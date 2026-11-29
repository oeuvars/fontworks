//! FontForge's PostScript Private dictionary (`struct psdict`): an ordered
//! list of key and value strings, kept in the font lib so every entry and
//! its order survive. It is filled from an SFD's `BeginPrivate` block, a
//! CFF Private DICT (cffprivatefillup in parsettf.c) or, for fonts that
//! have neither, from the hinting values; the hinting values are kept in
//! step with it.

use crate::font::Font;

const KEY: &str = "privatedict";

/// The entries in order.
pub fn entries(font: &Font) -> Vec<(String, String)> {
    let stored = font.extra.lib.get(&format!("{}{KEY}", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_array).map(|a| {
        a.iter()
            .filter_map(|e| {
                let e = e.as_array()?;
                Some((e.first()?.as_string()?.to_string(), e.get(1)?.as_string()?.to_string()))
            })
            .collect::<Vec<_>>()
    });
    stored.unwrap_or_else(|| from_hints(&font.info.ps))
}

/// Replaces the entries, and the hinting values they hold.
pub fn set_entries(font: &mut Font, list: &[(String, String)]) {
    let v = list.iter().map(|(k, v)| plist::Value::Array(vec![plist::Value::String(k.clone()), plist::Value::String(v.clone())])).collect();
    font.extra.lib.insert(format!("{}{KEY}", crate::ufo::ATTR_PREFIX), plist::Value::Array(v));
    let get = |k: &str| list.iter().find(|(n, _)| n == k).map(|(_, v)| numbers(v)).unwrap_or_default();
    let mut info = font.info.clone();
    info.ps.blue_values = get("BlueValues");
    info.ps.other_blues = get("OtherBlues");
    let either = |a: &str, b: &str| {
        let v = get(a);
        if v.is_empty() { get(b) } else { v }
    };
    info.ps.stem_snap_h = either("StemSnapH", "StdHW");
    info.ps.stem_snap_v = either("StemSnapV", "StdVW");
    font.set_info(info);
}

/// PSDictChangeEntry: replaces a value in place, or adds the entry last.
pub fn change(font: &mut Font, key: &str, value: &str) {
    let mut list = entries(font);
    match list.iter_mut().find(|(k, _)| k == key) {
        Some(e) => e.1 = value.to_string(),
        None => list.push((key.to_string(), value.to_string())),
    }
    set_entries(font, &list);
}

/// PSDictRemoveEntry.
pub fn remove(font: &mut Font, key: &str) {
    let mut list = entries(font);
    list.retain(|(k, _)| k != key);
    set_entries(font, &list);
}

/// The numbers of a value: one number, or a bracketed list.
pub fn numbers(v: &str) -> Vec<f64> {
    v.trim().trim_start_matches(['[', '{']).trim_end_matches([']', '}']).split_whitespace().filter_map(|t| t.parse().ok()).collect()
}

/// C's "%g" for a value.
fn g(v: f64) -> String {
    crate::ffscript::format_g(v)
}

fn array(v: &[f64]) -> String {
    format!("[{}]", v.iter().map(|x| g(*x)).collect::<Vec<_>>().join(" "))
}

/// The dictionary a font with no stored one shows, from its hinting values.
fn from_hints(ps: &crate::pshints::PsHints) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let list = |v: &[f64]| array(&v.iter().map(|x| *x as f64).collect::<Vec<_>>());
    if !ps.blue_values.is_empty() {
        out.push(("BlueValues".to_string(), list(&ps.blue_values)));
    }
    if !ps.other_blues.is_empty() {
        out.push(("OtherBlues".into(), list(&ps.other_blues)));
    }
    if let Some(h) = ps.stem_snap_h.first() {
        out.push(("StdHW".into(), format!("[{}]", g(*h as f64))));
    }
    if let Some(v) = ps.stem_snap_v.first() {
        out.push(("StdVW".into(), format!("[{}]", g(*v as f64))));
    }
    if !ps.stem_snap_h.is_empty() {
        out.push(("StemSnapH".into(), list(&ps.stem_snap_h)));
    }
    if !ps.stem_snap_v.is_empty() {
        out.push(("StemSnapV".into(), list(&ps.stem_snap_v)));
    }
    out
}

/// A CFF DICT's operators and operands, reals read from their decimal
/// digits (readcffthing).
pub(crate) fn parse_dict(b: &[u8]) -> Vec<(u16, Vec<f64>)> {
    let mut out = Vec::new();
    let mut stack: Vec<f64> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let b0 = b[i];
        match b0 {
            0..=21 => {
                let op = if b0 == 12 {
                    i += 1;
                    (12u16 << 8) | b.get(i).copied().unwrap_or(0) as u16
                } else {
                    b0 as u16
                };
                out.push((op, std::mem::take(&mut stack)));
                i += 1;
            }
            28 => {
                stack.push(i16::from_be_bytes([b.get(i + 1).copied().unwrap_or(0), b.get(i + 2).copied().unwrap_or(0)]) as f64);
                i += 3;
            }
            29 => {
                let v = b.get(i + 1..i + 5).map_or(0, |s| i32::from_be_bytes([s[0], s[1], s[2], s[3]]));
                stack.push(v as f64);
                i += 5;
            }
            30 => {
                let mut text = String::new();
                i += 1;
                'bcd: while i < b.len() {
                    for nib in [b[i] >> 4, b[i] & 15] {
                        match nib {
                            0..=9 => text.push((b'0' + nib) as char),
                            0xa => text.push('.'),
                            0xb => text.push('E'),
                            0xc => text.push_str("E-"),
                            0xe => text.push('-'),
                            0xf => {
                                i += 1;
                                break 'bcd;
                            }
                            _ => {}
                        }
                    }
                    i += 1;
                }
                stack.push(text.parse().unwrap_or(0.0));
            }
            32..=246 => {
                stack.push(b0 as f64 - 139.0);
                i += 1;
            }
            247..=250 => {
                stack.push((b0 as f64 - 247.0) * 256.0 + b.get(i + 1).copied().unwrap_or(0) as f64 + 108.0);
                i += 2;
            }
            251..=254 => {
                stack.push(-(b0 as f64 - 251.0) * 256.0 - b.get(i + 1).copied().unwrap_or(0) as f64 - 108.0);
                i += 2;
            }
            _ => i += 1,
        }
    }
    out
}

/// cffprivatefillup: a CFF Private DICT as FontForge lists it, in its
/// fixed order, defaults left out; delta arrays become absolute.
pub fn from_cff_private(bytes: &[u8]) -> Vec<(String, String)> {
    let ops = parse_dict(bytes);
    let get = |op: u16| ops.iter().find(|(o, _)| *o == op).map(|(_, v)| v.clone());
    let deltas = |op: u16| {
        get(op).map(|v| {
            let mut acc = 0.0;
            v.iter().map(|d| {
                acc += d;
                acc
            }).collect::<Vec<f64>>()
        })
    };
    // realarray2str: trailing zeros dropped; an odd blue list ending in a
    // negative keeps its last zero.
    let real_array = |v: Option<Vec<f64>>, even: bool| -> Option<String> {
        let v = v?;
        let mut last = v.iter().rposition(|x| *x != 0.0)?;
        if even && last % 2 == 0 && v[last] < 0.0 && last + 1 < v.len() {
            last += 1;
        }
        Some(array(&v[..=last]))
    };
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, v: Option<String>| {
        if let Some(v) = v {
            out.push((k.to_string(), v));
        }
    };
    let real = |op: u16, def: f64| get(op).and_then(|v| v.first().copied()).filter(|v| *v != def).map(g);
    add("BlueValues", real_array(deltas(6), true));
    add("OtherBlues", real_array(deltas(7), true));
    add("FamilyBlues", real_array(deltas(8), true));
    add("FamilyOtherBlues", real_array(deltas(9), true));
    add("BlueScale", real((12 << 8) | 9, 0.039625));
    add("BlueShift", real((12 << 8) | 10, 7.0));
    add("BlueFuzz", real((12 << 8) | 11, 1.0));
    let int_array = |op: u16| get(op).and_then(|v| v.first().copied()).map(|v| v as i64).filter(|v| *v != 0).map(|v| format!("[{v}]"));
    add("StdHW", int_array(10));
    add("StdVW", int_array(11));
    add("StemSnapH", real_array(deltas((12 << 8) | 12), false));
    add("StemSnapV", real_array(deltas((12 << 8) | 13), false));
    if get((12 << 8) | 14).and_then(|v| v.first().copied()).is_some_and(|v| v != 0.0) {
        add("ForceBold", Some("true".into()));
    }
    add("ForceBoldThreshold", real((12 << 8) | 15, 0.0));
    add("LanguageGroup", get((12 << 8) | 17).and_then(|v| v.first().copied()).map(|v| v as i64).filter(|v| *v != 0).map(|v| v.to_string()));
    add("ExpansionFactor", real((12 << 8) | 18, 0.06));
    out
}
