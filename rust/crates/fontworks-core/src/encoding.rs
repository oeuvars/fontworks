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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// ISO 8859-1: U+0020–U+007E and U+00A0–U+00FF.
    Latin1,
    /// Windows code page 1252: Latin-1 plus 27 characters in 0x80–0x9F.
    Windows1252,
}

/// Windows-1252's 0x80–0x9F, the slots it adds to Latin-1.
const CP1252_EXTRA: [u32; 27] = [
    0x20AC, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x017D, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013,
    0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x017E, 0x0178,
];

impl Encoding {
    pub fn chars(self) -> Vec<char> {
        let latin1 = (0x20..=0x7E).chain(0xA0..=0xFF);
        match self {
            Encoding::Latin1 => latin1.filter_map(char::from_u32).collect(),
            Encoding::Windows1252 => latin1.chain(CP1252_EXTRA).filter_map(char::from_u32).collect(),
        }
    }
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
        let added = add_missing(&mut small, Encoding::Windows1252);
        assert_eq!(small.index_of_char('€').map(|i| small.glyphs[i].name.as_str()), Some("Euro"));
        assert!(added >= 27 && Encoding::Windows1252.chars().iter().all(|c| small.index_of_char(*c).is_some()));
    }
}
