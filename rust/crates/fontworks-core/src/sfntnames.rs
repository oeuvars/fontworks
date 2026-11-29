//! A font's `name` strings as FontForge's Python `sfnt_names` lists them:
//! English strings the font sets, else DefaultTTFEnglishNames' defaults,
//! then every other language. Binary fonts read their `name` table the way
//! parsettf.c does (TTFAddLangStr, then TTF_PSDupsDefault).

use plist::Value;

use crate::font::{Font, Source};

/// ttf_namemax: name IDs FontForge keeps.
pub const NAME_MAX: usize = 26;

/// One language's strings by name ID.
pub type LangNames = (u16, [Option<String>; NAME_MAX]);

/// macenc.c's _WinLangFromMac: Windows language IDs by Mac language code.
const WIN_LANG_FROM_MAC: [u16; 152] = [
    0x409, 0x40c, 0x407, 0x410, 0x413, 0x41d, 0x40a, 0x406, 0x416, 0x414, 0x40d, 0x411, 0x401, 0x40b, 0x408, 0x40f, 0x43a, 0x41f, 0x41a, 0x404, 
    0x420, 0x439, 0x41e, 0x412, 0x427, 0x415, 0x40e, 0x425, 0x426, 0x43b, 0x438, 0x429, 0x419, 0x804, 0x813, 0x43c, 0x41c, 0x418, 0x405, 0x41b, 
    0x424, 0x43d, 0xc1a, 0x42f, 0x402, 0x422, 0x423, 0x843, 0x43f, 0x42c, 0x82c, 0x42b, 0x437, 0x818, 0x440, 0x428, 0x442, 0x450, 0x850, 0x463, 
    0x492, 0x860, 0x459, 0x451, 0x461, 0x44f, 0x44e, 0x445, 0x44d, 0x447, 0x446, 0x448, 0x44c, 0x44b, 0x449, 0x44a, 0x45b, 0x455, 0x453, 0x454, 
    0x42a, 0x421, 0x464, 0x43e, 0x83e, 0x45e, 0x473, 0x472, 0x477, 0x441, 0x487, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 
    0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 
    0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x1000, 0x452, 0x42d, 0x403, 0x476, 0x46b, 
    0x474, 0x1000, 0x444, 0x480, 0xc51, 0x1000, 0x1000, 0x456, 0x436, 0x47e, 0x45d, 0x43c, 0xc3c, 0x83c, 0x1000, 0x1000, 0x46f, 0x42c, 0x1000,
];

/// URW's four-letter weight abbreviations and FontForge's names for them.
const KNOWN_WEIGHTS: [&str; 19] = ["Demi", "Bold", "Regu", "Medi", "Book", "Thin", "Ligh", "Heav", "Blac", "Ultr", "Nord", "Norm", "Gras", "Stan", "Halb", "Fett", "Mage", "Mitt", "Buch"];
const REAL_WEIGHTS: [&str; 19] = ["Demi", "Bold", "Regular", "Medium", "Book", "Thin", "Light", "Heavy", "Black", "Ultra", "Nord", "Normal", "Gras", "Standard", "Halbfett", "Fett", "Mager", "Mittel", "Buchschrift"];
const MODIFIERS: [&str; 7] = ["Ital", "Obli", "Kursive", "Cursive", "Slanted", "Expa", "Cond"];
const FULL_MODIFIERS: [&str; 7] = ["Italic", "Oblique", "Kursive", "Cursive", "Slanted", "Expanded", "Condensed"];

/// _GetModifiers: the style part of a font name, spelled out.
pub fn modifiers(fontname: &str, familyname: Option<&str>, weight: Option<&str>) -> String {
    let f = fontname.as_bytes();
    let mut fpt: Option<usize> = match fontname.find('-') {
        Some(i) => (i + 1 < f.len()).then_some(i + 1),
        None => familyname.and_then(|fam| {
            // The family name with spaces and vowels it may drop.
            let fam = fam.as_bytes();
            let (mut a, mut b) = (0, 0);
            while a < fam.len() && b < f.len() {
                if fam[a] == f[b] {
                    a += 1;
                    b += 1;
                } else if fam[a] == b' ' {
                    a += 1;
                } else if f[b] == b' ' {
                    b += 1;
                } else if b"aeiou".contains(&fam[a]) {
                    a += 1;
                } else {
                    break;
                }
            }
            (a == fam.len() && b < f.len()).then_some(b)
        }),
    };
    let lists: [(&[&str], &[&str]); 2] = [(&KNOWN_WEIGHTS, &REAL_WEIGHTS), (&MODIFIERS, &FULL_MODIFIERS)];
    if fpt.is_none() {
        fpt = lists.iter().flat_map(|(l, _)| l.iter()).filter_map(|m| fontname.find(m)).min();
    }
    if let Some(at) = fpt {
        let rest = &fontname[at..];
        if let Some(full) = lists.iter().find_map(|(l, full)| l.iter().position(|m| *m == rest).map(|i| full[i])) {
            return full.to_string();
        }
        return match rest {
            "BoldItal" => "BoldItalic".to_string(),
            "BoldObli" => "BoldOblique".to_string(),
            r => r.to_string(),
        };
    }
    match weight {
        Some(w) if !w.is_empty() => w.to_string(),
        _ => "Regular".to_string(),
    }
}

/// StripToASCII: non-ASCII characters dropped, the copyright sign as
/// "(c)", accented letters as their base and a spacing accent.
pub fn strip_to_ascii(text: &str) -> String {
    let all_ascii = text.bytes().all(|b| (b' '..0x7f).contains(&b) || b == b'\t' || b == b'\n' || b == b'\r');
    if all_ascii {
        return text.to_string();
    }
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' '..='~' | '\n' | '\t' => out.push(c),
            '\r' if chars.peek() != Some(&'\n') => out.push('\n'),
            '\u{a9}' => out.push_str("(c)"),
            c => icu_normalizer::DecomposingNormalizerBorrowed::new_nfkd().normalize(&c.to_string()).chars().skip_while(|d| *d == c).for_each(|d| match d {
                ' '..='~' => out.push(d),
                '\u{300}' => out.push('`'),
                '\u{301}' => out.push('\''),
                '\u{302}' => out.push('^'),
                '\u{303}' => out.push('~'),
                '\u{308}' => out.push(':'),
                _ => {}
            }),
        }
    }
    out
}

fn be16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |x| u16::from_be_bytes([x[0], x[1]]))
}

/// The `name` table as TTFAddLangStr gathers it: languages in the order
/// they first appear, a Windows string replacing a Mac one, otherwise the
/// first string kept.
pub fn read_binary(data: &[u8]) -> Vec<LangNames> {
    let Ok(f) = read_fonts::FontRef::new(data).or_else(|_| read_fonts::FontRef::from_index(data, 0)) else { return Vec::new() };
    let Some(t) = f.table_data(read_fonts::types::Tag::new(b"name")) else { return Vec::new() };
    let t = t.as_bytes();
    let (count, strings) = (be16(t, 2) as usize, be16(t, 4) as usize);
    let mut out: Vec<LangNames> = Vec::new();
    let mut from_mac: Vec<(u16, usize)> = Vec::new();
    for k in 0..count {
        let r = 6 + 12 * k;
        let (plat, spec, lang, id, len, off) = (be16(t, r), be16(t, r + 2), be16(t, r + 4), be16(t, r + 6) as usize, be16(t, r + 8) as usize, be16(t, r + 10) as usize);
        if id >= NAME_MAX {
            continue;
        }
        let Some(bytes) = t.get(strings + off..strings + off + len) else { continue };
        let text = match (plat, spec) {
            (1, 0) => encoding_rs::MACINTOSH.decode_without_bom_handling(bytes).0.into_owned(),
            (0, _) | (3, 0 | 1 | 10) => char::decode_utf16(bytes.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]]))).map(|c| c.unwrap_or('\u{fffd}')).collect(),
            _ => continue,
        };
        if text.is_empty() {
            continue;
        }
        let mut lang = if plat == 0 || plat == 1 { WIN_LANG_FROM_MAC.get(lang as usize).copied().unwrap_or(0xffff) } else { lang };
        if lang & 0xff00 == 0 {
            lang |= 0x400;
        }
        let i = match out.iter().position(|(l, _)| *l == lang) {
            Some(i) => i,
            None => {
                out.push((lang, Default::default()));
                out.len() - 1
            }
        };
        let mac = from_mac.contains(&(lang, id));
        match &out[i].1[id] {
            None => {
                out[i].1[id] = Some(text);
                if plat == 0 || plat == 1 {
                    from_mac.push((lang, id));
                }
            }
            Some(old) if *old == text => {
                if plat == 3 {
                    from_mac.retain(|e| *e != (lang, id));
                }
            }
            Some(_) if plat == 3 && mac => {
                out[i].1[id] = Some(text);
                from_mac.retain(|e| *e != (lang, id));
            }
            // A second string for the same language: scripts keep the
            // second (python and native scripts answer "Use Second").
            Some(_) if plat != 1 => out[i].1[id] = Some(text),
            Some(_) => {}
        }
    }
    out
}

/// FindLangEntry: English, else a language ending in 9, else the first
/// ASCII string, else the first.
fn find_lang_entry(names: &[LangNames], id: usize) -> Option<String> {
    let with = |l: &LangNames| l.1[id].clone();
    let en = names.iter().find(|l| l.0 == 0x409).and_then(with);
    let nine = || names.iter().find(|l| l.0 & 0xf == 9).and_then(with);
    let ascii = || names.iter().find_map(|l| l.1[id].clone().filter(|s| s.bytes().all(|b| (b' '..127).contains(&b))));
    let any = || names.iter().find_map(with);
    en.or_else(nine).or_else(ascii).or_else(any)
}

/// The CFF top dict's strings FontForge prefers to the `name` table's.
fn cff_strings(data: &[u8]) -> [Option<String>; 4] {
    use read_fonts::ps::cff::dict::{Entry, entries};
    use read_fonts::FontRead;
    let mut out: [Option<String>; 4] = Default::default();
    let Ok(f) = read_fonts::FontRef::new(data).or_else(|_| read_fonts::FontRef::from_index(data, 0)) else { return out };
    let Some(cff) = f.table_data(read_fonts::types::Tag::new(b"CFF ")).and_then(|d| read_fonts::ps::cff::v1::Cff::read(d).ok()) else { return out };
    let Some(top) = cff.top_dicts().get(0) else { return out };
    let text = |sid: read_fonts::ps::Sid| {
        let b = match sid.resolve_standard() {
            Ok(b) => Some(b),
            Err(i) => cff.strings().get(i),
        };
        b.map(|b| String::from_utf8_lossy(b).into_owned())
    };
    let (mut copyright, mut notice) = (None, None);
    entries(top, None).flatten().for_each(|e| match e {
        Entry::Copyright(s) => copyright = text(s),
        Entry::Notice(s) => notice = text(s),
        Entry::FamilyName(s) => out[1] = text(s),
        Entry::FullName(s) => out[2] = text(s),
        Entry::Version(s) => out[3] = text(s),
        _ => {}
    });
    out[0] = copyright.or(notice);
    out
}

/// A binary font's copyright, family, full name and version as
/// SFFillFromTTF leaves them (CFF strings first, ASCII-stripped where
/// FontForge strips them).
pub fn binary_font_strings(data: &[u8], names: &[LangNames]) -> [Option<String>; 4] {
    let cff = cff_strings(data);
    let version = cff[3].clone().or_else(|| {
        let v = find_lang_entry(names, 5)?;
        Some(match v.get(..8).filter(|p| p.eq_ignore_ascii_case("Version ")) {
            Some(_) => v[8..].strip_suffix(' ').unwrap_or(&v[8..]).to_string(),
            None => v,
        })
    });
    let copyright = cff[0].clone().or_else(|| find_lang_entry(names, 0)).map(|s| strip_to_ascii(&s));
    let family = cff[1].clone().or_else(|| find_lang_entry(names, 1)).filter(|s| !s.is_empty()).map(|s| strip_to_ascii(&s));
    let full = cff[2].clone().or_else(|| find_lang_entry(names, 4)).filter(|s| !s.is_empty());
    [copyright, family, full, Some(version.map_or_else(|| "1.0".to_string(), |v| strip_to_ascii(&v)))]
}

/// The font's own strings by language: an SFD's LangName lines (and the
/// designer and license kept in the font info), a binary font's `name`
/// table less what TTF_PSDupsDefault drops.
pub fn explicit(font: &Font) -> Vec<LangNames> {
    let records = crate::fontinfo::get(font, "openTypeNameRecords").and_then(|v| v.as_array().cloned());
    if let (Source::Binary { data }, None) = (&font.source, &records) {
        let mut names = read_binary(data);
        let [copyright, family, full, version] = binary_font_strings(data, &names);
        let fontname = font.info.postscript_name.clone();
        let weight = crate::pfminfo::weight_name(font);
        if let Some((_, en)) = names.iter_mut().find(|l| l.0 == 0x409) {
            let mut drop_if = |id: usize, v: Option<String>| {
                if v.is_some() && en[id] == v {
                    en[id] = None;
                }
            };
            drop_if(1, family.clone());
            drop_if(0, copyright);
            drop_if(4, full);
            drop_if(5, version.map(|v| format!("Version {v} ")));
            drop_if(2, Some(modifiers(&fontname, family.as_deref(), weight.as_deref())));
            en[6] = None;
        }
        return names;
    }
    let mut out: Vec<LangNames> = Vec::new();
    let mut put = |lang: u16, id: usize, text: String| {
        if id >= NAME_MAX {
            return;
        }
        match out.iter_mut().find(|l| l.0 == lang) {
            Some(l) => l.1[id] = Some(text),
            None => {
                let mut l: LangNames = (lang, Default::default());
                l.1[id] = Some(text);
                out.push(l);
            }
        }
    };
    let i = &font.info;
    [(9usize, &i.designer), (13, &i.license)].into_iter().filter(|(_, v)| !v.is_empty()).for_each(|(id, v)| put(0x409, id, v.clone()));
    records.unwrap_or_default().iter().filter_map(Value::as_dictionary).for_each(|d| {
        let n = |k: &str| d.get(k).and_then(Value::as_signed_integer);
        if let (Some(id), Some(lang), Some(t)) = (n("nameID"), n("languageID"), d.get("string").and_then(Value::as_string)) {
            put(lang as u16, id as usize, t.to_string());
        }
    });
    // English first, as FontForge keeps it whatever the file order.
    out.sort_by_key(|l| l.0 != 0x409);
    out
}

/// DefaultTTFEnglishNames: copyright, family, subfamily, unique ID, full
/// name, version and PostScript name from the font's own fields.
pub fn english_defaults(font: &Font) -> [Option<String>; 7] {
    let i = &font.info;
    let text = |k: &str| crate::fontinfo::get(font, k).and_then(|v| v.as_string().map(str::to_string));
    let (copyright, family, full, version) = match &font.source {
        Source::Binary { data } if crate::fontinfo::get(font, "openTypeNameRecords").is_none() => {
            let [c, f, full, v] = binary_font_strings(data, &read_binary(data));
            (c, f, full, v)
        }
        _ => (
            (!i.copyright.is_empty()).then(|| i.copyright.clone()),
            (!i.family.is_empty()).then(|| i.family.clone()),
            text("postscriptFullName").or_else(|| font.extra.lib.get(&format!("{}fullname", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_string().map(str::to_string))),
            (!i.version.is_empty()).then(|| i.version.clone()),
        ),
    };
    let fontname = i.postscript_name.clone();
    let weight = crate::pfminfo::weight_name(font);
    let secs = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64));
    let date = crate::fontinfo::date(secs);
    let (y, m, d) = (&date[0..4], date[5..7].trim_start_matches('0'), date[8..10].trim_start_matches('0'));
    let unique = format!("FontForge 2.0 : {} : {d}-{m}-{y}", full.clone().unwrap_or_else(|| fontname.clone()));
    let version = match &font.cid {
        Some(_) => format!("Version {:.6}", font.extra.lib.get(&format!("{}cidversion", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_real()).unwrap_or(1.0)),
        None => version.map_or_else(|| "Version 1.0".to_string(), |v| format!("Version {}", v.chars().take(20).collect::<String>())),
    };
    [copyright, family.clone(), Some(modifiers(&fontname, family.as_deref(), weight.as_deref())), Some(unique), full, Some(version), (!fontname.is_empty()).then_some(fontname)]
}

/// Python's `sfnt_names`: (language, name ID, string), English first.
pub fn sfnt_names(font: &Font) -> Vec<(u16, usize, String)> {
    let names = explicit(font);
    let defaults = english_defaults(font);
    let en = names.iter().find(|l| l.0 == 0x409);
    let mut out: Vec<(u16, usize, String)> = (0..NAME_MAX)
        .filter_map(|id| {
            let s = en.and_then(|l| l.1[id].clone()).or_else(|| defaults.get(id).cloned().flatten())?;
            Some((0x409, id, s))
        })
        .collect();
    names.iter().filter(|l| l.0 != 0x409).for_each(|(lang, n)| n.iter().enumerate().for_each(|(id, s)| out.extend(s.clone().map(|s| (*lang, id, s)))));
    out
}
