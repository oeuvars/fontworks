//! UFO fontinfo values the model has no field for (OS/2 vendor, panose,
//! embedding, sub- and superscript metrics, underline, gasp...): set ones
//! live in [`crate::Extra::info`]; unset ones come from the source, a
//! UFO's fontinfo or a binary font's OS/2, post, head and gasp tables.

use plist::Value;
use read_fonts::{FontRef, TableProvider};

use crate::font::{Font, Source};

fn int(v: impl Into<i64>) -> Value {
    Value::Integer(v.into().into())
}

/// Bit numbers set in `bits`, as UFO bit lists are written.
fn bit_list(bits: u64, count: u32) -> Value {
    Value::Array((0..count).filter(|b| bits >> b & 1 == 1).map(|b| int(b as i64)).collect())
}

/// fontinfo keys read from a binary font's tables.
pub fn from_binary(data: &[u8]) -> plist::Dictionary {
    let mut d = plist::Dictionary::new();
    let Ok(f) = FontRef::new(data).or_else(|_| FontRef::from_index(data, 0)) else { return d };
    if let Ok(os2) = f.os2() {
        let vendor: String = os2.ach_vend_id().to_be_bytes().iter().map(|b| *b as char).collect();
        d.insert("openTypeOS2VendorID".into(), Value::String(vendor.trim_end().to_string()));
        d.insert("openTypeOS2WidthClass".into(), int(os2.us_width_class() as i64));
        d.insert("openTypeOS2Type".into(), bit_list(os2.fs_type() as u64, 16));
        d.insert("openTypeOS2Panose".into(), Value::Array(os2.panose_10().iter().map(|b| int(*b as i64)).collect()));
        let fc = os2.s_family_class() as u16;
        d.insert("openTypeOS2FamilyClass".into(), Value::Array(vec![int((fc >> 8) as i64), int((fc & 255) as i64)]));
        [
            ("openTypeOS2SubscriptXSize", os2.y_subscript_x_size()),
            ("openTypeOS2SubscriptYSize", os2.y_subscript_y_size()),
            ("openTypeOS2SubscriptXOffset", os2.y_subscript_x_offset()),
            ("openTypeOS2SubscriptYOffset", os2.y_subscript_y_offset()),
            ("openTypeOS2SuperscriptXSize", os2.y_superscript_x_size()),
            ("openTypeOS2SuperscriptYSize", os2.y_superscript_y_size()),
            ("openTypeOS2SuperscriptXOffset", os2.y_superscript_x_offset()),
            ("openTypeOS2SuperscriptYOffset", os2.y_superscript_y_offset()),
            ("openTypeOS2StrikeoutSize", os2.y_strikeout_size()),
            ("openTypeOS2StrikeoutPosition", os2.y_strikeout_position()),
        ]
        .into_iter()
        .for_each(|(k, v)| drop(d.insert(k.into(), int(v as i64))));
        let ranges = [os2.ul_unicode_range_1(), os2.ul_unicode_range_2(), os2.ul_unicode_range_3(), os2.ul_unicode_range_4()];
        d.insert("openTypeOS2UnicodeRanges".into(), Value::Array(ranges.iter().enumerate().flat_map(|(i, r)| (0..32).filter(move |b| r >> b & 1 == 1).map(move |b| int((i * 32 + b) as i64))).collect()));
        if let (Some(a), Some(b)) = (os2.ul_code_page_range_1(), os2.ul_code_page_range_2()) {
            d.insert("openTypeOS2CodePageRanges".into(), bit_list(a as u64 | (b as u64) << 32, 64));
        }
        d.insert("openTypeOS2Selection".into(), Value::Array([7u16, 8, 9].iter().filter(|b| os2.fs_selection().bits() >> **b & 1 == 1).map(|b| int(*b as i64)).collect()));
        d.insert("com.fontworks.os2Version".into(), int(os2.version() as i64));
    }
    // A CFF font's underline and weight come from its top DICT
    // (cffinfofillup; post is not read for them); the position kept here
    // is post's, the top of the underline.
    let top = f.cff().ok().and_then(|c| c.top_dicts().get(0).map(|t| (c.clone(), crate::psdict::parse_dict(t))));
    if let Some((cff, ops)) = &top {
        let get = |op: u16| ops.iter().find(|(o, _)| *o == op).and_then(|(_, v)| v.last().copied());
        let (upos, uwidth) = (get((12 << 8) | 3).unwrap_or(-100.0), get((12 << 8) | 4).unwrap_or(50.0));
        let num = |v: f64| if v.fract() == 0.0 { int(v as i64) } else { Value::Real(v) };
        d.insert("postscriptUnderlinePosition".into(), num(upos + (uwidth as i64 / 2) as f64));
        d.insert("postscriptUnderlineThickness".into(), num(uwidth));
        if let Some(sid) = get(4) {
            if let Some(w) = cff.string(read_fonts::ps::Sid::new(sid as u16)) {
                d.insert("postscriptWeightName".into(), Value::String(String::from_utf8_lossy(w).into_owned()));
            }
        }
    } else if let Ok(post) = f.post() {
        d.insert("postscriptUnderlinePosition".into(), int(post.underline_position().to_i16() as i64));
        d.insert("postscriptUnderlineThickness".into(), int(post.underline_thickness().to_i16() as i64));
    }
    // Else the weight from the OS/2 class (parsettf.c).
    if !d.contains_key("postscriptWeightName") {
        if let Ok(os2) = f.os2() {
            let w = os2.us_weight_class();
            let name = match w {
                0..=100 => "Thin",
                101..=200 => "Extra-Light",
                201..=300 => "Light",
                301..=400 => "Book",
                401..=500 => "Medium",
                501..=600 => "Demi",
                601..=700 => "Bold",
                701..=800 => "Heavy",
                _ => "Black",
            };
            d.insert("postscriptWeightName".into(), Value::String(name.into()));
        }
    }
    if let Ok(head) = f.head() {
        let flags = head.flags().bits();
        d.insert("openTypeHeadFlags".into(), bit_list(flags as u64 & !0b11, 16));
        // LONGDATETIME counts seconds from 1904-01-01.
        let secs = head.created().as_secs() - 2_082_844_800;
        d.insert("openTypeHeadCreated".into(), Value::String(crate::fontinfo::date(secs)));
        d.insert("com.fontworks.sfntRevision".into(), Value::Real(head.font_revision().to_f64()));
    }
    if let Some(gasp) = f.data_for_tag(read_fonts::types::Tag::new(b"gasp")) {
        let b = gasp.as_bytes();
        let n = b.get(2..4).map_or(0, |x| u16::from_be_bytes([x[0], x[1]]) as usize);
        let records: Vec<Value> = (0..n)
            .filter_map(|i| {
                let r = b.get(4 + i * 4..8 + i * 4)?;
                let mut e = plist::Dictionary::new();
                e.insert("rangeMaxPPEM".into(), int(u16::from_be_bytes([r[0], r[1]]) as i64));
                e.insert("rangeGaspBehavior".into(), bit_list(u16::from_be_bytes([r[2], r[3]]) as u64, 4));
                Some(Value::Dictionary(e))
            })
            .collect();
        d.insert("openTypeGaspRangeRecords".into(), Value::Array(records));
        d.insert("com.fontworks.gaspVersion".into(), int(b.get(0..2).map_or(0, |x| u16::from_be_bytes([x[0], x[1]]) as i64)));
    }
    d
}

/// Seconds since 1970 from a `YYYY/MM/DD HH:MM:SS` date.
pub fn date_secs(text: &str) -> Option<i64> {
    let n: Vec<i64> = text.split(|c: char| !c.is_ascii_digit()).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
    let [y, m, d, hh, mm, ss] = n.get(..6)?.try_into().ok()?;
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// `YYYY/MM/DD HH:MM:SS` for seconds since 1970, as UFO dates are written.
pub fn date(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + (month <= 2) as i64;
    format!("{year:04}/{month:02}/{day:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// A fontinfo value: set in the model's extras, else the source's.
pub fn get(font: &Font, key: &str) -> Option<Value> {
    if let Some(v) = font.extra.info.get(key) {
        return Some(v.clone());
    }
    match &font.source {
        Source::Ufo(ufo) => plist::to_value(&ufo.font_info).ok()?.as_dictionary()?.get(key).cloned(),
        Source::Binary { data } => from_binary(data).get(key).cloned(),
        Source::Imported => None,
    }
}

/// Sets (or with `None`, clears to unset) a fontinfo value.
pub fn set(font: &mut Font, key: &str, v: Option<Value>) {
    match v {
        Some(v) => drop(font.extra.info.insert(key.to_string(), v)),
        None => {
            font.extra.info.remove(key);
        }
    }
}

/// Seeds a new UFO's fontinfo from a binary source, so values the model
/// has no field for survive conversion. `com.fontworks.*` keys are not
/// fontinfo keys and stay out.
pub fn seed(font: &Font, info: &mut norad::FontInfo) {
    let Source::Binary { data } = &font.source else { return };
    let Ok(mut v) = plist::to_value(&*info) else { return };
    let Some(d) = v.as_dictionary_mut() else { return };
    from_binary(data).into_iter().filter(|(k, _)| !k.starts_with("com.")).for_each(|(k, x)| drop(d.insert(k, x)));
    if let Ok(i) = plist::from_value(&v) {
        *info = i;
    }
}

/// The number a version string gives, as FontForge reads it for
/// head.fontRevision: the first number in it, if it fits 16.16.
pub fn version_number(version: &str) -> Option<f64> {
    let start = version.find(|c: char| c.is_ascii_digit())?;
    let rest = &version[start..];
    // C's strtod also takes hex floats and exponents; anything it would
    // read past 16.16 does not fit.
    if rest.starts_with("0x") || rest.starts_with("0X") {
        return None;
    }
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == 'e' || c == 'E' || c == '+' || c == '-')).unwrap_or(rest.len());
    let v: f64 = rest[..end].trim_end_matches(['e', 'E', '+', '-']).parse().ok()?;
    (v.is_finite() && v < 32768.0).then_some(v)
}

/// head.fontRevision as FontForge writes it: the font's sfntRevision when
/// set, else the version's number, else 1.0; truncated to 16.16.
pub fn head_revision(font: &Font) -> u32 {
    let set = font.extra.lib.get(&format!("{}sfntRevision", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)));
    let v = set.or_else(|| version_number(&font.info.version)).unwrap_or(1.0);
    ((v * 65536.0).floor().clamp(0.0, 0x7fff_ffff as f64)) as u32
}

/// The WOFF header's version: woffMajorVersion/woffMinorVersion when set,
/// else the version string's number read as major.minor, else 1.0.
pub fn woff_version(font: &Font) -> (u16, u16) {
    let int = |k: &str| get(font, k).and_then(|v| v.as_signed_integer());
    if let (Some(a), Some(b)) = (int("woffMajorVersion"), int("woffMinorVersion")) {
        return (a as u16, b as u16);
    }
    let v = &font.info.version;
    if version_number(v).is_some() {
        let start = v.find(|c: char| c.is_ascii_digit()).unwrap_or(0);
        let num: String = v[start..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        let (a, b) = num.split_once('.').unwrap_or((&num, "0"));
        let digits = |t: &str| t.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().unwrap_or(0).min(65535) as u16;
        return (digits(a), digits(b));
    }
    (1, 0)
}
