//! FontForge's `struct pfminfo`: the OS/2, hhea and vhea values as
//! FontForge keeps them. Ascents and descents may be offsets (`*_add`)
//! from the font's ascent or bounds, and flags say which parts were ever
//! set; what is unset takes FontForge's defaults (SFDefaultOS2Info) when a
//! font is generated or Python reads it.
//!
//! The raw state lives in the font lib under [`LIB_KEY`], so UFO saves
//! keep it. [`Info`](crate::info::Info) holds the same metrics resolved to
//! the values a generated font gets; when the screen or a script edits one
//! of those, [`state`] takes the edit as an absolute value.

use plist::Value;

use crate::font::{Font, Source};

pub const LIB_KEY: &str = "com.fontworks.attr.pfminfo";

fn int(v: i64) -> Value {
    Value::Integer(v.into())
}

macro_rules! pfminfo {
    (bools: $($b:ident),* ; ints: $($i:ident),*) => {
        #[derive(Clone, Debug, PartialEq)]
        pub struct PfmInfo {
            $(pub $b: bool,)*
            pub pfmfamily: u8,
            $(pub $i: i16,)*
            pub panose: [i8; 10],
            pub os2_vendor: [u8; 4],
            pub codepages: [u32; 2],
            pub unicoderanges: [u32; 4],
        }

        impl PfmInfo {
            /// Every field zero, as FontForge's memset leaves the struct.
            pub fn zeroed() -> Self {
                PfmInfo { $($b: false,)* pfmfamily: 0, $($i: 0,)* panose: [0; 10], os2_vendor: [0; 4], codepages: [0; 2], unicoderanges: [0; 4] }
            }

            /// A 16-bit field by its C name.
            pub fn int_mut(&mut self, name: &str) -> Option<&mut i16> {
                match name {
                    $(stringify!($i) => Some(&mut self.$i),)*
                    _ => None,
                }
            }

            /// A flag by its C name.
            pub fn flag_mut(&mut self, name: &str) -> Option<&mut bool> {
                match name {
                    $(stringify!($b) => Some(&mut self.$b),)*
                    _ => None,
                }
            }

            fn to_dict(&self) -> plist::Dictionary {
                let mut d = plist::Dictionary::new();
                $(d.insert(stringify!($b).into(), Value::Boolean(self.$b));)*
                d.insert("pfmfamily".into(), int(self.pfmfamily as i64));
                $(d.insert(stringify!($i).into(), int(self.$i as i64));)*
                d.insert("panose".into(), Value::Array(self.panose.iter().map(|v| int(*v as i64)).collect()));
                d.insert("os2_vendor".into(), Value::Array(self.os2_vendor.iter().map(|v| int(*v as i64)).collect()));
                d.insert("codepages".into(), Value::Array(self.codepages.iter().map(|v| int(*v as i64)).collect()));
                d.insert("unicoderanges".into(), Value::Array(self.unicoderanges.iter().map(|v| int(*v as i64)).collect()));
                d
            }

            fn from_dict(d: &plist::Dictionary) -> Self {
                let n = |k: &str| d.get(k).and_then(Value::as_signed_integer).unwrap_or(0);
                let list = |k: &str| d.get(k).and_then(Value::as_array).map_or_else(Vec::new, |a| a.iter().map(|v| v.as_signed_integer().unwrap_or(0)).collect::<Vec<_>>());
                let mut p = Self::zeroed();
                $(p.$b = d.get(stringify!($b)).and_then(Value::as_boolean).unwrap_or(false);)*
                p.pfmfamily = n("pfmfamily") as u8;
                $(p.$i = n(stringify!($i)) as i16;)*
                list("panose").iter().take(10).enumerate().for_each(|(i, v)| p.panose[i] = *v as i8);
                list("os2_vendor").iter().take(4).enumerate().for_each(|(i, v)| p.os2_vendor[i] = *v as u8);
                list("codepages").iter().take(2).enumerate().for_each(|(i, v)| p.codepages[i] = *v as u32);
                list("unicoderanges").iter().take(4).enumerate().for_each(|(i, v)| p.unicoderanges[i] = *v as u32);
                p
            }
        }
    };
}

pfminfo!(
    bools: pfmset, winascent_add, windescent_add, hheadascent_add, hheaddescent_add, typoascent_add, typodescent_add, subsuper_set, panose_set, hheadset, vheadset, hascodepages, hasunicoderanges;
    ints: weight, width, stylemap, fstype, linegap, vlinegap, hhead_ascent, hhead_descent, os2_typoascent, os2_typodescent, os2_typolinegap, os2_winascent, os2_windescent,
        os2_subxsize, os2_subysize, os2_subxoff, os2_subyoff, os2_supxsize, os2_supysize, os2_supxoff, os2_supyoff, os2_strikeysize, os2_strikeypos, os2_capheight, os2_xheight, os2_family_class
);

/// A new font's, as SplineFontEmpty leaves it: unset, ascents and
/// descents offsets of zero, fsType and the style map unset (-1), and
/// FontForge's vendor tag.
impl Default for PfmInfo {
    fn default() -> Self {
        PfmInfo {
            fstype: -1,
            stylemap: -1,
            winascent_add: true,
            windescent_add: true,
            hheadascent_add: true,
            hheaddescent_add: true,
            typoascent_add: true,
            typodescent_add: true,
            os2_vendor: *b"PfEd",
            ..Self::zeroed()
        }
    }
}

/// The metrics [`Info`](crate::info::Info) holds, resolved as tottf.c
/// writes them: typo ascent, descent and line gap, win ascent and descent,
/// hhea ascent, descent and line gap, the weight class and the vhea line
/// gap.
pub type Resolved = [f64; 10];

// ------------------------------------------------------------ the font's own values

fn lib_num(font: &Font, key: &str) -> Option<f64> {
    font.extra.lib.get(&format!("{}{key}", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)))
}

/// `sf->ascent`: the font's own (an SFD's `Ascent:`), else for a binary
/// font FontForge's reading of it (the typo ascent when typo ascent and
/// descent span the em, else 80% of it), else the typo ascender.
pub fn ascent(font: &Font) -> i32 {
    if let Some(v) = lib_num(font, "ascent") {
        return v as i32;
    }
    if let Source::Binary { data } = &font.source
        && let Some((asc, _)) = binary_ascent(data)
    {
        return asc;
    }
    font.info.typo_ascender.round() as i32
}

/// `sf->descent`, positive.
pub fn descent(font: &Font) -> i32 {
    if let Some(v) = lib_num(font, "descent") {
        return v as i32;
    }
    if let Source::Binary { data } = &font.source
        && let Some((_, desc)) = binary_ascent(data)
    {
        return desc;
    }
    font.info.units_per_em.round() as i32 - ascent(font)
}

fn binary_ascent(data: &[u8]) -> Option<(i32, i32)> {
    let t = Tables::new(data)?;
    let em = t.u16("head", 18)? as i32;
    let (a, d) = (t.i16("OS/2", 68), t.i16("OS/2", 70));
    Some(match (a, d) {
        (Some(a), Some(d)) if a as i32 - d as i32 == em => (a as i32, -d as i32),
        _ => {
            let a = (0.8 * em as f64) as i32;
            (a, em - a)
        }
    })
}

/// `sf->weight`, the PostScript weight name, when the font has one.
pub fn weight_name(font: &Font) -> Option<String> {
    if let Some(Value::String(s)) = crate::fontinfo::get(font, "postscriptWeightName") {
        return Some(s);
    }
    if let Source::Binary { data } = &font.source {
        return binary_weight(data);
    }
    None
}

/// A binary font's weight name as SFFillFromTTF makes it: the CFF's, else
/// one for its OS/2 weight class, else empty.
fn binary_weight(data: &[u8]) -> Option<String> {
    use read_fonts::ps::cff::dict::{Entry, entries};
    use read_fonts::{FontRead, FontRef};
    let f = FontRef::new(data).or_else(|_| FontRef::from_index(data, 0)).ok()?;
    let cff = f.table_data(read_fonts::types::Tag::new(b"CFF ")).and_then(|d| read_fonts::ps::cff::v1::Cff::read(d).ok());
    if let Some(cff) = &cff
        && let Some(top) = cff.top_dicts().get(0)
        && let Some(sid) = entries(top, None).flatten().find_map(|e| if let Entry::Weight(s) = e { Some(s) } else { None })
    {
        let bytes = match sid.resolve_standard() {
            Ok(b) => Some(b),
            Err(i) => cff.strings().get(i),
        };
        if let Some(b) = bytes {
            return Some(String::from_utf8_lossy(b).into_owned());
        }
    }
    let t = Tables::new(data)?;
    Some(match t.u16("OS/2", 4) {
        None => String::new(),
        Some(w) => match w {
            ..=100 => "Thin",
            ..=200 => "Extra-Light",
            ..=300 => "Light",
            ..=400 => "Book",
            ..=500 => "Medium",
            ..=600 => "Demi",
            ..=700 => "Bold",
            ..=800 => "Heavy",
            _ => "Black",
        }
        .to_string(),
    })
}

/// FontForge's strstrmatch: a case-insensitive substring test.
fn has(text: &str, part: &str) -> bool {
    text.to_ascii_lowercase().contains(part)
}

/// SCWorthOutputting.
fn worth_outputting(font: &Font, i: usize) -> bool {
    let g = &font.glyphs[i];
    let width_set = g.lib.get(&format!("{}widthset", crate::ufo::ATTR_PREFIX)).and_then(Value::as_boolean) != Some(false);
    !g.contours.is_empty() || !g.components.is_empty() || g.image.is_some() || width_set || !g.anchors.is_empty() || !font.used_by(&g.name).is_empty()
}

/// SFOneWidth: the width every glyph shares (or a dual-width font's base
/// width), -1 when proportional, -2 when no glyph says.
pub fn one_width(font: &Font) -> i32 {
    #[derive(PartialEq)]
    enum Pitch {
        Unknown,
        Fixed,
        Dual,
    }
    let (mut pitch, mut width) = (Pitch::Unknown, -1i32);
    for (i, g) in font.glyphs.iter().enumerate() {
        if !worth_outputting(font, i) || g.name == ".null" || g.name == "nonmarkingreturn" || (g.name == ".notdef" && g.contours.is_empty()) {
            continue;
        }
        // The width as FontForge's int16 holds it.
        let w = g.advance.round() as i32 as i16 as i32;
        if w == 0 {
            continue;
        }
        match pitch {
            Pitch::Unknown => (width, pitch) = (w, Pitch::Fixed),
            Pitch::Fixed if w == 2 * width => pitch = Pitch::Dual,
            Pitch::Fixed if 2 * w == width => (width, pitch) = (w, Pitch::Dual),
            Pitch::Dual if w == width || w == 2 * width => {}
            Pitch::Fixed if w == width => {}
            _ => return -1,
        }
    }
    if pitch == Pitch::Unknown { -2 } else { width }
}

// ------------------------------------------------------------ tottf.c defaults

/// OS2WeightCheck: a weight class and panose weight from a name.
fn weight_check(p: &mut PfmInfo, weight: &str) {
    let (w, pan) = if has(weight, "medi") {
        (500, 6)
    } else if has(weight, "demi") || has(weight, "halb") || (has(weight, "semi") && has(weight, "bold")) {
        (600, 7)
    } else if has(weight, "bold") || has(weight, "fett") || has(weight, "gras") {
        (700, 8)
    } else if has(weight, "heavy") {
        (800, 9)
    } else if has(weight, "black") {
        (900, 10)
    } else if has(weight, "nord") {
        (950, 11)
    } else if has(weight, "thin") {
        (100, 2)
    } else if has(weight, "extra") || has(weight, "light") {
        (200, 3)
    } else {
        return;
    };
    p.weight = w;
    p.panose[2] = pan;
}

/// SFDefaultOS2Simple.
fn simple(p: &mut PfmInfo, em: i32) {
    p.pfmfamily = 0x11;
    p.panose[0] = 2;
    p.weight = 400;
    p.panose[2] = 5;
    p.width = 5;
    p.panose[3] = 3;
    p.winascent_add = true;
    p.windescent_add = true;
    p.hheadascent_add = true;
    p.hheaddescent_add = true;
    p.typoascent_add = true;
    p.typodescent_add = true;
    p.os2_winascent = 0;
    p.os2_windescent = 0;
    let gap = (0.09 * em as f64).round_ties_even() as i16;
    (p.linegap, p.vlinegap, p.os2_typolinegap) = (gap, gap, gap);
}

/// SFDefaultOS2SubSuper.
fn sub_super(p: &mut PfmInfo, em: i32, italic: f64) {
    let s = (italic * std::f64::consts::PI / 180.0).sin();
    let em = em as f64;
    // C assigns doubles to int16 fields, truncating.
    p.os2_supysize = (0.7 * em) as i16;
    p.os2_subysize = p.os2_supysize;
    p.os2_supxsize = (0.65 * em) as i16;
    p.os2_subxsize = p.os2_supxsize;
    p.os2_subyoff = (0.14 * em) as i16;
    p.os2_supyoff = (0.48 * em) as i16;
    p.os2_supxoff = (s * p.os2_supyoff as f64) as i16;
    p.os2_subxoff = (-s * p.os2_subyoff as f64) as i16;
    p.os2_strikeysize = (102 * em as i32 / 2048) as i16;
    p.os2_strikeypos = (530 * em as i32 / 2048) as i16;
}

/// SFDefaultOS2Info for a font whose pfminfo is `p`: a set one keeps its
/// values (with default panose when that was never set), an unset one
/// takes defaults from the font name, weight and widths, keeping hhea and
/// vhea values that were set. Sub- and superscripts default either way.
pub fn effective(font: &Font, p: &PfmInfo) -> PfmInfo {
    let em = ascent(font) + descent(font);
    let mut out = if p.pfmset {
        let mut out = p.clone();
        if !out.panose_set {
            out.panose = effective(font, &PfmInfo::zeroed()).panose;
        }
        out
    } else {
        let fontname = font.info.postscript_name.as_str();
        let mut out = PfmInfo::zeroed();
        simple(&mut out, em);
        let same = one_width(font);
        out.pfmfamily = 0x10;
        if same > 0 {
            out.pfmfamily = 0x30;
        } else if has(fontname, "sans") {
            out.pfmfamily = 0x20;
        } else if has(fontname, "script") {
            out.pfmfamily = 0x40;
            out.panose[0] = 3;
        }
        if same == -1 {
            out.pfmfamily |= 1;
        }
        if let Some(w) = weight_name(font) {
            weight_check(&mut out, &w);
        }
        weight_check(&mut out, fontname);
        let widths: [(&str, &str, i16, i8); 8] = [
            ("ultra", "condensed", 1, 8),
            ("extra", "condensed", 2, 8),
            ("semi", "condensed", 4, 6),
            ("condensed", "", 3, 6),
            ("ultra", "expanded", 9, 7),
            ("extra", "expanded", 8, 7),
            ("semi", "expanded", 6, 5),
            ("expanded", "", 7, 5),
        ];
        if let Some((_, _, w, pan)) = widths.iter().find(|(a, b, _, _)| has(fontname, a) && (b.is_empty() || has(fontname, b)) || (*a == "condensed" && has(fontname, "narrow"))) {
            out.width = *w;
            out.panose[3] = *pan;
        }
        if same > 0 {
            out.panose[3] = 9;
        }
        if p.hheadset {
            out.hheadset = true;
            out.hheadascent_add = p.hheadascent_add;
            out.hheaddescent_add = p.hheaddescent_add;
            out.hhead_ascent = p.hhead_ascent;
            out.hhead_descent = p.hhead_descent;
            out.linegap = p.linegap;
        }
        if p.vheadset {
            out.vheadset = true;
            out.vlinegap = p.vlinegap;
        }
        out
    };
    if !out.subsuper_set {
        sub_super(&mut out, em, font.info.italic_angle as f64);
    }
    out
}

/// The font's vertical extent over the glyphs it outputs, as the head
/// table and sethhead find it; (-descent, ascent) when nothing draws.
fn y_bounds(font: &Font) -> (f64, f64) {
    let b = (0..font.glyphs.len()).filter(|&i| worth_outputting(font, i)).filter_map(|i| font.exact_bounds(i)).fold(None, |acc: Option<(f64, f64)>, b| Some(acc.map_or((b.1, b.3), |a| (a.0.min(b.1), a.1.max(b.3)))));
    match b {
        // C stores the bounds in ints, truncating.
        Some((lo, hi)) if lo.trunc() != 0.0 || hi.trunc() != 0.0 => (lo.trunc(), hi.trunc()),
        _ => (-descent(font) as f64, ascent(font) as f64),
    }
}

/// What tottf.c writes for `p` (already [`effective`]).
fn resolve(font: &Font, p: &PfmInfo) -> Resolved {
    let (asc, desc) = (ascent(font) as f64, descent(font) as f64);
    let needs_bounds = p.winascent_add || p.windescent_add || p.hheadascent_add || p.hheaddescent_add;
    let (ymin, ymax) = if needs_bounds { y_bounds(font) } else { (0.0, 0.0) };
    let (ymin, ymax) = (ymin as f64, ymax as f64);
    let v = |x: i16| x as f64;
    [
        if p.typoascent_add { asc + v(p.os2_typoascent) } else { v(p.os2_typoascent) },
        if p.typodescent_add { -desc + v(p.os2_typodescent) } else { v(p.os2_typodescent) },
        v(p.os2_typolinegap),
        // usWinAscent and usWinDescent are unsigned 16-bit.
        (if p.winascent_add { ymax + v(p.os2_winascent) } else { v(p.os2_winascent) }) as i32 as u16 as f64,
        (if p.windescent_add { -ymin + v(p.os2_windescent) } else { v(p.os2_windescent) }) as i32 as u16 as f64,
        if p.hheadascent_add { ymax + v(p.hhead_ascent) } else { v(p.hhead_ascent) },
        if p.hheaddescent_add { ymin + v(p.hhead_descent) } else { v(p.hhead_descent) },
        v(p.linegap),
        v(p.weight),
        v(p.vlinegap),
    ]
}

fn info_values(font: &Font) -> Resolved {
    let i = &font.info;
    [i.typo_ascender, i.typo_descender, i.typo_line_gap, i.win_ascent, i.win_descent, i.hhea_ascender, i.hhea_descender, i.hhea_line_gap, i.weight_class, i.vhea.map_or(0.0, |v| v[2])]
}

// ------------------------------------------------------------ the state

/// Whether the font keeps a pfminfo of its own (an SFD's, or one a script
/// set), rather than one read afresh from its source.
pub fn stored(font: &Font) -> bool {
    font.extra.lib.contains_key(LIB_KEY)
}

/// The font's pfminfo: the stored one, with edits made to the font info
/// since taken as absolute values; else one read from the source (a
/// binary font's tables, a UFO's fontinfo), else a new font's.
pub fn state(font: &Font) -> PfmInfo {
    let Some(d) = font.extra.lib.get(LIB_KEY).and_then(Value::as_dictionary) else { return derived(font) };
    let p = PfmInfo::from_dict(d);
    let snapshot: Option<Vec<f64>> = d.get("resolved").and_then(Value::as_array).map(|a| a.iter().map(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)).unwrap_or(0.0) as f64).collect());
    let snapshot = snapshot.filter(|s| s.len() == 10).unwrap_or_else(|| resolve(font, &effective(font, &p)).to_vec());
    reconcile(font, p, &snapshot)
}

/// [`state`], also taking the font info's metrics where a pfminfo read
/// from the source gives others: what an SFD or a generated font gets.
pub fn output_state(font: &Font) -> PfmInfo {
    if stored(font) {
        return state(font);
    }
    let p = derived(font);
    let r = resolve(font, &effective(font, &p));
    reconcile(font, p, &r)
}

fn reconcile(font: &Font, mut p: PfmInfo, snapshot: &[f64]) -> PfmInfo {
    let now = info_values(font);
    let changed: Vec<usize> = (0..10).filter(|&k| now[k].round() != snapshot[k].round() && !(k == 9 && font.info.vhea.is_none())).collect();
    if changed.is_empty() {
        return p;
    }
    // FontForge's font info dialog sets everything when it applies.
    if !p.pfmset {
        p = effective(font, &p);
        p.pfmset = true;
        p.subsuper_set = true;
        p.panose_set = true;
        p.hheadset = true;
        p.vheadset = true;
    }
    changed.into_iter().for_each(|k| {
        let v = now[k].round() as i32 as i16;
        match k {
            0 => (p.os2_typoascent, p.typoascent_add) = (v, false),
            1 => (p.os2_typodescent, p.typodescent_add) = (v, false),
            2 => p.os2_typolinegap = v,
            3 => (p.os2_winascent, p.winascent_add) = (v, false),
            4 => (p.os2_windescent, p.windescent_add) = (v, false),
            5 => (p.hhead_ascent, p.hheadascent_add) = (v, false),
            6 => (p.hhead_descent, p.hheaddescent_add) = (v, false),
            7 => p.linegap = v,
            8 => p.weight = v,
            _ => p.vlinegap = v,
        }
    });
    p
}

/// Keeps `p` as the font's pfminfo and resolves the font info's metrics
/// from it.
pub fn store(font: &mut Font, p: &PfmInfo) {
    let r = resolve(font, &effective(font, p));
    let mut info = font.info.clone();
    [info.typo_ascender, info.typo_descender, info.typo_line_gap, info.win_ascent, info.win_descent, info.hhea_ascender, info.hhea_descender, info.hhea_line_gap, info.weight_class] =
        [r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7], r[8]];
    if let Some(v) = info.vhea.as_mut() {
        v[2] = r[9];
    }
    font.set_info(info);
    let mut d = p.to_dict();
    d.insert("resolved".into(), Value::Array(r.iter().map(|v| Value::Real(*v as f64)).collect()));
    font.extra.lib.insert(LIB_KEY.into(), Value::Dictionary(d));
}

/// python.cpp's SFDefaultOS2: an unset pfminfo takes its defaults and
/// becomes set, as reading or writing any OS/2 value from Python does.
pub fn ensure(font: &mut Font) -> PfmInfo {
    let p = state(font);
    if p.pfmset {
        return p;
    }
    let mut p = effective(font, &p);
    p.pfmset = true;
    p.subsuper_set = true;
    p.panose_set = true;
    p.hheadset = true;
    p.vheadset = true;
    store(font, &p);
    p
}

/// A pfminfo read from the source when the font keeps none.
fn derived(font: &Font) -> PfmInfo {
    match &font.source {
        Source::Binary { data } => from_binary(data),
        Source::Ufo(_) => from_fontinfo(font),
        Source::Imported => PfmInfo::default(),
    }
}

/// As FontForge's UFO import fills it: set, absolute, from the fontinfo.
fn from_fontinfo(font: &Font) -> PfmInfo {
    let i = &font.info;
    let get = |k: &str| crate::fontinfo::get(font, k);
    let num = |k: &str| get(k).and_then(|v| v.as_signed_integer().or_else(|| v.as_real().map(|r| r as i64)));
    let list = |k: &str| get(k).and_then(|v| v.as_array().map(|a| a.iter().filter_map(Value::as_signed_integer).collect::<Vec<_>>()));
    let mut p = PfmInfo { pfmset: true, hheadset: true, fstype: -1, stylemap: -1, os2_vendor: *b"PfEd", ..PfmInfo::zeroed() };
    p.weight = i.weight_class.round() as i16;
    p.width = num("openTypeOS2WidthClass").unwrap_or(5) as i16;
    (p.os2_typoascent, p.os2_typodescent, p.os2_typolinegap) = (i.typo_ascender.round() as i16, i.typo_descender.round() as i16, i.typo_line_gap.round() as i16);
    (p.os2_winascent, p.os2_windescent) = (i.win_ascent.round() as i16, i.win_descent.round() as i16);
    (p.hhead_ascent, p.hhead_descent, p.linegap) = (i.hhea_ascender.round() as i16, i.hhea_descender.round() as i16, i.hhea_line_gap.round() as i16);
    if let Some(v) = i.vhea {
        p.vheadset = true;
        p.vlinegap = v[2].round() as i16;
    }
    if let Some(pan) = list("openTypeOS2Panose") {
        p.panose_set = true;
        pan.iter().take(10).enumerate().for_each(|(k, v)| p.panose[k] = *v as i8);
    }
    // ufo.c copies the tag's own bytes over the default, without a NUL.
    if let Some(Value::String(v)) = get("openTypeOS2VendorID").filter(|v| v.as_string().is_some_and(|t| t.len() <= 4)) {
        v.bytes().enumerate().for_each(|(k, b)| p.os2_vendor[k] = b);
    }
    if let Some(fc) = list("openTypeOS2FamilyClass") {
        p.os2_family_class = (fc.first().copied().unwrap_or(0) << 8 | fc.get(1).copied().unwrap_or(0)) as i16;
    }
    if let Some(t) = list("openTypeOS2Type") {
        p.fstype = t.iter().fold(0i64, |acc, b| acc | 1 << b) as i16;
    }
    let keys = [
        "openTypeOS2SubscriptXSize",
        "openTypeOS2SubscriptYSize",
        "openTypeOS2SubscriptXOffset",
        "openTypeOS2SubscriptYOffset",
        "openTypeOS2SuperscriptXSize",
        "openTypeOS2SuperscriptYSize",
        "openTypeOS2SuperscriptXOffset",
        "openTypeOS2SuperscriptYOffset",
        "openTypeOS2StrikeoutSize",
        "openTypeOS2StrikeoutPosition",
    ];
    if keys.iter().any(|k| num(k).is_some()) {
        let mut d = PfmInfo::zeroed();
        sub_super(&mut d, i.units_per_em.round() as i32, i.italic_angle as f64);
        p.subsuper_set = true;
        let defaults = [d.os2_subxsize, d.os2_subysize, d.os2_subxoff, d.os2_subyoff, d.os2_supxsize, d.os2_supysize, d.os2_supxoff, d.os2_supyoff, d.os2_strikeysize, d.os2_strikeypos];
        let vals: Vec<i16> = keys.iter().zip(defaults).map(|(k, d)| num(k).map_or(d, |v| v as i16)).collect();
        [p.os2_subxsize, p.os2_subysize, p.os2_subxoff, p.os2_subyoff, p.os2_supxsize, p.os2_supysize, p.os2_supxoff, p.os2_supyoff, p.os2_strikeysize, p.os2_strikeypos] =
            [vals[0], vals[1], vals[2], vals[3], vals[4], vals[5], vals[6], vals[7], vals[8], vals[9]];
    }
    if let Some(r) = list("openTypeOS2UnicodeRanges") {
        p.hasunicoderanges = true;
        r.iter().filter(|b| (0..128).contains(*b)).for_each(|b| p.unicoderanges[*b as usize / 32] |= 1 << (b % 32));
    }
    if let Some(r) = list("openTypeOS2CodePageRanges") {
        p.hascodepages = true;
        r.iter().filter(|b| (0..64).contains(*b)).for_each(|b| p.codepages[*b as usize / 32] |= 1 << (b % 32));
    }
    p.stylemap = match get("styleMapStyleName").and_then(|v| v.as_string().map(str::to_string)).as_deref() {
        Some("regular") => 0x40,
        Some("bold") => 0x20,
        Some("italic") => 0x01,
        Some("bold italic") => 0x21,
        _ => -1,
    };
    p
}

// ------------------------------------------------------------ binary fonts

/// The tables of an sfnt (the first face of a collection).
struct Tables<'a> {
    data: &'a [u8],
    dir: Vec<([u8; 4], usize, usize)>,
}

impl<'a> Tables<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let be32 = |at: usize| data.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let base = if data.get(0..4) == Some(b"ttcf") { be32(12)? } else { 0 };
        let n = data.get(base + 4..base + 6).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)?;
        let dir = (0..n)
            .filter_map(|k| {
                let at = base + 12 + 16 * k;
                let tag: [u8; 4] = data.get(at..at + 4)?.try_into().ok()?;
                Some((tag, be32(at + 8)?, be32(at + 12)?))
            })
            .collect();
        Some(Tables { data, dir })
    }
    fn table(&self, tag: &str) -> Option<&'a [u8]> {
        let (_, off, len) = self.dir.iter().find(|(t, _, _)| t == tag.as_bytes())?;
        self.data.get(*off..off + len)
    }
    fn u16(&self, tag: &str, at: usize) -> Option<u16> {
        self.table(tag)?.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn i16(&self, tag: &str, at: usize) -> Option<i16> {
        self.u16(tag, at).map(|v| v as i16)
    }
}

/// parsettf.c's reading: hhea and vhea line gaps, and all of OS/2.
pub fn from_binary(data: &[u8]) -> PfmInfo {
    let mut p = PfmInfo::zeroed();
    let Some(t) = Tables::new(data) else { return p };
    if t.table("hhea").is_some() {
        p.hhead_ascent = t.i16("hhea", 4).unwrap_or(0);
        p.hhead_descent = t.i16("hhea", 6).unwrap_or(0);
        p.linegap = t.i16("hhea", 8).unwrap_or(0);
        p.hheadset = true;
    }
    if t.table("vhea").is_some() && t.table("vmtx").is_some() {
        p.vlinegap = t.i16("vhea", 8).unwrap_or(0);
        p.vheadset = true;
    }
    let Some(os2) = t.table("OS/2") else { return p };
    let u = |at: usize| os2.get(at..at + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
    let s = |at: usize| u(at) as i16;
    let l = |at: usize| os2.get(at..at + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let version = u(0);
    p.weight = s(4);
    p.width = s(6);
    p.fstype = s(8);
    [p.os2_subxsize, p.os2_subysize, p.os2_subxoff, p.os2_subyoff, p.os2_supxsize, p.os2_supysize, p.os2_supxoff, p.os2_supyoff, p.os2_strikeysize, p.os2_strikeypos, p.os2_family_class] =
        [s(10), s(12), s(14), s(16), s(18), s(20), s(22), s(24), s(26), s(28), s(30)];
    (0..10).for_each(|k| p.panose[k] = os2.get(32 + k).copied().unwrap_or(0) as i8);
    p.pfmfamily = match p.panose[0] {
        2 => 0x11,
        3 => 0x41,
        _ => 0x51,
    };
    p.unicoderanges = [l(42), l(46), l(50), l(54)];
    p.hasunicoderanges = true;
    (0..4).for_each(|k| p.os2_vendor[k] = os2.get(58 + k).copied().unwrap_or(0));
    p.stylemap = (u(62) & 0x61) as i16;
    p.os2_typoascent = s(68);
    p.os2_typodescent = s(70);
    p.os2_typolinegap = s(72);
    p.os2_winascent = s(74);
    p.os2_windescent = s(76);
    p.pfmset = true;
    p.panose_set = true;
    p.subsuper_set = true;
    if version >= 1 {
        p.codepages = [l(78), l(82)];
        p.hascodepages = true;
        if version >= 2 {
            p.os2_xheight = s(86);
            p.os2_capheight = s(88);
        }
    }
    p
}

// ------------------------------------------------------------ code pages and Unicode ranges

/// OS2FigureCodePages.
pub fn code_pages(font: &Font) -> [u32; 2] {
    let unis: Vec<u32> = font.glyphs.iter().filter_map(|g| g.unicode().map(|c| c as u32)).collect();
    let mut latin1 = [0u32; 8];
    unis.iter().filter(|u| **u < 256).for_each(|u| latin1[(*u >> 5) as usize] |= 1 << (u & 31));
    let ascii = latin1[1] == 0xffff_ffff && latin1[2] == 0xffff_ffff && (latin1[3] & 0x7fff_ffff) == 0x7fff_ffff;
    let mut cp = [0u32; 2];
    let (mut cp852, mut cp775, mut cp861, mut cp860, mut cp857, mut cp855, mut cp862, mut cp863) = (0, 0, 0, 0, 0, 0, 0, 0);
    let (mut cp864, mut cp865, mut cp866, mut cp869, mut cp737, mut cp708, mut mac) = (0, 0, 0, 0, 0, 0, 0);
    let (mut lineart, mut radical, mut summation) = (0, false, false);
    unis.iter().for_each(|&uni| match uni {
        0xde if ascii => cp[0] |= 1,
        0x255a if ascii => cp[1] |= 3 << 30,
        0x13d if ascii => {
            cp[0] |= 1 << 1;
            cp852 += 1;
        }
        0x411 => {
            cp[0] |= 1 << 2;
            cp866 += 1;
            cp855 += 1;
        }
        0x405 => cp855 += 1,
        0x386 => {
            cp[0] |= 1 << 3;
            cp869 += 1;
            cp737 += 1;
        }
        0x130 if ascii => {
            cp[0] |= 1 << 4;
            cp857 += 1;
        }
        0x5d0 => {
            cp[0] |= 1 << 5;
            cp862 += 1;
        }
        0x631 => {
            cp[0] |= 1 << 6;
            cp864 += 1;
            cp708 += 1;
        }
        0x157 if ascii => {
            cp[0] |= 1 << 7;
            cp775 += 1;
        }
        0x20ab if ascii => cp[0] |= 1 << 8,
        0xe45 => cp[0] |= 1 << 16,
        0x30a8 => cp[0] |= 1 << 17,
        0x3105 => cp[0] |= 1 << 18,
        0x3131 => cp[0] |= 1 << 19,
        0x592e => cp[0] |= 1 << 20,
        0xacf4 => cp[0] |= 1 << 21,
        0x2030 if ascii => mac += 1,
        0x2665 if ascii => cp[0] |= 1 << 30,
        0xf000..=0xf0ff => cp[0] |= 1 << 31,
        0xc5 if ascii => cp865 += 1,
        0xe9 if ascii => cp863 += 1,
        0xf5 if ascii => cp860 += 1,
        0xfe if ascii => cp861 += 1,
        0x2524 => lineart += 1,
        0x255c => cp866 += 1,
        0xbd => cp869 += 1,
        0x221a => radical = true,
        0x2211 => summation = true,
        _ => {}
    });
    let la = lineart > 0;
    [
        (cp852 > 0 && la, 26),
        (cp775 > 0 && la, 27),
        (cp861 > 0 && la, 22),
        (cp866 == 2 && la, 17),
        (cp855 == 2 && la, 25),
        (cp869 == 2 && la, 16),
        (cp737 > 0 && la && radical, 28),
        (cp857 > 0 && la, 24),
        (cp862 > 0 && la && radical, 21),
        (cp864 > 0 && radical, 19),
        (cp708 > 0 && la, 29),
        (cp863 > 0 && la && radical, 20),
        (cp865 > 0 && la && radical, 18),
        (cp860 > 0 && la && radical, 23),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .for_each(|(_, bit)| cp[1] |= 1 << bit);
    if mac > 0 && summation {
        cp[0] |= 1 << 29;
    }
    cp
}

/// OS/2 Unicode range bits (tottf.c's `uniranges`): first, last, bit.
const UNIRANGES: [(u32, u32, u32); 150] = [
    (0x0, 0x7f, 0), (0x80, 0xff, 1), (0x100, 0x17f, 2), (0x180, 0x24f, 3), (0x250, 0x2af, 4), (0x2b0, 0x2ff, 5), (0x300, 0x36f, 6), (0x370, 0x3ff, 7), 
    (0x400, 0x52f, 9), (0x530, 0x58f, 10), (0x590, 0x5ff, 11), (0x600, 0x6ff, 13), (0x700, 0x74f, 71), (0x750, 0x77f, 13), (0x780, 0x7bf, 72), (0x7c0, 
    0x7ff, 14), (0x900, 0x97f, 15), (0x980, 0x9ff, 16), (0xa00, 0xa7f, 17), (0xa80, 0xaff, 18), (0xb00, 0xb7f, 19), (0xb80, 0xbff, 20), (0xc00, 0xc7f, 
    21), (0xc80, 0xcff, 22), (0xd00, 0xd7f, 23), (0xd80, 0xdff, 73), (0xe00, 0xe7f, 24), (0xe80, 0xeff, 25), (0xf00, 0xfff, 70), (0x1000, 0x109f, 74), 
    (0x10a0, 0x10ff, 26), (0x1100, 0x11ff, 28), (0x1200, 0x139f, 75), (0x13a0, 0x13ff, 76), (0x1400, 0x167f, 77), (0x1680, 0x169f, 78), (0x16a0, 0x16ff, 
    79), (0x1700, 0x177f, 84), (0x1780, 0x17ff, 80), (0x1800, 0x18af, 81), (0x1900, 0x194f, 93), (0x1950, 0x197f, 94), (0x1980, 0x19df, 95), (0x19e0, 
    0x19ff, 80), (0x1a00, 0x1a1f, 96), (0x1b00, 0x1b7f, 27), (0x1b80, 0x1bbf, 112), (0x1c00, 0x1c4f, 113), (0x1c50, 0x1c7f, 114), (0x1d00, 0x1dbf, 4), 
    (0x1dc0, 0x1dff, 6), (0x1e00, 0x1eff, 29), (0x1f00, 0x1fff, 30), (0x2000, 0x206f, 31), (0x2070, 0x209f, 32), (0x20a0, 0x20cf, 33), (0x20d0, 0x20ff, 
    34), (0x2100, 0x214f, 35), (0x2150, 0x218f, 36), (0x2190, 0x21ff, 37), (0x2200, 0x22ff, 38), (0x2300, 0x23ff, 39), (0x2400, 0x243f, 40), (0x2440, 
    0x245f, 41), (0x2460, 0x24ff, 42), (0x2500, 0x257f, 43), (0x2580, 0x259f, 44), (0x25a0, 0x25ff, 45), (0x2600, 0x26ff, 46), (0x2700, 0x27bf, 47), 
    (0x27c0, 0x27ef, 38), (0x27f0, 0x27ff, 37), (0x2800, 0x28ff, 82), (0x2900, 0x297f, 37), (0x2980, 0x2aff, 38), (0x2b00, 0x2bff, 37), (0x2c00, 0x2c5f, 
    97), (0x2c60, 0x2c7f, 29), (0x2c80, 0x2cff, 8), (0x2d00, 0x2d2f, 26), (0x2d30, 0x2d7f, 98), (0x2d80, 0x2ddf, 75), (0x2de0, 0x2dff, 9), (0x2e00, 
    0x2e7f, 31), (0x2e80, 0x2fdf, 59), (0x2ff0, 0x303f, 59), (0x3040, 0x309f, 49), (0x30a0, 0x30ff, 50), (0x3100, 0x312f, 51), (0x3130, 0x318f, 52), 
    (0x3190, 0x319f, 59), (0x31a0, 0x31bf, 51), (0x31c0, 0x31ef, 61), (0x31f0, 0x31ff, 50), (0x3200, 0x32ff, 54), (0x3300, 0x33ff, 55), (0x3400, 0x4dbf, 
    59), (0x4dc0, 0x4dff, 99), (0x4e00, 0x9fff, 59), (0xa000, 0xa4cf, 83), (0xa500, 0xa63f, 12), (0xa640, 0xa69f, 9), (0xa700, 0xa71f, 5), (0xa720, 
    0xa7ff, 29), (0xa800, 0xa82f, 100), (0xa840, 0xa87f, 53), (0xa880, 0xa8df, 115), (0xa900, 0xa92f, 116), (0xa930, 0xa95f, 117), (0xaa00, 0xaa5f, 118), 
    (0xac00, 0xd7af, 56), (0xe000, 0xf8ff, 60), (0xf900, 0xfaff, 61), (0xfb00, 0xfb4f, 62), (0xfb50, 0xfdff, 63), (0xfe00, 0xfe0f, 91), (0xfe10, 0xfe1f, 
    65), (0xfe20, 0xfe2f, 64), (0xfe30, 0xfe4f, 65), (0xfe50, 0xfe6f, 66), (0xfe70, 0xfeff, 67), (0xff00, 0xffef, 68), (0xfff0, 0xffff, 69), (0x10000, 
    0x1013f, 101), (0x10190, 0x101cf, 119), (0x101d0, 0x101ff, 120), (0x10280, 0x102df, 121), (0x10300, 0x1032f, 85), (0x10330, 0x1034f, 86), (0x10380, 
    0x1039f, 103), (0x103a0, 0x103df, 104), (0x10400, 0x1044f, 87), (0x10450, 0x1047f, 105), (0x10480, 0x104af, 106), (0x10800, 0x1083f, 107), (0x10900, 
    0x1091f, 58), (0x10920, 0x1093f, 121), (0x10a00, 0x10a5f, 108), (0x12000, 0x1247f, 110), (0x1d000, 0x1d24f, 88), (0x1d300, 0x1d35f, 109), (0x1d360, 
    0x1d37f, 111), (0x1d400, 0x1d7ff, 89), (0x1f000, 0x1f09f, 122), (0x20000, 0x2a6df, 59), (0x2f800, 0x2fa1f, 61), (0xe0000, 0xe007f, 92), (0xe0100, 
    0xe01ef, 91), (0xf0000, 0xffffd, 90), (0x100000, 0x10fffd, 90),
];

/// OS2FigureUnicodeRanges.
pub fn unicode_ranges(font: &Font) -> [u32; 4] {
    let mut r = [0u32; 4];
    font.glyphs.iter().enumerate().filter(|(i, _)| worth_outputting(font, *i)).filter_map(|(_, g)| g.unicode().map(|c| c as u32)).for_each(|u| {
        if u > 0xffff {
            r[1] |= 1 << (57 & 31);
        }
        if let Some((_, _, bit)) = UNIRANGES.iter().find(|(a, b, _)| (*a..=*b).contains(&u)) {
            r[*bit as usize >> 5] |= 1 << (bit & 31);
        }
    });
    r
}

// ------------------------------------------------------------ SFD

/// The pfminfo an SFD header gives, as sfd.cpp reads it; keys it lacks
/// stay as a new font has them.
pub fn from_sfd(header: &[&str]) -> PfmInfo {
    let mut p = PfmInfo::default();
    header.iter().for_each(|line| {
        let Some((key, rest)) = line.split_once(':') else { return };
        let rest = rest.trim();
        let n = || rest.split_whitespace().next().and_then(|t| t.parse::<i64>().ok()).unwrap_or(0);
        let hex = |t: &str| u32::from_str_radix(t.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).unwrap_or(0);
        match key {
            "PfmFamily" => (p.pfmfamily, p.pfmset) = (n() as u8, true),
            "PfmWeight" | "TTFWeight" => (p.weight, p.pfmset) = (n() as i16, true),
            "TTFWidth" => (p.width, p.pfmset) = (n() as i16, true),
            "Panose" => {
                rest.split_whitespace().take(10).enumerate().for_each(|(k, t)| p.panose[k] = t.parse::<i64>().unwrap_or(0) as i8);
                p.panose_set = true;
            }
            "LineGap" => (p.linegap, p.pfmset) = (n() as i16, true),
            "VLineGap" => (p.vlinegap, p.pfmset) = (n() as i16, true),
            "HheadAscent" | "HHeadAscent" => p.hhead_ascent = n() as i16,
            "HheadAOffset" | "HHeadAOffset" => p.hheadascent_add = n() & 1 == 1,
            "HheadDescent" | "HHeadDescent" => p.hhead_descent = n() as i16,
            "HheadDOffset" | "HHeadDOffset" => p.hheaddescent_add = n() & 1 == 1,
            "OS2TypoLinegap" => p.os2_typolinegap = n() as i16,
            "OS2TypoAscent" => p.os2_typoascent = n() as i16,
            "OS2TypoAOffset" => p.typoascent_add = n() & 1 == 1,
            "OS2TypoDescent" => p.os2_typodescent = n() as i16,
            "OS2TypoDOffset" => p.typodescent_add = n() & 1 == 1,
            "OS2WinAscent" => p.os2_winascent = n() as i16,
            "OS2WinDescent" => p.os2_windescent = n() as i16,
            "OS2WinAOffset" => p.winascent_add = n() & 1 == 1,
            "OS2WinDOffset" => p.windescent_add = n() & 1 == 1,
            "OS2SubXSize" => (p.os2_subxsize, p.subsuper_set) = (n() as i16, true),
            "OS2SubYSize" => p.os2_subysize = n() as i16,
            "OS2SubXOff" => p.os2_subxoff = n() as i16,
            "OS2SubYOff" => p.os2_subyoff = n() as i16,
            "OS2SupXSize" => p.os2_supxsize = n() as i16,
            "OS2SupYSize" => p.os2_supysize = n() as i16,
            "OS2SupXOff" => p.os2_supxoff = n() as i16,
            "OS2SupYOff" => p.os2_supyoff = n() as i16,
            "OS2StrikeYSize" => p.os2_strikeysize = n() as i16,
            "OS2StrikeYPos" => p.os2_strikeypos = n() as i16,
            "OS2CapHeight" => p.os2_capheight = n() as i16,
            "OS2XHeight" => p.os2_xheight = n() as i16,
            "OS2FamilyClass" => p.os2_family_class = n() as i16,
            "OS2Vendor" => {
                // A quoted four-character tag: 'PfEd'.
                let t: Vec<u8> = rest.trim_start_matches('\'').bytes().take(4).collect();
                (0..4).for_each(|k| p.os2_vendor[k] = t.get(k).copied().unwrap_or(0));
            }
            "OS2CodePages" => {
                let v: Vec<u32> = rest.split('.').map(hex).collect();
                p.codepages = [v.first().copied().unwrap_or(0), v.get(1).copied().unwrap_or(0)];
                p.hascodepages = true;
            }
            "OS2UnicodeRanges" => {
                let v: Vec<u32> = rest.split('.').map(hex).collect();
                (0..4).for_each(|k| p.unicoderanges[k] = v.get(k).copied().unwrap_or(0));
                p.hasunicoderanges = true;
            }
            "StyleMap" => p.stylemap = hex(rest) as i16,
            "OS2StyleName" if p.stylemap == -1 => {
                p.stylemap = match crate::sfd::utf7_unquote(rest).as_str() {
                    "bold italic" => 0x21,
                    "bold" => 0x20,
                    "italic" => 0x01,
                    "regular" => 0x40,
                    _ => -1,
                }
            }
            "FSType" => p.fstype = n() as i16,
            _ => {}
        }
    });
    p
}

/// The SFD lines sfd.cpp writes for a pfminfo, from StyleMap through the
/// Unicode ranges; `extra` comes between OS2_UseTypoMetrics and PfmFamily
/// (the creation time), `os2` gives OS2Version, OS2_WeightWidthSlopeOnly
/// and OS2_UseTypoMetrics.
pub fn sfd_lines(p: &PfmInfo, os2: (i32, bool, bool), extra: &str) -> String {
    let mut o = String::new();
    if p.stylemap != -1 {
        o += &format!("StyleMap: 0x{:04x}\n", p.stylemap as u16);
    }
    if p.fstype != -1 {
        o += &format!("FSType: {}\n", p.fstype);
    }
    o += &format!("OS2Version: {}\nOS2_WeightWidthSlopeOnly: {}\nOS2_UseTypoMetrics: {}\n", os2.0, os2.1 as u8, os2.2 as u8);
    o += extra;
    if p.pfmset {
        o += &format!("PfmFamily: {}\nTTFWeight: {}\nTTFWidth: {}\nLineGap: {}\nVLineGap: {}\n", p.pfmfamily, p.weight, p.width, p.linegap, p.vlinegap);
    }
    if p.panose_set {
        o += "Panose:";
        p.panose.iter().for_each(|v| o += &format!(" {v}"));
        o.push('\n');
    }
    let b = |v: bool| v as u8;
    o += &format!(
        "OS2TypoAscent: {}\nOS2TypoAOffset: {}\nOS2TypoDescent: {}\nOS2TypoDOffset: {}\nOS2TypoLinegap: {}\nOS2WinAscent: {}\nOS2WinAOffset: {}\nOS2WinDescent: {}\nOS2WinDOffset: {}\nHheadAscent: {}\nHheadAOffset: {}\nHheadDescent: {}\nHheadDOffset: {}\n",
        p.os2_typoascent,
        b(p.typoascent_add),
        p.os2_typodescent,
        b(p.typodescent_add),
        p.os2_typolinegap,
        p.os2_winascent,
        b(p.winascent_add),
        p.os2_windescent,
        b(p.windescent_add),
        p.hhead_ascent,
        b(p.hheadascent_add),
        p.hhead_descent,
        b(p.hheaddescent_add)
    );
    if p.subsuper_set {
        o += &format!(
            "OS2SubXSize: {}\nOS2SubYSize: {}\nOS2SubXOff: {}\nOS2SubYOff: {}\nOS2SupXSize: {}\nOS2SupYSize: {}\nOS2SupXOff: {}\nOS2SupYOff: {}\nOS2StrikeYSize: {}\nOS2StrikeYPos: {}\n",
            p.os2_subxsize, p.os2_subysize, p.os2_subxoff, p.os2_subyoff, p.os2_supxsize, p.os2_supysize, p.os2_supxoff, p.os2_supyoff, p.os2_strikeysize, p.os2_strikeypos
        );
    }
    if p.os2_capheight != 0 {
        o += &format!("OS2CapHeight: {}\n", p.os2_capheight);
    }
    if p.os2_xheight != 0 {
        o += &format!("OS2XHeight: {}\n", p.os2_xheight);
    }
    if p.os2_family_class != 0 {
        o += &format!("OS2FamilyClass: {}\n", p.os2_family_class);
    }
    if p.os2_vendor[0] != 0 {
        o += &format!("OS2Vendor: '{}'\n", p.os2_vendor.iter().map(|c| *c as char).collect::<String>());
    }
    if p.hascodepages {
        o += &format!("OS2CodePages: {:08x}.{:08x}\n", p.codepages[0], p.codepages[1]);
    }
    if p.hasunicoderanges {
        o += &format!("OS2UnicodeRanges: {:08x}.{:08x}.{:08x}.{:08x}\n", p.unicoderanges[0], p.unicoderanges[1], p.unicoderanges[2], p.unicoderanges[3]);
    }
    o
}

// ------------------------------------------------------------ output

/// `sf->upos` and `sf->uwidth`: the underline's centre and thickness. A
/// binary font's fontinfo holds its `post` values, the underline's top,
/// which FontForge reads as the top less half the thickness.
pub fn underline(font: &Font) -> (f64, f64) {
    let num = |k: &str| crate::fontinfo::get(font, k).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)));
    let em = font.info.units_per_em as f64;
    let (pos, thick) = (num("postscriptUnderlinePosition"), num("postscriptUnderlineThickness"));
    let uwidth = thick.unwrap_or((0.05 * em).round());
    let binary = matches!(font.source, Source::Binary { .. }) && !font.extra.info.contains_key("postscriptUnderlinePosition");
    let upos = match pos {
        Some(p) if binary => p - (thick.unwrap_or(0.0) as i64 / 2) as f64,
        Some(p) => p,
        None => (-0.1 * em).round(),
    };
    (upos, uwidth)
}

/// The fontinfo keys FontForge's UFO export writes from a pfminfo.
pub fn write_fontinfo(font: &Font, d: &mut plist::Dictionary) {
    if !stored(font) {
        return;
    }
    let p = state(font);
    let bits = |v: &[u32]| Value::Array(v.iter().enumerate().flat_map(|(w, x)| (0..32).filter(move |b| x >> b & 1 == 1).map(move |b| int((w * 32 + b) as i64))).collect());
    let mut put = |k: &str, v: Value| drop(d.insert(k.into(), v));
    if p.panose_set {
        put("openTypeOS2Panose", Value::Array(p.panose.iter().map(|v| int(*v as i64)).collect()));
    }
    if p.pfmset {
        put("openTypeOS2WidthClass", int(p.width as i64));
        put("openTypeOS2WeightClass", int(p.weight as i64));
        let vendor: String = p.os2_vendor.iter().take_while(|c| **c != 0).map(|c| *c as char).collect();
        put("openTypeOS2VendorID", Value::String(vendor));
        put("openTypeOS2FamilyClass", Value::Array(vec![int((p.os2_family_class >> 8) as i64), int((p.os2_family_class & 0xff) as i64)]));
        if p.fstype != -1 {
            put("openTypeOS2Type", bits(&[p.fstype as u16 as u32]));
        }
    }
    if p.subsuper_set {
        [
            ("openTypeOS2SubscriptXSize", p.os2_subxsize),
            ("openTypeOS2SubscriptYSize", p.os2_subysize),
            ("openTypeOS2SubscriptXOffset", p.os2_subxoff),
            ("openTypeOS2SubscriptYOffset", p.os2_subyoff),
            ("openTypeOS2SuperscriptXSize", p.os2_supxsize),
            ("openTypeOS2SuperscriptYSize", p.os2_supysize),
            ("openTypeOS2SuperscriptXOffset", p.os2_supxoff),
            ("openTypeOS2SuperscriptYOffset", p.os2_supyoff),
            ("openTypeOS2StrikeoutSize", p.os2_strikeysize),
            ("openTypeOS2StrikeoutPosition", p.os2_strikeypos),
        ]
        .iter()
        .for_each(|(k, v)| put(k, int(*v as i64)));
    }
    if p.hasunicoderanges && p.unicoderanges.iter().any(|v| *v != 0) {
        put("openTypeOS2UnicodeRanges", bits(&p.unicoderanges));
    }
    if p.hascodepages && p.codepages.iter().any(|v| *v != 0) {
        put("openTypeOS2CodePageRanges", bits(&p.codepages));
    }
}

/// setos2's xAvgCharWidth: the one width of a monospaced font, else the
/// mean advance (version 3 and up), else the weighted lowercase mean.
fn avg_char_width(font: &Font, version: u16) -> i32 {
    const WEIGHTS: [i64; 26] = [64, 14, 27, 35, 100, 20, 14, 42, 63, 3, 6, 35, 20, 56, 56, 17, 4, 49, 56, 71, 31, 10, 18, 3, 18, 2];
    let (mut avg1, mut cnt1, mut avg2, mut cnt2) = (0i64, 0, 0i64, 0i64);
    font.glyphs.iter().enumerate().filter(|(i, _)| worth_outputting(font, *i)).for_each(|(_, g)| {
        let Some(u) = g.unicode() else { return };
        let w = g.advance.round() as i64;
        if w != 0 {
            avg2 += w;
            cnt2 += 1;
        }
        match u {
            ' ' => {
                avg1 += w * 166;
                cnt1 += 1;
            }
            'a'..='z' => {
                avg1 += w * WEIGHTS[u as usize - 'a' as usize];
                cnt1 += 1;
            }
            _ => {}
        }
    });
    let v1 = if cnt1 == 27 { avg1 / 1000 } else { 0 };
    let v3 = if cnt2 != 0 { avg2 / cnt2 } else { 0 };
    let one = one_width(font);
    (if one > 0 {
        one as i64
    } else if version >= 3 && v3 != 0 {
        v3
    } else if v1 != 0 {
        v1
    } else if v3 != 0 {
        v3
    } else {
        500
    }) as i32
}

/// tottf.c's OS/2, hhea and post values in a compiled sfnt, for a font
/// that keeps a pfminfo or was read from a binary font: offsets resolved against the compiled bounds,
/// unset parts at FontForge's defaults. Tables keep their length.
pub fn patch_sfnt(font: &Font, sfnt: &[u8]) -> Result<Vec<u8>, String> {
    // A UFO's fontinfo already says what the compiler writes.
    if !stored(font) && !matches!(font.source, Source::Binary { .. }) {
        return Ok(sfnt.to_vec());
    }
    let Some(t) = Tables::new(sfnt) else { return Ok(sfnt.to_vec()) };
    let p = effective(font, &output_state(font));
    let (asc, desc) = (ascent(font) as i32, descent(font) as i32);
    let head_ymax = t.i16("head", 42).unwrap_or(0) as i32;
    let head_ymin = t.i16("head", 38).unwrap_or(0) as i32;
    let put16 = |b: &mut Vec<u8>, at: usize, v: i32| {
        if let Some(x) = b.get_mut(at..at + 2) {
            x.copy_from_slice(&(v as u16).to_be_bytes());
        }
    };
    let put32 = |b: &mut Vec<u8>, at: usize, v: u32| {
        if let Some(x) = b.get_mut(at..at + 4) {
            x.copy_from_slice(&v.to_be_bytes());
        }
    };
    let mut out = std::collections::BTreeMap::new();
    if let Some(os2) = t.table("OS/2") {
        let mut b = os2.to_vec();
        // setos2's version: 1 for TrueType, 3 for CFF, 4 with typo
        // metrics or weight-width-slope-only, the font's own if higher.
        let wwso = crate::fontinfo::get(font, "openTypeOS2Selection").and_then(|v| v.as_array().map(|a| a.iter().any(|x| x.as_signed_integer() == Some(8)))).unwrap_or(false);
        let mut version: u16 = if t.table("CFF ").is_some() || t.table("CFF2").is_some() { 3 } else { 1 };
        if font.info.use_typo_metrics || wwso {
            version = 4;
        }
        let own = lib_num(font, "os2_version").or_else(|| crate::fontinfo::get(font, "com.fontworks.os2Version").and_then(|v| v.as_signed_integer()).map(|v| v as f64)).unwrap_or(0.0) as u16;
        version = version.max(own);
        b.resize(match version {
            0 => 78,
            1 => 86,
            2..=4 => 96,
            _ => 100,
        }, 0);
        put16(&mut b, 0, version as i32);
        put16(&mut b, 2, avg_char_width(font, version) as i32);
        put16(&mut b, 4, p.weight as i32);
        put16(&mut b, 6, p.width as i32);
        put16(&mut b, 8, if p.fstype != -1 { p.fstype as i32 } else { 8 });
        [p.os2_subxsize, p.os2_subysize, p.os2_subxoff, p.os2_subyoff, p.os2_supxsize, p.os2_supysize, p.os2_supxoff, p.os2_supyoff, p.os2_strikeysize, p.os2_strikeypos, p.os2_family_class]
            .iter()
            .enumerate()
            .for_each(|(k, v)| put16(&mut b, 10 + 2 * k, *v as i32));
        (0..10).for_each(|k| b[32 + k] = p.panose[k] as u8);
        let ranges = if p.hasunicoderanges { p.unicoderanges } else { unicode_ranges(font) };
        (0..4).for_each(|k| put32(&mut b, 42 + 4 * k, ranges[k]));
        let vendor = if p.pfmset { p.os2_vendor } else { *b"PfEd" };
        // Padded with spaces, not NULs.
        let mut v = vendor;
        let end = v.iter().position(|c| *c == 0).unwrap_or(4);
        v[end..].iter_mut().for_each(|c| *c = b' ');
        b[58..62].copy_from_slice(&v);
        if p.stylemap != -1 {
            let sel = t.u16("OS/2", 62).unwrap_or(0) as i32;
            put16(&mut b, 62, (sel & !0x61) | (p.stylemap as i32 & 0x61));
        }
        put16(&mut b, 68, if p.typoascent_add { asc + p.os2_typoascent as i32 } else { p.os2_typoascent as i32 });
        put16(&mut b, 70, if p.typodescent_add { -desc + p.os2_typodescent as i32 } else { p.os2_typodescent as i32 });
        put16(&mut b, 72, p.os2_typolinegap as i32);
        put16(&mut b, 74, if p.winascent_add { head_ymax + p.os2_winascent as i32 } else { p.os2_winascent as i32 });
        put16(&mut b, 76, if p.windescent_add { -head_ymin + p.os2_windescent as i32 } else { p.os2_windescent as i32 });
        if version >= 1 {
            let mut cp = if p.hascodepages { p.codepages } else { code_pages(font) };
            if !p.hascodepages && (cp[0] & !(1 << 31)) == 0 && cp[1] == 0 {
                cp[0] |= 1;
            }
            put32(&mut b, 78, cp[0]);
            put32(&mut b, 82, cp[1]);
        }
        if version >= 2 {
            let (cap, x) = crate::metricsfiles::cap_and_x_height(font);
            let found = |v: Option<f64>| v.filter(|h| *h >= 0.0).unwrap_or(0.0) as i32;
            put16(&mut b, 86, if p.os2_xheight != 0 { p.os2_xheight as i32 } else { found(x) });
            put16(&mut b, 88, if p.os2_capheight != 0 { p.os2_capheight as i32 } else { found(cap) });
        }
        out.insert("OS/2".to_string(), b);
    }
    if let Some(hhea) = t.table("hhea") {
        let mut b = hhea.to_vec();
        let (ymin, ymax) = y_bounds(font);
        let (ymin, ymax) = ((ymin as i32).min(head_ymin), (ymax as i32).max(head_ymax));
        put16(&mut b, 4, if p.hheadascent_add { ymax + p.hhead_ascent as i32 } else { p.hhead_ascent as i32 });
        put16(&mut b, 6, if p.hheaddescent_add { ymin + p.hhead_descent as i32 } else { p.hhead_descent as i32 });
        put16(&mut b, 8, p.linegap as i32);
        out.insert("hhea".to_string(), b);
    }
    if let Some(post) = t.table("post") {
        let mut b = post.to_vec();
        let (upos, uwidth) = underline(font);
        // 'post' gives the top of the underline, FontForge its centre.
        put16(&mut b, 8, (upos + uwidth / 2.0) as i32);
        put16(&mut b, 10, uwidth as i32);
        out.insert("post".to_string(), b);
    }
    crate::sfnt::with_tables(sfnt, &out)
}

/// SFScaleToEm's share for a new em: the em split, the underline and the
/// pfminfo's sizes, rounded. Returns the pfminfo to [`store`] once the
/// outlines and font info are scaled too.
pub fn scale_to_em(font: &mut Font, em: i32) -> PfmInfo {
    let (asc, desc) = (ascent(font), descent(font));
    let old = if asc + desc <= 0 { 1 } else { asc + desc };
    let ds = (em as f64 * desc as f64 / old as f64).round_ties_even() as i32;
    let k = em as f64 / old as f64;
    let mut p = state(font);
    let r = |v: i16| (v as f64 * k).round_ties_even() as i16;
    [
        &mut p.hhead_ascent, &mut p.hhead_descent, &mut p.linegap, &mut p.vlinegap, &mut p.os2_winascent, &mut p.os2_windescent, &mut p.os2_typoascent, &mut p.os2_typodescent, &mut p.os2_typolinegap,
        &mut p.os2_subxsize, &mut p.os2_subysize, &mut p.os2_subxoff, &mut p.os2_subyoff, &mut p.os2_supxsize, &mut p.os2_supysize, &mut p.os2_supxoff, &mut p.os2_supyoff, &mut p.os2_strikeysize,
        &mut p.os2_strikeypos, &mut p.os2_xheight, &mut p.os2_capheight,
    ]
    .into_iter()
    .for_each(|v| *v = r(*v));
    for key in ["postscriptUnderlinePosition", "postscriptUnderlineThickness"] {
        if let Some(v) = crate::fontinfo::get(font, key).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64))) {
            crate::fontinfo::set(font, key, Some(Value::Real(v * k)));
        }
    }
    let attr = |k: &str| format!("{}{k}", crate::ufo::ATTR_PREFIX);
    font.extra.lib.insert(attr("ascent"), int((em - ds) as i64));
    font.extra.lib.insert(attr("descent"), int(ds as i64));
    p
}
