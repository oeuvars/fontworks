//! FontForge's font metrics files (fontforge/splinesaveafm.c, with the
//! file naming and companion files of savefont.c and the `.g2n` glyph map
//! of tottf.c): AFM (with `CC` composites from anchors, ligatures and
//! kerning), AMFM for Multiple Master fonts, PFM (Windows metrics), TFM
//! (TeX, with its lig/kern program, char lists, extensible recipes and
//! parameters) and OFM (Omega), and the readers FontForge's MergeKern uses
//! to take kerning and TeX metrics back from them.
//!
//! The model differs from FontForge's in a few places, and the port
//! follows these rules:
//! - Every glyph in `font.glyphs` exists, so each is "worth outputting".
//! - The encoding is the SFD one when glyphs carry their slot (lib `slot`,
//!   name in the font lib `encoding`), else Unicode, unencoded glyphs
//!   after the code points, as FontForge's UnicodeBmp/UnicodeFull do.
//! - Kerning classes are the UFO groups, expanded to glyph pairs by
//!   [`crate::kerning::Kerning::lookup`] precedence as
//!   SFKernClassTempDecompose leaves them.
//! - Ligatures are the `Rule::Ligature` rules of gsub_ligature lookups in
//!   `font.lookups`; ligatures compiled only into feature code are not seen.
//! - TeX glyph heights and depths are the glyph lib `texheight`/`texdepth`,
//!   italic corrections the MATH italics, char lists and extensible recipes
//!   the MATH vertical (else horizontal) variants and assemblies.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::font::Font;
use crate::kerning::Kerning;
use crate::outline::PathEl;

/// FontForge's TEX_UNDEF: no TeX value set.
const TEX_UNDEF: i32 = 0x7fff;
const FIX: f64 = (1u32 << 20) as f64;

/// Which metrics files to write beside a generated font.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetricsFlags {
    pub afm: bool,
    pub pfm: bool,
    pub tfm: bool,
    pub ofm: bool,
    /// `ps_flag_afmwithmarks`: `CC` composites from anchor classes.
    pub composites_in_afm: bool,
    /// `ttf_flag_glyphmap`: the `.g2n` glyph id to name map.
    pub glyph_map: bool,
}

/// FontForge's generate flag names (python.cpp `gen_flags`) and their
/// `fm_flag_*` bits (savefont.h).
pub const GEN_FLAGS: [(&str, i64); 27] = [
    ("afm", 0x1),
    ("pfm", 0x2),
    ("short-post", 0x4),
    ("omit-instructions", 0x8),
    ("apple", 0x10),
    ("opentype", 0x80),
    ("PfEd-comments", 0x20),
    ("PfEd-colors", 0x40),
    ("PfEd-lookups", 0x800000),
    ("PfEd-guides", 0x1000000),
    ("PfEd-background", 0x2000000),
    ("winkern", 0x4000000),
    ("glyph-map-file", 0x100),
    ("TeX-table", 0x200),
    ("ofm", 0x400),
    ("old-kern", 0x800),
    ("symbol", 0x2000),
    ("dummy-dsig", 0x4000),
    ("dummy-DSIG", 0x4000),
    ("no-FFTM-table", 0x8000),
    ("tfm", 0x10000),
    ("no-flex", 0x40000),
    ("no-hints", 0x80000),
    ("round", 0x200000),
    ("composites-in-afm", 0x400000),
    ("no-mac-names", 0x8000000),
    ("no-special-null-cr", 0x10000000),
];

impl MetricsFlags {
    /// The metrics files GenerateScript and _DoSave write for `fmflags`
    /// (FontForge's `fm_flag_*` bits, -1 for the defaults) and the output
    /// `path`. PostScript formats take afm, pfm, tfm and composites; the
    /// others go through fmflag2ttfflag, which has afm, pfm, ofm,
    /// composites and the glyph map but no tfm. With -1 FontForge reuses
    /// the last flags, which start as afm (and round) for PostScript and
    /// OpenType mode for the rest.
    pub fn from_fm_flags(fmflags: i64, path: &Path) -> MetricsFlags {
        let ps = is_postscript(path);
        if fmflags == -1 {
            return MetricsFlags { afm: ps, ..Default::default() };
        }
        let has = |b: i64| fmflags & b != 0;
        MetricsFlags { afm: has(0x1), pfm: has(0x2), tfm: ps && has(0x10000), ofm: !ps && has(0x400), composites_in_afm: has(0x400000), glyph_map: !ps && has(0x100) }
    }

    /// The `fm_flag_*` bit of a generate flag name.
    pub fn fm_flag(name: &str) -> Option<i64> {
        GEN_FLAGS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
    }
}

/// A PostScript format of savefont.c (`oldformatstate<=ff_cffcid`).
fn is_postscript(path: &Path) -> bool {
    let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().to_lowercase());
    if name.ends_with(".ttf.bin") || name.ends_with(".suit") {
        return false;
    }
    let ext = path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    ["pfa", "pfb", "bin", "res", "mult", "pt3", "pf3", "ps", "cid", "cff"].contains(&ext.as_str())
}

/// The AFM flavour a format asks for (AfmSplineFont's formattype).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfmKind {
    /// Type 1 and the formats with a 256-slot encoding.
    Plain,
    /// Type 0 (`.ps`): codes up to 65535, Zapf Dingbats filled in.
    Type0,
    /// OpenType: codes up to 65535.
    Otf,
    /// CID-keyed: `C -1` with the CID as the name.
    Cid,
}

impl AfmKind {
    pub fn of(path: &Path, font: &Font) -> AfmKind {
        let ext = path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
        match ext.as_str() {
            "ps" => AfmKind::Type0,
            "cid" if font.cid.is_some() => AfmKind::Cid,
            "otf" if font.cid.is_some() => AfmKind::Cid,
            "otf" => AfmKind::Otf,
            _ => AfmKind::Plain,
        }
    }
}

// ---------------------------------------------------------------------------
// Shared pieces: encoding, glyph measures, kerning and ligature lists.
// ---------------------------------------------------------------------------

/// FontForge's EncMap: slot to glyph and glyph to (first) slot.
struct EncMap {
    name: String,
    map: Vec<Option<usize>>,
    back: Vec<Option<usize>>,
}

impl EncMap {
    fn of(font: &Font) -> EncMap {
        let n = font.glyphs.len();
        let mut back = vec![None; n];
        let attr = |k: &str| format!("{}{k}", crate::ufo::ATTR_PREFIX);
        let slot_key = attr("slot");
        let place = |map: &mut Vec<Option<usize>>, back: &mut Vec<Option<usize>>, slot: usize, gid: usize| {
            if map.len() <= slot {
                map.resize(slot + 1, None);
            }
            if map[slot].is_none() {
                map[slot] = Some(gid);
            }
            if back[gid].is_none() {
                back[gid] = Some(slot);
            }
        };
        // CID-keyed fonts are encoded by CID.
        if font.cid.is_some() {
            let mut map = Vec::new();
            font.glyphs.iter().enumerate().for_each(|(gid, g)| {
                let cid = g.name.strip_prefix("cid").and_then(|c| c.parse().ok()).unwrap_or(gid);
                place(&mut map, &mut back, cid, gid);
            });
            return EncMap { name: "Identity".into(), map, back };
        }
        let slots: Vec<Option<i64>> = font.glyphs.iter().map(|g| g.lib.get(&slot_key).and_then(plist::Value::as_signed_integer)).collect();
        let lib_name = font.extra.lib.get(&attr("encoding")).and_then(plist::Value::as_string).map(str::to_string);
        let mut map = Vec::new();
        let name = if slots.iter().any(|s| s.is_some_and(|s| s >= 0)) {
            slots.iter().enumerate().for_each(|(gid, s)| {
                if let Some(s) = s.filter(|s| *s >= 0) {
                    place(&mut map, &mut back, s as usize, gid);
                }
            });
            lib_name.unwrap_or_else(|| "Custom".into())
        } else {
            let full = font.glyphs.iter().flat_map(|g| &g.unicodes).any(|c| *c as u32 > 0xffff);
            map.resize(if full { 0x110000 } else { 0x10000 }, None);
            font.glyphs.iter().enumerate().for_each(|(gid, g)| g.unicodes.iter().for_each(|c| place(&mut map, &mut back, *c as usize, gid)));
            (if full { "UnicodeFull" } else { "UnicodeBmp" }).to_string()
        };
        // Unencoded glyphs follow the encoding.
        (0..n).filter(|g| back[*g].is_none()).collect::<Vec<_>>().into_iter().for_each(|gid| {
            let s = map.len();
            place(&mut map, &mut back, s, gid);
        });
        EncMap { name, map, back }
    }

    fn lower(&self) -> String {
        self.name.to_lowercase()
    }
    fn is_unicode(&self) -> bool {
        let l = self.lower();
        l.starts_with("unicode") || l.starts_with("iso10646") || l.starts_with("ucs")
    }
    fn is_custom(&self) -> bool {
        self.lower() == "custom"
    }
    fn is_japanese(&self) -> bool {
        let l = self.lower();
        l.contains("jis") || l.contains("jp")
    }
    fn is_korean(&self) -> bool {
        let l = self.lower();
        l.contains("ksc") || l.contains("wansung") || l.contains("johab") || l.contains("euc-kr") || l.contains("korea")
    }
    fn is_tradchinese(&self) -> bool {
        self.lower().contains("big5")
    }
    fn is_simplechinese(&self) -> bool {
        let l = self.lower();
        l.starts_with("gb") || l.contains("euc-cn")
    }
}

/// EncodingName: the name metrics files give an encoding.
fn encoding_name(map: &EncMap) -> String {
    let name = &map.name;
    let l = map.lower();
    let b = name.as_bytes();
    let len = b.len();
    if l == "adobestandard" {
        return "AdobeStandardEncoding".into();
    }
    if (name.contains("8859") && b[len - 1] == b'1' && (!b[len - 2].is_ascii_digit() || b[len - 2] == b'9')) || l.contains("latin1") {
        return "ISOLatin1Encoding".into();
    }
    if map.is_unicode() {
        return "ISO10646-1".into();
    }
    if l == "mac" || l == "macintosh" || l == "macroman" {
        return "MacRoman".into();
    }
    if l == "ms-ansi" || l.contains("1252") {
        return "WinRoman".into();
    }
    if l == "sjis" || (l.find("jp").is_some_and(|p| p + 2 == len) && !name.contains("646")) {
        return "JISX0208.1997".into();
    }
    if map.is_japanese() {
        return "JISX0212.1990".into();
    }
    if l == "johab" {
        return "Johab".into();
    }
    if map.is_korean() {
        return "KSC5601.1992".into();
    }
    if map.is_simplechinese() {
        return "GB2312.1980".into();
    }
    if l.contains("hkscs") {
        return "BIG5HKSCS.2001".into();
    }
    if map.is_tradchinese() {
        return "BIG5".into();
    }
    if map.is_custom() || l == "original" || l.starts_with("compacted") {
        return "FontSpecific".into();
    }
    name.clone()
}

fn em(font: &Font) -> i32 {
    (font.info.units_per_em.round() as i32).max(1)
}

fn width(font: &Font, gid: usize) -> i32 {
    font.glyphs[gid].advance.round() as i32
}

fn font_name(font: &Font) -> String {
    if font.info.postscript_name.is_empty() { font.info.family.replace(' ', "") } else { font.info.postscript_name.clone() }
}

fn info_str(font: &Font, key: &str) -> Option<String> {
    crate::fontinfo::get(font, key).and_then(|v| v.as_string().map(str::to_string)).filter(|s| !s.is_empty())
}

fn info_num(font: &Font, key: &str) -> Option<f64> {
    crate::fontinfo::get(font, key).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)))
}

fn full_name(font: &Font) -> String {
    info_str(font, "postscriptFullName").unwrap_or_else(|| format!("{} {}", font.info.family, font.info.style).trim().to_string())
}

fn weight_name(font: &Font) -> String {
    info_str(font, "postscriptWeightName").unwrap_or_else(|| font.info.style.clone())
}

/// `sf->upos` and `sf->uwidth`: the underline, FontForge's -em/10 and
/// em/20 when unset.
fn underline(font: &Font) -> (f64, f64) {
    crate::pfminfo::underline(font)
}

fn kurbo_path(els: &[PathEl]) -> kurbo::BezPath {
    let mut p = kurbo::BezPath::new();
    let f = |v: f64| v as f64;
    els.iter().for_each(|e| match *e {
        PathEl::MoveTo(x, y) => p.move_to((f(x), f(y))),
        PathEl::LineTo(x, y) => p.line_to((f(x), f(y))),
        PathEl::QuadTo(a, b, x, y) => p.quad_to((f(a), f(b)), (f(x), f(y))),
        PathEl::CubicTo(a, b, c, d, x, y) => p.curve_to((f(a), f(b)), (f(c), f(d)), (f(x), f(y))),
        PathEl::Close => p.close_path(),
    });
    p
}

/// SplineCharLayerFindBounds: the outline's true bounds (curve extrema,
/// not control points), all zero for an empty glyph.
fn bounds(font: &Font, gid: usize) -> [f64; 4] {
    let els = font.outline(gid);
    if !els.iter().any(|e| !matches!(e, PathEl::MoveTo(..) | PathEl::Close)) {
        return [0.0; 4];
    }
    let r = kurbo::Shape::bounding_box(&kurbo_path(&els));
    [r.x0, r.y0, r.x1, r.y1]
}

/// SplineFontLayerFindBounds: every drawn glyph's bounds together.
fn font_bounds(font: &Font) -> [f64; 4] {
    (0..font.glyphs.len())
        .filter(|&g| font.outline(g).iter().any(|e| !matches!(e, PathEl::MoveTo(..) | PathEl::Close)))
        .map(|g| bounds(font, g))
        .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
        .unwrap_or([0.0; 4])
}

/// SFOneWidth: the width every glyph shares (or the base width of a
/// dual-width font), -1 when proportional, -2 when nothing says.
fn one_width(font: &Font) -> i32 {
    #[derive(PartialEq)]
    enum Pitch {
        Unknown,
        Fixed,
        Dual,
    }
    let mut pitch = Pitch::Unknown;
    let mut w = -1;
    for (gid, g) in font.glyphs.iter().enumerate() {
        if g.name == ".null" || g.name == "nonmarkingreturn" || (g.name == ".notdef" && g.contours.is_empty()) {
            continue;
        }
        let this = width(font, gid);
        if this == 0 {
            continue;
        }
        match pitch {
            Pitch::Unknown => {
                w = this;
                pitch = Pitch::Fixed;
            }
            Pitch::Fixed if this == 2 * w => pitch = Pitch::Dual,
            Pitch::Fixed if 2 * this == w => {
                w = this;
                pitch = Pitch::Dual;
            }
            Pitch::Fixed | Pitch::Dual if this != w && this != 2 * w => return -1,
            _ => {}
        }
    }
    if pitch == Pitch::Unknown { -2 } else { w }
}

const SF_BOLD: u16 = 1;
const SF_ITALIC: u16 = 2;
const SF_CONDENSE: u16 = 0x20;
const SF_EXTEND: u16 = 0x40;

/// MacStyleCode: the font lib `macstyle` when set, else read from the
/// style name, weight and italic angle (_MacStyleCode).
fn mac_style(font: &Font) -> u16 {
    if let Some(m) = font.extra.lib.get(&format!("{}macstyle", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_signed_integer).filter(|m| *m != -1) {
        return m as u16;
    }
    let styles = &font.info.style;
    let has = |s: &str, k: &str| s.to_lowercase().contains(&k.to_lowercase());
    let boldish = |s: &str| ["Bold", "Demi", "Heav", "Blac", "Fett", "Gras"].iter().any(|k| has(s, k));
    let mut code = 0;
    if boldish(styles) || boldish(&weight_name(font)) {
        code = SF_BOLD;
    }
    if font.info.italic_angle != 0.0 || ["Ital", "Obli", "Slanted", "Kurs"].iter().any(|k| has(styles, k)) || styles.contains("It") {
        code |= SF_ITALIC;
    }
    if has(styles, "Underline") {
        code |= 4;
    }
    if has(styles, "Outl") {
        code |= 8;
    }
    if styles.contains("Shadow") {
        code |= 0x10;
    }
    if has(styles, "Cond") || styles.contains("Cn") || has(styles, "Narrow") {
        code |= SF_CONDENSE;
    }
    if has(styles, "Exte") || styles.contains("Ex") {
        code |= SF_EXTEND;
    }
    if code & SF_EXTEND != 0 && code & SF_CONDENSE != 0 {
        code &= !SF_EXTEND;
    }
    code
}

/// One curve piece for the height measures: four points, and whether
/// FontForge knows it to be a line.
struct Seg {
    p: [(f64, f64); 4],
    linear: bool,
}

fn segments(els: &[PathEl]) -> Vec<Seg> {
    let mut out = Vec::new();
    let mut cur = (0.0, 0.0);
    let f = |x: f64, y: f64| (x as f64, y as f64);
    els.iter().for_each(|e| match *e {
        PathEl::MoveTo(x, y) => cur = f(x, y),
        PathEl::LineTo(x, y) => {
            let to = f(x, y);
            out.push(Seg { p: [cur, cur, to, to], linear: true });
            cur = to;
        }
        PathEl::QuadTo(a, b, x, y) => {
            let (q, to) = (f(a, b), f(x, y));
            let c1 = (cur.0 + 2.0 / 3.0 * (q.0 - cur.0), cur.1 + 2.0 / 3.0 * (q.1 - cur.1));
            let c2 = (to.0 + 2.0 / 3.0 * (q.0 - to.0), to.1 + 2.0 / 3.0 * (q.1 - to.1));
            out.push(Seg { p: [cur, c1, c2, to], linear: false });
            cur = to;
        }
        PathEl::CubicTo(a, b, c, d, x, y) => {
            let to = f(x, y);
            out.push(Seg { p: [cur, f(a, b), f(c, d), to], linear: false });
            cur = to;
        }
        PathEl::Close => {}
    });
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Flat {
    Unknown,
    Flat,
    Round,
    Pointy,
}

/// SPLMaxHeight: the highest point of the pieces and its shape. The
/// minimum is the same measure taken upside down.
fn spl_max_height(segs: &[Seg], sign: f64) -> (f64, Flat) {
    let mut f = Flat::Unknown;
    let mut max = -1.0e23;
    for s in segs {
        let y: [f64; 4] = [s.p[0].1 * sign, s.p[1].1 * sign, s.p[2].1 * sign, s.p[3].1 * sign];
        if !(y[0] >= max || y[3] >= max || y[1] > max || y[2] > max) {
            continue;
        }
        if !s.linear {
            if y[0] > max {
                f = Flat::Round;
                max = y[0];
            }
            if y[3] > max {
                f = Flat::Round;
                max = y[3];
            }
            // SplineFindExtrema on y: the roots of the derivative.
            let (d, c, b, a) = (y[0], 3.0 * (y[1] - y[0]), 3.0 * (y[0] - 2.0 * y[1] + y[2]), y[3] - y[0] + 3.0 * (y[1] - y[2]));
            let mut ts = Vec::new();
            if a.abs() > 1e-12 {
                let disc = 4.0 * b * b - 12.0 * a * c;
                if disc >= 0.0 {
                    let r = disc.sqrt();
                    ts.extend([(-2.0 * b + r) / (6.0 * a), (-2.0 * b - r) / (6.0 * a)]);
                }
            } else if b.abs() > 1e-12 {
                ts.push(-c / (2.0 * b));
            }
            ts.into_iter().filter(|t| *t > 0.0 && *t < 1.0).for_each(|t| {
                let v = ((a * t + b) * t + c) * t + d;
                if v > max {
                    f = Flat::Round;
                    max = v;
                }
            });
        } else if y[0] == y[3] {
            if y[0] >= max {
                max = y[0];
                f = Flat::Flat;
            }
        } else {
            if y[0] > max {
                f = Flat::Pointy;
                max = y[0];
            }
            if y[3] > max {
                f = Flat::Pointy;
                max = y[3];
            }
        }
    }
    (max, f)
}

/// SCMaxHeight / SCMinHeight: the glyph's own outline, then each reference.
fn sc_height(font: &Font, gid: usize, do_max: bool) -> (f64, Flat) {
    let sign = if do_max { 1.0 } else { -1.0 };
    let g = &font.glyphs[gid];
    let own: Vec<PathEl> = g.contours.iter().flat_map(|c| c.path()).collect();
    let (mut max, mut f) = spl_max_height(&segments(&own), sign);
    g.components.iter().for_each(|c| {
        if font.index_of(&c.base).is_none() {
            return;
        }
        let els = font.ref_splines(c);
        let (test, cf) = spl_max_height(&segments(&els), sign);
        if test > max || (test == max && cf == Flat::Flat) {
            max = test;
            f = cf;
        }
    });
    (max * sign, f)
}

const CAPHEIGHT: &[(u32, u32)] = &[(0x41, 0x5a), (0x391, 0x3a9), (0x402, 0x402), (0x404, 0x404), (0x405, 0x405), (0x406, 0x406), (0x408, 0x40b), (0x40f, 0x418), (0x41a, 0x41a), (0x42f, 0x42f)];
const XHEIGHT: &[(u32, u32)] = &[
    (0x61, 0x61), (0x63, 0x63), (0x65, 0x65), (0x67, 0x67), (0x6d, 0x6d), (0x6e, 0x6e), (0x6f, 0x6f), (0x70, 0x70), (0x71, 0x71), (0x72, 0x72), (0x73, 0x73), (0x75, 0x75), (0x76, 0x76), (0x77, 0x77), (0x78, 0x78), (0x79, 0x79), (0x7a, 0x7a), (0x131, 0x131),
    (0x3b3, 0x3b3), (0x3b9, 0x3b9), (0x3ba, 0x3ba), (0x3bc, 0x3bc), (0x3bd, 0x3bd), (0x3c0, 0x3c0), (0x3c3, 0x3c3), (0x3c4, 0x3c4), (0x3c5, 0x3c5), (0x3c7, 0x3c7), (0x3c8, 0x3c8), (0x3c9, 0x3c9),
    (0x432, 0x432), (0x433, 0x433), (0x438, 0x438), (0x43a, 0x43f), (0x442, 0x442), (0x443, 0x443), (0x445, 0x445), (0x44c, 0x44c), (0x44f, 0x44f), (0x459, 0x459), (0x45a, 0x45a),
];
const ASCENDER: &[(u32, u32)] = &[(0x62, 0x62), (0x64, 0x64), (0x66, 0x66), (0x68, 0x68), (0x6b, 0x6b), (0x6c, 0x6c), (0x3b3, 0x3b3), (0x3b4, 0x3b4), (0x3b6, 0x3b6), (0x3b8, 0x3b8), (0x444, 0x444), (0x452, 0x452)];
const DESCENDER: &[(u32, u32)] = &[(0x67, 0x67), (0x6a, 0x6a), (0x70, 0x70), (0x71, 0x71), (0x79, 0x79), (0x3b2, 0x3b2), (0x3b3, 0x3b3), (0x3c7, 0x3c7), (0x3c8, 0x3c8), (0x434, 0x434), (0x440, 0x440), (0x443, 0x443), (0x444, 0x444), (0x452, 0x452), (0x458, 0x458)];

/// SFCapHeight and SFXHeight with their errors: None when no glyph of
/// the list is in the font.
pub fn cap_and_x_height(font: &Font) -> (Option<f64>, Option<f64>) {
    (standard_height(font, true, CAPHEIGHT), standard_height(font, true, XHEIGHT))
}

/// SFXHeight, SFAscender and SFDescender without their errors: FontForge's
/// defaults (from the ascent, in `int` arithmetic) when no glyph is there.
pub(crate) fn sf_xheight(font: &Font) -> f64 {
    standard_height(font, true, XHEIGHT).unwrap_or_else(|| ((6 * crate::pfminfo::ascent(font)) / 10) as f64)
}
pub(crate) fn sf_ascender(font: &Font) -> f64 {
    standard_height(font, true, ASCENDER).unwrap_or_else(|| ((81 * crate::pfminfo::ascent(font)) / 100) as f64)
}
pub(crate) fn sf_descender(font: &Font) -> f64 {
    let descent = font.info.units_per_em as i32 - crate::pfminfo::ascent(font);
    standard_height(font, false, DESCENDER).unwrap_or((-descent / 2) as f64)
}

/// SFStandardHeight: the mode of the flat tops (or bottoms) of the listed
/// characters, else the mean of the curved ones, snapped to the bottom of
/// the closest blue zone within an em/100. None when no glyph is there.
fn standard_height(font: &Font, do_max: bool, list: &[(u32, u32)]) -> Option<f64> {
    let insert = |arr: &mut Vec<(f64, usize)>, v: f64| match arr.iter_mut().find(|e| e.0 == v) {
        Some(e) => e.1 += 1,
        None => arr.push((v, 1)),
    };
    let (mut flats, mut curves) = (Vec::new(), Vec::new());
    list.iter().flat_map(|(a, b)| *a..=*b).filter_map(char::from_u32).filter_map(|c| font.index_of_char(c)).for_each(|gid| {
        let (test, f) = sc_height(font, gid, do_max);
        match f {
            Flat::Flat => insert(&mut flats, test),
            Flat::Unknown => {}
            _ => insert(&mut curves, test),
        }
    });
    let result = if flats.len() == 1 {
        flats[0].0
    } else if flats.len() > 1 {
        let top = flats.iter().map(|e| e.1).max().unwrap_or(0);
        let modes: Vec<f64> = flats.iter().filter(|e| e.1 == top).map(|e| e.0).collect();
        modes.iter().sum::<f64>() / modes.len() as f64
    } else if curves.is_empty() {
        return None;
    } else {
        curves.iter().map(|e| e.0).sum::<f64>() / curves.len() as f64
    };
    let blues = if do_max { &font.info.ps.blue_values } else { &font.info.ps.other_blues };
    if blues.is_empty() {
        return Some(result);
    }
    let mut best = (result, font.info.units_per_em as f64 / 100.0);
    blues.iter().step_by(2).for_each(|v| {
        let d = (*v as f64 - result).abs();
        if d < best.1 {
            best = (*v as f64, d);
        }
    });
    Some(best.0)
}

/// QuickBlues' x-height, which is all TeXDefaultParams reads from it.
fn quick_xheight(font: &Font) -> f64 {
    let (mut xheight, mut xheighttop) = (-1e10f64, -1e10f64);
    font.glyphs.iter().for_each(|g| {
        let Some(enc) = g.unicode().map(|c| c as u32) else { return };
        if ![0x43f, 0x445, 0x43e, 0x3ba, 0x3c7, 0x3bf, 0x78, 0x6f, 0x75, 0x76, 0x77, 0x79, 0x7a].contains(&enc) {
            return;
        }
        // Down the first reference while the glyph has no outline of its own.
        let mut t = g;
        for _ in 0..16 {
            if !t.contours.is_empty() {
                break;
            }
            match t.components.first().and_then(|c| font.glyph(&c.base)) {
                Some(b) => t = b,
                None => break,
            }
        }
        if t.contours.is_empty() {
            return;
        }
        let max = t.contours.iter().flat_map(|c| c.path()).filter_map(|e| match e {
            PathEl::MoveTo(_, y) | PathEl::LineTo(_, y) | PathEl::QuadTo(_, _, _, y) | PathEl::CubicTo(_, _, _, _, _, y) => Some(y as f64),
            PathEl::Close => None,
        }).fold(-1e10f64, f64::max);
        match enc {
            0x43f | 0x445 | 0x3ba | 0x3c7 if xheight < 0.0 => xheight = max,
            0x43e | 0x3bf => xheighttop = max,
            0x43f | 0x445 | 0x3ba | 0x3c7 => {}
            _ => {
                if xheighttop == -1e10 {
                    xheighttop = max;
                }
                if xheight == -1e10 {
                    xheight = max;
                }
                if max > xheighttop {
                    xheighttop = max;
                } else if max < xheight && max > 20.0 {
                    xheight = max;
                }
            }
        }
    });
    if xheighttop >= xheight && xheight == -1e10 {
        xheight = xheighttop;
    }
    xheight
}

/// The TeX parameters FontForge keeps in `texdata`: the kind (0 unset,
/// 1 text, 2 math, 3 math extension), 22 fix_words and the design size
/// in decipoints. Read from the font lib `texparameters` (FontForge's
/// Python form: kind name, then values in font units; or SetTeXParams'
/// arguments: kind number, design size in points, slant in percent, then
/// font units), defaulted by TeXDefaultParams when unset.
pub fn tex_data(font: &Font) -> (u8, [i32; 22], i32) {
    let attr = |k: &str| font.extra.lib.get(&format!("{}{k}", crate::ufo::ATTR_PREFIX));
    let num = |v: &plist::Value| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)).unwrap_or(0.0);
    let em = em(font) as f64;
    let mut design = attr("design_size").map_or(0, |v| (num(v) * 10.0).round() as i32);
    let mut params = [0i32; 22];
    let mut kind = 0u8;
    match attr("texparameters").and_then(plist::Value::as_array) {
        Some(a) if a.first().and_then(plist::Value::as_string).is_some() => {
            kind = match a[0].as_string() {
                Some("text") => 1,
                Some("mathsym" | "math") => 2,
                Some("mathext") => 3,
                _ => 0,
            };
            a.iter().skip(1).take(22).enumerate().for_each(|(i, v)| params[i] = (num(v) * FIX / em).round() as i32);
        }
        Some(a) if !a.is_empty() => {
            kind = num(&a[0]) as u8;
            design = a.get(1).map_or(design, |v| num(v) as i32 * 10);
            params[0] = (a.get(2).map_or(0.0, num) * FIX / 100.0) as i32;
            a.iter().skip(3).take(21).enumerate().for_each(|(i, v)| params[i + 1] = (num(v) * FIX / em) as i32);
        }
        _ => {}
    }
    if kind == 0 {
        // TeXDefaultParams. FontForge takes the sine of the italic angle
        // in degrees as if it were radians; kept.
        let space = font.glyphs.iter().enumerate().find(|(_, g)| g.unicode() == Some(' ')).map_or((0.33 * FIX).round() as i32, |(gid, _)| (((width(font, gid) as i64) << 20) / em as i64) as i32);
        params = [0; 22];
        params[0] = (-(font.info.italic_angle as f64).sin() * FIX).round() as i32;
        params[1] = space;
        params[2] = (space as f64 / 2.0).round() as i32;
        params[3] = (space as f64 / 3.0).round() as i32;
        let xh = quick_xheight(font);
        if xh > 0.0 {
            params[4] = (xh * FIX / em).round() as i32;
        }
        params[5] = 1 << 20;
        params[6] = (space as f64 / 3.0).round() as i32;
        [0.747, 0.424, 0.474, 0.756, 0.375, 0.413, 0.363, 0.289, 0.15, 0.309, 0.386, 0.05, 2.39, 1.01, 0.25].iter().enumerate().for_each(|(i, v)| params[7 + i] = (v * FIX).round() as i32);
    }
    (kind, params, design)
}

/// Kern pairs by first glyph: (second glyph, offset), class kerning
/// expanded the way FontForge's temporary class decomposition does.
fn kern_lists(font: &Font, k: &Kerning) -> Vec<Vec<(usize, i32)>> {
    let mut by_left: HashMap<&str, Vec<&str>> = HashMap::new();
    k.pairs().keys().for_each(|(l, r)| by_left.entry(l.as_str()).or_default().push(r.as_str()));
    font.glyphs
        .iter()
        .map(|g| {
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            [Some(g.name.as_str()), k.left_group(&g.name)].into_iter().flatten().for_each(|key| {
                by_left.get(key).into_iter().flatten().for_each(|r| {
                    let members = if r.starts_with(crate::kerning::RIGHT_PREFIX) { k.groups().get(*r).cloned().unwrap_or_default() } else { vec![r.to_string()] };
                    members.iter().for_each(|m| {
                        if let Some(g2) = font.index_of(m).filter(|g2| seen.insert(*g2))
                            && let Some(p) = k.lookup(&g.name, m)
                        {
                            out.push((g2, p.value.round() as i32));
                        }
                    });
                });
            });
            out.sort_by_key(|e| e.0);
            out
        })
        .collect()
}

/// A LigList entry: a ligature attached to its first component.
#[derive(Clone, Debug, PartialEq)]
struct Lig {
    lig: usize,
    /// The components after the first.
    rest: Vec<usize>,
    store_in_afm: bool,
    subtable: (usize, usize),
}

/// SFLigaturePrepare and LigatureClosure: each glyph's ligatures, longest
/// first, with ffi-style three-part ligatures also made from a two-part
/// one and the last letter where that ligature exists.
fn lig_lists(font: &Font) -> Vec<Vec<Lig>> {
    let mut rules: HashMap<&str, Vec<(&Vec<String>, bool, (usize, usize))>> = HashMap::new();
    font.lookups.iter().enumerate().filter(|(_, l)| l.kind == "gsub_ligature").for_each(|(li, l)| {
        l.subtables.iter().enumerate().for_each(|(si, s)| {
            s.rules.iter().for_each(|r| {
                if let crate::lookups::Rule::Ligature { glyph, parts } = r {
                    rules.entry(glyph.as_str()).or_default().push((parts, l.store_in_afm, (li, si)));
                }
            })
        })
    });
    let mut lists: Vec<Vec<Lig>> = vec![Vec::new(); font.glyphs.len()];
    font.glyphs.iter().enumerate().for_each(|(gid, g)| {
        rules.get(g.name.as_str()).into_iter().flatten().for_each(|(parts, store, sub)| {
            let gids: Option<Vec<usize>> = parts.iter().map(|p| font.index_of(p)).collect();
            if let Some(gids) = gids.filter(|v| !v.is_empty()) {
                lists[gids[0]].insert(0, Lig { lig: gid, rest: gids[1..].to_vec(), store_in_afm: *store, subtable: *sub });
            }
        });
    });
    lists.iter_mut().for_each(|all| {
        let n = all.len();
        for k in 0..n.saturating_sub(1) {
            for j in k + 1..n {
                if all[k].rest.len() < all[j].rest.len() {
                    all.swap(k, j);
                }
            }
        }
    });
    // LigatureClosure.
    for sc in 0..lists.len() {
        let mut idx = 0;
        while idx < lists[sc].len() {
            let l = lists[sc][idx].clone();
            if l.store_in_afm && l.rest.len() == 2 {
                let found = lists[sc][idx + 1..].iter().find(|l2| l2.subtable == l.subtable && l2.rest.len() == 1 && l2.rest[0] == l.rest[0]).map(|l2| l2.lig);
                if let Some(sublig) = found
                    && !lists[sublig].iter().any(|l3| l3.rest.len() == 1 && l3.rest[0] == l.rest[1] && l3.store_in_afm)
                {
                    lists[sublig].insert(0, Lig { lig: l.lig, rest: vec![l.rest[1]], store_in_afm: l.store_in_afm, subtable: l.subtable });
                    if sublig == sc {
                        idx += 1;
                    }
                }
            }
            idx += 1;
        }
    }
    lists
}

/// printf's `%g`.
fn g(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let s = format!("{v:.5e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = e.parse().unwrap_or(0);
    let trim = |t: String| if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t };
    if !(-4..6).contains(&e) {
        format!("{}e{}{:02}", trim(m.to_string()), if e < 0 { '-' } else { '+' }, e.abs())
    } else {
        trim(format!("{:.*}", (5 - e) as usize, v))
    }
}

/// ctime() of FontForge's GetTime (SOURCE_DATE_EPOCH when set), in UTC.
pub(crate) fn ctime() -> String {
    // C's ctime: GetTime's moment in local time.
    let now = crate::font::get_time();
    let secs = now + crate::cvexport::local_offset(now);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + (month <= 2) as i64;
    let wd = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let mn = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(month - 1) as usize];
    format!("{wd} {mn}{day:3} {:02}:{:02}:{:02} {year}\n", rem / 3600, rem % 3600 / 60, rem % 60)
}

// ---------------------------------------------------------------------------
// AFM and AMFM.
// ---------------------------------------------------------------------------

/// The AFM header lines (AfmSplineFontHeader).
fn afm_header(font: &Font, kind: AfmKind, ismm: bool, map: &EncMap) -> String {
    let em = em(font) as f64;
    let iscid = kind == AfmKind::Cid;
    let mut o = String::from(if ismm {
        "StartMasterFontMetrics 4.0\n"
    } else if iscid {
        "StartFontMetrics 4.1\n"
    } else {
        "StartFontMetrics 2.0\n"
    });
    o += &format!("Comment Generated by Ductelle {}\n", env!("CARGO_PKG_VERSION"));
    o += &format!("Comment Creation Date: {}", ctime());
    o += &format!("FontName {}\n", font_name(font));
    o += &format!("FullName {}\n", full_name(font));
    o += &format!("FamilyName {}\n", font.info.family);
    o += &format!("Weight {}\n", weight_name(font));
    // AFM lines are limited to 256 characters and US ASCII.
    if !font.info.copyright.is_empty() {
        let ascii = |s: &[char]| s.iter().map(|&c| if c == '\u{a9}' { "(C)".to_string() } else if c == '\t' || (' '..'\u{7f}').contains(&c) { c.to_string() } else { String::new() }).collect::<String>();
        // Lines of at most 200 characters: the Notice, then Comments.
        let chars: Vec<char> = font.info.copyright.chars().collect();
        let mut i = 0;
        let mut first = true;
        loop {
            if !first {
                if i >= chars.len() {
                    break;
                }
                if chars[i] == '\n' {
                    i += 1;
                }
            }
            let start = i;
            while i < chars.len() && i - start < 200 && chars[i] != '\n' {
                i += 1;
            }
            o += &format!("{}{}{}\n", if first { "Notice (" } else { "Comment " }, ascii(&chars[start..i]), if first { ")" } else { "" });
            first = false;
        }
    }
    if iscid {
        let cid = font.cid.as_ref();
        let version = font.extra.lib.get(&format!("{}cidversion", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64))).unwrap_or(1.0);
        o += &format!("Characters {}\n", font.glyphs.len());
        o += &format!("Version {}\n", g(version));
        o += &format!("CharacterSet {}-{}-{}\n", cid.map_or("", |c| &c.registry), cid.map_or("", |c| &c.ordering), cid.map_or(0, |c| c.supplement));
        o += "IsBaseFont true\nIsCIDFont true\n";
    }
    let (upos, uwidth) = underline(font);
    o += &format!("ItalicAngle {}\n", g(font.info.italic_angle as f64));
    o += &format!("IsFixedPitch {}\n", if one_width(font) == -1 { "false" } else { "true" });
    o += &format!("UnderlinePosition {}\n", g(upos));
    o += &format!("UnderlineThickness {}\n", g(uwidth));
    if !iscid {
        if !font.info.version.is_empty() {
            o += &format!("Version {}\n", font.info.version);
        }
        o += &format!("EncodingScheme {}\n", encoding_name(map));
    }
    let b = font_bounds(font);
    o += &format!("FontBBox {} {} {} {}\n", (b[0] * 1000.0 / em).floor() as i32, (b[1] * 1000.0 / em).floor() as i32, (b[2] * 1000.0 / em).ceil() as i32, (b[3] * 1000.0 / em).ceil() as i32);
    let r = |v: f64| (v * 1000.0 / em).round() as i32;
    if let Some(v) = standard_height(font, true, CAPHEIGHT) {
        o += &format!("CapHeight {}\n", r(v));
    }
    if let Some(v) = standard_height(font, true, XHEIGHT) {
        o += &format!("XHeight {}\n", r(v));
    }
    if let Some(v) = standard_height(font, true, ASCENDER) {
        o += &format!("Ascender {}\n", r(v));
    }
    if let Some(v) = standard_height(font, false, DESCENDER) {
        o += &format!("Descender {}\n", r(v));
    }
    o
}

/// One `CC` composite: its name, base glyph and (accent, x, y offsets).
struct Cc {
    name: String,
    base: usize,
    accents: Vec<(usize, f64, f64)>,
}

/// CanonicalCombiner: spacing accents to their combining forms.
fn canonical_combiner(uni: u32) -> u32 {
    const ACCENTS: [&[u32]; 70] = [
        &[0x2cb, 0x300, 0x60], &[0x2ca, 0x301, 0xb4], &[0x2c6, 0x302, 0x5e], &[0x2dc, 0x303, 0x7e], &[0x2c9, 0x304, 0xaf], &[0x305, 0xaf], &[0x2d8, 0x306], &[0x2d9, 0x307, 0x2e],
        &[0xa8, 0x308], &[0x2c0], &[0x2da, 0xb0], &[0x2dd], &[0x2c7], &[0x2c8, 0x384, 0x30d, 0x27], &[0x30e, 0x22], &[], &[], &[], &[0x2bb], &[0x2bc, 0x313, 0x2c], &[0x2bd],
        &[0x2bc, 0x315, 0x2c], &[0x316, 0x60, 0x2cb], &[0x317, 0xb4, 0x2ca], &[], &[], &[], &[0x31b, 0x2c], &[], &[0x2d4], &[0x2d5], &[0x2d6, 0x31f, 0x2b], &[0x2d7, 0x320, 0x2d],
        &[0x2b2], &[], &[0x323, 0x2d9, 0x2e], &[0x324, 0xa8], &[0x325, 0x2da, 0xb0], &[0x326, 0x2bc, 0x2c], &[0xb8], &[0x2db], &[0x329, 0x2c8, 0x384, 0x27], &[], &[], &[0x32c, 0x2c7],
        &[0x32d, 0x2c6, 0x52], &[0x32e, 0x2d8], &[], &[0x330, 0x2dc, 0x7e], &[0x331, 0xaf, 0x2c9], &[0x332, 0x5f], &[], &[0x334, 0x2dc, 0x7e], &[0x335, 0x2d], &[0x336, 0x5f],
        &[0x337, 0x2f], &[0x338, 0x2f], &[], &[], &[], &[], &[], &[], &[], &[0x340, 0x60, 0x2cb], &[0x341, 0xb4, 0x2ca], &[0x342, 0x2dc, 0x7e], &[0x343, 0x2bc, 0x2c], &[], &[0x37a],
    ];
    if [',', '\'', '"', '~', '^', '-', '+', '.'].iter().any(|c| *c as u32 == uni) {
        return uni;
    }
    let mut uni = uni;
    for (j, row) in ACCENTS.iter().enumerate() {
        if row.contains(&uni) {
            uni = 0x300 + j as u32;
        }
        if (0x300..0x370).contains(&uni) {
            break;
        }
    }
    uni
}

/// The canonical (normative) decomposition of a character, if it has one.
fn decomposition(c: char) -> Option<Vec<u32>> {
    let d: Vec<u32> = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd().normalize(&c.to_string()).chars().map(|c| c as u32).collect();
    (d != [c as u32]).then_some(d)
}

/// FindDecomposition: the BMP character that decomposes to `unicode`.
fn find_decomposition(unicode: &[u32]) -> Option<u32> {
    static TABLE: std::sync::OnceLock<HashMap<Vec<u32>, u32>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = HashMap::new();
        (0..0x10000u32).filter_map(char::from_u32).for_each(|c| {
            if let Some(d) = decomposition(c) {
                t.entry(d).or_insert(c as u32);
            }
        });
        t
    });
    table.get(unicode).copied()
}

/// FigureName: the code points a glyph name stands for (`a_b`, `uniXXXX`).
fn figure_name(unicode: &mut Vec<u32>, name: &str) -> bool {
    let parts: Vec<&str> = name.split('_').collect();
    parts.iter().all(|part| {
        if let Some(hex) = part.strip_prefix("uni").filter(|h| h.len() % 4 == 0) {
            return (0..hex.len() / 4).all(|k| match u32::from_str_radix(&hex[4 * k..4 * k + 4], 16) {
                Ok(v) => {
                    unicode.push(v);
                    true
                }
                Err(_) => false,
            });
        }
        match crate::agl::unicode(part) {
            Some(c) => {
                unicode.push(c as u32);
                true
            }
            None => false,
        }
    })
}

/// AfmBuildCCName: a name for a composite unless the font already has the
/// glyph it would stand for.
fn cc_name(font: &Font, base: usize, accents: &[(usize, f64, f64)]) -> Option<String> {
    let mut unicode = Vec::new();
    let ok = std::iter::once(base).chain(accents.iter().map(|a| a.0)).all(|gid| {
        let g = &font.glyphs[gid];
        match g.unicode() {
            None => figure_name(&mut unicode, &g.name),
            Some(c) => {
                match decomposition(c) {
                    Some(d) => unicode.extend(d),
                    None => unicode.push(c as u32),
                }
                true
            }
        }
    });
    let ok = ok && !unicode.is_empty();
    let uni = if ok {
        if unicode[0] == 0x131 {
            unicode[0] = 'i' as u32;
        }
        if unicode[0] == 0x237 || unicode[0] == 0xf6be {
            unicode[0] = 'j' as u32;
        }
        unicode[1..].iter_mut().for_each(|u| *u = canonical_combiner(*u));
        unicode[1..].sort();
        find_decomposition(&unicode)
    } else {
        None
    };
    if let Some(u) = uni
        && char::from_u32(u).and_then(|c| font.index_of_char(c)).is_some()
    {
        return None;
    }
    let name = match uni {
        Some(u) => char::from_u32(u).and_then(crate::agl::name).map_or_else(|| if u < 0x10000 { format!("uni{u:04X}") } else { format!("u{u:04X}") }, str::to_string),
        // Greek decompositions would give acute for tonos; those are named from the parts.
        None if ok && !(0x370..=0x3ff).contains(&unicode[0]) => std::iter::once("uni".to_string()).chain(unicode.iter().map(|u| format!("{u:04X}"))).collect(),
        None => std::iter::once(font.glyphs[base].name.clone()).chain(accents.iter().map(|a| font.glyphs[a.0].name.clone())).collect::<Vec<_>>().join("_"),
    };
    font.index_of(&name).is_none().then_some(name)
}

/// AfmFigureCCdata: every base glyph with every choice of marks on any
/// set of its base anchors (at most 5 anchors and 200 combinations).
fn cc_data(font: &Font) -> Vec<Cc> {
    // Anchor classes in first use order; each anchor's class and whether
    // it is a mark (`_name`) or a base-glyph anchor. Ligature carets,
    // cursive, ligature and mark-to-mark anchors take no part.
    let mut classes: Vec<String> = Vec::new();
    let types: Vec<Vec<Option<(usize, bool)>>> = font
        .glyphs
        .iter()
        .map(|g| {
            let is_mark = g.anchors.iter().any(|a| a.name.starts_with('_'));
            g.anchors
                .iter()
                .map(|a| {
                    let (class, mark) = match a.name.strip_prefix('_') {
                        Some(c) => (c, true),
                        None => (a.name.as_str(), false),
                    };
                    if class.starts_with("caret_") || class == "entry" || class == "exit" {
                        return None;
                    }
                    let ac = classes.iter().position(|c| c == class).unwrap_or_else(|| {
                        classes.push(class.to_string());
                        classes.len() - 1
                    });
                    if !mark {
                        let kind = crate::lookups::anchor_subtable(&font.lookups, class).map(|(l, _)| font.lookups[l].kind.as_str());
                        let base = match kind {
                            Some("gpos_mark2base") => true,
                            Some(_) => false,
                            None => !is_mark,
                        };
                        if !base {
                            return None;
                        }
                    }
                    Some((ac, mark))
                })
                .collect()
        })
        .collect();
    let mut marks: Vec<Vec<usize>> = vec![Vec::new(); classes.len()];
    types.iter().enumerate().for_each(|(gid, t)| t.iter().flatten().filter(|(_, m)| *m).for_each(|(ac, _)| marks[*ac].push(gid)));
    let mut out = Vec::new();
    for (gid, t) in types.iter().enumerate() {
        if t.is_empty() {
            continue;
        }
        let mut ticked = vec![false; t.len()];
        combos(font, gid, 0, &mut ticked, t, &marks, &types, &mut out);
    }
    out
}

/// AfmBuildCombos: every subset of the glyph's base anchors.
#[allow(clippy::too_many_arguments)]
fn combos(font: &Font, gid: usize, ap: usize, ticked: &mut Vec<bool>, t: &[Option<(usize, bool)>], marks: &[Vec<usize>], types: &[Vec<Option<(usize, bool)>>], out: &mut Vec<Cc>) {
    if ap < t.len() {
        combos(font, gid, ap + 1, ticked, t, marks, types, out);
        if t[ap].is_some_and(|(_, m)| !m) {
            ticked[ap] = true;
            combos(font, gid, ap + 1, ticked, t, marks, types, out);
            ticked[ap] = false;
        }
        return;
    }
    let chosen: Vec<usize> = (0..t.len()).filter(|&i| ticked[i]).collect();
    let cnt: usize = chosen.iter().map(|&i| marks[t[i].unwrap().0].len()).product();
    if chosen.is_empty() || chosen.len() > 5 || cnt > 200 {
        return;
    }
    let mut mpos = vec![0usize; marks.len()];
    mark_combos(font, gid, 0, ticked, t, marks, types, &mut mpos, out);
}

/// AfmBuildMarkCombos: every choice of mark for the ticked anchors.
#[allow(clippy::too_many_arguments)]
fn mark_combos(font: &Font, gid: usize, ap: usize, ticked: &[bool], t: &[Option<(usize, bool)>], marks: &[Vec<usize>], types: &[Vec<Option<(usize, bool)>>], mpos: &mut Vec<usize>, out: &mut Vec<Cc>) {
    if ap == t.len() {
        let g = &font.glyphs[gid];
        let mut accents = Vec::new();
        (0..t.len()).filter(|&i| ticked[i]).for_each(|i| {
            let ac = t[i].unwrap().0;
            let accent = marks[ac][mpos[ac]];
            let at = types[accent].iter().position(|x| *x == Some((ac, true))).map(|k| &font.glyphs[accent].anchors[k]);
            let (dx, dy) = at.map_or((0.0, 0.0), |m| ((g.anchors[i].x - m.x) as f64, (g.anchors[i].y - m.y) as f64));
            accents.insert(0, (accent, dx, dy));
        });
        if let Some(name) = cc_name(font, gid, &accents) {
            out.push(Cc { name, base: gid, accents });
        }
    } else if ticked[ap] {
        let ac = t[ap].unwrap().0;
        for m in 0..marks[ac].len() {
            mpos[ac] = m;
            mark_combos(font, gid, ap + 1, ticked, t, marks, types, mpos, out);
        }
    } else {
        mark_combos(font, gid, ap + 1, ticked, t, marks, types, mpos, out);
    }
}

/// An AFM `C` line (AfmSplineChar, AfmSplineCharX, AfmCIDChar).
fn afm_char(font: &Font, gid: usize, code: i64, name: &str, b: [f64; 4], ligs: &[Lig]) -> String {
    let em = em(font);
    let emf = em as f64;
    let mut o = format!("C {code} ; WX {} ; ", width(font, gid) * 1000 / em);
    if font.info.vhea.is_some() {
        let vw = font.glyphs[gid].height.map_or(em, |h| h.round() as i32);
        o += &format!("WY {} ; ", vw * 1000 / em);
    }
    o += &format!("N {name} ; B {} {} {} {} ;", (b[0] * 1000.0 / emf).floor() as i32, (b[1] * 1000.0 / emf).floor() as i32, (b[2] * 1000.0 / emf).ceil() as i32, (b[3] * 1000.0 / emf).ceil() as i32);
    // AFM files hold two-letter ligatures only.
    ligs.iter().filter(|l| l.store_in_afm && l.rest.len() == 1).for_each(|l| o += &format!(" L {} {} ;", font.glyphs[l.rest[0]].name, font.glyphs[l.lig].name));
    o + "\n"
}

/// AfmSplineFont: the AFM file for `font` written as `kind`, with `CC`
/// composites from its anchors when `composites` is set.
pub fn afm(font: &Font, kind: AfmKind, composites: bool) -> String {
    let map = EncMap::of(font);
    let ligs = lig_lists(font);
    let ccs = if composites && font.glyphs.iter().any(|g| !g.anchors.is_empty()) { cc_data(font) } else { Vec::new() };
    let em = em(font);
    let emf = em as f64;
    let iscid = kind == AfmKind::Cid;
    let encmax = if kind == AfmKind::Plain { 256 } else { 65536 };
    let mut o = afm_header(font, kind, false, &map);
    let mut cnt = map.map.iter().filter(|m| m.is_some()).count();
    let type0_uni = kind == AfmKind::Type0 && map.is_unicode();
    let anyzapf = type0_uni && (0x2700..map.map.len().min(encmax).min(0x2800)).any(|i| map.map[i].is_some());
    if type0_uni && !anyzapf {
        cnt += ZAPF.len();
    }
    o += &format!("StartCharMetrics {}\n", cnt + ccs.len());
    let plain = |o: &mut String, i: usize, code: i64| {
        if let Some(gid) = map.map[i] {
            *o += &afm_char(font, gid, code, &font.glyphs[gid].name, bounds(font, gid), &ligs[gid]);
        }
    };
    let mut i = 0;
    let n = map.map.len();
    if iscid {
        while i < n {
            if let Some(gid) = map.map[i] {
                o += &afm_char(font, gid, -1, &i.to_string(), bounds(font, gid), &[]);
            }
            i += 1;
        }
    } else if type0_uni {
        while i < n && i < encmax && i < 0x2700 {
            plain(&mut o, i, i as i64);
            i += 1;
        }
        if !anyzapf {
            ZAPF.iter().for_each(|(zi, name, wx, bb)| o += &format!("C {} ; WX {wx} ; N {name} ; B {} {} {} {} ;\n", 0x2700 + zi, bb[0], bb[1], bb[2], bb[3]));
            i = 0x27c0;
        }
        while i < n && i < encmax {
            plain(&mut o, i, i as i64);
            i += 1;
        }
    } else {
        while i < n && i < encmax {
            plain(&mut o, i, i as i64);
            i += 1;
        }
    }
    while i < n {
        plain(&mut o, i, -1);
        i += 1;
    }
    ccs.iter().for_each(|cc| {
        let mut b = bounds(font, cc.base);
        cc.accents.iter().for_each(|(a, dx, dy)| {
            let b1 = bounds(font, *a);
            b = [b[0].min(b1[0] + dx), b[1].min(b1[1] + dy), b[2].max(b1[2] + dx), b[3].max(b1[3] + dy)];
        });
        o += &afm_char(font, cc.base, -2, &cc.name, b, &[]);
    });
    o += "EndCharMetrics\n";
    let lists = [kern_lists(font, &font.kerning), kern_lists(font, &font.vkerning)];
    let counted = |l: &Vec<Vec<(usize, i32)>>| -> usize { l.iter().enumerate().filter(|(g, _)| font.glyphs[*g].name != ".notdef").map(|(_, k)| k.iter().filter(|(g2, off)| *off != 0 && font.glyphs[*g2].name != ".notdef").count()).sum() };
    let (hcnt, vcnt) = (counted(&lists[0]), counted(&lists[1]));
    if hcnt > 0 || vcnt > 0 {
        o += "StartKernData\n";
        for (v, c) in [(false, hcnt), (true, vcnt)] {
            if c == 0 {
                continue;
            }
            o += &format!("StartKernPairs{} {c}\n", if v { "1" } else if vcnt == 0 { "" } else { "0" });
            map.map.iter().flatten().filter(|g| font.glyphs[**g].name != ".notdef").for_each(|&gid| {
                lists[v as usize][gid].iter().filter(|(g2, off)| *off != 0 && font.glyphs[*g2].name != ".notdef").for_each(|(g2, off)| {
                    o += &format!("{} {} {} {}\n", if v { "KPY" } else { "KPX" }, font.glyphs[gid].name, font.glyphs[*g2].name, off * 1000 / em);
                });
            });
            o += "EndKernPairs\n";
        }
        o += "EndKernData\n";
    }
    if composites && font.glyphs.iter().any(|g| !g.anchors.is_empty()) {
        o += &format!("StartComposites {}\n", ccs.len());
        ccs.iter().for_each(|cc| {
            o += &format!("CC {} {}; PCC {} 0 0;", cc.name, cc.accents.len() + 1, font.glyphs[cc.base].name);
            cc.accents.iter().for_each(|(a, dx, dy)| o += &format!(" PCC {} {} {};", font.glyphs[*a].name, g((1000.0 * dx / emf).round()), g((1000.0 * dy / emf).round())));
            o.push('\n');
        });
        o += "EndComposites\n";
    }
    o + "EndFontMetrics\n"
}

/// AmfmSplineFont: the Multiple Master metrics, None for other fonts.
pub fn amfm(font: &Font) -> Option<String> {
    let mm = font.mm.as_ref()?;
    let set = crate::ps_write::MultipleMaster::from_family(&mm.family, &mm.masters).ok()?;
    let map = EncMap::of(font);
    let mut o = afm_header(font, AfmKind::Plain, true, &map);
    let n = mm.masters.len();
    o += &format!("Masters {n}\nAxes {}\n", set.axes.len());
    let weights = mm.weights(&mm.blend);
    o += &format!("WeightVector [{}]\n", weights.iter().map(|w| g(*w as f64)).collect::<Vec<_>>().join(" "));
    o += &format!("BlendDesignPositions [{}]\n", set.positions.iter().map(|p| format!("[{}]", p.iter().map(|v| g(*v as f64)).collect::<Vec<_>>().join(" "))).collect::<Vec<_>>().join(" "));
    o += &format!("BlendDesignMap [{}]\n", set.maps.iter().map(|m| format!("[{}]", m.iter().map(|(d, b)| format!("[{} {}]", g(*d as f64), g(*b as f64))).collect::<String>())).collect::<Vec<_>>().join(" "));
    o += &format!("BlendAxisTypes [{}]\n", set.axes.iter().map(|a| format!("/{a}")).collect::<Vec<_>>().join(" "));
    set.axes.iter().for_each(|a| {
        let abbrev = match a.as_str() {
            "Weight" => "wt",
            "Width" => "wd",
            "OpticalSize" => "op",
            "Slant" => "sl",
            other => other,
        };
        o += &format!("StartAxis\nAxisType {a}\nAxisLabel {abbrev}\nEndAxis\n");
    });
    mm.masters.iter().enumerate().for_each(|(i, m)| {
        o += &format!("StartMaster\nFontName {}\nFullName {}\nFamilyName {}\n", font_name(m), full_name(m), m.info.family);
        if !m.info.version.is_empty() {
            o += &format!("Version {}\n", m.info.version);
        }
        o += &format!("WeightVector [{}]\nEndMaster\n", (0..n).map(|j| ((i == j) as u8).to_string()).collect::<Vec<_>>().join(" "));
    });
    Some(o + "EndMasterFontMetrics\n")
}

// ---------------------------------------------------------------------------
// PFM.
// ---------------------------------------------------------------------------

/// Windows ANSI (code page 1252) to Unicode.
const UNICODE_FROM_WIN: [u16; 256] = {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = i as u16;
        i += 1;
    }
    let high: [u16; 32] = [
        0x20ac, 0x0081, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039, 0x0152, 0x008d, 0x008e, 0x008f, 0x0090, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
        0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x009d, 0x009e, 0x0178,
    ];
    let mut k = 0;
    while k < 32 {
        t[0x80 + k] = high[k];
        k += 1;
    }
    t
};

/// inwin: the glyph at each Windows ANSI code; true when more than 64 of
/// the upper half are there.
fn inwin(font: &Font) -> ([Option<usize>; 256], bool) {
    let mut winmap = [None; 256];
    font.glyphs.iter().enumerate().for_each(|(gid, g)| {
        let Some(u) = g.unicode().map(|c| c as u32).filter(|u| *u <= 0x3000) else { return };
        if let Some(j) = (0..256).rev().find(|&j| UNICODE_FROM_WIN[j] as u32 == u) {
            winmap[j] = Some(gid);
        }
    });
    let cnt = (0x80..0x100).filter(|&i| winmap[i].is_some()).count();
    (winmap, cnt > 64)
}

/// PfmSplineFont: a Windows PostScript font metrics file.
pub fn pfm(font: &Font) -> Vec<u8> {
    let map = EncMap::of(font);
    let em = em(font);
    let cid = font.cid.as_ref().map(|c| c.ordering.to_lowercase()).unwrap_or_default();
    let mut windows_encoding: u8 = if map.is_japanese() || cid.starts_with("japan") {
        128
    } else if map.is_korean() || cid.starts_with("korea") {
        129
    } else if map.is_tradchinese() || cid.starts_with("cns") {
        136
    } else if map.is_simplechinese() || cid.starts_with("gb") {
        134
    } else if map.is_custom() || map.lower() == "symbol" {
        2
    } else {
        0
    };
    let mut winmap = [None; 256];
    if windows_encoding == 0 {
        let (w, ok) = inwin(font);
        winmap = w;
        if !ok {
            windows_encoding = 0xff;
        }
    }
    if windows_encoding != 0 {
        winmap = [None; 256];
        map.back.iter().enumerate().for_each(|(gid, s)| {
            if let Some(s) = s.filter(|s| *s < 256) {
                winmap[s] = Some(gid);
            }
        });
    }
    let revwin = |gid: usize| (0..256).rev().find(|&i| winmap[i] == Some(gid));
    let kerns = kern_lists(font, &font.kerning);
    let (mut caph, mut xh, mut ash, mut dsh, mut cnt, mut first, mut maxwid, mut last, mut wid, mut ymax, mut ymin) = (0i32, 0i32, 0i32, 0i32, 0i32, -1i32, -1i32, 0i32, 0i32, 0i32, 0i32);
    let (mut kerncnt, mut spacepos) = (0usize, 0x20i32);
    for ii in 0..256 {
        let Some(i) = winmap[ii] else { continue };
        let u = font.glyphs[i].unicode();
        if u == Some(' ') {
            spacepos = ii as i32;
        }
        cnt += 1;
        if let Some(c @ ('I' | 'x' | 'H' | 'd' | 'p' | 'l')) = u {
            let b = bounds(font, i);
            if (ymax as f64) < b[3] {
                ymax = b[3] as i32;
            }
            if (ymin as f64) > b[1] {
                ymin = b[1] as i32;
            }
            match c {
                'I' | 'H' => caph = b[3] as i32,
                'x' => xh = b[3] as i32,
                'd' | 'l' => ash = b[3] as i32,
                _ => dsh = b[1] as i32,
            }
        }
        maxwid = maxwid.max(width(font, i));
        if first == -1 {
            first = ii as i32;
        }
        wid += width(font, i);
        last = ii as i32;
        kerncnt += kerns[i].iter().filter(|(g2, _)| revwin(*g2).is_some()).count();
    }
    if spacepos < first {
        first = spacepos;
    }
    if first == -1 {
        first = 0;
    }
    if spacepos > last {
        last = spacepos;
    }
    if cnt != 0 {
        wid /= cnt;
    }
    kerncnt = kerncnt.min(512);
    // SFDefaultOS2Info's PFM family: fixed pitch, sans or script by name,
    // plus 1 for proportional fonts.
    let fname = font_name(font);
    let samewid = one_width(font);
    let lname = fname.to_lowercase();
    let mut family: u8 = if samewid > 0 { 0x30 } else if lname.contains("sans") { 0x20 } else if lname.contains("script") { 0x40 } else { 0x10 };
    if samewid == -1 {
        family |= 1;
    }
    let (upos, uwidth) = underline(font);
    let mut o: Vec<u8> = Vec::new();
    let sh = |o: &mut Vec<u8>, v: i32| o.extend((v as i16).to_le_bytes());
    let int = |o: &mut Vec<u8>, v: i32| o.extend(v.to_le_bytes());
    sh(&mut o, 0x100);
    int(&mut o, -1);
    let c: Vec<u8> = font.info.copyright.bytes().take(60).collect();
    o.extend(&c);
    o.extend(std::iter::repeat_n(b' ', 60 - c.len()));
    sh(&mut o, 0x81);
    sh(&mut o, 10);
    sh(&mut o, 300);
    sh(&mut o, 300);
    sh(&mut o, ymax);
    if caph == 0 {
        caph = ash;
    }
    sh(&mut o, if ymax - ymin >= em { 0 } else { em - (ymax - ymin) });
    sh(&mut o, 196 * em / 1000);
    o.push((mac_style(font) & SF_ITALIC != 0) as u8);
    o.extend([0, 0]);
    sh(&mut o, font.info.weight_class.round() as i32);
    o.push(windows_encoding);
    sh(&mut o, 0);
    sh(&mut o, em);
    o.push(family);
    sh(&mut o, wid);
    sh(&mut o, maxwid);
    if first > 255 {
        first = 0;
        last = 0;
    } else if last > 255 {
        first = 32;
        last = 255;
    }
    o.extend([first as u8, last as u8]);
    if spacepos >= first && spacepos <= last {
        o.extend([(spacepos - first) as u8; 2]);
    } else {
        o.extend([0, 0]);
    }
    sh(&mut o, 0);
    let devname = o.len();
    int(&mut o, -1);
    let facename = o.len();
    int(&mut o, -1);
    int(&mut o, 0);
    int(&mut o, 0);
    sh(&mut o, 0x1e);
    let extmetrics = o.len();
    int(&mut o, -1);
    let exttable = o.len();
    int(&mut o, -1);
    int(&mut o, 0);
    let kernpairs = o.len();
    int(&mut o, if kerncnt == 0 { 0 } else { -1 });
    int(&mut o, 0);
    let driverinfo = o.len();
    int(&mut o, -1);
    int(&mut o, 0);
    let patch = |o: &mut Vec<u8>, at: usize| {
        let pos = o.len() as i32;
        o[at..at + 4].copy_from_slice(&pos.to_le_bytes());
    };
    patch(&mut o, devname);
    o.extend(b"PostScript\0");
    patch(&mut o, facename);
    o.extend(if font.info.family.is_empty() { fname.as_bytes() } else { font.info.family.as_bytes() });
    o.push(0);
    patch(&mut o, extmetrics);
    let uw = uwidth as i32;
    [0x34, 240, 0, em, 3, 1000, em, caph, xh, ash, -dsh, (10.0 * font.info.italic_angle) as i32, -xh, xh / 2, 2 * em / 3, 2 * em / 3, (-upos) as i32, uw, (-upos) as i32, (-upos + 2.0 * uwidth) as i32, uw, uw, ((xh as f64 + uwidth) / 2.0) as i32, uw, kerncnt as i32, 0]
        .into_iter()
        .for_each(|v| sh(&mut o, v));
    patch(&mut o, exttable);
    (first..=last).for_each(|ii| {
        let w = winmap[ii as usize].map_or(0, |i| width(font, i));
        sh(&mut o, w);
    });
    patch(&mut o, driverinfo);
    o.extend(fname.as_bytes());
    o.push(0);
    if kerncnt != 0 {
        patch(&mut o, kernpairs);
        sh(&mut o, kerncnt as i32);
        let mut written = 0;
        for ii in first..last {
            let Some(i) = winmap[ii as usize] else { continue };
            for (g2, off) in &kerns[i] {
                if let Some(r) = revwin(*g2).filter(|_| written < 512) {
                    o.extend([ii as u8, r as u8]);
                    sh(&mut o, *off);
                    written += 1;
                }
            }
        }
    }
    let size = o.len() as i32;
    o[2..6].copy_from_slice(&size.to_le_bytes());
    o
}

// ---------------------------------------------------------------------------
// TFM and OFM.
// ---------------------------------------------------------------------------

/// CoalesceValues: squeezes `values` (maxc+1 entries) into at most `max`
/// distinct ones, zero first, merging the closest neighbours into their
/// average. `index` maps each slot to its value. Returns the count.
fn coalesce(values: &mut [f64], max: usize, index: &mut [usize], maxc: usize) -> usize {
    let mut backindex: Vec<usize> = (0..=maxc).collect();
    values[maxc] = 0.0;
    // Zeroes first, which speeds up the sort.
    let mut eoz = 0;
    for i in 1..maxc {
        if values[i] == 0.0 {
            let l = backindex[i];
            backindex[i] = backindex[eoz];
            values[i] = values[eoz];
            backindex[eoz] = l;
            values[eoz] = 0.0;
            eoz += 1;
        }
    }
    for i in eoz..maxc {
        for j in i + 1..=maxc {
            if values[i] > values[j] {
                backindex.swap(i, j);
                values.swap(i, j);
            }
        }
    }
    (0..=maxc).for_each(|i| index[backindex[i]] = i);
    let mut cnt = vec![0usize; maxc + 1];
    let mut top = maxc + 1;
    let mut i = 0;
    while i < top {
        let mut j = i + 1;
        while j < top && values[i] == values[j] {
            j += 1;
        }
        if j > i + 1 {
            let diff = j - i - 1;
            let mut k = i + 1;
            while k + diff < top {
                values[k] = values[k + diff];
                k += 1;
            }
            index.iter_mut().take(maxc + 1).for_each(|ix| {
                if *ix >= j {
                    *ix -= diff;
                } else if *ix > i {
                    *ix = i;
                }
            });
            top -= diff;
        }
        cnt[i] = j - i;
        i += 1;
    }
    if top <= max {
        if values[0] != 0.0
            && let Some(z) = (0..top).find(|&i| values[i] == 0.0)
        {
            values[z] = values[0];
            values[0] = 0.0;
            index.iter_mut().take(maxc + 1).for_each(|ix| {
                if *ix == 0 {
                    *ix = z;
                } else if *ix == z {
                    *ix = 0;
                }
            });
        }
        return top;
    }
    let mut topvalues: Vec<f64> = values[..top].to_vec();
    let mut totvalues: Vec<f64> = (0..top).map(|i| cnt[i] as f64 * values[i]).collect();
    while top > max {
        let mut off = (topvalues[0] - values[1]).abs();
        let mut offpos = 0;
        for i in 1..top - 1 {
            let test = (topvalues[i] - values[i + 1]).abs();
            if test < off {
                off = test;
                offpos = i;
            }
        }
        topvalues[offpos] = topvalues[offpos + 1];
        cnt[offpos] += cnt[offpos + 1];
        totvalues[offpos] += totvalues[offpos + 1];
        let mut k = offpos + 1;
        while k + 1 < top {
            values[k] = values[k + 1];
            topvalues[k] = topvalues[k + 1];
            cnt[k] = cnt[k + 1];
            totvalues[k] = totvalues[k + 1];
            k += 1;
        }
        index.iter_mut().take(maxc + 1).for_each(|ix| {
            if *ix > offpos {
                *ix -= 1;
            }
        });
        top -= 1;
    }
    values[0] = 0.0;
    (1..top).for_each(|i| values[i] = totvalues[i] / cnt[i] as f64);
    top
}

/// A lig/kern program step (TFM bytes, OFM shorts).
#[derive(Clone, Copy)]
struct LigKern {
    other: u32,
    op: u32,
    remainder: u32,
}

/// _OTfmSplineFont: a TFM (`maxc` 256) or OFM (`maxc` 65536) file.
fn otfm(font: &Font, maxc: usize) -> Vec<u8> {
    let map = EncMap::of(font);
    let emf = em(font) as f64;
    let scale = FIX / emf;
    let ligs = lig_lists(font);
    let kern_l = kern_lists(font, &font.kerning);
    let (tex_kind, params, design) = tex_data(font);
    let attr = format!("{}texheight", crate::ufo::ATTR_PREFIX);
    let dattr = format!("{}texdepth", crate::ufo::ATTR_PREFIX);
    let tex = |gid: usize, k: &str| font.glyphs[gid].lib.get(k).and_then(plist::Value::as_signed_integer).map_or(TEX_UNDEF, |v| v as i32);
    let italic = |gid: usize| font.math.as_ref().and_then(|m| m.italics.get(&font.glyphs[gid].name).copied()).unwrap_or(TEX_UNDEF);
    let at = |i: usize| map.map.get(i).copied().flatten();
    let slot = |gid: usize| map.back[gid].filter(|s| *s < maxc);
    let n = maxc.min(map.map.len());

    let mut header = vec![0u8; 72];
    header[4..8].copy_from_slice(&(if design == 0 { 10 << 20 } else { ((design << 19) + 2) / 5 }).to_be_bytes());
    let encname = match tex_kind {
        2 => "TEX MATH SYMBOLS".to_string(),
        3 => "TEX MATH EXTENSION".to_string(),
        _ if !map.is_custom() => encoding_name(&map),
        _ => format!("{}-Enc", font_name(font)),
    };
    let e = &encname.as_bytes()[..encname.len().min(39)];
    header[8] = e.len() as u8;
    header[9..9 + e.len()].copy_from_slice(e);
    let fam = &font.info.family.as_bytes()[..font.info.family.len().min(19)];
    header[48] = fam.len() as u8;
    header[49..49 + fam.len()].copy_from_slice(fam);
    header[68] = (128..n).all(|i| at(i).is_none()) as u8;
    let style = mac_style(font);
    let mut face = 0u8;
    if style & SF_ITALIC != 0 {
        face = 1;
    }
    let lname = font_name(font).to_lowercase();
    if style & SF_BOLD != 0 {
        face += 2;
    } else if ["ligh", "thin", "maigre", "mager"].iter().any(|k| lname.contains(k)) {
        face += 4;
    }
    if style & SF_CONDENSE != 0 {
        face += 6;
    } else if style & SF_EXTEND != 0 {
        face += 12;
    }
    header[71] = face;
    let pcnt = match tex_kind {
        2 => 22,
        3 => 13,
        _ => 7,
    };

    let (mut widths, mut heights, mut depths, mut italics) = (vec![0.0f64; maxc + 1], vec![0.0f64; maxc + 1], vec![0.0f64; maxc + 1], vec![0.0f64; maxc + 1]);
    let mut tags = vec![0u8; maxc];
    let (mut first, mut last) = (-1i64, -1i64);
    // Text and math fonts use the italic correction and width fields differently.
    let any_itlc = (0..n).any(|i| at(i).is_some_and(|g| italic(g) != TEX_UNDEF));
    let lim = (16 << 20) as f64;
    let mut b = [0.0f64; 4];
    for i in 0..n {
        let Some(gid) = at(i) else { continue };
        let (th, td, ti) = (tex(gid, &attr), tex(gid, &dattr), italic(gid));
        if th == TEX_UNDEF || td == TEX_UNDEF || ti == TEX_UNDEF {
            b = bounds(font, gid);
            heights[i] = b[3] * scale;
            depths[i] = -b[1] * scale;
        }
        if th != TEX_UNDEF {
            heights[i] = th as f64 * scale;
        }
        if td != TEX_UNDEF {
            depths[i] = td as f64 * scale;
        }
        // Depth is never negative, for the way accents are placed.
        if depths[i] < 0.0 {
            depths[i] = 0.0;
        }
        let w = width(font, gid) as f64;
        // TeX takes a zero width for a missing character, so a zero
        // width glyph gets the smallest one there is.
        widths[i] = if w == 0.0 { 1.0 } else if w * scale >= lim { lim - 1.0 } else { w * scale };
        if ti != TEX_UNDEF {
            italics[i] = ti as f64 * scale;
        } else if style & SF_ITALIC != 0 && b[2] > w && !any_itlc {
            // With a 1/16 em of white after it.
            italics[i] = ((b[2] - w) + emf / 16.0) * scale;
        }
        if widths[i] < 0.0 {
            widths[i] = 0.0;
        }
        if first == -1 {
            first = i as i64;
        }
        last = i as i64;
        [&mut widths, &mut heights, &mut depths, &mut italics].into_iter().for_each(|v| v[i] = v[i].min(lim - 1.0));
    }
    let (mut widthindex, mut heightindex, mut depthindex, mut italicindex) = (vec![0usize; maxc + 1], vec![0usize; maxc + 1], vec![0usize; maxc + 1], vec![0usize; maxc + 1]);
    let widcnt = coalesce(&mut widths, maxc, &mut widthindex, maxc);
    let hcnt = coalesce(&mut heights, if maxc <= 256 { 16 } else { 256 }, &mut heightindex, maxc);
    let dcnt = coalesce(&mut depths, if maxc <= 256 { 16 } else { 256 }, &mut depthindex, maxc);
    let icnt = coalesce(&mut italics, if maxc <= 256 { 64 } else { 256 }, &mut italicindex, maxc);
    if last == -1 {
        first = 1;
        last = 0;
    }

    // FindCharlists: each glyph's next larger variant.
    let mut charlistindex = vec![-1i64; maxc + 1];
    let construction = |gid: usize, pick: fn(&crate::tables::Construction) -> bool| -> Option<&crate::tables::Construction> {
        let m = font.math.as_ref()?;
        let name = &font.glyphs[gid].name;
        m.vertical.get(name).filter(|c| pick(c)).or_else(|| m.horizontal.get(name).filter(|c| pick(c)))
    };
    (0..n).for_each(|i| {
        let Some(gid) = at(i) else { return };
        let Some(c) = construction(gid, |c| !c.variants.is_empty()) else { return };
        let mut lastc = i;
        c.variants.iter().for_each(|v| {
            if let Some(s) = font.index_of(v).and_then(slot) {
                charlistindex[lastc] = s as i64;
                lastc = s;
            }
        });
    });
    // FindExtensions: assemblies as bottom, middle, top and repeat.
    let mut extenindex = vec![-1i64; maxc + 1];
    let mut extensions: Vec<[u32; 4]> = Vec::new();
    (0..n).for_each(|i| {
        let Some(gid) = at(i) else { return };
        let Some(c) = construction(gid, |c| !c.assembly.is_empty()) else { return };
        let mut found: [Option<&str>; 4] = [None; 4];
        let mut k = 0;
        let len = c.assembly.len();
        for (j, p) in c.assembly.iter().enumerate() {
            if !p.extender {
                if k >= 3 {
                    k = 4;
                    break;
                } else if k == 1 && j == len - 1 {
                    found[2] = Some(&p.glyph);
                } else {
                    found[k] = Some(&p.glyph);
                    k += 1;
                }
            } else if found[3].is_none() || found[3] == Some(p.glyph.as_str()) {
                found[3] = Some(&p.glyph);
                if k == 0 {
                    k = 1;
                }
            } else {
                k = 4;
                break;
            }
        }
        let mut founds = [0u32; 4];
        (0..4).for_each(|j| {
            if let Some(name) = found[j] {
                match font.index_of(name).and_then(slot) {
                    Some(s) => founds[j] = s as u32,
                    None => k = 4,
                }
            }
        });
        if k != 4 {
            extenindex[i] = extensions.len() as i64;
            extensions.push(founds);
        }
    });
    let ecnt = extensions.len();

    // Each character's lig/kern steps, ligatures before kerns, each in
    // the reverse of the order FontForge links them.
    let mut kerns: Vec<f64> = Vec::new();
    let mut ligkerns: Vec<Vec<LigKern>> = vec![Vec::new(); maxc];
    let mut lkcnt = 0;
    (0..n).for_each(|i| {
        let Some(gid) = at(i) else { return };
        let mut list = Vec::new();
        kern_l[gid].iter().for_each(|(g2, off)| {
            let Some(other) = slot(*g2) else { return };
            let off = *off as f64;
            let k = kerns.iter().rposition(|v| *v == off).unwrap_or_else(|| {
                kerns.push(off);
                kerns.len() - 1
            });
            let (op, remainder) = if maxc == 256 { (128 + (k >> 8), k & 0xff) } else { (128 + (k >> 16), k & 0xffff) };
            list.push(LigKern { other: other as u32, op: op as u32, remainder: remainder as u32 });
        });
        ligs[gid].iter().filter(|l| l.store_in_afm && l.rest.len() == 1).for_each(|l| {
            if let (Some(lig), Some(other)) = (slot(l.lig), slot(l.rest[0])) {
                list.push(LigKern { other: other as u32, op: 0, remainder: lig as u32 });
            }
        });
        list.reverse();
        if !list.is_empty() {
            tags[i] = 1;
            lkcnt += list.len();
        }
        if extenindex[i] != -1 {
            tags[i] = 3;
        } else if charlistindex[i] != -1 {
            tags[i] = 2;
        }
        ligkerns[i] = list;
    });
    let sccnt = ligkerns.iter().filter(|l| !l.is_empty()).count();
    let mut lkindex = vec![0usize; maxc];
    // (skip, other, op, remainder)
    let mut lkarray: Vec<[u32; 4]> = Vec::new();
    if sccnt < 128 {
        // Interleaved: each character's next step at most 127 entries on.
        let mut former: Vec<Option<usize>> = vec![None; maxc];
        let mut pos = vec![0usize; maxc];
        loop {
            let mut any = false;
            for i in 0..maxc {
                if pos[i] >= ligkerns[i].len() {
                    continue;
                }
                let lk = ligkerns[i][pos[i]];
                pos[i] += 1;
                let here = lkarray.len();
                match former[i] {
                    None => lkindex[i] = here,
                    Some(f) => lkarray[f][0] |= (here - f - 1) as u32,
                }
                former[i] = Some(here);
                lkarray.push([if pos[i] == ligkerns[i].len() { 128 } else { 0 }, lk.other, lk.op, lk.remainder]);
                any = true;
            }
            if !any {
                break;
            }
        }
    } else {
        // A long pointer per character into the program after them.
        let mut tail: Vec<[u32; 4]> = Vec::new();
        for i in 0..maxc {
            if ligkerns[i].is_empty() {
                continue;
            }
            lkindex[i] = lkarray.len();
            let at = sccnt + tail.len();
            lkarray.push(if maxc == 256 { [129, 0, (at >> 8) as u32, (at & 0xff) as u32] } else { [129, 0, (at >> 16) as u32, (at & 0xffff) as u32] });
            let len = ligkerns[i].len();
            ligkerns[i].iter().enumerate().for_each(|(k, lk)| tail.push([if k + 1 == len { 128 } else { 0 }, lk.other, lk.op, lk.remainder]));
        }
        lkarray.extend(tail);
    }
    let lkcnt = lkarray.len();
    let kcnt = kerns.len();

    let mut o: Vec<u8> = Vec::new();
    let sh = |o: &mut Vec<u8>, v: usize| o.extend((v as u16).to_be_bytes());
    let long = |o: &mut Vec<u8>, v: i64| o.extend((v as i32).to_be_bytes());
    let glyphs = (last - first + 1) as usize;
    if maxc == 256 {
        let lf = 6 + 18 + glyphs + widcnt + hcnt + dcnt + icnt + lkcnt + kcnt + ecnt + pcnt;
        [lf, 18, first as usize, last as usize, widcnt, hcnt, dcnt, icnt, lkcnt, kcnt, ecnt, pcnt].into_iter().for_each(|v| sh(&mut o, v));
    } else {
        // Level 0, and font direction 0 (top left) as every OFM has it.
        long(&mut o, 0);
        let lf = 14 + 18 + 2 * glyphs + widcnt + hcnt + dcnt + icnt + 2 * lkcnt + kcnt + 2 * ecnt + pcnt;
        [lf, 18, first as usize, last as usize, widcnt, hcnt, dcnt, icnt, lkcnt, kcnt, ecnt, pcnt, 0].into_iter().for_each(|v| long(&mut o, v as i64));
    }
    o.extend(&header);
    if first <= last {
        for i in first as usize..=last as usize {
            if at(i).is_none() {
                long(&mut o, 0);
                if maxc > 256 {
                    long(&mut o, 0);
                }
                continue;
            }
            let rem = match tags[i] {
                0 => 0,
                1 => lkindex[i],
                2 => charlistindex[i] as usize,
                _ => extenindex[i] as usize,
            };
            if maxc == 256 {
                o.extend([widthindex[i] as u8, ((heightindex[i] << 4) | depthindex[i]) as u8, ((italicindex[i] << 2) | tags[i] as usize) as u8, rem as u8]);
            } else {
                sh(&mut o, widthindex[i]);
                o.extend([heightindex[i] as u8, depthindex[i] as u8, italicindex[i] as u8, tags[i]]);
                sh(&mut o, rem);
            }
        }
    }
    [(&widths, widcnt), (&heights, hcnt), (&depths, dcnt), (&italics, icnt)].into_iter().for_each(|(v, c)| v[..c].iter().for_each(|x| long(&mut o, *x as i64)));
    lkarray.iter().for_each(|e| {
        if maxc == 256 {
            o.extend([e[0] as u8, e[1] as u8, e[2] as u8, e[3] as u8]);
        } else {
            e.iter().for_each(|v| sh(&mut o, *v as usize));
        }
    });
    kerns.iter().for_each(|k| long(&mut o, (k * FIX / emf) as i64));
    extensions.iter().for_each(|e| {
        if maxc == 256 {
            o.extend(e.map(|v| v as u8));
        } else {
            e.iter().for_each(|v| sh(&mut o, *v as usize));
        }
    });
    params[..pcnt].iter().for_each(|p| long(&mut o, *p as i64));
    o
}

/// TfmSplineFont: a TeX font metrics file.
pub fn tfm(font: &Font) -> Vec<u8> {
    otfm(font, 256)
}

/// OfmSplineFont: an Omega font metrics file.
pub fn ofm(font: &Font) -> Vec<u8> {
    otfm(font, 65536)
}

/// The `.enc` encoding vector WriteTfmFile writes beside a TFM.
pub fn tfm_encoding(font: &Font) -> String {
    let map = EncMap::of(font);
    let mut o = if map.is_custom() { format!("/{}-Enc [\n", font_name(font)) } else { format!("/{} [\n", encoding_name(&map)) };
    let n = map.map.len().min(256);
    (0..n).for_each(|i| {
        o += &format!(" /{}", map.map[i].map_or(".notdef", |g| font.glyphs[g].name.as_str()));
        if i & 0xf == 0 {
            o += &format!("\t\t% 0x{i:02x}");
        }
        o.push('\n');
    });
    // FontForge tests a different mask for the padding.
    (n..256).for_each(|i| {
        o += " /.notdef";
        if i & 0xf0 == 0 {
            o += &format!("\t\t% 0x{i:02x}");
        }
        o.push('\n');
    });
    o + "] def\n"
}

/// The `.cfg` file WriteOfmFile writes beside an OFM. FontForge prints
/// CODINGSCHEME through an inverted test, `(null)` for a named encoding.
pub fn ofm_cfg(font: &Font) -> String {
    let map = EncMap::of(font);
    let (_, params, _) = tex_data(font);
    let mut o = format!("VTITLE {}\nFAMILY {}\nCODINGSCHEME {}\nEPSILON 0.090\n", font_name(font), font.info.family, if map.is_custom() { "(null)" } else { "FONT-SPECIFIC" });
    ["SLANT", "SPACE", "STRETCH", "SHRINK", "XHEIGHT", "QUAD", "EXTRASPACE"].iter().enumerate().for_each(|(i, n)| o += &format!("{n} {}\n", g(params[i] as f64 / FIX)));
    (0..map.map.len().min(65536)).for_each(|i| {
        if let Some(gid) = map.map[i] {
            o += &format!("{i:04X} N {}\n", font.glyphs[gid].name);
        }
    });
    o
}

/// DumpGlyphToNameMap: the `.g2n` file, one line per glyph id of the
/// generated font `output`, Unicode values from the source `font`.
pub fn glyph_map(font: &Font, output: &Font) -> String {
    output
        .glyphs
        .iter()
        .enumerate()
        .map(|(gid, g)| {
            let uni = font.glyph(&g.name).map_or(g.unicode(), |s| s.unicode());
            format!("GLYPHID {gid}\tPSNAME {}{}\n", g.name, uni.map_or(String::new(), |u| format!("\tUNICODE {:04X}", u as u32)))
        })
        .collect()
}

/// The metrics files `flags` ask for, beside the font generated at `path`
/// (its name with the extension replaced), in _DoSave's order: TFM (and
/// `.enc`), OFM (and `.cfg`), AFM (with the masters' AFMs and the AMFM
/// for a Multiple Master font), PFM, then the glyph map.
pub fn write_beside(font: &Font, path: &Path, flags: &MetricsFlags) -> Result<(), String> {
    let ext = path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    let mm = font.mm.as_ref().filter(|_| ext == "pfa" || ext == "pfb");
    // _DoSave saves a Multiple Master font's first master as the font.
    let first = mm.and_then(|m| m.masters.first()).unwrap_or(font);
    let kind = AfmKind::of(path, font);
    let write = |p: PathBuf, data: &[u8]| std::fs::write(&p, data).map_err(|e| format!("{}: {e}", p.display()));
    if flags.tfm {
        write(path.with_extension("tfm"), &tfm(first))?;
        write(path.with_extension("enc"), tfm_encoding(first).as_bytes())?;
    }
    if flags.ofm {
        write(path.with_extension("ofm"), &ofm(first))?;
        write(path.with_extension("cfg"), ofm_cfg(first).as_bytes())?;
    }
    if flags.afm {
        write(path.with_extension("afm"), afm(font, kind, flags.composites_in_afm).as_bytes())?;
        if let Some(mm) = mm {
            let dir = path.parent().unwrap_or(Path::new(""));
            mm.masters.iter().try_for_each(|m| write(dir.join(format!("{}.afm", font_name(m))), afm(m, AfmKind::Plain, flags.composites_in_afm).as_bytes()))?;
            if let Some(a) = amfm(font) {
                write(path.with_extension("amfm"), a.as_bytes())?;
            }
        }
    }
    if flags.pfm && kind != AfmKind::Cid {
        write(path.with_extension("pfm"), &pfm(first))?;
    }
    if flags.glyph_map && ["ttf", "otf", "otb"].contains(&ext.as_str()) {
        let out = crate::open(path).map_err(|e| e.to_string())?;
        write(path.with_extension("g2n"), glyph_map(font, &out).as_bytes())?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reading kerning back.
// ---------------------------------------------------------------------------

/// SFGetChar by name, falling back to the character the name stands for.
fn get_char(font: &Font, name: &str) -> Option<usize> {
    font.index_of(name).or_else(|| crate::agl::unicode(name).and_then(|c| font.index_of_char(c)))
}

/// KPInsert: sets a glyph pair, adding it only when the offset is not 0.
fn kp_insert(font: &mut Font, a: usize, b: usize, off: i32, vertical: bool) {
    let (l, r) = (font.glyphs[a].name.clone(), font.glyphs[b].name.clone());
    let k = if vertical { &mut font.vkerning } else { &mut font.kerning };
    if k.get(&l, &r).is_some() || off != 0 {
        k.set(&l, &r, Some(off as f64));
    }
}

/// LigatureNew and the AFM `L` reader: `lig` made of `a b`, in the
/// font's first `liga` lookup (made, stored in AFMs, when there is none).
fn ligature_new(font: &mut Font, lig: usize, a: usize, b: usize) -> bool {
    let parts = vec![font.glyphs[a].name.clone(), font.glyphs[b].name.clone()];
    let glyph = font.glyphs[lig].name.clone();
    let exists = font.lookups.iter().filter(|l| l.kind == "gsub_ligature").flat_map(|l| &l.subtables).flat_map(|s| &s.rules).any(|r| matches!(r, crate::lookups::Rule::Ligature { glyph: g, parts: p } if *g == glyph && *p == parts));
    if exists {
        return false;
    }
    let li = match font.lookups.iter().position(|l| l.kind == "gsub_ligature" && l.features.iter().any(|f| f.0 == "liga")) {
        Some(li) => li,
        None => {
            let name = format!("'liga' Standard Ligatures lookup {}", font.lookups.len());
            font.lookups.push(crate::lookups::Lookup {
                name: name.clone(),
                kind: "gsub_ligature".into(),
                features: vec![("liga".into(), vec![("DFLT".into(), vec!["dflt".into()]), ("latn".into(), vec!["dflt".into()])])],
                subtables: vec![crate::lookups::Subtable { name: format!("{name} subtable"), ..Default::default() }],
                ..Default::default()
            });
            font.lookups.len() - 1
        }
    };
    let l = &mut font.lookups[li];
    l.store_in_afm = true;
    if l.subtables.is_empty() {
        l.subtables.push(crate::lookups::Subtable { name: format!("{} subtable", l.name), ..Default::default() });
    }
    l.subtables[0].rules.push(crate::lookups::Rule::Ligature { glyph, parts });
    true
}

/// LoadKerningDataFromAfm: `KPX`/`KPY` pairs (scaled from 1000 units)
/// and `L` ligatures. False when the file cannot be read.
pub fn load_afm(font: &mut Font, path: &Path) -> bool {
    let Ok(data) = std::fs::read(path) else { return false };
    let text = String::from_utf8_lossy(&data);
    let scale = em(font) as f64 / 1000.0;
    let mut ligs = false;
    text.split(['\r', '\n']).for_each(|line| {
        if let Some(rest) = line.strip_prefix("KPX").or_else(|| line.strip_prefix("KPY")) {
            let vertical = line.starts_with("KPY");
            let mut t = rest.split_whitespace();
            let (a, b) = (t.next().and_then(|n| get_char(font, n)), t.next().and_then(|n| get_char(font, n)));
            let off: i64 = t.next().map_or(0, |v| v.trim_start_matches('+').chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect::<String>().parse().unwrap_or(0));
            if let (Some(a), Some(b)) = (a, b) {
                kp_insert(font, a, b, (off as f64 * scale).round() as i32, vertical);
            }
        } else if line.starts_with('C') && line[1..].starts_with(char::is_whitespace) {
            let mut sc2 = None;
            let mut name = String::new();
            line.split(';').skip(1).for_each(|field| {
                let t: Vec<&str> = field.split_whitespace().collect();
                match t.as_slice() {
                    ["N", n, ..] => {
                        name = n.chars().take(40).collect();
                        sc2 = get_char(font, &name);
                    }
                    ["L", second, lig, ..] if sc2.is_some() => {
                        if let (Some(l), Some(a), Some(b)) = (get_char(font, lig), get_char(font, &name), get_char(font, second)) {
                            ligs |= ligature_new(font, l, a, b);
                        }
                    }
                    _ => {}
                }
            });
        }
    });
    if ligs {
        crate::lookups::sync(font);
    }
    true
}

/// LoadKerningDataFromAmfm: the base AFM beside the file, then each
/// master's AFM, named after the FontName of its StartMaster block.
pub fn load_amfm(font: &mut Font, path: &Path) -> bool {
    if font.mm.is_none() {
        return false;
    }
    let name = path.to_string_lossy().to_string();
    if let Some(p) = name.to_lowercase().rfind(".amfm") {
        let upper = name[p + 1..].starts_with(|c: char| c.is_ascii_uppercase());
        load_afm(font, Path::new(&format!("{}{}", &name[..p], if upper { ".AFM" } else { ".afm" })));
    }
    let Ok(data) = std::fs::read(path) else { return false };
    let text = String::from_utf8_lossy(&data);
    // The header line itself holds "StartMaster", as FontForge finds it.
    let lines = text.lines().skip_while(|l| !l.to_lowercase().contains("startmaster")).skip(1);
    let (mut index, mut lastname): (Option<usize>, String) = (None, String::new());
    for line in lines {
        if line.to_lowercase().contains("endmaster") {
            let mm = font.mm.as_mut().unwrap();
            if let Some(m) = index.filter(|i| !lastname.is_empty() && *i < mm.masters.len()).map(|i| &mut mm.masters[i]) {
                // CheckMMAfmFile: the master takes the name and its AFM.
                m.info.postscript_name = lastname.clone();
                let afm = path.with_file_name(format!("{lastname}.afm"));
                if !load_afm(m, &afm) {
                    load_afm(m, &path.with_file_name(format!("{lastname}.AFM")));
                }
            }
            index = None;
            lastname.clear();
        } else if let Some(n) = line.strip_prefix("FontName ") {
            lastname = n.split_whitespace().next().unwrap_or("").chars().take(256).collect();
        } else if let Some(p) = line.find("WeightVector") {
            let rest = line[p + 12..].trim_start_matches([' ', '[']);
            let mut i = 0;
            for c in rest.chars().take_while(|c| *c != ']') {
                if c == '0' {
                    i += 1;
                } else if c == '1' {
                    index = Some(i);
                    break;
                }
            }
        }
    }
    true
}

/// CheckAfmOfPostScript: the `.afm` (or `.amfm` for a Multiple Master)
/// beside a PostScript font, in either case.
pub fn check_afm_of_postscript(font: &mut Font, psname: &Path) -> bool {
    let s = psname.to_string_lossy().to_string();
    let base = s.rfind('.').map_or(s.as_str(), |p| &s[..p]).to_string();
    let wasuc = s.rfind('.').is_some_and(|p| s[p + 1..].starts_with(|c: char| c.is_ascii_uppercase()));
    let (a, b) = if font.mm.is_some() { (".AMFM", ".amfm") } else { (".AFM", ".afm") };
    let (first, second) = if wasuc { (a, b) } else { (b, a) };
    let load = |f: &mut Font, p: &str| if f.mm.is_some() { load_amfm(f, Path::new(p)) } else { load_afm(f, Path::new(p)) };
    load(font, &format!("{base}{first}")) || load(font, &format!("{base}{second}"))
}

/// The parts of a TFM or OFM file the reader uses.
struct TfmData<'a> {
    first: usize,
    last: usize,
    ofm: bool,
    ligkern: &'a [u8],
    kern: &'a [u8],
    ext: &'a [u8],
    italic: &'a [u8],
    depth: &'a [u8],
    height: &'a [u8],
}

fn be(b: &[u8], at: usize, n: usize) -> u32 {
    (0..n).fold(0u32, |a, k| a << 8 | *b.get(at + k).unwrap_or(&0) as u32)
}

impl TfmData<'_> {
    /// Byte (TFM) or short (OFM) `off` of lig/kern step `index`.
    fn lk(&self, index: usize, off: usize) -> usize {
        if self.ofm { be(self.ligkern, 8 * index + 2 * off, 2) as usize } else { be(self.ligkern, 4 * index + off, 1) as usize }
    }
    fn in_range(&self, enc: usize) -> bool {
        enc >= self.first && enc <= self.last
    }
}

/// tfmDoLigKern / ofmDoLigKern: one character's lig/kern program. The
/// kern word is read as the signed fix_word it is (FontForge multiplies
/// it unsigned, so its negative kerns wrap), and kern indices are checked
/// against the table in words for OFM too.
fn tfm_lig_kern(font: &mut Font, map: &EncMap, t: &TfmData, enc: usize, mut lk: usize, ligs: &mut bool) {
    let gid = |e: usize| map.map.get(e).copied().flatten();
    let Some(sc1) = gid(enc) else { return };
    let size = t.ligkern.len() / if t.ofm { 8 } else { 4 };
    let big = if t.ofm { 65536 } else { 256 };
    if !t.in_range(enc) || lk >= size {
        return;
    }
    if t.lk(lk, 0) > 128 {
        lk = big * t.lk(lk, 2) + t.lk(lk, 3);
    }
    let em = em(font) as f64;
    loop {
        if lk >= size {
            return;
        }
        let enc2 = t.lk(lk, 1);
        if let Some(sc2) = gid(enc2).filter(|_| t.in_range(enc2)) {
            if t.lk(lk, 2) >= 128 {
                let k = ((t.lk(lk, 2) - 128) * big + t.lk(lk, 3)) * 4;
                if k + 4 > t.kern.len() {
                    return;
                }
                let off = em * be(t.kern, k, 4) as i32 as f64 / FIX;
                kp_insert(font, sc1, sc2, off.round() as i32, false);
            } else if t.lk(lk, 2) == 0 {
                let e3 = t.lk(lk, 3);
                if let Some(sc3) = gid(e3).filter(|_| t.in_range(e3)) {
                    *ligs |= ligature_new(font, sc3, sc1, sc2);
                }
            }
        }
        if t.lk(lk, 0) >= 128 {
            break;
        }
        lk += t.lk(lk, 0) + 1;
    }
}

/// LoadKerningDataFromTfm and LoadKerningDataFromOfm: kerning and
/// ligatures from the lig/kern program, char lists and extensible recipes
/// as MATH vertical variants and assemblies, TeX heights, depths and
/// italic corrections, the design size and the TeX parameters.
fn load_tfm_data(font: &mut Font, data: &[u8], ofm: bool) -> bool {
    let w = if ofm { 4 } else { 2 };
    let hd = |i: usize| be(data, if ofm { 4 + 4 * i } else { 2 * i }, w) as usize;
    let (lf, lh, first, last, nw, nh, nd, ni, nl, nk, ne, np) = (hd(0), hd(1), hd(2), hd(3), hd(4), hd(5), hd(6), hd(7), hd(8), hd(9), hd(10), hd(11));
    if first > last + 1 || last >= if ofm { 65536 } else { 256 } {
        return false;
    }
    if ofm {
        let level = be(data, 0, 4);
        if lf != 14 + lh + 2 * (last + 1 - first) + nw + nh + nd + ni + 2 * nl + nk + 2 * ne + np || level != 0 {
            // FontForge reads level 0 OFM files only.
            return false;
        }
    }
    let toc = if ofm { 14 } else { 6 };
    let ci = if ofm { 2 } else { 1 };
    let words = |at: usize, n: usize| -> &[u8] { data.get(4 * at..4 * (at + n)).unwrap_or(&[]) };
    let tables = toc + lh + ci * (last + 1 - first);
    let (widtab_at, ht_at) = (tables, tables + nw);
    let (dp_at, ic_at) = (ht_at + nh, ht_at + nh + nd);
    let lk_at = ic_at + ni;
    let k_at = lk_at + ci * nl;
    let e_at = k_at + nk;
    let p_at = e_at + ci * ne;
    let _ = widtab_at;
    let t = TfmData { first, last, ofm, ligkern: words(lk_at, ci * nl), kern: words(k_at, nk), ext: words(e_at, ci * ne), italic: words(ic_at, ni), depth: words(dp_at, nd), height: words(ht_at, nh) };
    let em = em(font) as f64;
    let scale = em / FIX;
    let attr = |k: &str| format!("{}{k}", crate::ufo::ATTR_PREFIX);
    // TeX stores the design size << 20, FontForge keeps decipoints.
    let design = (5 * be(data, 4 * (toc + 1), 4) as i32 as i64 + (1 << 18)) >> 19;
    font.extra.lib.insert(attr("design_size"), plist::Value::Real(design as f64 / 10.0));
    let params: Vec<i32> = (0..np.min(22)).map(|i| be(data, 4 * (p_at + i), 4) as i32).collect();
    let old = font.extra.lib.get(&attr("texparameters")).and_then(plist::Value::as_array).and_then(|a| a.first()).and_then(plist::Value::as_string).unwrap_or("unset").to_string();
    let kind = match np {
        22 => "mathsym".to_string(),
        13 => "mathext".to_string(),
        n if n >= 7 => "text".to_string(),
        _ => old,
    };
    let mut vals = vec![plist::Value::String(kind)];
    vals.extend((0..22).map(|i| plist::Value::Real((params.get(i).copied().unwrap_or(0) as f64 * em / FIX).round())));
    font.extra.lib.insert(attr("texparameters"), plist::Value::Array(vals));

    let map = EncMap::of(font);
    let gid = |e: usize| map.map.get(e).copied().flatten();
    let word = |tab: &[u8], i: usize| be(tab, 4 * i, 4) as i32 as f64;
    let mut charlist = vec![-1i64; last + 1];
    let mut ligs = false;
    let had_math = font.math.is_some();
    let mut math = font.math.take().unwrap_or_default();
    for i in first..=last {
        let at = 4 * (toc + lh) + ci * 4 * (i - first);
        let (height, depth, ictag, tag, left) = if ofm {
            let tag = data.get(at + 5).map_or(0, |b| b & 3);
            (be(data, at + 2, 1) as usize, be(data, at + 3, 1) as usize, be(data, at + 4, 1) as usize, tag, be(data, at + 6, 2) as usize)
        } else {
            let hd = be(data, at + 1, 1) as usize;
            let ic = be(data, at + 2, 1) as usize;
            (hd >> 4, hd & 0xf, ic >> 2, (ic & 3) as u8, be(data, at + 3, 1) as usize)
        };
        match tag {
            1 => tfm_lig_kern(font, &map, &t, i, left, &mut ligs),
            2 => charlist[i] = left as i64,
            3 => {
                // tfmDoExten / ofmDoExten: bottom, extender, middle,
                // extender, top. FontForge's OFM reader steps 4 bytes per
                // 8-byte recipe and puts the middle where the top goes;
                // here recipes are read whole and in place.
                if let Some(g) = gid(i).filter(|_| left < ne) {
                    let bits: Vec<Option<usize>> = (0..4).map(|j| if ofm { be(t.ext, 8 * left + 2 * j, 2) } else { be(t.ext, 4 * left + j, 1) } as usize).map(|k| if k == 0 { None } else { gid(k) }).collect();
                    let mut bats = Vec::new();
                    bats.extend(bits[0].map(|b| (b, false)));
                    bats.extend(bits[3].map(|b| (b, true)));
                    if let Some(b1) = bits[1] {
                        bats.push((b1, false));
                        bats.extend(bits[3].map(|b| (b, true)));
                    }
                    bats.extend(bits[2].map(|b| (b, false)));
                    let parts = bats
                        .iter()
                        .map(|&(b, ext)| {
                            let len = bounds(font, b)[3];
                            crate::tables::Part { glyph: font.glyphs[b].name.clone(), extender: ext && Some(b) == bits[3], start: (len / 4.0) as i32, end: (len / 4.0) as i32 }
                        })
                        .collect();
                    math.vertical.entry(font.glyphs[g].name.clone()).or_default().assembly = parts;
                }
            }
            _ => {}
        }
        // Heights, depths and italic corrections are fractions of the design size.
        if let Some(g) = gid(i) {
            let name = font.glyphs[g].name.clone();
            if height < nh {
                font.glyphs[g].lib.insert(attr("texheight"), plist::Value::Integer(((word(t.height, height) * scale) as i64).into()));
            }
            if depth < nd {
                font.glyphs[g].lib.insert(attr("texdepth"), plist::Value::Integer(((word(t.depth, depth) * scale) as i64).into()));
            }
            if ictag != 0 && ictag < ni {
                math.italics.insert(name, (word(t.italic, ictag) * scale) as i32);
            }
        }
    }
    // tfmDoCharList: a chain of larger variants on its first glyph.
    for i in first..=last {
        if charlist[i] == -1 || gid(i).is_none() {
            continue;
        }
        let mut used = Vec::new();
        let mut c = i as i64;
        while c != -1 {
            let ci = c as usize;
            if let Some(g) = gid(ci).filter(|_| t.in_range(ci)) {
                used.push(g);
            }
            c = charlist.get(ci).copied().unwrap_or(-1);
            if ci < charlist.len() {
                charlist[ci] = -1;
            }
        }
        if used.len() > 1 {
            math.vertical.entry(font.glyphs[used[0]].name.clone()).or_default().variants = used[1..].iter().map(|g| font.glyphs[*g].name.clone()).collect();
        }
    }
    if had_math || math != crate::tables::MathInfo::default() {
        font.math = Some(math);
    }
    if ligs {
        crate::lookups::sync(font);
    }
    true
}

/// LoadKerningDataFromTfm.
pub fn load_tfm(font: &mut Font, path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|d| load_tfm_data(font, &d, false))
}

/// LoadKerningDataFromOfm.
pub fn load_ofm(font: &mut Font, path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|d| load_tfm_data(font, &d, true))
}

/// LoadKerningDataFromPfm: the kerning pairs of a Windows ANSI PFM. Like
/// FontForge, a PFM with another character set gives no pairs.
pub fn load_pfm(font: &mut Font, path: &Path) -> bool {
    let Ok(d) = std::fs::read(path) else { return false };
    let s = |at: usize| d.get(at..at + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let l = |at: usize| d.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    if s(0) != 0x100 {
        return false;
    }
    let encoding = d.get(85).copied().unwrap_or(0);
    let widthbytes = s(99);
    let ext = 117 + widthbytes;
    let kernoff = if s(ext) < 0x12 { 0 } else { l(ext + 14) };
    if kernoff == 0 || ext + 2 > d.len() {
        return true;
    }
    let winmap = if encoding == 0 { inwin(font).0 } else { [None; 256] };
    let kerncnt = s(kernoff);
    (0..kerncnt).for_each(|i| {
        let at = kernoff + 2 + 4 * i;
        if at + 4 > d.len() {
            return;
        }
        let off = s(at + 2) as u16 as i16 as i32;
        if let (Some(a), Some(b)) = (winmap[d[at] as usize], winmap[d[at + 1] as usize]) {
            kp_insert(font, a, b, off, false);
        }
    });
    true
}

/// LoadKerningDataFromMacFOND: the FOND kerning of a Mac resource file,
/// matched to this font's glyphs by character.
pub fn load_mac_fond(font: &mut Font, path: &Path) -> bool {
    let Ok(other) = crate::mac::load(path) else { return false };
    let pairs: Vec<(char, char, f64)> = other.kerning.pairs().iter().filter_map(|((l, r), v)| Some((other.glyph(l)?.unicode()?, other.glyph(r)?.unicode()?, *v))).collect();
    let scale = font.info.units_per_em / other.info.units_per_em.max(1.0);
    pairs.into_iter().for_each(|(l, r, v)| {
        if let (Some(a), Some(b)) = (font.index_of_char(l), font.index_of_char(r)) {
            kp_insert(font, a, b, (v * scale).round() as i32, false);
        }
    });
    true
}

#[derive(Debug, PartialEq)]
enum MetricsFormat {
    None,
    Afm,
    Amfm,
    Tfm,
    Ofm,
    Pfm,
    Feat,
}

/// MetricsFormatType: what a metrics file is, from its first bytes, else
/// its name.
fn metrics_format(path: &Path) -> MetricsFormat {
    let Ok(d) = std::fs::read(path) else { return MetricsFormat::None };
    let size = d.len();
    let b = &d[..d.len().min(199)];
    let text = String::from_utf8_lossy(b);
    if text.contains("StartFontMetrics") {
        return MetricsFormat::Afm;
    }
    // FontForge once wrote "StarMasterFontMetrics" by mistake.
    if text.contains("StartMasterFontMetrics") || text.contains("StarMasterFontMetrics") {
        return MetricsFormat::Amfm;
    }
    let s = |i: usize| be(b, 2 * i, 2) as usize;
    if b.len() >= 48 && size == 4 * s(0) && s(0) == 6 + s(1) + (s(3) + 1).wrapping_sub(s(2)) + (4..12).map(s).sum::<usize>() {
        return MetricsFormat::Tfm;
    }
    let w = |at: usize| be(b, at, 4) as usize;
    if b.len() >= 52 && size == 4 * w(4) && w(0) == 0 && w(4) == 14 + w(8) + 2 * (w(16) + 1).wrapping_sub(w(12)) + w(20) + w(24) + w(28) + w(32) + 2 * w(36) + w(40) + 2 * w(44) + w(48) {
        return MetricsFormat::Ofm;
    }
    if b.len() >= 6 && b[0] == 0 && b[1] == 1 && u32::from_le_bytes([b[2], b[3], b[4], b[5]]) as usize == size {
        return MetricsFormat::Pfm;
    }
    let name = path.to_string_lossy().to_lowercase();
    [(".afm", MetricsFormat::Afm), (".amfm", MetricsFormat::Amfm), (".tfm", MetricsFormat::Tfm), (".ofm", MetricsFormat::Ofm), (".pfm", MetricsFormat::Pfm), (".fea", MetricsFormat::Feat)]
        .into_iter()
        .find(|(e, _)| name.contains(e))
        .map_or(MetricsFormat::None, |(_, f)| f)
}

/// LoadKerningDataFromMetricsFile, behind MergeKern: kerning (and what
/// else the format holds) from an AFM, AMFM, TFM, OFM, PFM or feature
/// file, else from a Mac resource file's FOND.
pub fn merge_kern(font: &mut Font, path: &Path) -> bool {
    match metrics_format(path) {
        MetricsFormat::Afm => load_afm(font, path),
        MetricsFormat::Amfm => load_amfm(font, path),
        MetricsFormat::Tfm => load_tfm(font, path),
        MetricsFormat::Ofm => load_ofm(font, path),
        MetricsFormat::Pfm => load_pfm(font, path),
        MetricsFormat::Feat => match std::fs::read_to_string(path) {
            Ok(fea) => {
                font.features += "\n";
                font.features += &fea;
                true
            }
            Err(_) => false,
        },
        MetricsFormat::None => load_mac_fond(font, path),
    }
}

/// Zapf Dingbats from Adobe's AFM (zapfnomen.c), slotted at U+2700 plus
/// the index: (index, name, width, bounds), the ones `zapfexists` marks.
const ZAPF: [(u16, &str, i16, [i16; 4]); 160] = [
    (1, "a1", 974, [35, 72, 939, 621]), (2, "a2", 961, [35, 81, 927, 611]), (3, "a202", 974, [35, 72, 939, 621]), (4, "a3", 980, [35, 0, 945, 692]),
    (6, "a5", 789, [35, -14, 755, 705]), (7, "a119", 790, [35, -14, 755, 705]), (8, "a118", 791, [35, -13, 761, 705]), (9, "a117", 690, [35, 138, 655, 553]),
    (12, "a13", 549, [29, -11, 516, 705]), (13, "a14", 855, [34, 59, 820, 632]), (14, "a15", 911, [35, 50, 876, 642]), (15, "a16", 933, [35, 139, 899, 550]),
    (16, "a105", 911, [35, 50, 876, 642]), (17, "a17", 945, [35, 139, 909, 553]), (18, "a18", 974, [35, 104, 938, 587]), (19, "a19", 755, [34, -13, 721, 705]),
    (20, "a20", 846, [36, -14, 811, 705]), (21, "a21", 762, [35, 0, 727, 692]), (22, "a22", 761, [35, 0, 727, 692]), (23, "a23", 571, [-1, -68, 571, 661]),
    (24, "a24", 677, [36, -13, 642, 705]), (25, "a25", 763, [35, 0, 728, 692]), (26, "a26", 760, [35, 0, 726, 692]), (27, "a27", 759, [35, 0, 725, 692]),
    (28, "a28", 754, [35, 0, 720, 692]), (29, "a6", 494, [35, 0, 460, 692]), (30, "a7", 552, [35, 0, 517, 692]), (31, "a8", 537, [35, 0, 503, 692]),
    (32, "a9", 577, [35, 96, 542, 596]), (33, "a10", 692, [35, -14, 657, 705]), (34, "a29", 786, [35, -14, 751, 705]), (35, "a30", 788, [35, -14, 752, 705]),
    (36, "a31", 788, [35, -14, 753, 705]), (37, "a32", 790, [35, -14, 756, 705]), (38, "a33", 793, [35, -13, 759, 705]), (39, "a34", 794, [35, -13, 759, 705]),
    (41, "a36", 823, [35, -14, 787, 705]), (42, "a37", 789, [35, -14, 754, 705]), (43, "a38", 841, [35, -14, 807, 705]), (44, "a39", 823, [35, -14, 789, 705]),
    (45, "a40", 833, [35, -14, 798, 705]), (46, "a41", 816, [35, -13, 782, 705]), (47, "a42", 831, [35, -14, 796, 705]), (48, "a43", 923, [35, -14, 888, 705]),
    (49, "a44", 744, [35, 0, 710, 692]), (50, "a45", 723, [35, 0, 688, 692]), (51, "a46", 749, [35, 0, 714, 692]), (52, "a47", 790, [34, -14, 756, 705]),
    (53, "a48", 792, [35, -14, 758, 705]), (54, "a49", 695, [35, -14, 661, 706]), (55, "a50", 776, [35, -6, 741, 699]), (56, "a51", 768, [35, -7, 734, 699]),
    (57, "a52", 792, [35, -14, 757, 705]), (58, "a53", 759, [35, 0, 725, 692]), (59, "a54", 707, [35, -13, 672, 704]), (60, "a55", 708, [35, -14, 672, 705]),
    (61, "a56", 682, [35, -14, 647, 705]), (62, "a57", 701, [35, -14, 666, 705]), (63, "a58", 826, [35, -14, 791, 705]), (64, "a59", 815, [35, -14, 780, 705]),
    (65, "a60", 789, [35, -14, 754, 705]), (66, "a61", 789, [35, -14, 754, 705]), (67, "a62", 707, [34, -14, 673, 705]), (68, "a63", 687, [36, 0, 651, 692]),
    (69, "a64", 696, [35, 0, 661, 691]), (70, "a65", 689, [35, 0, 655, 692]), (71, "a66", 786, [34, -14, 751, 705]), (72, "a67", 787, [35, -14, 752, 705]),
    (73, "a68", 713, [35, -14, 678, 705]), (74, "a69", 791, [35, -14, 756, 705]), (75, "a70", 785, [36, -14, 751, 705]), (77, "a72", 873, [35, -14, 838, 705]),
    (79, "a74", 762, [35, 0, 727, 692]), (80, "a203", 762, [35, 0, 727, 692]), (81, "a75", 759, [35, 0, 725, 692]), (82, "a204", 759, [35, 0, 725, 692]),
    (86, "a79", 784, [35, -14, 749, 705]), (88, "a82", 138, [35, 0, 104, 692]), (89, "a83", 277, [35, 0, 242, 692]), (90, "a84", 415, [35, 0, 380, 692]),
    (91, "a97", 392, [35, 263, 357, 705]), (92, "a98", 392, [34, 263, 357, 705]), (93, "a99", 668, [35, 263, 633, 705]), (94, "a100", 668, [36, 263, 634, 705]),
    (97, "a101", 732, [35, -143, 697, 806]), (98, "a102", 544, [56, -14, 488, 706]), (99, "a103", 544, [34, -14, 508, 705]), (100, "a104", 910, [35, 40, 875, 651]),
    (101, "a106", 667, [35, -14, 633, 705]), (102, "a107", 760, [35, -14, 726, 705]), (103, "a108", 760, [0, 121, 758, 569]), (118, "a130", 788, [35, -14, 754, 705]),
    (119, "a131", 788, [35, -14, 754, 705]), (120, "a132", 788, [35, -14, 754, 705]), (121, "a133", 788, [35, -14, 754, 705]), (122, "a134", 788, [35, -14, 754, 705]),
    (123, "a135", 788, [35, -14, 754, 705]), (124, "a136", 788, [35, -14, 754, 705]), (125, "a137", 788, [35, -14, 754, 705]), (126, "a138", 788, [35, -14, 754, 705]),
    (127, "a139", 788, [35, -14, 754, 705]), (128, "a140", 788, [35, -14, 754, 705]), (129, "a141", 788, [35, -14, 754, 705]), (130, "a142", 788, [35, -14, 754, 705]),
    (131, "a143", 788, [35, -14, 754, 705]), (132, "a144", 788, [35, -14, 754, 705]), (133, "a145", 788, [35, -14, 754, 705]), (134, "a146", 788, [35, -14, 754, 705]),
    (135, "a147", 788, [35, -14, 754, 705]), (136, "a148", 788, [35, -14, 754, 705]), (137, "a149", 788, [35, -14, 754, 705]), (138, "a150", 788, [35, -14, 754, 705]),
    (139, "a151", 788, [35, -14, 754, 705]), (140, "a152", 788, [35, -14, 754, 705]), (141, "a153", 788, [35, -14, 754, 705]), (142, "a154", 788, [35, -14, 754, 705]),
    (143, "a155", 788, [35, -14, 754, 705]), (144, "a156", 788, [35, -14, 754, 705]), (145, "a157", 788, [35, -14, 754, 705]), (146, "a158", 788, [35, -14, 754, 705]),
    (147, "a159", 788, [35, -14, 754, 705]), (148, "a160", 894, [35, 58, 860, 634]), (152, "a196", 748, [35, 94, 698, 597]), (153, "a165", 924, [35, 140, 890, 552]),
    (154, "a192", 748, [35, 94, 698, 597]), (155, "a166", 918, [35, 166, 884, 526]), (156, "a167", 927, [35, 32, 892, 660]), (157, "a168", 928, [35, 129, 891, 562]),
    (158, "a169", 928, [35, 128, 893, 563]), (159, "a170", 834, [35, 155, 799, 537]), (160, "a171", 873, [35, 93, 838, 599]), (161, "a172", 828, [35, 104, 791, 588]),
    (162, "a173", 924, [35, 98, 889, 594]), (163, "a162", 924, [35, 98, 889, 594]), (164, "a174", 917, [35, 0, 882, 692]), (165, "a175", 930, [35, 84, 896, 608]),
    (166, "a176", 931, [35, 84, 896, 608]), (167, "a177", 463, [35, -99, 429, 791]), (168, "a178", 883, [35, 71, 848, 623]), (169, "a179", 836, [35, 44, 802, 648]),
    (170, "a193", 836, [35, 44, 802, 648]), (171, "a180", 867, [35, 101, 832, 591]), (172, "a199", 867, [35, 101, 832, 591]), (173, "a181", 696, [35, 44, 661, 648]),
    (174, "a200", 696, [35, 44, 661, 648]), (175, "a182", 874, [35, 77, 840, 619]), (177, "a201", 874, [35, 73, 840, 615]), (178, "a183", 760, [35, 0, 725, 692]),
    (179, "a184", 946, [35, 160, 911, 533]), (180, "a197", 771, [34, 37, 736, 655]), (181, "a185", 865, [35, 207, 830, 481]), (182, "a194", 771, [34, 37, 736, 655]),
    (183, "a198", 888, [34, -19, 853, 712]), (184, "a186", 967, [35, 124, 932, 568]), (185, "a195", 888, [34, -19, 853, 712]), (186, "a187", 831, [35, 113, 796, 579]),
    (187, "a188", 873, [36, 118, 838, 578]), (188, "a189", 927, [35, 150, 891, 542]), (189, "a190", 970, [35, 76, 931, 616]), (190, "a191", 918, [34, 99, 884, 593]),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn ambrosia() -> Font {
        crate::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/Ambrosia.sfd")).unwrap()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fontworks-metrics-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Ambrosia (whose SFD has an fi ligature) with that ligature stored
    /// in AFMs and two kern pairs.
    fn prepared() -> Font {
        let mut font = ambrosia();
        let fi = font.index_of("fi").unwrap();
        let (f, i) = (font.index_of("f").unwrap(), font.index_of("i").unwrap());
        ligature_new(&mut font, fi, f, i);
        assert!(lig_lists(&font)[f].iter().any(|l| l.lig == fi && l.rest == [i] && l.store_in_afm));
        font.kerning.set("A", "V", Some(-80.0));
        font.kerning.set("T", "o", Some(-45.0));
        font
    }

    #[test]
    fn afm_round_trip() {
        let font = prepared();
        let text = afm(&font, AfmKind::Plain, false);
        assert!(text.starts_with("StartFontMetrics 2.0\n"));
        assert!(text.contains("FontName Ambrosia\n"));
        assert!(text.contains(" L i fi ;"), "{text}");
        assert!(text.contains("KPX A V -80\n"));
        let a = font.index_of("A").unwrap();
        assert!(text.contains(&format!("WX {} ; N A ;", width(&font, a) * 1000 / em(&font))));
        let dir = scratch("afm");
        let path = dir.join("A.afm");
        std::fs::write(&path, &text).unwrap();
        let mut back = ambrosia();
        back.kerning = Kerning::default();
        back.lookups.clear();
        assert!(merge_kern(&mut back, &path));
        assert_eq!(back.kerning.get("A", "V"), Some(-80.0));
        assert_eq!(back.kerning.get("T", "o"), Some(-45.0));
        let has_fi = back.lookups.iter().filter(|l| l.store_in_afm).flat_map(|l| &l.subtables).flat_map(|s| &s.rules).any(|r| matches!(r, crate::lookups::Rule::Ligature { glyph, parts } if glyph == "fi" && parts == &["f".to_string(), "i".to_string()]));
        assert!(has_fi);
        // Composites from anchors: a base with a top anchor and a mark.
        let mut marked = font.clone();
        let o = marked.index_of("o").unwrap();
        let acute = marked.index_of("acute").unwrap();
        marked.glyphs[o].anchors.push(crate::Anchor { name: "top".into(), x: 250.0, y: 500.0 });
        marked.glyphs[acute].anchors.push(crate::Anchor { name: "_top".into(), x: 100.0, y: 0.0 });
        let cc = afm(&marked, AfmKind::Plain, true);
        assert!(cc.contains("StartComposites"), "{cc}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tfm_round_trip() {
        let font = prepared();
        let data = tfm(&font);
        let dir = scratch("tfm");
        let path = dir.join("A.tfm");
        std::fs::write(&path, &data).unwrap();
        assert_eq!(metrics_format(&path), MetricsFormat::Tfm);
        let mut back = ambrosia();
        back.kerning = Kerning::default();
        back.lookups.clear();
        assert!(merge_kern(&mut back, &path));
        assert_eq!(back.kerning.get("A", "V"), Some(-80.0));
        assert_eq!(back.kerning.get("T", "o"), Some(-45.0));
        assert!(back.lookups.iter().flat_map(|l| &l.subtables).flat_map(|s| &s.rules).any(|r| matches!(r, crate::lookups::Rule::Ligature { glyph, .. } if glyph == "fi")));
        // Widths in TeX units: each character's width index points at its
        // advance as a fraction of the em, to within the 1/2^20 of a word.
        let map = EncMap::of(&font);
        let (bc, nw) = (be(&data, 4, 2) as usize, be(&data, 8, 2) as usize);
        let lh = be(&data, 2, 2) as usize;
        let ec = be(&data, 6, 2) as usize;
        let wtab = 4 * (6 + lh + ec + 1 - bc);
        let a = font.index_of("A").unwrap();
        let slot = map.back[a].unwrap();
        let wi = data[4 * (6 + lh) + 4 * (slot - bc)] as usize;
        assert!(wi < nw);
        let w = be(&data, wtab + 4 * wi, 4) as i32 as f64 / FIX;
        assert!((w - width(&font, a) as f64 / em(&font) as f64).abs() < 1e-5, "{w}");
        // Heights (at most 16 of them, so merged) land in the glyph lib in font units.
        let nh = be(&data, 10, 2) as usize;
        let hi = (data[4 * (6 + lh) + 4 * (slot - bc) + 1] >> 4) as usize;
        assert!(hi < nh);
        let want = (be(&data, wtab + 4 * (nw + hi), 4) as i32 as f64 * em(&font) as f64 / FIX) as i64;
        let h = back.glyphs[a].lib.get(&format!("{}texheight", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_signed_integer).unwrap();
        assert_eq!(h, want);
        assert!((h as f64 - bounds(&font, a)[3]).abs() < em(&font) as f64 / 10.0, "{h}");
        // OFM reads back the same pairs.
        let opath = dir.join("A.ofm");
        std::fs::write(&opath, ofm(&font)).unwrap();
        assert_eq!(metrics_format(&opath), MetricsFormat::Ofm);
        let mut oback = ambrosia();
        oback.kerning = Kerning::default();
        assert!(merge_kern(&mut oback, &opath));
        assert_eq!(oback.kerning.get("A", "V"), Some(-80.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pfm_header() {
        let font = prepared();
        let data = pfm(&font);
        let dir = scratch("pfm");
        let path = dir.join("A.pfm");
        std::fs::write(&path, &data).unwrap();
        assert_eq!(metrics_format(&path), MetricsFormat::Pfm);
        assert_eq!(u16::from_le_bytes([data[0], data[1]]), 0x100);
        assert_eq!(u32::from_le_bytes([data[2], data[3], data[4], data[5]]) as usize, data.len());
        assert_eq!(&data[6..14], b"Generate");
        assert_eq!(u16::from_le_bytes([data[88], data[89]]) as i32, em(&font));
        let face = u32::from_le_bytes([data[105], data[106], data[107], data[108]]) as usize;
        assert_eq!(&data[face..face + 9], b"Ambrosia\0");
        let mut back = ambrosia();
        back.kerning = Kerning::default();
        assert!(merge_kern(&mut back, &path));
        assert_eq!(back.kerning.get("A", "V"), Some(-80.0));
        assert_eq!(MetricsFlags::from_fm_flags(-1, Path::new("x.pfb")), MetricsFlags { afm: true, ..Default::default() });
        assert_eq!(MetricsFlags::from_fm_flags(0x10000 | 0x400 | 0x2, Path::new("x.ttf")), MetricsFlags { pfm: true, ofm: true, ..Default::default() });
        assert_eq!(MetricsFlags::from_fm_flags(0x10000 | 0x400, Path::new("x.pfb")), MetricsFlags { tfm: true, ..Default::default() });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
