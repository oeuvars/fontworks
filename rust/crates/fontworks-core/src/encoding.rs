//! Font-wide encoding work from FontForge's Encoding menu: renaming every
//! glyph to a namelist, ordering glyphs by Unicode, and adding the glyphs a
//! legacy 8-bit encoding needs.

use crate::font::Font;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Names {
    /// AGL names where one exists (`Aacute`, `quoteright`), else `uniXXXX`.
    Friendly,
    /// `uniXXXX`, or `uXXXXX` above the BMP, for every encoded glyph.
    Production,
}

/// A legacy 8-bit code page whose characters a font can be filled out to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// ISO 8859-1: U+0020–U+007E and U+00A0–U+00FF.
    Latin1,
    /// Any single-byte code page encoding_rs knows: Mac Roman, the
    /// Windows 125x pages, ISO 8859-2 and on, KOI8.
    CodePage(&'static encoding_rs::Encoding),
}

/// The code pages the Encoding commands offer, by their usual names.
pub const CODE_PAGES: [(&str, &encoding_rs::Encoding); 16] = [
    ("Windows-1252", encoding_rs::WINDOWS_1252),
    ("Mac Roman", encoding_rs::MACINTOSH),
    ("Mac Cyrillic", encoding_rs::X_MAC_CYRILLIC),
    ("Windows-1250 Central European", encoding_rs::WINDOWS_1250),
    ("Windows-1251 Cyrillic", encoding_rs::WINDOWS_1251),
    ("Windows-1253 Greek", encoding_rs::WINDOWS_1253),
    ("Windows-1254 Turkish", encoding_rs::WINDOWS_1254),
    ("Windows-1257 Baltic", encoding_rs::WINDOWS_1257),
    ("Windows-1258 Vietnamese", encoding_rs::WINDOWS_1258),
    ("ISO 8859-2 Latin-2", encoding_rs::ISO_8859_2),
    ("ISO 8859-4 Baltic", encoding_rs::ISO_8859_4),
    ("ISO 8859-5 Cyrillic", encoding_rs::ISO_8859_5),
    ("ISO 8859-7 Greek", encoding_rs::ISO_8859_7),
    ("ISO 8859-13 Baltic", encoding_rs::ISO_8859_13),
    ("ISO 8859-15 Latin-9", encoding_rs::ISO_8859_15),
    ("KOI8-R", encoding_rs::KOI8_R),
];

impl Encoding {
    /// The printable characters in slot order, 0x20 to 0xFF.
    pub fn chars(self) -> Vec<char> {
        match self {
            Encoding::Latin1 => (0x20..=0x7E).chain(0xA0..=0xFF).filter_map(char::from_u32).collect(),
            Encoding::CodePage(page) => (0x20..=0xFFu8)
                .filter_map(|b| page.decode_without_bom_handling_and_without_replacement(&[b])?.chars().next())
                .filter(|c| !c.is_control())
                .collect(),
        }
    }
}

/// The code page a typed name means: `mac roman`, `1251`, `8859-5`,
/// `latin1`. Spaces, hyphens and case do not matter.
pub fn code_page(name: &str) -> Option<(&'static str, Encoding)> {
    let squash = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
    let want = squash(name);
    if want.is_empty() {
        return None;
    }
    let latin1 = ("Latin-1", Encoding::Latin1);
    let pages = std::iter::once(latin1).chain(CODE_PAGES.iter().map(|(n, p)| (*n, Encoding::CodePage(p))));
    let pages: Vec<_> = pages.collect();
    pages.iter().find(|(n, _)| squash(n).starts_with(&want)).or_else(|| pages.iter().find(|(n, _)| squash(n).contains(&want))).copied()
}

/// FontForge's Reencode with slots added: an empty glyph for each missing
/// character, then the encoding's glyphs moved to the front in slot order.
/// Returns how many glyphs were added and how many the encoding placed.
pub fn reencode(font: &mut Font, encoding: Encoding) -> (usize, usize) {
    let added = add_missing(font, encoding);
    (added, reorder(font, encoding))
}

/// Moves the encoding's glyphs to the front in slot order, after
/// `.notdef`, the way FontForge's Reencode lays out the font view. The
/// rest keep their order. Returns how many glyphs the encoding placed.
pub fn reorder(font: &mut Font, encoding: Encoding) -> usize {
    let chars = encoding.chars();
    let slot = |g: &crate::font::Glyph| g.unicodes.iter().filter_map(|c| chars.iter().position(|e| e == c)).min();
    let placed = font.glyphs.iter().filter(|g| slot(g).is_some()).count();
    font.glyphs.sort_by_key(|g| (g.name != ".notdef", slot(g).unwrap_or(usize::MAX)));
    font.reindex();
    placed
}

/// The name a character takes under a namelist.
pub fn name_for(c: char, names: Names) -> String {
    let code = format!("{:04X}", c as u32);
    match (names, crate::agl::name(c)) {
        (Names::Friendly, Some(n)) => n.to_string(),
        _ if code.len() > 4 => format!("u{code}"),
        _ => format!("uni{code}"),
    }
}

/// Renames every encoded glyph to the namelist, keeping suffixes such as
/// `.sc` off unencoded glyphs alone. Components and kerning follow. Returns
/// how many glyphs were renamed; a name already taken is left as it was.
pub fn rename_all(font: &mut Font, names: Names) -> usize {
    let plan: Vec<(String, String)> = font
        .glyphs
        .iter()
        .filter_map(|g| Some((g.name.clone(), name_for(*g.unicodes.first()?, names))))
        .filter(|(old, new)| old != new && old != ".notdef")
        .collect();
    plan.iter().filter(|(old, new)| font.rename_glyph(old, new).is_ok()).count()
}

/// Puts encoded glyphs in Unicode order after `.notdef`, then the
/// unencoded ones in their current order.
pub fn sort_by_unicode(font: &mut Font) {
    let key = |g: &crate::font::Glyph| (g.name != ".notdef", g.unicodes.first().map_or(u32::MAX, |c| *c as u32));
    font.glyphs.sort_by_key(key);
    font.reindex();
}

/// Adds an empty glyph for each character of the encoding the font lacks,
/// named friendly. Returns how many were added.
pub fn add_missing(font: &mut Font, encoding: Encoding) -> usize {
    let width = font.info.units_per_em / 2.0;
    let missing: Vec<char> = encoding.chars().into_iter().filter(|c| font.index_of_char(*c).is_none()).collect();
    missing
        .into_iter()
        .filter(|c| font.add_glyph(&name_for(*c, Names::Friendly), Some(*c), width).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namelists_order_and_encodings() {
        let mut font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let aacute = font.index_of_char('á').unwrap();
        let before = font.glyphs[aacute].name.clone();
        let n = rename_all(&mut font, Names::Production);
        assert!(n > 500, "{n} renamed");
        assert_eq!(font.glyphs[aacute].name, "uni00E1");
        // Composites follow their bases.
        assert!(font.glyphs[aacute].components.iter().any(|c| c.base == "uni0061"), "{:?}", font.glyphs[aacute].components);
        rename_all(&mut font, Names::Friendly);
        assert_eq!(font.glyphs[aacute].name, before);
        assert_eq!(name_for('\u{1F600}', Names::Production), "u1F600");

        sort_by_unicode(&mut font);
        assert_eq!(font.glyphs[0].name, ".notdef");
        let codes: Vec<u32> = font.glyphs.iter().filter_map(|g| g.unicodes.first()).map(|c| *c as u32).collect();
        assert!(codes.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(font.index_of_char('a').map(|i| font.glyphs[i].name.as_str()), Some("a"));

        let mut small = crate::Font::blank("x.ufo".into());
        let cp1252 = Encoding::CodePage(encoding_rs::WINDOWS_1252);
        assert_eq!(cp1252.chars().len(), 95 + 96 + 27);
        let added = add_missing(&mut small, cp1252);
        assert_eq!(small.index_of_char('€').map(|i| small.glyphs[i].name.as_str()), Some("Euro"));
        assert!(added >= 27 && cp1252.chars().iter().all(|c| small.index_of_char(*c).is_some()));
        // Mac Roman: the Apple logo slot is private use, 0xF0 decodes to it.
        let mac = Encoding::CodePage(encoding_rs::MACINTOSH);
        assert!(mac.chars().contains(&'\u{F8FF}') && mac.chars().contains(&'ﬁ'));
        // Every slot from 0x20 but DEL is printable.
        assert_eq!(mac.chars().len(), 223);
        // Reencoding Georgia to Mac Roman lays out its slots in order: space
        // first, then Ä (0x80) right after the tilde (0x7E).
        let placed = reorder(&mut font, mac);
        assert_eq!(font.glyphs[1].unicodes.first(), Some(&' '));
        assert_eq!(font.index_of_char('Ä'), font.index_of_char('~').map(|i| i + 1));
        assert!(placed > 200 && font.glyphs[1..=placed].iter().all(|g| g.unicodes.iter().any(|u| mac.chars().contains(u))));
        assert_eq!(code_page("mac roman").map(|p| p.0), Some("Mac Roman"));
        assert_eq!(code_page("1251").map(|p| p.0), Some("Windows-1251 Cyrillic"));
        assert_eq!(code_page("latin1").map(|p| p.1), Some(Encoding::Latin1));
        assert_eq!(code_page("8859-5").map(|p| p.0), Some("ISO 8859-5 Cyrillic"));
        let koi = Encoding::CodePage(encoding_rs::KOI8_R).chars();
        assert!(koi.contains(&'Ж') && koi.contains(&'─'));
    }
}

/// The font's encoding name, as FontForge reports it.
pub fn encoding_name(f: &crate::font::Font) -> String {
    f.extra.lib.get(&format!("{}encoding", crate::ATTR_PREFIX)).and_then(plist::Value::as_string).map(str::to_string).unwrap_or_else(|| {
        if f.glyphs.iter().any(|g| g.unicodes.iter().any(|c| *c as u32 > 0xFFFF)) { "UnicodeFull".into() } else { "UnicodeBmp".into() }
    })
}

/// Each glyph's slot in the font's encoding (FontForge's glyph.encoding):
/// the glyph index for Custom and Original, the code point for Unicode,
/// the code-page position for 8-bit encodings; glyphs the encoding has
/// no slot for follow in glyph order.
pub fn encoding_slots(f: &crate::font::Font) -> Vec<i64> {
    let name = encoding_name(f);
    let low = name.to_lowercase();
    let attr = format!("{}slot", crate::ATTR_PREFIX);
    if low == "custom" || low == "original" || low.starts_with("compacted") {
        // SFD slots when the file gave them, else glyph order.
        let given: Vec<Option<i64>> = f.glyphs.iter().map(|g| g.lib.get(&attr).and_then(plist::Value::as_signed_integer).filter(|v| *v >= 0)).collect();
        return if given.iter().all(Option::is_some) { given.into_iter().flatten().collect() } else { (0..f.glyphs.len() as i64).collect() };
    }
    let table: Option<Vec<char>> = (!low.starts_with("unicode") && !low.starts_with("iso10646")).then(|| crate::encoding::code_page(&name).map(|(_, e)| e.chars())).flatten();
    let size = match &table {
        Some(_) => 256,
        None if low.contains("full") || low.contains("4") => 0x110000,
        None => 0x10000,
    };
    let mut next = size;
    // A slot holds one glyph: a second glyph mapping to it (a duplicate
    // code point) goes with the unencoded glyphs, as FontForge's map does.
    let mut taken = std::collections::HashSet::new();
    // In an 8-bit encoding the slots an SFD gave stand (FontForge keeps the
    // file's map); the rest follow the encoding.
    f.glyphs
        .iter()
        .map(|g| {
            if let Some(given) = g.lib.get(&attr).and_then(plist::Value::as_signed_integer).filter(|v| *v >= 0 && table.is_some() && !taken.contains(v)) {
                taken.insert(given);
                return given;
            }
            let slot = match (&table, g.unicode()) {
                (Some(t), Some(c)) => t.iter().position(|x| *x == c).map(|p| p as i64 + 0x20).filter(|_| (c as u32) >= 0x20),
                // An SFD's own slot stands; a map built from code points (a
                // binary font's cmap, or a re-encoding) leaves a glyph with
                // several at the last of them.
                (None, _) if g.lib.get(&attr).and_then(plist::Value::as_signed_integer).is_some_and(|v| v >= 0 && v < size) => g.lib.get(&attr).and_then(plist::Value::as_signed_integer),
                (None, Some(c)) => match g.lib.get(&attr).and_then(plist::Value::as_signed_integer).filter(|v| *v >= 0 && *v < size) {
                    Some(given) => Some(given),
                    None => g.unicodes.iter().map(|u| *u as i64).filter(|u| *u < size).max().or_else(|| ((c as i64) < size).then_some(c as i64)),
                },
                (None, Some(c)) if (c as i64) < size => Some(c as i64),
                _ => None,
            };
            match slot.filter(|s| taken.insert(*s)) {
                Some(s) => s,
                // An unencoded glyph keeps the slot its SFD gave it.
                None => match g.lib.get(&attr).and_then(plist::Value::as_signed_integer).filter(|v| *v >= size && !taken.contains(v)) {
                    Some(given) => {
                        taken.insert(given);
                        next = next.max(given + 1);
                        given
                    }
                    None => {
                        next += 1;
                        next - 1
                    }
                },
            }
        })
        .collect()
}

/// `UniFromEnc`: the code point the font's encoding gives `slot`, -1 for
/// none (custom encodings, slots past the encoding).
pub fn slot_unicode(f: &crate::font::Font, slot: i64) -> i64 {
    let name = encoding_name(f);
    let low = name.to_lowercase();
    if low.starts_with("unicode") || low.starts_with("iso10646") {
        return if (0..encoding_size(f)).contains(&slot) { slot } else { -1 };
    }
    if !(0..256).contains(&slot) {
        return -1;
    }
    // FontForge's encoding names (iso8859_1, mac, win, adobestandard...).
    let squashed: String = low.chars().filter(char::is_ascii_alphanumeric).collect();
    if squashed == "adobestandard" {
        return crate::agl::standard_encoding(slot as usize).and_then(crate::agl::unicode).map_or(-1, |c| c as i64);
    }
    if ["iso88591", "isolatin1", "latin1"].contains(&squashed.as_str()) {
        return slot;
    }
    let label = match squashed.as_str() {
        "mac" | "macroman" => "macintosh".to_string(),
        "win" => "windows-1252".to_string(),
        s if s.starts_with("iso8859") => format!("iso-8859-{}", &s[7..]),
        _ => low,
    };
    let Some(enc) = encoding_rs::Encoding::for_label(label.as_bytes()) else { return -1 };
    if slot < 0x20 {
        return slot;
    }
    enc.decode_without_bom_handling_and_without_replacement(&[slot as u8]).and_then(|s| s.chars().next()).map_or(-1, |c| c as i64)
}

/// FontForge's map->enccount: the encoding's slots, or past the last
/// glyph's slot when unencoded glyphs follow them.
pub fn enc_count(f: &crate::font::Font) -> i64 {
    encoding_slots(f).into_iter().max().map_or(0, |m| m + 1).max(encoding_size(f))
}

/// The number of slots the encoding has before unencoded glyphs.
pub fn encoding_size(f: &crate::font::Font) -> i64 {
    let low = encoding_name(f).to_lowercase();
    if low.starts_with("unicode") || low.starts_with("iso10646") {
        if low.contains("full") || low.contains("4") { 0x110000 } else { 0x10000 }
    } else if crate::encoding::code_page(&encoding_name(f)).is_some() {
        256
    } else {
        0
    }
}
