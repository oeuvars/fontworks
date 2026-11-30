//! FontForge's TrueType autoinstructor, ported from nowakowskittfinstr.c:
//! the global instructing context (blues and standard stems from the
//! Private dictionary, the cvt, fpgm, prep and maxp FontForge installs)
//! and, per glyph, instructions built on the stem database run from the
//! glyph's own hints (`GlyphDataBuild` with `use_existing`).
//!
//! The C's quirks stay, since the bytes must match: StemSnap values are
//! compared with StdHW for both directions, a missing StdW takes the
//! middle StemSnap entry through a byte-count `memmove`, points found for
//! a blue zone are snapped through cvt entry 0, and the ldone/rdone and
//! leftidx/rightidx marks one stem's instructions leave stay for the next.

use super::*;

const SVTCA_Y: u8 = 0x00;
const SVTCA_X: u8 = 0x01;
const SRP0: u8 = 0x10;
const SRP1: u8 = 0x11;
const SRP2: u8 = 0x12;
const SLOOP: u8 = 0x17;
const SMD: u8 = 0x1a;
const DUP: u8 = 0x20;
const DEPTH: u8 = 0x24;
const CALL: u8 = 0x2b;
const MDAP: u8 = 0x2e;
const MDAP_RND: u8 = 0x2f;
const IUP_Y: u8 = 0x30;
const IUP_X: u8 = 0x31;
const SHP_RP2: u8 = 0x32;
const SHP_RP1: u8 = 0x33;
const SHPIX: u8 = 0x38;
const IP: u8 = 0x39;
const ALIGNRP: u8 = 0x3c;
const MIAP_RND: u8 = 0x3f;
const ADD: u8 = 0x60;
const MUL: u8 = 0x63;
const NEG: u8 = 0x65;
const SROUND: u8 = 0x76;
const FLIPPT: u8 = 0x80;
const MDRP_GREY: u8 = 0xc0;
const MDRP_MIN_BLACK: u8 = 0xc9;
const MDRP_MIN_RND_BLACK: u8 = 0xcd;
const MDRP_RP0_RND_WHITE: u8 = 0xd6;
const MDRP_RP0_MIN_RND_GREY: u8 = 0xdc;
const MDRP_RP0_MIN_RND_BLACK: u8 = 0xdd;
const MIRP_MIN_BLACK: u8 = 0xe9;
const MIRP_MIN_RND_BLACK: u8 = 0xed;
const MIRP_RP0_MIN_BLACK: u8 = 0xf9;
const MIRP_RP0_MIN_RND_BLACK: u8 = 0xfd;

const STACK_DEPTH: usize = 256;
const EDGE_FUZZ: f64 = 500.0;
const SNAP_THRESHOLD: i32 = 64;
const DIAG_MIN_DISTANCE: f64 = 0.84375;

/// FontForge's autoinstructor preferences, at their defaults.
const INSTRUCT_DIAGONAL_STEMS: bool = true;
const INSTRUCT_SERIF_STEMS: bool = true;
const INSTRUCT_BALL_TERMINALS: bool = true;
const INTERPOLATE_STRONG: bool = true;
const INTERPOLATE_MORE_STRONG: bool = true;
const CONTROL_COUNTERS: bool = false;

const TF_X: u8 = 1;
const TF_Y: u8 = 2;
const TF_D: u8 = 4;
const TF_ENDCONTOUR: u8 = 0x80;
const TF_STARTCONTOUR: u8 = 0x40;

const EXTERNAL_CONTOURS: i32 = 0;
const ALL_CONTOURS: i32 = 1;

/// The fpgm FontForge installs; `BS` marks the two BlueScale bytes.
const BS: u16 = 0x100;
const NEW_FPGM: [u16; 613] = [
    0xb0, 0x00, 0x2c, 0xb0, 0x00, 0x13, 0x4b, 0xb0, BS, 0x50, 0x58, 0xb0, 0x4a, 0x76, 0x59, 0xb0,
    0x00, 0x23, 0x3f, 0x18, 0xb0, 0x06, 0x2b, 0x58, 0x3d, 0x59, 0x4b, 0xb0, BS, 0x50, 0x58, 0x7d,
    0x59, 0x20, 0xd4, 0xb0, 0x01, 0x13, 0x2e, 0x18, 0x2d, 0xb0, 0x01, 0x2c, 0x20, 0xda, 0xb0, 0x0c,
    0x2b, 0x2d, 0xb0, 0x02, 0x2c, 0x4b, 0x52, 0x58, 0x45, 0x23, 0x59, 0x21, 0x2d, 0xb0, 0x03, 0x2c,
    0x69, 0x18, 0x20, 0xb0, 0x40, 0x50, 0x58, 0x21, 0xb0, 0x40, 0x59, 0x2d, 0xb0, 0x04, 0x2c, 0xb0,
    0x06, 0x2b, 0x58, 0x21, 0x23, 0x21, 0x7a, 0x58, 0xdd, 0x1b, 0xcd, 0x59, 0x1b, 0x4b, 0x52, 0x58,
    0x58, 0xfd, 0x1b, 0xed, 0x59, 0x1b, 0x23, 0x21, 0xb0, 0x05, 0x2b, 0x58, 0xb0, 0x46, 0x76, 0x59,
    0x58, 0xdd, 0x1b, 0xcd, 0x59, 0x59, 0x59, 0x18, 0x2d, 0xb0, 0x05, 0x2c, 0x0d, 0x5c, 0x5a, 0x2d,
    0xb0, 0x06, 0x2c, 0xb1, 0x22, 0x01, 0x88, 0x50, 0x58, 0xb0, 0x20, 0x88, 0x5c, 0x5c, 0x1b, 0xb0,
    0x00, 0x59, 0x2d, 0xb0, 0x07, 0x2c, 0xb1, 0x24, 0x01, 0x88, 0x50, 0x58, 0xb0, 0x40, 0x88, 0x5c,
    0x5c, 0x1b, 0xb0, 0x00, 0x59, 0x2d, 0xb0, 0x08, 0x2c, 0x12, 0x11, 0x20, 0x39, 0x2f, 0x2d, 0xb0,
    0x09, 0x2c, 0x20, 0x7d, 0xb0, 0x06, 0x2b, 0x58, 0xc4, 0x1b, 0xcd, 0x59, 0x20, 0xb0, 0x03, 0x25,
    0x49, 0x23, 0x20, 0xb0, 0x04, 0x26, 0x4a, 0xb0, 0x00, 0x50, 0x58, 0x8a, 0x65, 0x8a, 0x61, 0x20,
    0xb0, 0x00, 0x50, 0x58, 0x38, 0x1b, 0x21, 0x21, 0x59, 0x1b, 0x8a, 0x8a, 0x61, 0x20, 0xb0, 0x00,
    0x52, 0x58, 0x38, 0x1b, 0x21, 0x21, 0x59, 0x59, 0x18, 0x2d, 0xb0, 0x0a, 0x2c, 0xb0, 0x06, 0x2b,
    0x58, 0x21, 0x10, 0x1b, 0x10, 0x21, 0x59, 0x2d, 0xb0, 0x0b, 0x2c, 0x20, 0xd2, 0xb0, 0x0c, 0x2b,
    0x2d, 0xb0, 0x0c, 0x2c, 0x20, 0x2f, 0xb0, 0x07, 0x2b, 0x5c, 0x58, 0x20, 0x20, 0x47, 0x23, 0x46,
    0x61, 0x6a, 0x20, 0x58, 0x20, 0x64, 0x62, 0x38, 0x1b, 0x21, 0x21, 0x59, 0x1b, 0x21, 0x59, 0x2d,
    0xb0, 0x0d, 0x2c, 0x12, 0x11, 0x20, 0x20, 0x39, 0x2f, 0x20, 0x8a, 0x20, 0x47, 0x8a, 0x46, 0x61,
    0x23, 0x8a, 0x20, 0x8a, 0x23, 0x4a, 0xb0, 0x00, 0x50, 0x58, 0x23, 0xb0, 0x00, 0x52, 0x58, 0xb0,
    0x40, 0x38, 0x1b, 0x21, 0x59, 0x1b, 0x23, 0xb0, 0x00, 0x50, 0x58, 0xb0, 0x40, 0x65, 0x38, 0x1b,
    0x21, 0x59, 0x59, 0x2d, 0xb0, 0x0e, 0x2c, 0xb0, 0x06, 0x2b, 0x58, 0x3d, 0xd6, 0x18, 0x21, 0x21,
    0x1b, 0x20, 0xd6, 0x8a, 0x4b, 0x52, 0x58, 0x20, 0x8a, 0x23, 0x49, 0x20, 0xb0, 0x00, 0x55, 0x58,
    0x38, 0x1b, 0x21, 0x21, 0x59, 0x1b, 0x21, 0x21, 0x59, 0x59, 0x2d, 0xb0, 0x0f, 0x2c, 0x23, 0x20,
    0xd6, 0x20, 0x2f, 0xb0, 0x07, 0x2b, 0x5c, 0x58, 0x23, 0x20, 0x58, 0x4b, 0x53, 0x1b, 0x21, 0xb0,
    0x01, 0x59, 0x58, 0x8a, 0xb0, 0x04, 0x26, 0x49, 0x23, 0x8a, 0x23, 0x20, 0x8a, 0x49, 0x8a, 0x23,
    0x61, 0x38, 0x1b, 0x21, 0x21, 0x21, 0x21, 0x59, 0x1b, 0x21, 0x21, 0x21, 0x21, 0x21, 0x59, 0x2d,
    0xb0, 0x10, 0x2c, 0x20, 0xda, 0xb0, 0x12, 0x2b, 0x2d, 0xb0, 0x11, 0x2c, 0x20, 0xd2, 0xb0, 0x12,
    0x2b, 0x2d, 0xb0, 0x12, 0x2c, 0x20, 0x2f, 0xb0, 0x07, 0x2b, 0x5c, 0x58, 0x20, 0x20, 0x47, 0x23,
    0x46, 0x61, 0x6a, 0x8a, 0x20, 0x47, 0x23, 0x46, 0x23, 0x61, 0x6a, 0x60, 0x20, 0x58, 0x20, 0x64,
    0x62, 0x38, 0x1b, 0x21, 0x21, 0x59, 0x1b, 0x21, 0x21, 0x59, 0x2d, 0xb0, 0x13, 0x2c, 0x20, 0x8a,
    0x20, 0x8a, 0x87, 0x20, 0xb0, 0x03, 0x25, 0x4a, 0x64, 0x23, 0x8a, 0x07, 0xb0, 0x20, 0x50, 0x58,
    0x3c, 0x1b, 0xc0, 0x59, 0x2d, 0xb0, 0x14, 0x2c, 0xb3, 0x00, 0x40, 0x01, 0x40, 0x42, 0x42, 0x01,
    0x4b, 0xb8, 0x10, 0x00, 0x63, 0x00, 0x4b, 0xb8, 0x10, 0x00, 0x63, 0x20, 0x8a, 0x20, 0x8a, 0x55,
    0x58, 0x20, 0x8a, 0x20, 0x8a, 0x52, 0x58, 0x23, 0x62, 0x20, 0xb0, 0x00, 0x23, 0x42, 0x1b, 0x62,
    0x20, 0xb0, 0x01, 0x23, 0x42, 0x59, 0x20, 0xb0, 0x40, 0x52, 0x58, 0xb2, 0x00, 0x20, 0x00, 0x43,
    0x63, 0x42, 0xb2, 0x01, 0x20, 0x01, 0x43, 0x63, 0x42, 0xb0, 0x20, 0x63, 0xb0, 0x19, 0x65, 0x1c,
    0x21, 0x59, 0x1b, 0x21, 0x21, 0x59, 0x2d, 0xb0, 0x15, 0x2c, 0xb0, 0x01, 0x43, 0x63, 0x23, 0xb0,
    0x00, 0x43, 0x63, 0x23, 0x2d,
];

/// `BlueZone`.
#[derive(Clone, Copy, Debug)]
struct BlueZone {
    base: f64,
    cvtindex: i32,
    /// NaN if none.
    family_base: f64,
    family_cvtindex: i32,
    overshoot: f64,
    highest: i32,
    lowest: i32,
}

impl Default for BlueZone {
    fn default() -> Self {
        BlueZone { base: 0.0, cvtindex: 0, family_base: f64::NAN, family_cvtindex: 0, overshoot: 0.0, highest: -1, lowest: -1 }
    }
}

/// Which standard stem a `StdStem.snapto` names: Std*W, or a StemSnap* entry.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Snap {
    Main,
    Other(usize),
}

/// `StdStem`.
#[derive(Clone, Copy, Debug)]
struct StdStem {
    /// -1 if none.
    width: f64,
    cvtindex: i32,
    snapto: Option<Snap>,
    stopat: i32,
}

impl Default for StdStem {
    fn default() -> Self {
        StdStem { width: -1.0, cvtindex: 0, snapto: None, stopat: 0 }
    }
}

/// The font's TrueType tables the autoinstructor reads and writes, as
/// FontForge's `ttf_tables` (absent or present, possibly empty).
#[derive(Clone, Debug, Default)]
struct Tables {
    cvt: Option<Vec<u8>>,
    fpgm: Option<Vec<u8>>,
    prep: Option<Vec<u8>>,
    maxp: Option<Vec<u8>>,
}

impl Tables {
    fn read(font: &Font) -> Tables {
        let non_empty = |v: Vec<u8>| (!v.is_empty()).then_some(v);
        let maxp = font.extra.lib.get(&format!("{}ttf.maxp", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_data).map(<[u8]>::to_vec);
        match &font.programs {
            Some(p) => Tables {
                cvt: non_empty(p.cvt_bytes()),
                fpgm: non_empty(p.fpgm.clone()),
                prep: non_empty(p.prep.clone()),
                maxp: maxp.or_else(|| {
                    p.limits.iter().any(|v| *v != 0).then(|| {
                        let mut m = vec![0u8; 32];
                        m[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
                        p.limits.iter().enumerate().for_each(|(k, v)| m[14 + 2 * k..16 + 2 * k].copy_from_slice(&v.to_be_bytes()));
                        m
                    })
                }),
            },
            None => Tables { maxp, ..Default::default() },
        }
    }

    fn write(&self, font: &mut Font) {
        let maxp = self.maxp.clone().unwrap_or_default();
        let word = |at: usize| maxp.get(at..at + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
        font.programs = Some(crate::hinting::Programs {
            fpgm: self.fpgm.clone().unwrap_or_default(),
            prep: self.prep.clone().unwrap_or_default(),
            cvt: self.cvt.clone().unwrap_or_default().chunks(2).filter(|c| c.len() == 2).map(|c| i16::from_be_bytes([c[0], c[1]])).collect(),
            limits: [word(14), word(16), word(18), word(20), word(22), word(24)],
        });
        if let Some(m) = &self.maxp {
            font.extra.lib.insert(format!("{}ttf.maxp", crate::ufo::ATTR_PREFIX), plist::Value::Data(m.clone()));
        }
    }

    /// `TTF__getcvtval`: the cvt entry within one unit of `val`, added
    /// when there is none.
    fn cvt_index(&mut self, val: i32) -> i32 {
        let cvt = self.cvt.get_or_insert_with(Vec::new);
        let n = cvt.len() / 2;
        for i in 0..n {
            let t = i16::from_be_bytes([cvt[2 * i], cvt[2 * i + 1]]) as i32;
            if val >= t - 1 && val <= t + 1 {
                return i as i32;
            }
        }
        cvt.truncate(2 * n);
        cvt.extend_from_slice(&(val as u16).to_be_bytes());
        n as i32
    }

    /// `TTF_getcvtval`: the sign does not matter.
    fn cvt_abs_index(&mut self, val: i32) -> i32 {
        self.cvt_index(val.abs())
    }
}

/// `GlobalInstrCt`.
pub(crate) struct Gic {
    fudge: f64,
    cvt_done: bool,
    fpgm_done: bool,
    prep_done: bool,
    blues: [BlueZone; 12],
    bluecnt: usize,
    stdhw: StdStem,
    stemsnaph: Vec<StdStem>,
    stdvw: StdStem,
    stemsnapv: Vec<StdStem>,
    /// ascent + descent.
    em: i32,
    bluescale: i32,
    bluefuzz: i32,
    tables: Tables,
}

fn private_entry(font: &Font, key: &str) -> Option<String> {
    crate::psdict::entries(font).into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// `GetBlueScale`: the ppem at which overshoots stop being suppressed.
fn blue_scale(font: &Font) -> i32 {
    let Some(s) = private_entry(font, "BlueScale") else { return 42 };
    let (mut bs, used) = crate::splinesave::strtod(&s);
    if used == 0 || bs <= 0.0 {
        bs = 0.039625;
    }
    bs *= 240.0;
    bs += 0.49;
    bs *= 300.0 / 72.0;
    (rint(bs) as i32).min(255)
}

/// `ParsePSArray`: the numbers in a PostScript array, those within a
/// short's range.
fn parse_ps_array(s: Option<String>) -> Option<Vec<f64>> {
    let s = s?;
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && !b[i].is_ascii_digit() && !matches!(b[i], b'-' | b'+' | b'.') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let (d, used) = crate::splinesave::strtod(&s[i..]);
        if (-32768.0..=32767.0).contains(&d) {
            out.push(d);
        }
        // The C would spin on a sign or point with no number after it.
        i += used.max(1);
    }
    (!out.is_empty()).then_some(out)
}

/// `SegmentsOverlap`.
fn segments_overlap(mut b1: f64, mut o1: f64, mut b2: f64, mut o2: f64) -> bool {
    if b1 > o1 {
        std::mem::swap(&mut b1, &mut o1);
    }
    if b2 > o2 {
        std::mem::swap(&mut b2, &mut o2);
    }
    !(b2 > o1 || o2 < b1)
}

extern "C" fn sort_blues(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[BlueZone]`.
    let (a, b) = unsafe { ((*a.cast::<BlueZone>()).base, (*b.cast::<BlueZone>()).base) };
    (a > b) as i32 - (a < b) as i32
}

extern "C" fn sort_stems_by_width(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[StdStem]`.
    let (a, b) = unsafe { ((*a.cast::<StdStem>()).width, (*b.cast::<StdStem>()).width) };
    (a > b) as i32 - (a < b) as i32
}

/// `compute_blue_height`.
fn compute_blue_height(val: f64, em: i32, bluescale: i32, ppem: i32) -> i32 {
    let mut scaled = rint((rint(val.abs()) * ppem as f64 * 64.0) / em as f64) as i32;
    if ppem < bluescale {
        scaled += 16;
    }
    ((scaled + 32) / 64) as f64 as i32 * (val / val.abs()) as i32
}

impl Gic {
    fn stem(&self, xdir: bool, s: Snap) -> &StdStem {
        match (xdir, s) {
            (false, Snap::Main) => &self.stdhw,
            (true, Snap::Main) => &self.stdvw,
            (false, Snap::Other(i)) => &self.stemsnaph[i],
            (true, Snap::Other(i)) => &self.stemsnapv[i],
        }
    }

    fn stem_mut(&mut self, xdir: bool, s: Snap) -> &mut StdStem {
        match (xdir, s) {
            (false, Snap::Main) => &mut self.stdhw,
            (true, Snap::Main) => &mut self.stdvw,
            (false, Snap::Other(i)) => &mut self.stemsnaph[i],
            (true, Snap::Other(i)) => &mut self.stemsnapv[i],
        }
    }

    fn others(&self, xdir: bool) -> &[StdStem] {
        if xdir { &self.stemsnapv } else { &self.stemsnaph }
    }

    /// `compute_stem_width`: the stem's width in pixels, snaps included.
    fn compute_stem_width(&self, xdir: bool, stem: &StdStem, em: i32, ppem: i32) -> i32 {
        let mut scaled = rint((rint(stem.width.abs()) * ppem as f64 * 64.0) / em as f64) as i32;
        if scaled < 64 {
            scaled = 64;
        }
        if let Some(s) = stem.snapto {
            if stem.stopat > ppem {
                let snapto = 64 * self.compute_stem_width(xdir, self.stem(xdir, s), em, ppem);
                if (snapto - scaled).abs() < SNAP_THRESHOLD {
                    scaled = snapto;
                }
            }
            if xdir {
                scaled -= 16;
            }
        }
        (scaled + 32) / 64
    }

    /// `CVTSeekStem`: the standard stem closest to `value`.
    fn cvt_seek_stem(&self, xdir: bool, value: f64, can_fail: bool) -> Option<Snap> {
        let main = if xdir { &self.stdvw } else { &self.stdhw };
        if main.width == -1.0 {
            return None;
        }
        let value = value.abs();
        let mut mindelta = 1e20;
        let mut closestwidth = 1e20;
        let mut closest = None;
        let delta = (main.width - value).abs();
        if delta < mindelta {
            mindelta = delta;
            closestwidth = rint(main.width);
            closest = Some(Snap::Main);
        }
        for (i, o) in self.others(xdir).iter().enumerate() {
            let delta = (o.width - value).abs();
            if delta < mindelta {
                mindelta = delta;
                closestwidth = o.width;
                closest = Some(Snap::Other(i));
            }
        }
        if mindelta <= self.fudge {
            return closest;
        }
        if value / closestwidth < 1.11 && value / closestwidth > 0.9 {
            return closest;
        }
        if can_fail {
            return None;
        }
        closest
    }

    /// `InitGlobalInstrCt`.
    /// With the blues QuickBlues finds for the font.
    pub(crate) fn for_font(font: &Font) -> Gic {
        Gic::new(font, &quick_blues(font))
    }

    fn new(font: &Font, bd: &BlueData) -> Gic {
        let em = font.info.units_per_em as i32;
        let mut gic = Gic {
            fudge: em as f64 / EDGE_FUZZ,
            cvt_done: false,
            fpgm_done: false,
            prep_done: false,
            blues: [BlueZone::default(); 12],
            bluecnt: 0,
            stdhw: StdStem::default(),
            stemsnaph: Vec::new(),
            stdvw: StdStem::default(),
            stemsnapv: Vec::new(),
            em,
            bluescale: blue_scale(font),
            bluefuzz: super::blue_fuzz(font),
            tables: Tables::read(font),
        };
        gic.import_blues(font, bd);
        gic.import_stems(font, false);
        gic.import_stems(font, true);
        gic.init_cvt();
        gic.init_fpgm();
        gic.init_prep();
        gic.init_maxp();
        gic
    }

    /// Stores the tables the context changed back into the font.
    pub(crate) fn finish(&self, font: &mut Font) {
        self.tables.write(font);
    }

    /// `GICImportBlues`.
    fn import_blues(&mut self, font: &Font, bd: &BlueData) {
        let has = |k: &str| private_entry(font, k).is_some();
        let has_ps = has("BlueValues") || has("OtherBlues");
        let has_family = has("FamilyBlues") || has("FamilyOtherBlues");
        let (primary, other) = if has_ps { ("BlueValues", "OtherBlues") } else { ("FamilyBlues", "FamilyOtherBlues") };
        let parse = |k: &str| parse_ps_array(private_entry(font, k));
        let mut bluecnt = 0;
        if has_ps || has_family {
            if let Some(v) = parse(primary) {
                let cnt = (v.len() / 2).min(7);
                self.bluecnt = cnt;
                bluecnt = cnt;
                // The first pair is a bottom zone, the rest top zones.
                let at = |k: usize| v.get(k).copied().unwrap_or(0.0);
                self.blues[0].base = at(1);
                self.blues[0].overshoot = at(0);
                self.blues[0].family_base = f64::NAN;
                for i in 1..bluecnt {
                    self.blues[i].family_base = f64::NAN;
                    self.blues[i].base = v[2 * i];
                    self.blues[i].overshoot = v[2 * i + 1];
                }
            }
            if let Some(v) = parse(other) {
                let cnt = (v.len() / 2).min(5);
                self.bluecnt += cnt;
                // All bottom zones.
                for i in 0..cnt {
                    self.blues[i + bluecnt].family_base = f64::NAN;
                    self.blues[i + bluecnt].base = v[2 * i + 1];
                    self.blues[i + bluecnt].overshoot = v[2 * i];
                }
                bluecnt += cnt;
            }
            if has_ps && has_family {
                if let Some(v) = parse("FamilyBlues") {
                    let cnt = (v.len() / 2).min(7);
                    let at = |k: usize| v.get(k).copied().unwrap_or(0.0);
                    for j in 0..bluecnt {
                        let b = self.blues[j];
                        if !b.family_base.is_finite() && at(1) != b.base && segments_overlap(b.base, b.overshoot, at(0), at(1)) {
                            self.blues[j].family_base = at(1);
                        }
                    }
                    for i in 1..cnt {
                        for j in 0..bluecnt {
                            let b = self.blues[j];
                            if !b.family_base.is_finite() && v[2 * i] != b.base && segments_overlap(b.base, b.overshoot, v[2 * i], v[2 * i + 1]) {
                                self.blues[j].family_base = v[2 * i];
                            }
                        }
                    }
                }
                if let Some(v) = parse("FamilyOtherBlues") {
                    let cnt = (v.len() / 2).min(5);
                    for i in 0..cnt {
                        for j in 0..bluecnt {
                            let b = self.blues[j];
                            if !b.family_base.is_finite() && v[2 * i + 1] != b.base && segments_overlap(b.base, b.overshoot, v[2 * i], v[2 * i + 1]) {
                                self.blues[j].family_base = v[2 * i + 1];
                            }
                        }
                    }
                }
            }
        } else if bd.bluecnt > 0 {
            // No Private entries: FontForge's quickly guessed blues.
            self.bluecnt = bd.bluecnt;
            for i in 0..bd.bluecnt {
                self.blues[i].family_base = f64::NAN;
                self.blues[i].family_cvtindex = -1;
                if bd.blues[i][1] <= 0.0 {
                    self.blues[i].base = bd.blues[i][1];
                    self.blues[i].overshoot = bd.blues[i][0];
                } else {
                    self.blues[i].base = bd.blues[i][0];
                    self.blues[i].overshoot = bd.blues[i][1];
                }
            }
        }
        for b in self.blues.iter_mut().take(self.bluecnt) {
            b.highest = -1;
            b.lowest = -1;
        }
        let n = self.bluecnt;
        crate::splineutil::splineoverlap::c_qsort(&mut self.blues[..n], sort_blues);
    }

    /// `GICImportStems`.
    fn import_stems(&mut self, font: &Font, xdir: bool) {
        let (std_w, snap) = if xdir { ("StdVW", "StemSnapV") } else { ("StdHW", "StemSnapH") };
        if let Some(v) = parse_ps_array(private_entry(font, std_w)) {
            if xdir {
                self.stdvw.width = v[0];
            } else {
                self.stdhw.width = v[0];
            }
        }
        let mut snaps: Option<Vec<StdStem>> = None;
        if let Some(v) = parse_ps_array(private_entry(font, snap)) {
            // Compared with StdHW in both directions, as the C does.
            let list: Vec<StdStem> = v.iter().filter(|&&w| w != self.stdhw.width).map(|&w| StdStem { width: w, cvtindex: 0, snapto: None, stopat: 0 }).collect();
            if !list.is_empty() {
                let mut list = list;
                crate::splineutil::splineoverlap::c_qsort(&mut list, sort_stems_by_width);
                snaps = Some(list);
            }
        }
        let std = if xdir { &mut self.stdvw } else { &mut self.stdhw };
        if std.width == -1.0 {
            if let Some(list) = snaps.as_mut() {
                // The middle entry becomes Std*W; the C's memmove moves
                // `cnt-i-1` bytes, not entries, of the next one over it.
                let cnt = list.len();
                let i = cnt / 2;
                std.width = list[i].width;
                let mut bytes: Vec<u8> = list.iter().flat_map(|s| {
                    let mut r = [0u8; 32];
                    r[..8].copy_from_slice(&s.width.to_le_bytes());
                    r
                }).collect();
                let n = cnt - i - 1;
                bytes.copy_within((i + 1) * 32..(i + 1) * 32 + n, i * 32);
                list.iter_mut().enumerate().for_each(|(k, s)| s.width = f64::from_le_bytes(bytes[k * 32..k * 32 + 8].try_into().unwrap()));
                list.truncate(cnt - 1);
                if list.is_empty() {
                    snaps = None;
                }
            }
        }
        if xdir {
            self.stemsnapv = snaps.unwrap_or_default();
        } else {
            self.stemsnaph = snaps.unwrap_or_default();
        }
    }

    /// `init_cvt`.
    fn init_cvt(&mut self) {
        let mut cvt: Vec<u8> = Vec::new();
        let mut cvtindex = 0;
        let mut put = |cvt: &mut Vec<u8>, v: f64| {
            cvt.extend_from_slice(&((rint(v) as i32) as u16).to_be_bytes());
            cvtindex += 1;
            cvtindex - 1
        };
        for i in 0..self.bluecnt {
            self.blues[i].cvtindex = put(&mut cvt, self.blues[i].base);
            if self.blues[i].family_base.is_finite() {
                self.blues[i].family_cvtindex = put(&mut cvt, self.blues[i].family_base);
            }
        }
        if self.stdhw.width != -1.0 {
            self.stdhw.cvtindex = put(&mut cvt, self.stdhw.width);
        }
        for i in 0..self.stemsnaph.len() {
            self.stemsnaph[i].cvtindex = put(&mut cvt, self.stemsnaph[i].width);
        }
        if self.stdvw.width != -1.0 {
            self.stdvw.cvtindex = put(&mut cvt, self.stdvw.width);
        }
        for i in 0..self.stemsnapv.len() {
            self.stemsnapv[i].cvtindex = put(&mut cvt, self.stemsnapv[i].width);
        }
        self.cvt_done = false;
        match &self.tables.cvt {
            None => {
                self.tables.cvt = Some(cvt);
                self.cvt_done = true;
            }
            Some(tab) => {
                if tab.len() >= cvt.len() && tab[..cvt.len()] == cvt[..] {
                    self.cvt_done = true;
                }
                if !self.cvt_done {
                    eprintln!("Can't insert 'cvt': There already exists a 'cvt' table, perhaps legacy. FontForge can use it, but can't make any assumptions on values stored there, so generated instructions will be of lower quality. If legacy hinting is to be scrapped, it is suggested to clear the `cvt` and repeat autoinstructing. ");
                }
            }
        }
        if self.cvt_done {
            return;
        }
        // Fallback: indices picked from the cvt there, values added.
        for i in 0..self.bluecnt {
            self.blues[i].cvtindex = self.tables.cvt_abs_index(self.blues[i].base as i32);
        }
        if self.stdhw.width != -1.0 {
            self.stdhw.cvtindex = self.tables.cvt_abs_index(self.stdhw.width as i32);
        }
        for i in 0..self.stemsnaph.len() {
            self.stemsnaph[i].cvtindex = self.tables.cvt_abs_index(self.stemsnaph[i].width as i32);
        }
        if self.stdvw.width != -1.0 {
            self.stdvw.cvtindex = self.tables.cvt_abs_index(self.stdvw.width as i32);
        }
        for i in 0..self.stemsnapv.len() {
            self.stemsnapv[i].cvtindex = self.tables.cvt_abs_index(self.stemsnapv[i].width as i32);
        }
    }

    /// `init_fpgm`.
    fn init_fpgm(&mut self) {
        let new: Vec<u8> = NEW_FPGM.iter().map(|&b| if b == BS { self.bluescale as u8 } else { b as u8 }).collect();
        let tab = self.tables.fpgm.get_or_insert_with(Vec::new);
        if tab.is_empty() || (tab.len() < new.len() && new[..tab.len()] == tab[..]) {
            *tab = new;
            self.fpgm_done = true;
        } else {
            self.fpgm_done = tab.len() >= new.len() && tab[..new.len()] == new[..];
            if !self.fpgm_done {
                eprintln!("Can't insert 'fpgm': There exists a 'fpgm' code that seems incompatible with FontForge's. Instructions generated will be of lower quality. If legacy hinting is to be scrapped, it is suggested to clear the `fpgm` and repeat autoinstructing. It will be then possible to append user's code to FontForge's 'fpgm', but due to possible future updates, it is extremely advised to use high numbers for user's functions.");
            }
        }
    }

    /// `use_family_blues`.
    fn use_family_blues(&self, prep: &mut Vec<u8>) {
        for i in 0..self.bluecnt {
            let b = self.blues[i];
            if !b.family_base.is_finite() {
                continue;
            }
            let mut stopat = 0;
            while stopat < 32768 {
                let h1 = compute_blue_height(b.base, self.em, self.bluescale, stopat);
                let h2 = compute_blue_height(b.family_base, self.em, self.bluescale, stopat);
                if (h1 - h2).abs() > 1 {
                    break;
                }
                stopat += 1;
            }
            push_num(prep, b.cvtindex);
            prep.push(DUP);
            prep.push(0x45);
            push_nums(prep, &[b.family_cvtindex, stopat, 2]);
            prep.push(CALL);
            prep.push(0x44);
        }
    }

    /// `normalize_stem`.
    fn normalize_stem(&mut self, prep: &mut Vec<u8>, xdir: bool, which: Snap) {
        self.stem_mut(xdir, which).stopat = 32767;
        let stem = *self.stem(xdir, which);
        if let Some(snapto) = stem.snapto {
            let em = self.em;
            for i in 7..32768 {
                let parent = self.compute_stem_width(xdir, self.stem(xdir, snapto), em, i);
                let me = self.compute_stem_width(xdir, self.stem(xdir, which), em, i);
                if parent != me {
                    self.stem_mut(xdir, which).stopat = i;
                    break;
                }
            }
            let stopat = self.stem(xdir, which).stopat;
            push_nums(prep, &[self.stem(xdir, snapto).cvtindex, stopat, 2]);
            prep.push(CALL);
            if xdir {
                push_nums(prep, &[3, 70]);
                prep.push(SROUND);
            } else {
                push_num(prep, 3);
            }
            prep.push(CALL);
        } else {
            push_num(prep, 3);
            prep.push(CALL);
        }
    }

    /// `normalize_stems`.
    fn normalize_stems(&mut self, prep: &mut Vec<u8>, xdir: bool) {
        if self.stem(xdir, Snap::Main).width == -1.0 {
            return;
        }
        self.stem_mut(xdir, Snap::Main).snapto = None;
        prep.push(if xdir { SVTCA_X } else { SVTCA_Y });
        push_num(prep, self.stem(xdir, Snap::Main).cvtindex);
        prep.push(DUP);
        prep.push(0x45);
        self.normalize_stem(prep, xdir, Snap::Main);
        prep.push(0x44);
        let main_w = self.stem(xdir, Snap::Main).width;
        let cnt = self.others(xdir).len();
        let mut i = 0;
        while i < cnt && self.others(xdir)[i].width < main_w {
            i += 1;
        }
        let t = i as i64 - 1;
        let mut k = t;
        while k >= 0 {
            let ku = k as usize;
            self.stem_mut(xdir, Snap::Other(ku)).snapto = Some(if k == t { Snap::Main } else { Snap::Other(ku + 1) });
            push_num(prep, self.stem(xdir, Snap::Other(ku)).cvtindex);
            prep.push(DUP);
            prep.push(0x45);
            self.normalize_stem(prep, xdir, Snap::Other(ku));
            prep.push(0x44);
            k -= 1;
        }
        for ku in (t + 1) as usize..cnt {
            self.stem_mut(xdir, Snap::Other(ku)).snapto = Some(if ku as i64 == t + 1 { Snap::Main } else { Snap::Other(ku - 1) });
            push_num(prep, self.stem(xdir, Snap::Other(ku)).cvtindex);
            prep.push(DUP);
            prep.push(0x45);
            self.normalize_stem(prep, xdir, Snap::Other(ku));
            prep.push(0x44);
        }
    }

    /// `init_prep`.
    fn init_prep(&mut self) {
        let mut prep: Vec<u8> = vec![
            0xb8, 0x01, 0xff, 0x85, 0xb0, 0x01, 0x8d, 0x00, 0x4b, 0xb0, 0x08, 0x50, 0x58, 0xb1, 0x01, 0x01,
            0x8e, 0x59, 0xb1, 0x46, 0x06, 0x2b, 0x58, 0x21, 0xb0, 0x10, 0x59, 0x4b, 0xb0, 0x14, 0x52, 0x58,
            0x21, 0xb0, 0x80, 0x59, 0x1d,
        ];
        if self.cvt_done && self.fpgm_done {
            self.use_family_blues(&mut prep);
            // Stems normalized in monochrome mode only.
            push_num(&mut prep, 6);
            prep.push(CALL);
            prep.push(0x5c);
            prep.push(0x58);
            self.normalize_stems(&mut prep, false);
            self.normalize_stems(&mut prep, true);
            prep.push(0x59);
        }
        if self.fpgm_done {
            push_num(&mut prep, 20);
            prep.push(CALL);
        }
        let tab = self.tables.prep.get_or_insert_with(Vec::new);
        if tab.is_empty() || (tab.len() < prep.len() && prep[..tab.len()] == tab[..]) {
            *tab = prep;
            self.prep_done = true;
        } else {
            self.prep_done = tab.len() >= prep.len() && tab[..prep.len()] == prep[..];
            if !self.prep_done {
                eprintln!("Can't insert 'prep': There exists a 'prep' code incompatible with FontForge's. It can't be guaranteed it will work well. It is suggested to allow FontForge to insert its code and then append user's own.");
            }
        }
    }

    /// `init_maxp`.
    fn init_maxp(&mut self) {
        let tab = self.tables.maxp.get_or_insert_with(Vec::new);
        if tab.len() < 32 {
            tab.resize(32, 0);
        }
        let word = |t: &[u8], k: usize| u16::from_be_bytes([t[2 * k], t[2 * k + 1]]);
        let (mut zones, mut twpts, mut store, mut fdefs, mut stack) = (word(tab, 7), word(tab, 8), word(tab, 9), word(tab, 10), word(tab, 12));
        if self.fpgm_done && zones < 2 {
            zones = 2;
        }
        if self.fpgm_done && twpts < 1 {
            twpts = 1;
        }
        if self.fpgm_done && self.prep_done && store < 2 {
            store = 2;
        }
        if self.fpgm_done && fdefs < 22 {
            fdefs = 22;
        }
        if (stack as usize) < STACK_DEPTH {
            stack = STACK_DEPTH as u16;
        }
        for (k, v) in [(7, zones), (8, twpts), (9, store), (10, fdefs), (12, stack)] {
            tab[2 * k..2 * k + 2].copy_from_slice(&v.to_be_bytes());
        }
    }
}

// ------------------------------------------------------------ pushes

/// `pushheader`.
fn push_header(out: &mut Vec<u8>, isword: bool, tot: usize) {
    if isword {
        if tot > 8 {
            out.push(0x41);
            out.push(tot as u8);
        } else {
            out.push(0xb8 + (tot as u8 - 1));
        }
    } else if tot > 8 {
        out.push(0x40);
        out.push(tot as u8);
    } else {
        out.push(0xb0 + (tot as u8 - 1));
    }
}

/// `addpoint`.
fn add_point(out: &mut Vec<u8>, isword: bool, pt: i32) {
    if isword {
        out.push((pt >> 8) as u8);
        out.push((pt & 0xff) as u8);
    } else {
        out.push(pt as u8);
    }
}

/// `pushpoint` (`pushnum`).
fn push_num(out: &mut Vec<u8>, pt: i32) {
    let w = !(0..=255).contains(&pt);
    push_header(out, w, 1);
    add_point(out, w, pt);
}

/// `pushpoints` (`pushnums`, and `pushpointstem` for two).
fn push_nums(out: &mut Vec<u8>, pts: &[i32]) {
    let isword = pts.iter().any(|&p| !(0..=255).contains(&p));
    let mut pts = pts;
    if pts.len() > 255 && !isword {
        push_nums(out, &pts[..255]);
        pts = &pts[255..];
    }
    push_header(out, isword, pts.len());
    pts.iter().for_each(|&p| add_point(out, isword, p));
}

/// `pushF26Dot6`.
fn push_f26dot6(out: &mut Vec<u8>, num: f64) {
    let negative = num < 0.0;
    let num = num.abs() * 64.0;
    let a = rint(num) as i32;
    let elems = [a % 65536, (rint(a as f64 / 65536.0) as i32) % 65536, 16384];
    if elems[1] != 0 {
        push_nums(out, &elems);
        out.extend([DUP, MUL, MUL, ADD]);
    } else {
        push_num(out, elems[0]);
    }
    if negative {
        out.push(NEG);
    }
}

/// `EF2Dot14`.
fn ef2dot14(num: f64) -> i32 {
    rint(num * 16384.0) as i32
}

/// `instructpoints`.
fn instruct_points(out: &mut Vec<u8>, pts: &[i32], command: u8) {
    let use_sloop = matches!(command, SHP_RP1 | SHP_RP2 | SHPIX | IP | FLIPPT | ALIGNRP) && pts.len() > 3;
    let n = pts.len().min(STACK_DEPTH - 1);
    push_nums(out, &pts[..n]);
    if use_sloop {
        out.extend([DEPTH, SLOOP, command]);
    } else {
        (0..n).for_each(|_| out.push(command));
    }
    if pts.len() >= STACK_DEPTH {
        instruct_points(out, &pts[STACK_DEPTH - 1..], command);
    }
}

// ------------------------------------------------------- the glyph context

/// A line through two points (`PointVector`).
#[derive(Clone, Copy, Debug, Default)]
struct PointVector {
    pd1: usize,
    pd2: usize,
    done: i32,
}

/// `DiagPointInfo`: the diagonals a point is positioned against.
#[derive(Clone, Copy, Debug, Default)]
struct DiagPointInfo {
    line: [PointVector; 2],
    count: usize,
}

/// `struct __edge`.
#[derive(Clone, Debug, Default)]
struct Edge {
    base: f64,
    refpt: i32,
    refscore: i32,
    others: Vec<i32>,
}

/// `InstrCt`.
struct Ct<'a> {
    gic: &'a mut Gic,
    gd: GlyphData,
    width: f64,
    pt: Vec<u8>,
    contourends: Vec<i32>,
    clockwise: Vec<bool>,
    ptcnt: usize,
    bp: Vec<Bp>,
    touched: Vec<u8>,
    affected: Vec<u8>,
    diagcnt: usize,
    diagstems: Vec<usize>,
    diagpts: Vec<DiagPointInfo>,
    xdir: bool,
    cdir: bool,
    edge: Edge,
    rp0: i32,
}

fn prev_on_contour(ce: &[i32], p: i32) -> i32 {
    if p == 0 {
        return ce[0];
    }
    let mut i = 0;
    while ce[i + 1] != -1 {
        if ce[i] + 1 == p {
            return ce[i + 1];
        }
        i += 1;
    }
    p - 1
}

fn next_on_contour(ce: &[i32], p: i32) -> i32 {
    let mut i = 0;
    while ce[i] != -1 {
        if ce[i] == p {
            return if i == 0 { 0 } else { ce[i - 1] + 1 };
        }
        i += 1;
    }
    p + 1
}

fn co_x(b: Bp, xdir: bool) -> f64 {
    if xdir { b.x } else { b.y }
}

impl Ct<'_> {
    fn ce(&self) -> &[i32] {
        &self.contourends
    }
    fn flag(&self) -> u8 {
        if self.xdir { TF_X } else { TF_Y }
    }
    fn bpc(&self, p: i32) -> f64 {
        co_x(self.bp[p as usize], self.xdir)
    }
    fn sp(&self, p: Pid) -> &Sp {
        &self.gd.sp.p[p]
    }
    fn ttf(&self, p: Pid) -> usize {
        self.gd.ttfindex[p]
    }
    fn ncp(&self, p: Pid) -> usize {
        self.gd.nextcpindex[p]
    }
    fn next_pt(&self, p: Pid) -> Option<Pid> {
        self.sp(p).next.map(|s| self.gd.sp.s[s].to)
    }
    fn prev_pt(&self, p: Pid) -> Option<Pid> {
        self.sp(p).prev.map(|s| self.gd.sp.s[s].from)
    }
    /// Whether TrueType point `p` is an on-curve point of the glyph data.
    fn oncurve(&self, p: i32) -> bool {
        // When GlyphDataBuild dropped zero-length splines the glyph data has
        // fewer points than the numbering here, and the C reads past them.
        self.gd.points.get(p as usize).is_some_and(|q| q.sp.is_some())
    }

    fn same_angle_(&self, p: i32, angle: f64) -> bool {
        let ce = self.ce();
        let (pp, np) = (prev_on_contour(ce, p) as usize, next_on_contour(ce, p) as usize);
        let b = &self.bp;
        let p = p as usize;
        let mut pt = (b[p].y - b[pp].y).atan2(b[p].x - b[pp].x);
        let mut nt = (b[np].y - b[p].y).atan2(b[np].x - b[p].x);
        pt = (pt - angle).abs();
        nt = (nt - angle).abs();
        while pt > FF_PI {
            pt -= 2.0 * FF_PI;
        }
        while nt > FF_PI {
            nt -= 2.0 * FF_PI;
        }
        pt.abs() <= 0.087 || nt.abs() <= 0.087
    }

    fn same_angle(&self, p: i32, angle: f64) -> bool {
        self.same_angle_(p, angle) || self.same_angle_(p, angle + FF_PI)
    }

    fn is_extremum_(&self, xdir: bool, sp: Pid) -> bool {
        let p = self.sp(sp);
        !p.nonextcp && !p.noprevcp && if xdir { p.nextcp.x == p.me.x && p.prevcp.x == p.me.x } else { p.nextcp.y == p.me.y && p.prevcp.y == p.me.y }
    }

    fn is_extremum(&self, xdir: bool, p: i32, sp: Pid) -> bool {
        let mut ret = self.is_extremum_(xdir, sp);
        if self.ncp(sp) as i32 == p && self.sp(sp).next.is_some() {
            ret = ret || self.is_extremum_(xdir, self.next_pt(sp).unwrap());
        } else if self.ttf(sp) as i32 != p && self.sp(sp).prev.is_some() {
            ret = ret || self.is_extremum_(xdir, self.prev_pt(sp).unwrap());
        }
        ret
    }

    fn is_corner_extremum(&self, xdir: bool, p: i32) -> bool {
        let ce = self.ce();
        let (pp, np) = (self.bp[prev_on_contour(ce, p) as usize], self.bp[next_on_contour(ce, p) as usize]);
        let c = self.bp[p as usize];
        if xdir {
            (pp.x > c.x && np.x > c.x) || (pp.x < c.x && np.x < c.x)
        } else {
            (pp.y > c.y && np.y > c.y) || (pp.y < c.y && np.y < c.y)
        }
    }

    fn is_angle_point(&self, sp: Pid) -> bool {
        let p = self.ttf(sp);
        if self.sp(sp).pointtype != Pt::Corner || p == 0xffff {
            return false;
        }
        let ce = self.ce();
        let p = p as i32;
        let (pp, np) = (prev_on_contour(ce, p) as usize, next_on_contour(ce, p) as usize);
        let b = &self.bp;
        let p = p as usize;
        let pt = (b[p].y - b[pp].y).atan2(b[p].x - b[pp].x);
        let nt = (b[np].y - b[p].y).atan2(b[np].x - b[p].x);
        (pt - nt).abs() > 0.261
    }

    fn is_inflection_point(&self, sp: Pid) -> bool {
        const TH: f64 = 1e-9;
        if self.is_angle_point(sp) {
            return false;
        }
        if self.prev_pt(sp) == Some(sp) {
            return false;
        }
        let curv = |s: Sid, t: f64| spline_curvature(&self.gd.sp.s[s], t);
        let sp_prev = self.sp(sp).prev;
        let mut prev = sp_prev;
        let mut inn = 0.0f64;
        while let Some(pv) = prev {
            if inn.abs() >= TH {
                break;
            }
            inn = curv(pv, 1.0);
            if inn.abs() < TH {
                inn = curv(pv, 0.0);
            }
            if inn.abs() < TH {
                prev = self.sp(self.gd.sp.s[pv].from).prev;
            }
            if prev.is_some_and(|p| self.is_angle_point(self.gd.sp.s[p].to)) || prev == sp_prev {
                break;
            }
        }
        let sp_next = self.sp(sp).next;
        let mut next = sp_next;
        let mut out = 0.0f64;
        while let Some(nx) = next {
            if out.abs() >= TH {
                break;
            }
            out = curv(nx, 0.0);
            if out.abs() < TH {
                out = curv(nx, 1.0);
            }
            if out.abs() < TH {
                next = self.sp(self.gd.sp.s[nx].to).next;
            }
            if next.is_some_and(|n| self.is_angle_point(self.gd.sp.s[n].from)) || next == sp_next {
                break;
            }
        }
        if inn == 0.0 || out == 0.0 || (prev != sp_prev && next != sp_next) {
            return false;
        }
        (inn / inn.abs()) * (out / out.abs()) < 0.0
    }

    /// `RunOnPoints` with `search_edge`.
    fn run_on_points(&mut self, contour_direction: i32) {
        let mut done = vec![false; self.ptcnt];
        let sets: Vec<Ss> = self.gd.sp.sets.iter().flatten().copied().collect();
        for (c, ss) in sets.iter().enumerate() {
            self.cdir = self.clockwise.get(c).copied().unwrap_or(false);
            if (contour_direction == EXTERNAL_CONTOURS && !self.cdir) || (contour_direction == 2 && self.cdir) {
                continue;
            }
            let mut sp = ss.first;
            loop {
                let (ttf, ncp) = (self.ttf(sp), self.ncp(sp));
                let p = self.sp(sp).clone();
                let mut visit = |me: &mut Self, q: usize| {
                    if q < done.len() && !done[q] {
                        me.search_edge(q as i32, sp);
                        done[q] = true;
                    }
                };
                if ttf != 0xffff {
                    if !p.noprevcp {
                        let q = prev_on_contour(&self.contourends, ttf as i32) as usize;
                        visit(self, q);
                    }
                    visit(self, ttf);
                    if !p.nonextcp {
                        visit(self, ncp);
                    }
                } else if !p.nonextcp {
                    let q = prev_on_contour(&self.contourends, ncp as i32) as usize;
                    visit(self, q);
                    visit(self, ncp);
                }
                let Some(n) = self.next_pt(sp) else { break };
                sp = n;
                if sp == ss.first {
                    break;
                }
            }
        }
    }

    /// `value_point`.
    fn value_point(&self, p: i32, sp: Pid, fudge: f64) -> i32 {
        let mut score = 0;
        let em = self.gic.em;
        if self.is_corner_extremum(self.xdir, p) || self.is_extremum(self.xdir, p, sp) {
            score += 4;
        }
        if self.same_angle(p, if self.xdir { 0.5 * FF_PI } else { 0.0 }) {
            score += 1;
        }
        if p == self.ttf(sp) as i32 && self.is_angle_point(sp) {
            score += 1;
        }
        if INTERPOLATE_MORE_STRONG && fudge > (em as f64 / EDGE_FUZZ + 0.0001) && self.is_extremum(!self.xdir, p, sp) {
            score += 1;
        }
        if self.is_inflection_point(sp) {
            score += 1;
        }
        if score != 0 && self.oncurve(p) {
            score += 2;
        }
        if score == 0 {
            return 0;
        }
        if self.diagpts[p as usize].count > 0 {
            score += 9;
        }
        if self.touched[p as usize] & self.flag() != 0 {
            score += 26;
        }
        score
    }

    /// `search_edge`.
    fn search_edge(&mut self, mut p: i32, sp: Pid) {
        let fudge = self.gic.fudge;
        let coord = self.bpc(p);
        if (coord - self.edge.base).abs() > fudge {
            return;
        }
        let score = self.value_point(p, sp, fudge);
        if score == 0 {
            return;
        }
        if self.edge.refpt == -1 {
            self.edge.refpt = p;
            self.edge.refscore = score;
            return;
        }
        let refcoord = self.bpc(self.edge.refpt);
        if score > self.edge.refscore || (score == self.edge.refscore && (coord - self.edge.base).abs() < (refcoord - self.edge.base).abs()) {
            let tmp = self.edge.refpt;
            self.edge.refpt = p;
            self.edge.refscore = score;
            p = tmp;
        }
        if p != -1 && (self.touched[p as usize] | self.affected[p as usize]) & self.flag() == 0 {
            self.edge.others.push(p);
        }
    }

    /// `StemPreferredForPoint`.
    fn stem_preferred_for_point(&self, pd: usize, stem: usize, is_next: bool) -> i32 {
        let p = &self.gd.points[pd];
        let (stems, isl) = if is_next { (&p.nextstems, &p.next_is_l) } else { (&p.prevstems, &p.prev_is_l) };
        let st = &self.gd.stems[stem];
        let mut bestoff = 1e4;
        let mut best = 0;
        for (i, &s) in stems.iter().enumerate() {
            let t = &self.gd.stems[s];
            if t.toobig > st.toobig || t.unit.x != st.unit.x || t.unit.y != st.unit.y {
                continue;
            }
            let bp = if isl[i] { t.left } else { t.right };
            let off = (p.base.x - bp.x).mul_add(st.l_to_r.x, (p.base.y - bp.y) * st.l_to_r.y).abs();
            if off < bestoff || (real_near(off, bestoff) && s == stem) {
                best = i;
                bestoff = off;
            }
        }
        if best < stems.len() && stems[best] == stem {
            best as i32
        } else {
            -1
        }
    }

    /// `has_valid_dstem`.
    fn has_valid_dstem(&self, pd: usize, next: bool) -> i32 {
        let p = &self.gd.points[pd];
        let list = if next { &p.nextstems } else { &p.prevstems };
        list.iter()
            .position(|&s| {
                let t = &self.gd.stems[s];
                t.toobig == 0 && t.lpcnt > 1 && t.rpcnt > 1 && t.unit.x.abs() > 0.05 && t.unit.y.abs() > 0.05
            })
            .map_or(-1, |i| i as i32)
    }

    fn refidx(&self, stem: usize, is_l: bool) -> i32 {
        let s = &self.gd.stems[stem];
        if is_l { s.leftidx } else { s.rightidx }
    }

    fn set_refidx(&mut self, stem: usize, is_l: bool, v: i32) {
        let s = &mut self.gd.stems[stem];
        if is_l {
            s.leftidx = v;
        } else {
            s.rightidx = v;
        }
    }

    /// `assign_points_to_edge`; `owner` holds the reference index.
    fn assign_points_to_edge(&mut self, stem: usize, is_l: bool, owner: usize) {
        let flag = if real_near(self.gd.stems[stem].unit.y, 1.0) { TF_X } else { TF_Y };
        // Once set, the C never clears it for the following points.
        let mut dint_inner = false;
        for i in 0..self.gd.realcnt {
            let previdx = self.stem_preferred_for_point(i, stem, false);
            let nextidx = self.stem_preferred_for_point(i, stem, true);
            if self.gd.points[i].ticked || (previdx == -1 && nextidx == -1) {
                continue;
            }
            self.gd.points[i].ticked = true;
            let st = &self.gd.stems[stem];
            let pd = &self.gd.points[i];
            if self.diagcnt > 0 && ((st.unit.y == 1.0 && pd.x_corner == 2) || (st.unit.x == 1.0 && pd.y_corner == 2)) {
                dint_inner = self.has_valid_dstem(i, true) != -1 && self.has_valid_dstem(i, false) != -1;
            }
            let pd = &self.gd.points[i];
            let test_l = if nextidx != -1 { pd.next_is_l[nextidx as usize] } else { pd.prev_is_l[previdx as usize] };
            let t = pd.ttfindex;
            if test_l == is_l && !dint_inner && self.touched[t] & flag == 0 && self.affected[t] & flag == 0 {
                self.edge.others.push(t as i32);
                if self.refidx(owner, is_l) == -1 {
                    self.set_refidx(owner, is_l, t as i32);
                }
            }
        }
    }

    /// `init_stem_edge`.
    fn init_stem_edge(&mut self, stem: usize, is_l: bool) {
        let st = &self.gd.stems[stem];
        let left = if st.unit.x == 0.0 { st.left.x } else { st.left.y };
        let right = if st.unit.x == 0.0 { st.right.x } else { st.right.y };
        self.edge = Edge { base: if is_l { left } else { right }, refpt: -1, refscore: 0, others: Vec::new() };
        let r = self.refidx(stem, is_l);
        if r != -1 {
            let rpd = &self.gd.points[r as usize];
            let st = &self.gd.stems[stem];
            if self.diagcnt > 0
                && ((st.unit.y == 1.0 && rpd.x_corner == 2) || (st.unit.x == 1.0 && rpd.y_corner == 2))
                && self.has_valid_dstem(r as usize, true) != -1
                && self.has_valid_dstem(r as usize, false) != -1
            {
                self.set_refidx(stem, is_l, -1);
            }
        }
        for i in 0..self.gd.realcnt {
            self.gd.points[i].ticked = false;
        }
        self.assign_points_to_edge(stem, is_l, stem);
        let deps = self.gd.stems[stem].dependent.clone();
        for d in deps {
            if d.dep_type == b'a' && d.lbase == is_l {
                let r = self.refidx(stem, is_l);
                self.set_refidx(d.stem, is_l, r);
                // The C passes the master's index pointer on.
                self.assign_points_to_edge(d.stem, is_l, stem);
            }
        }
        self.edge.refpt = self.refidx(stem, is_l);
    }

    /// `init_edge`.
    fn init_edge(&mut self, base: f64, contour_direction: i32) {
        self.edge = Edge { base, refpt: -1, refscore: 0, others: Vec::new() };
        self.run_on_points(contour_direction);
    }

    /// `optimize_segment`.
    fn optimize_segment(&mut self, segstart: usize, segend: usize) {
        if segstart == segend {
            return;
        }
        let flag = self.flag();
        self.edge.others[segstart..=segend].sort_unstable();
        let seg: Vec<i32> = self.edge.others[segstart..=segend].to_vec();
        let ondiags = seg.iter().any(|&o| self.diagpts[o as usize].count > 0);
        if ondiags {
            for &o in &seg {
                if self.diagpts[o as usize].count == 0 {
                    self.affected[o as usize] |= flag;
                }
            }
        } else {
            let mut local = seg.iter().copied().find(|&o| self.oncurve(o)).unwrap_or(-1);
            if seg.contains(&self.edge.refpt) {
                local = self.edge.refpt;
            }
            if local == -1 {
                local = seg[0];
            }
            for &o in &seg {
                if o != local {
                    self.affected[o as usize] |= flag;
                }
            }
        }
    }

    /// `optimize_edge`.
    fn optimize_edge(&mut self) {
        let flag = self.flag();
        let refpt = self.edge.refpt;
        if self.edge.others.is_empty() {
            return;
        }
        self.edge.others.push(refpt);
        let othercnt = self.edge.others.len();
        let mut next = 0;
        while next < othercnt {
            let segstart = next;
            let mut p = self.edge.others[next];
            next += 1;
            loop {
                if next >= othercnt {
                    break;
                }
                let want = next_on_contour(&self.contourends, p);
                let Some(i) = self.edge.others[next..].iter().position(|&o| o == want) else { break };
                let i = i + next;
                p = self.edge.others[i];
                self.edge.others[i] = self.edge.others[next];
                self.edge.others[next] = p;
                next += 1;
            }
            p = self.edge.others[segstart];
            loop {
                if next >= othercnt {
                    break;
                }
                let want = prev_on_contour(&self.contourends, p);
                let Some(i) = self.edge.others[next..].iter().position(|&o| o == want) else { break };
                let i = i + next;
                p = self.edge.others[i];
                self.edge.others[i] = self.edge.others[next];
                self.edge.others[next] = p;
                next += 1;
            }
            self.optimize_segment(segstart, next - 1);
        }
        let kept: Vec<i32> = self.edge.others.iter().copied().filter(|&o| self.affected[o as usize] & flag == 0 && o != refpt).collect();
        self.edge.others = kept;
        self.edge.others.sort_unstable();
    }

    /// `optimize_blue`.
    fn optimize_blue(&mut self) {
        let flag = self.flag();
        if self.edge.others.is_empty() {
            return;
        }
        let mut tosnap = vec![false; self.ptcnt];
        let others = self.edge.others.clone();
        for &o in &others {
            if self.diagpts[o as usize].count > 0 {
                continue;
            }
            for forward in [true, false] {
                if forward || self.affected[o as usize] & flag == 0 {
                    let step = |c: i32| if forward { next_on_contour(&self.contourends, c) } else { prev_on_contour(&self.contourends, c) };
                    let mut curr = step(o);
                    while curr != o {
                        let coord = self.bpc(curr);
                        if (self.edge.base - coord).abs() > self.gic.fudge {
                            break;
                        }
                        if (self.touched[curr as usize] | self.affected[curr as usize]) & flag != 0 || tosnap[curr as usize] {
                            self.affected[o as usize] |= flag;
                            break;
                        }
                        curr = step(curr);
                    }
                }
                if forward && self.affected[o as usize] & flag != 0 {
                    break;
                }
            }
            if self.affected[o as usize] & flag == 0 {
                tosnap[o as usize] = true;
            }
        }
        // Any affected flag drops the point, as in the C.
        let kept: Vec<i32> = self.edge.others.iter().copied().filter(|&o| self.affected[o as usize] == 0).collect();
        self.edge.others = kept;
    }

    /// `optimize_strongpts_step1`.
    fn optimize_strongpts_step1(&mut self) {
        if self.edge.others.is_empty() {
            return;
        }
        let mut tocull = vec![false; self.ptcnt];
        for &pt in &self.edge.others {
            let b = self.bp[pt as usize];
            let pn = next_on_contour(&self.contourends, pt);
            let pp = prev_on_contour(&self.contourends, pt);
            let (bn, bpp) = (self.bp[pn as usize], self.bp[pp as usize]);
            if self.oncurve(pt) || self.is_corner_extremum(self.xdir, pt) {
                continue;
            }
            if self.oncurve(pn) && (b.x == bn.x || b.y == bn.y) {
                tocull[pt as usize] = true;
            }
            if self.oncurve(pp) && (b.x == bpp.x || b.y == bpp.y) {
                tocull[pt as usize] = true;
            }
        }
        self.edge.others.retain(|&o| !tocull[o as usize]);
    }

    /// `optimize_strongpts_step2`.
    fn optimize_strongpts_step2(&mut self) {
        let flag = self.flag();
        if self.edge.others.is_empty() {
            return;
        }
        let n = self.ptcnt;
        let (mut toinstr, mut tocull, mut tocheck) = (vec![false; n], vec![false; n], vec![false; n]);
        self.edge.others.iter().for_each(|&o| tocheck[o as usize] = true);
        for pass in 0..2 {
            for i in 0..self.edge.others.len() {
                let pt = self.edge.others[i];
                let pt_coord = self.bpc(pt);
                if pass == 0 && self.oncurve(pt) {
                    continue;
                }
                if tocull[pt as usize] || toinstr[pt as usize] {
                    continue;
                }
                let mut res = [(false, 0i32, 0i32, 0i32, 0i32); 2];
                for forward in 0..2 {
                    let mut closed = false;
                    let (mut pt_max, mut pt_min) = (pt, pt);
                    let (mut coord_max, mut coord_min) = (pt_coord, pt_coord);
                    let step = |c: i32| if forward == 1 { next_on_contour(&self.contourends, c) } else { prev_on_contour(&self.contourends, c) };
                    let mut curr = step(pt);
                    while curr != pt {
                        let coord = self.bpc(curr);
                        if (self.edge.base - coord).abs() > self.gic.fudge {
                            break;
                        }
                        let tf = (self.touched[curr as usize] | self.affected[curr as usize]) & flag != 0;
                        if tf || tocheck[curr as usize] {
                            if coord > coord_max {
                                coord_max = coord;
                                pt_max = curr;
                            } else if coord == coord_max && curr < pt_max {
                                pt_max = curr;
                            }
                            if coord < coord_min {
                                coord_min = coord;
                                pt_min = curr;
                            } else if coord == coord_min && curr < pt_min {
                                pt_min = curr;
                            }
                            closed = true;
                        }
                        if tf || toinstr[curr as usize] {
                            break;
                        }
                        curr = step(curr);
                    }
                    // The C keeps the extremes in ints.
                    res[forward] = (closed, pt_max, pt_min, coord_max as i32, coord_min as i32);
                }
                let (prev_closed, prev_pt_max, prev_pt_min, prev_coord_max, prev_coord_min) = res[0];
                let (next_closed, next_pt_max, next_pt_min, next_coord_max, next_coord_min) = res[1];
                let (pmax, pmin, nmax, nmin) = (prev_coord_max as f64, prev_coord_min as f64, next_coord_max as f64, next_coord_min as f64);
                if prev_closed
                    && next_closed
                    && ((pmax >= pt_coord && pt != prev_pt_max && nmin <= pt_coord && pt != next_pt_min) || (pmin <= pt_coord && pt != prev_pt_min && nmax >= pt_coord && pt != next_pt_max))
                {
                    tocull[pt as usize] = true;
                } else {
                    toinstr[pt as usize] = true;
                }
            }
        }
        self.edge.others.retain(|&o| !tocull[o as usize]);
    }

    /// `finish_edge`.
    fn finish_edge(&mut self, command: u8) {
        if std::env::var_os("FONTWORKS_AI_DEBUG").is_some() {
            let aff: Vec<String> = (0..self.ptcnt).filter(|&i| self.affected[i] != 0).map(|i| format!("{i}:{}", self.affected[i])).collect();
            let tch: Vec<String> = (0..self.ptcnt).filter(|&i| self.touched[i] & 7 != 0).map(|i| format!("{i}:{}", self.touched[i] & 7)).collect();
            let oth: Vec<String> = self.edge.others.iter().map(|o| o.to_string()).collect();
            eprintln!("FINISH base {} ref {} xdir {} others {} | affected {} | touched {}", crate::ffscript::format_g(self.edge.base), self.edge.refpt, self.xdir as i32, oth.join(" "), aff.join(" "), tch.join(" "));
        }
        self.optimize_edge();
        if self.edge.others.is_empty() {
            return;
        }
        let others = std::mem::take(&mut self.edge.others);
        instruct_points(&mut self.pt, &others, command);
        let flag = self.flag();
        others.iter().for_each(|&o| self.touched[o as usize] |= flag);
    }

    /// `mark_startenddones`.
    fn mark_startenddones(&mut self, stem: usize, is_l: bool) {
        if is_l {
            self.gd.stems[stem].ldone = true;
        } else {
            self.gd.stems[stem].rdone = true;
        }
        let deps = self.gd.stems[stem].dependent.clone();
        for d in deps {
            if d.dep_type == b'a' && d.lbase == is_l {
                if is_l {
                    self.gd.stems[d.stem].ldone = true;
                } else {
                    self.gd.stems[d.stem].rdone = true;
                }
            }
        }
    }

    /// `build_cvt_stem`.
    fn build_cvt_stem(&self, width: f64) -> StdStem {
        let em = self.gic.em;
        let mut s = StdStem { width: rint(width.abs()) as i32 as f64, cvtindex: 0, snapto: self.gic.cvt_seek_stem(self.xdir, width, false), stopat: 32767 };
        for i in 7..32768 {
            let parent = self.gic.compute_stem_width(self.xdir, self.gic.stem(self.xdir, s.snapto.unwrap()), em, i);
            let me = self.gic.compute_stem_width(self.xdir, &s, em, i);
            if parent != me {
                s.stopat = i;
                break;
            }
        }
        s
    }

    fn all_done(&self) -> bool {
        self.gic.cvt_done && self.gic.fpgm_done && self.gic.prep_done
    }

    fn std_w(&self) -> f64 {
        self.gic.stem(self.xdir, Snap::Main).width
    }

    /// `maintain_black_dist`.
    fn maintain_black_dist(&mut self, width: f64, refpt: i32, chg_rp0: bool) {
        if let Some(c) = self.gic.cvt_seek_stem(self.xdir, width, true) {
            let ci = self.gic.stem(self.xdir, c).cvtindex;
            push_nums(&mut self.pt, &[refpt, ci]);
            // The C swaps the two non-rp0 forms here.
            self.pt.push(if self.all_done() { if chg_rp0 { MIRP_RP0_MIN_BLACK } else { MIRP_MIN_BLACK } } else if chg_rp0 { MIRP_MIN_RND_BLACK } else { MIRP_RP0_MIN_RND_BLACK });
        } else if self.all_done() && self.std_w() != -1.0 {
            let s = self.build_cvt_stem(width);
            let ci = self.gic.stem(self.xdir, s.snapto.unwrap()).cvtindex;
            push_nums(&mut self.pt, &[self.edge.refpt, ci, chg_rp0 as i32, s.stopat, 4]);
            self.pt.push(CALL);
        } else {
            push_num(&mut self.pt, self.edge.refpt);
            self.pt.push(if chg_rp0 { MDRP_RP0_MIN_RND_BLACK } else { MDRP_MIN_RND_BLACK });
        }
    }

    fn touch_ref(&mut self) {
        let f = self.flag();
        self.touched[self.edge.refpt as usize] |= f;
    }

    /// `finish_stem`.
    fn finish_stem(&mut self, stem: Option<usize>, shp_rp1: bool, chg_rp0: bool) {
        let Some(stem) = stem else { return };
        let st = &self.gd.stems[stem];
        let hleft = co_x(st.left, self.xdir);
        let hright = co_x(st.right, self.xdir);
        let mut is_l = (hleft - self.edge.base).abs() < (hright - self.edge.base).abs();
        let basedone = (is_l && st.ldone) || (!is_l && st.rdone);
        let oppdone = (is_l && st.rdone) || (!is_l && st.ldone);
        let reverse = self.xdir && !is_l && !st.ldone && !st.ghost;
        let width = st.width;
        let ghost20 = st.ghost && (st.width == 20.0 || st.width == 21.0);
        if !reverse && !basedone {
            self.touch_ref();
            self.finish_edge(if shp_rp1 { SHP_RP1 } else { SHP_RP2 });
            self.mark_startenddones(stem, is_l);
        }
        if oppdone || ghost20 {
            self.gd.stems[stem].ldone = true;
            self.gd.stems[stem].rdone = true;
            return;
        }
        self.init_stem_edge(stem, !is_l);
        if self.edge.refpt == -1 {
            // Back to the edge skipped to start from the left one.
            if reverse && !basedone {
                self.init_stem_edge(stem, is_l);
                self.touch_ref();
                self.finish_edge(if shp_rp1 { SHP_RP1 } else { SHP_RP2 });
                self.mark_startenddones(stem, is_l);
            }
            return;
        }
        self.maintain_black_dist(width, self.edge.refpt, chg_rp0);
        if reverse {
            is_l = !is_l;
            self.rp0 = self.edge.refpt;
            push_num(&mut self.pt, self.rp0);
            self.pt.push(MDAP_RND);
            self.touch_ref();
            self.finish_edge(SHP_RP1);
            self.mark_startenddones(stem, is_l);
            if !self.gd.stems[stem].rdone {
                self.init_stem_edge(stem, false);
                if self.edge.refpt == -1 {
                    return;
                }
                self.maintain_black_dist(width, self.edge.refpt, chg_rp0);
            }
        }
        if chg_rp0 {
            self.rp0 = self.edge.refpt;
        }
        self.touch_ref();
        self.finish_edge(SHP_RP2);
        self.mark_startenddones(stem, !is_l);
    }

    /// `mark_points_affected`.
    fn mark_points_affected(&mut self, target: usize, opd: usize, next: bool) {
        let step = |me: &Self, pd: usize| -> usize {
            let sp = me.gd.points[pd].sp.unwrap();
            let q = if next { me.next_pt(sp) } else { me.prev_pt(sp) }.unwrap();
            me.gd.ptindex[q]
        };
        let flag = self.flag();
        let em = self.gd.emsize;
        let mut pd = step(self, opd);
        while self.gd.is_stem_assigned_to_point(pd, target, !next).is_none() {
            let p = &self.gd.points[pd];
            let sp = p.sp.unwrap();
            if p.ttfindex < self.gd.realcnt && self.value_point(p.ttfindex as i32, sp, em) != 0 {
                let t = self.gd.points[pd].ttfindex;
                self.affected[t] |= flag;
            }
            if !self.sp(sp).noprevcp {
                let cpidx = self.ncp(self.prev_pt(sp).unwrap());
                let t = self.gd.points[cpidx].ttfindex;
                if self.value_point(t as i32, sp, em) != 0 {
                    self.affected[t] |= flag;
                }
            }
            if !self.sp(sp).nonextcp {
                let cpidx = self.ncp(sp);
                let t = self.gd.points[cpidx].ttfindex;
                if self.value_point(t as i32, sp, em) != 0 {
                    self.affected[t] |= flag;
                }
            }
            pd = step(self, pd);
            if pd == opd {
                eprintln!("The ball terminal with a key point at {:.3},{:.3}\nappears to be incorrectly linked to the {} stem", self.gd.points[pd].base.x, self.gd.points[pd].base.y, if self.xdir { "vertical" } else { "horizontal" });
                break;
            }
        }
    }

    /// `finish_serif`.
    fn finish_serif(&mut self, slave: usize, master: usize, lbase: bool, is_ball: bool) {
        let inner_pt = if lbase { self.gd.stems[master].rightidx } else { self.gd.stems[master].leftidx };
        self.init_stem_edge(slave, !lbase);
        if self.edge.refpt == -1 {
            return;
        }
        if self.gic.fpgm_done {
            push_nums(&mut self.pt, &[if is_ball { 0 } else { 64 }, inner_pt, self.edge.refpt, 9]);
            self.pt.push(CALL);
        } else {
            self.pt.push(0x7d);
            push_num(&mut self.pt, self.edge.refpt);
            self.pt.push(MDRP_MIN_RND_BLACK);
            self.pt.push(0x18);
        }
        self.touch_ref();
        self.finish_edge(SHP_RP2);
        self.mark_startenddones(slave, !lbase);
        if !INTERPOLATE_STRONG || !INSTRUCT_BALL_TERMINALS {
            return;
        }
        // Points on ball terminals are kept from interpolation.
        for i in 0..self.gd.stems[slave].chunks.len() {
            let c = self.gd.stems[slave].chunks[i];
            let opd = if lbase { c.r } else { c.l };
            if let (true, Some(opd), Some(m)) = (c.is_ball, opd, c.ball_m) {
                self.mark_points_affected(m, opd, true);
                self.mark_points_affected(m, opd, false);
            }
        }
    }

    /// `link_serifs_to_edge`.
    fn link_serifs_to_edge(&mut self, stem: usize, is_l: bool) {
        if self.gic.fpgm_done {
            // rp0 is set by an fpgm function, so it is unknown here.
            self.rp0 = -1;
            let st = &self.gd.stems[stem];
            let args = [if is_l { st.rightidx } else { st.leftidx }, if is_l { st.leftidx } else { st.rightidx }, 10];
            push_nums(&mut self.pt, &args);
            self.pt.push(CALL);
        } else {
            self.init_stem_edge(stem, !is_l);
            if self.rp0 != self.edge.refpt {
                push_num(&mut self.pt, self.edge.refpt);
                self.pt.push(SRP0);
                self.rp0 = self.edge.refpt;
            }
        }
        let serifs = self.gd.stems[stem].serifs.clone();
        for s in serifs {
            if s.lbase == is_l && ((s.is_ball && INSTRUCT_BALL_TERMINALS) || (!s.is_ball && INSTRUCT_SERIF_STEMS)) {
                self.finish_serif(s.stem, stem, is_l, s.is_ball);
            }
        }
    }

    /// `instruct_serifs`.
    fn instruct_serifs(&mut self, stem: usize) {
        let st = &self.gd.stems[stem];
        if st.leftidx == -1 || st.rightidx == -1 {
            return;
        }
        let wanted = |s: &DependentSerif| !((s.is_ball && !INSTRUCT_BALL_TERMINALS) || (!s.is_ball && !INSTRUCT_SERIF_STEMS));
        let lcnt = st.serifs.iter().filter(|s| wanted(s) && s.lbase).count();
        let rcnt = st.serifs.iter().filter(|s| wanted(s) && !s.lbase).count();
        if self.gd.stems[stem].ldone && lcnt > 0 {
            self.link_serifs_to_edge(stem, true);
        }
        if self.gd.stems[stem].rdone && rcnt > 0 {
            self.link_serifs_to_edge(stem, false);
        }
    }

    /// `instruct_dependent`.
    fn instruct_dependent(&mut self, stem: usize) {
        let deps = self.gd.stems[stem].dependent.clone();
        for d in deps {
            if self.gd.stems[d.stem].master.is_none() {
                continue;
            }
            self.init_stem_edge(d.stem, d.lbase);
            if self.edge.refpt == -1 {
                continue;
            }
            let st = self.gd.stems[stem].clone();
            if d.dep_type == b'i' && st.ldone && st.rdone {
                let rp1 = if self.xdir { st.leftidx } else { st.rightidx };
                let rp2 = if self.xdir { st.rightidx } else { st.leftidx };
                if self.gic.fpgm_done {
                    push_nums(&mut self.pt, &[self.edge.refpt, rp2, rp1, 8]);
                    self.pt.push(CALL);
                } else {
                    push_nums(&mut self.pt, &[self.edge.refpt, rp2, rp1]);
                    self.pt.extend([SRP1, SRP2, DUP, IP, MDAP_RND]);
                }
            } else if d.dep_type == b'm' && ((d.lbase && st.ldone) || (!d.lbase && st.rdone)) {
                let rp = if d.lbase { st.leftidx } else { st.rightidx };
                if rp != self.rp0 {
                    push_num(&mut self.pt, rp);
                    self.pt.push(SRP0);
                    self.rp0 = rp;
                }
                let sl = self.gd.stems[d.stem].clone();
                let (sl0, sr0, tl0, tr0) = (co_x(st.left, self.xdir), co_x(st.right, self.xdir), co_x(sl.left, self.xdir), co_x(sl.right, self.xdir));
                if self.all_done() && self.std_w() != -1.0 && ((sl0 <= tl0 && sr0 >= tr0) || (sl0 >= tl0 && sr0 <= tr0)) {
                    let resolve = |me: &Self, w: f64| -> StdStem {
                        match me.gic.cvt_seek_stem(me.xdir, w, true) {
                            Some(s) => *me.gic.stem(me.xdir, s),
                            None => me.build_cvt_stem(w),
                        }
                    };
                    let std_master = resolve(self, st.width);
                    let std_slave = resolve(self, sl.width);
                    let em = self.gd.emsize as i32;
                    let mut stopat = 32768;
                    let mut j = 7;
                    while j <= stopat {
                        let wm = self.gic.compute_stem_width(self.xdir, &std_master, em, j);
                        let ws = self.gic.compute_stem_width(self.xdir, &std_slave, em, j);
                        if wm != ws {
                            stopat = j;
                        }
                        j += 1;
                    }
                    push_nums(&mut self.pt, &[stopat, self.rp0, self.edge.refpt, 14]);
                    self.pt.push(CALL);
                } else {
                    push_num(&mut self.pt, self.edge.refpt);
                    self.pt.extend([DUP, MDRP_RP0_RND_WHITE, SRP1]);
                }
            } else if d.dep_type == b'a' && ((d.lbase && st.ldone) || (!d.lbase && st.rdone)) {
                if self.edge.refpt != self.rp0 {
                    push_num(&mut self.pt, self.edge.refpt);
                    self.pt.push(SRP0);
                }
            } else {
                continue;
            }
            self.rp0 = self.edge.refpt;
            self.finish_stem(Some(d.stem), true, false);
            if INSTRUCT_SERIF_STEMS || INSTRUCT_BALL_TERMINALS {
                self.instruct_serifs(d.stem);
            }
            self.instruct_dependent(d.stem);
        }
    }
}

// ------------------------------------------------------------ blues and stems

impl Ct<'_> {
    /// `update_blue_pts`.
    fn update_blue_pts(&mut self, idx: usize) {
        let r = self.edge.refpt;
        if r == -1 {
            return;
        }
        let y = |p: i32| self.bp[p as usize].y;
        let b = self.gic.blues[idx];
        if b.highest == -1 || y(r) > y(b.highest) {
            self.gic.blues[idx].highest = r;
        }
        if b.lowest == -1 || y(r) < y(b.lowest) {
            self.gic.blues[idx].lowest = r;
        }
    }

    /// `check_blue_pts`.
    fn check_blue_pts(&mut self) {
        let n = self.gic.bluecnt;
        let y = |me: &Self, p: i32| me.bp[p as usize].y;
        for i in 0..n {
            if self.gic.blues[i].lowest == -1 {
                continue;
            }
            for j in 0..n {
                let (bi, bj) = (self.gic.blues[i], self.gic.blues[j]);
                if i != j && bj.lowest != -1 && segments_overlap(y(self, bi.lowest), y(self, bi.highest), y(self, bj.lowest), y(self, bj.highest)) {
                    // fixup_blue_pts
                    if bi.lowest > bj.lowest {
                        self.gic.blues[i].lowest = bj.lowest;
                    }
                    if bi.highest < bj.highest {
                        self.gic.blues[i].highest = bj.highest;
                    }
                }
            }
        }
    }

    /// `snap_stem_to_blue`.
    fn snap_stem_to_blue(&mut self, stem: usize, idx: usize) -> i32 {
        let blue = self.gic.blues[idx];
        let fuzz = self.gic.bluefuzz as f64;
        let st = &self.gd.stems[stem];
        let (mut is_l, mut base, mut advance) = if blue.overshoot < blue.base && (!st.ghost || st.width == 21.0) { (false, st.right.y, st.left.y) } else { (true, st.left.y, st.right.y) };
        // A fallback for a base edge outside the zone and an advance one inside.
        if !st.ghost && !segments_overlap(base + fuzz, base - fuzz, blue.base, blue.overshoot) && segments_overlap(advance + fuzz, advance - fuzz, blue.base, blue.overshoot) {
            std::mem::swap(&mut base, &mut advance);
            is_l = !is_l;
        }
        let _ = (base, advance);
        let mut ret = 0;
        self.init_stem_edge(stem, is_l);
        if self.edge.refpt == -1 {
            let deps = self.gd.stems[stem].dependent.clone();
            for d in deps {
                // Lets single-edge hints tie features to remote zones.
                if self.gd.stems[stem].ghost {
                    self.gd.stems[d.stem].blue = idx as i32;
                }
                if self.gd.stems[d.stem].blue == idx as i32 {
                    ret += self.snap_stem_to_blue(d.stem, idx);
                }
            }
            return ret;
        }
        self.update_blue_pts(idx);
        self.rp0 = self.edge.refpt;
        let args = [self.edge.refpt, blue.cvtindex, 0];
        if self.gic.fpgm_done {
            push_nums(&mut self.pt, &args);
            self.pt.push(CALL);
        } else {
            push_nums(&mut self.pt, &args[..2]);
            self.pt.push(MIAP_RND);
        }
        self.finish_stem(Some(stem), true, false);
        let deps = self.gd.stems[stem].dependent.clone();
        for d in deps {
            if self.gd.stems[d.stem].blue == idx as i32 {
                ret += self.snap_stem_to_blue(d.stem, idx);
                self.gd.stems[d.stem].master = None;
            }
        }
        if INSTRUCT_SERIF_STEMS || INSTRUCT_BALL_TERMINALS {
            self.instruct_serifs(stem);
        }
        self.instruct_dependent(stem);
        self.update_blue_pts(idx);
        ret + 1
    }

    /// `snap_to_blues`.
    fn snap_to_blues(&mut self) {
        let bluecnt = self.gic.bluecnt;
        let fuzz = self.gic.bluefuzz as f64;
        if bluecnt == 0 {
            return;
        }
        // Baseline first, then bottom zones upwards, then top zones downwards.
        let mut queue = [0usize; 13];
        let mut i = 0;
        while i < bluecnt && self.gic.blues[i].base < 0.0 {
            i += 1;
        }
        queue[0] = i;
        for i in 0..queue[0] {
            queue[i + 1] = i;
        }
        for i in queue[0] + 1..bluecnt {
            queue[i] = bluecnt - i + queue[0];
        }
        for &q in queue.iter().take(bluecnt) {
            let mut therewerestems = 0;
            let list = self.gd.hbundle.as_ref().map(|b| b.stemlist.clone()).unwrap_or_default();
            for st in list {
                let s = &self.gd.stems[st];
                if s.master.is_some() || s.blue != q as i32 || s.ldone || s.rdone {
                    continue;
                }
                therewerestems += self.snap_stem_to_blue(st, q);
            }
            if therewerestems == 0 {
                continue;
            }
            // Points no stem hint snapped.
            let b = self.gic.blues.get(q).copied().unwrap_or_default();
            let base = (b.base + b.overshoot) / 2.0;
            let fudge = self.gic.fudge;
            self.gic.fudge = (base - b.base).abs() + fuzz;
            self.init_edge(base, EXTERNAL_CONTOURS);
            self.optimize_blue();
            self.optimize_edge();
            if self.edge.refpt == -1 {
                self.gic.fudge = fudge;
                continue;
            }
            // The C never sets the cvt index here: entry 0 it is.
            let snap = |me: &mut Self, p: i32| {
                let args = [p, 0, 0];
                if me.gic.fpgm_done {
                    push_nums(&mut me.pt, &args);
                    me.pt.push(CALL);
                } else {
                    push_nums(&mut me.pt, &args[..2]);
                    me.pt.push(MIAP_RND);
                }
                me.touched[p as usize] |= TF_Y;
            };
            let r = self.edge.refpt;
            if (self.touched[r as usize] | self.affected[r as usize]) & TF_Y == 0 {
                self.rp0 = r;
                snap(self, r);
            }
            for o in self.edge.others.clone() {
                self.rp0 = o;
                snap(self, o);
            }
            self.update_blue_pts(q);
            self.edge.others.clear();
            self.gic.fudge = fudge;
        }
        self.check_blue_pts();
    }

    /// `get_counters_cut_in`.
    fn get_counters_cut_in(&self, m1: i32, m2: i32, c1: i32, c2: i32) -> i32 {
        let c = |p: i32| co_x(self.gd.points[p as usize].base, self.xdir);
        let (w1, w2) = (c(m2) - c(m1), c(c2) - c(c1));
        if real_near(w1, w2) {
            return 0;
        }
        let em = self.gic.em as f64;
        let mut i = 7;
        while i < 32768 {
            let s1 = rint((rint(w1.abs()) * i as f64 * 64.0) / em) as i32;
            let s2 = rint((rint(w2.abs()) * i as f64 * 64.0) / em) as i32;
            if (s1 - s2).abs() >= SNAP_THRESHOLD {
                break;
            }
            i += 1;
        }
        i
    }

    /// `geninstrs`: positions one stem relative to the others.
    fn geninstrs(&mut self, stem: usize, prev: Option<usize>, mut lbase: bool) {
        let st = &self.gd.stems[stem];
        if st.ldone && st.rdone {
            return;
        }
        if (lbase && st.rdone) || (!lbase && st.ldone) {
            lbase = !lbase;
        }
        self.init_stem_edge(stem, lbase);
        if self.edge.refpt == -1 {
            lbase = !lbase;
            self.init_stem_edge(stem, lbase);
        }
        if self.edge.refpt == -1 {
            return;
        }
        let mut prev_pos = 0.0;
        if self.rp0 < self.gd.realcnt as i32 && self.rp0 >= 0 {
            prev_pos = co_x(self.gd.points[self.rp0 as usize].base, self.xdir);
        }
        let cur_pos = co_x(self.gd.points[self.edge.refpt as usize].base, self.xdir);
        let (mut c_m_pt1, mut c_m_pt2) = (-1, -1);
        if let Some(pv) = prev {
            if let (Some(pcm), Some(ncm)) = (self.gd.stems[stem].prev_c_m, self.gd.stems[pv].next_c_m) {
                c_m_pt1 = if self.xdir { self.gd.stems[ncm].rightidx } else { self.gd.stems[ncm].leftidx };
                c_m_pt2 = if self.xdir { self.gd.stems[pcm].leftidx } else { self.gd.stems[pcm].rightidx };
            }
        }
        let st = &self.gd.stems[stem];
        let (shp_rp1, chg_rp0);
        if st.ldone || st.rdone {
            push_num(&mut self.pt, self.edge.refpt);
            self.pt.push(MDAP);
            shp_rp1 = true;
            chg_rp0 = (self.xdir && !lbase) || (!self.xdir && lbase);
        } else if !self.xdir {
            push_num(&mut self.pt, self.edge.refpt);
            self.pt.push(MDAP_RND);
            shp_rp1 = true;
            chg_rp0 = false;
        } else if prev.is_none() {
            push_num(&mut self.pt, self.edge.refpt);
            self.pt.push(MDRP_RP0_RND_WHITE);
            shp_rp1 = false;
            chg_rp0 = false;
        } else {
            if self.gic.fpgm_done {
                let pv = prev.unwrap();
                if CONTROL_COUNTERS && c_m_pt1 != -1 && c_m_pt2 != -1 {
                    let cut = self.get_counters_cut_in(c_m_pt1, c_m_pt2, self.rp0, self.edge.refpt);
                    push_nums(&mut self.pt, &[c_m_pt1, c_m_pt2, self.rp0, self.edge.refpt, cut, 15]);
                } else if CONTROL_COUNTERS && self.gd.stems[pv].leftidx != -1 && self.gd.stems[pv].rightidx != -1 {
                    let p = if self.xdir { self.gd.stems[pv].leftidx } else { self.gd.stems[pv].rightidx };
                    push_nums(&mut self.pt, &[p, self.edge.refpt, if cur_pos - prev_pos > self.gic.fudge { 16 } else { 17 }]);
                } else if (cur_pos - prev_pos).abs() > self.gic.fudge {
                    push_nums(&mut self.pt, &[self.edge.refpt, 1]);
                } else {
                    push_nums(&mut self.pt, &[self.edge.refpt, 11]);
                }
                self.pt.push(CALL);
            } else {
                push_num(&mut self.pt, self.edge.refpt);
                self.pt.push(if (cur_pos - prev_pos).abs() > self.gic.fudge { MDRP_RP0_MIN_RND_GREY } else { MDRP_RP0_RND_WHITE });
            }
            shp_rp1 = false;
            chg_rp0 = false;
        }
        self.rp0 = self.edge.refpt;
        self.finish_stem(Some(stem), shp_rp1, chg_rp0);
        if INSTRUCT_SERIF_STEMS || INSTRUCT_BALL_TERMINALS {
            self.instruct_serifs(stem);
        }
        self.instruct_dependent(stem);
    }

    /// `HStemGeninst`: the stems blues did not take, between blues.
    fn hstem_geninst(&mut self) {
        let Some(list) = self.gd.hbundle.as_ref().map(|b| b.stemlist.clone()) else { return };
        let bluecnt = self.gic.bluecnt;
        let mut rpts1 = vec![0i32; list.len()];
        let mut rpts2 = vec![0i32; list.len()];
        let y = |me: &Self, p: i32| me.bp[p as usize].y;
        for (i, &stem) in list.iter().enumerate() {
            let st = &self.gd.stems[stem];
            if st.ldone || st.rdone {
                continue;
            }
            let (hbase, hend) = (st.right.y, st.left.y);
            let (mut rp1, mut rp2) = (-1, -1);
            for j in 0..bluecnt {
                let b = self.gic.blues[j];
                if b.lowest == -1 {
                    continue;
                }
                if y(self, b.lowest) < hbase && (rp1 == -1 || y(self, rp1) < y(self, b.lowest)) {
                    rp1 = b.lowest;
                }
                if y(self, b.highest) > hend && (rp2 == -1 || y(self, rp2) > y(self, b.highest)) {
                    rp2 = b.highest;
                }
            }
            rpts1[i] = rp1;
            rpts2[i] = rp2;
            // Nested stems to interpolate stay with the nesting stem.
            if rp1 != -1 && rp2 != -1 {
                if let Some(m) = self.gd.stems[stem].master {
                    let ms = &self.gd.stems[m];
                    if ms.dependent.iter().any(|d| d.stem == stem && d.dep_type == b'i' && (ms.left.y <= self.gd.stems[stem].left.y || ms.right.y >= self.gd.stems[stem].right.y)) {
                        self.gd.stems[stem].master = None;
                    }
                }
            }
        }
        for (i, &stem) in list.iter().enumerate() {
            let st = &self.gd.stems[stem];
            if st.master.is_some() || st.ldone || st.rdone {
                continue;
            }
            let (hbase, hend) = (st.right.y, st.left.y);
            let (ghost, width) = (st.ghost, st.width);
            let (rp1, rp2) = (rpts1[i], rpts2[i]);
            if rp1 == -1 || rp2 == -1 {
                self.geninstrs(stem, None, false);
                continue;
            }
            let (mut bpt, mut ept) = (-1, -1);
            if !ghost || width == 21.0 {
                self.init_stem_edge(stem, false);
                bpt = self.edge.refpt;
            }
            if !ghost || width == 20.0 {
                self.init_stem_edge(stem, true);
                ept = self.edge.refpt;
            }
            if bpt == -1 && ept == -1 {
                continue;
            }
            let span = (y(self, rp2) - y(self, rp1)).abs();
            let mdrp_end = ept != -1 && (y(self, rp2) - hbase).abs() < 0.2 * span;
            let mdrp_base = bpt != -1 && (y(self, rp1) - hend).abs() < 0.2 * span;
            if mdrp_end || mdrp_base {
                self.init_stem_edge(stem, mdrp_end);
                if self.edge.refpt == -1 {
                    continue;
                }
                push_nums(&mut self.pt, &[self.edge.refpt, if mdrp_end { rp2 } else { rp1 }]);
                self.pt.extend([SRP0, DUP, MDRP_GREY, MDAP_RND]);
            } else if bpt == -1 || ept == -1 {
                let ip_base = ept == -1;
                self.init_stem_edge(stem, !ip_base);
                if self.gic.fpgm_done {
                    push_nums(&mut self.pt, &[self.edge.refpt, rp1, rp2, 8]);
                    self.pt.push(CALL);
                } else {
                    push_nums(&mut self.pt, &[self.edge.refpt, rp1, rp2]);
                    self.pt.extend([SRP2, SRP1, DUP, IP, MDAP_RND]);
                }
            } else {
                let ip_base = (y(self, rp2) - hend).abs() < (y(self, rp1) - hbase).abs();
                let opp = if ip_base { ept } else { bpt };
                self.init_stem_edge(stem, !ip_base);
                if self.edge.refpt == -1 {
                    continue;
                }
                if self.gic.fpgm_done {
                    push_nums(&mut self.pt, &[opp, self.edge.refpt, rp1, rp2, 13]);
                    self.pt.push(CALL);
                } else {
                    push_nums(&mut self.pt, &[self.edge.refpt, rp1, rp2]);
                    self.pt.extend([SRP2, SRP1, DUP, IP, MDAP_RND]);
                }
            }
            self.rp0 = self.edge.refpt;
            self.finish_stem(Some(stem), true, false);
            if INSTRUCT_SERIF_STEMS || INSTRUCT_BALL_TERMINALS {
                self.instruct_serifs(stem);
            }
            self.instruct_dependent(stem);
        }
    }

    /// `VStemGeninst`: vertical stems left to right, then the advance.
    fn vstem_geninst(&mut self) {
        let ptcnt = self.ptcnt as i32;
        if self.rp0 != ptcnt {
            push_num(&mut self.pt, ptcnt);
            self.pt.push(MDAP_RND);
            self.rp0 = ptcnt;
        }
        let mut prev: Option<usize> = None;
        let list = self.gd.vbundle.as_ref().map(|b| b.stemlist.clone()).unwrap_or_default();
        for stem in list {
            let st = &self.gd.stems[stem];
            if (!st.ldone || !st.rdone) && st.master.is_none() {
                if let Some(pv) = prev {
                    let r = self.gd.stems[pv].rightidx;
                    if r != -1 && self.rp0 != r {
                        push_num(&mut self.pt, r);
                        self.pt.push(SRP0);
                        self.rp0 = r;
                    }
                }
                self.geninstrs(stem, prev, true);
                prev = Some(stem);
            }
        }
        if self.width != 0.0 {
            if self.gic.fpgm_done && !CONTROL_COUNTERS {
                push_nums(&mut self.pt, &[ptcnt + 1, 1]);
                self.pt.push(CALL);
            } else {
                if let Some(pv) = prev {
                    let r = self.gd.stems[pv].rightidx;
                    if r != -1 && self.rp0 != r {
                        push_num(&mut self.pt, r);
                        self.pt.push(SRP0);
                        self.rp0 = r;
                    }
                }
                push_num(&mut self.pt, ptcnt + 1);
                self.pt.push(MDRP_RP0_RND_WHITE);
            }
            self.rp0 = ptcnt + 1;
        }
    }
}

// ------------------------------------------------------------ diagonals

/// `GetVector`: the unit vector from `bottom` to `top`, or its normal.
fn get_vector(top: Bp, bottom: Bp, orth: bool) -> Bp {
    let (catx, caty) = (top.x - bottom.x, top.y - bottom.y);
    let hyp = catx.mul_add(catx, caty * caty).sqrt();
    let r = Bp::new(catx / hyp, caty / hyp);
    if orth { Bp::new(-r.y, r.x) } else { r }
}

extern "C" fn ds_cmp(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[(Bp, usize)]`.
    let (a, b) = unsafe { ((*a.cast::<(Bp, usize)>()).0, (*b.cast::<(Bp, usize)>()).0) };
    if a.x < b.x || (a.x == b.x && a.y < b.y) {
        -1
    } else if b.x < a.x || (b.x == a.x && b.y < a.y) {
        1
    } else {
        0
    }
}

impl Ct<'_> {
    fn keypt(&self, stem: usize, i: usize) -> usize {
        self.gd.stems[stem].keypts[i].unwrap()
    }
    fn kttf(&self, stem: usize, i: usize) -> i32 {
        self.gd.points[self.keypt(stem, i)].ttfindex as i32
    }

    /// `SetDStemKeyPoint`.
    fn set_dstem_key_point(&mut self, stem: usize, pd: Option<usize>, aindex: usize) -> bool {
        let Some(pd) = pd else { return false };
        let st = &self.gd.stems[stem];
        let flag = if st.unit.y.abs() > st.unit.x.abs() { TF_Y } else { TF_X };
        let is_start = aindex == 0 || aindex == 2;
        let p = &self.gd.points[pd];
        let prevdot = p.prevunit.x.mul_add(st.unit.x, p.prevunit.y * st.unit.y);
        let nextdot = p.nextunit.x.mul_add(st.unit.x, p.nextunit.y * st.unit.y);
        let prev_outer = self.gd.is_stem_assigned_to_point(pd, stem, false).is_some() && ((is_start && prevdot < 0.0) || (!is_start && prevdot > 0.0));
        let next_outer = self.gd.is_stem_assigned_to_point(pd, stem, true).is_some() && ((is_start && nextdot < 0.0) || (!is_start && nextdot > 0.0));
        let sp = p.sp.unwrap();
        let best;
        if p.ttfindex >= self.gd.realcnt {
            let nextidx = self.ncp(sp);
            let previdx = self.ncp(self.prev_pt(sp).unwrap());
            let psidx = self.gd.is_stem_assigned_to_point(previdx, stem, true);
            let nsidx = self.gd.is_stem_assigned_to_point(nextidx, stem, false);
            if psidx.is_none() && nsidx.is_none() {
                return false;
            }
            best = if psidx.is_some() && nsidx.is_some() {
                if prev_outer { previdx } else { nextidx }
            } else if psidx.is_some() {
                previdx
            } else {
                nextidx
            };
        } else if (!self.sp(sp).nonextcp && next_outer) || (!self.sp(sp).noprevcp && prev_outer) {
            let cpidx = if prev_outer { self.ncp(self.prev_pt(sp).unwrap()) } else { self.ncp(sp) };
            let mut b = None;
            if self.gd.is_stem_assigned_to_point(cpidx, stem, prev_outer).is_some() {
                let (pb, cb) = (self.gd.points[pd].base, self.gd.points[cpidx].base);
                let cpdist = (pb.x - cb.x).mul_add(st.unit.x, (pb.y - cb.y) * st.unit.y).abs();
                let (pt, ct) = (self.gd.points[pd].ttfindex, self.gd.points[cpidx].ttfindex);
                if cpdist > st.clen / 2.0 || (self.touched[pt] & flag == 0 && self.affected[pt] & flag == 0 && (self.touched[ct] & flag != 0 || self.affected[ct] & flag != 0)) {
                    b = Some(cpidx);
                }
            }
            best = b.unwrap_or(pd);
        } else {
            best = pd;
        }
        self.gd.stems[stem].keypts[aindex] = Some(best);
        true
    }

    /// `AssignLineToPoint`.
    fn assign_line_to_point(&mut self, stem: usize, idx: usize, is_l: bool) {
        let base = if is_l { 0 } else { 2 };
        let (pd1, pd2) = (self.keypt(stem, base), self.keypt(stem, base + 1));
        let d = &mut self.diagpts[idx];
        if d.line[..d.count].iter().any(|l| l.pd1 == pd1 && l.pd2 == pd2) {
            return;
        }
        let n = d.count;
        d.line[n] = PointVector { pd1, pd2, done: 0 };
        d.count += 1;
    }

    /// `InitDStemData`.
    fn init_dstem_data(&mut self) {
        let mut cnt = Vec::new();
        for i in 0..self.gd.stems.len() {
            let st = &self.gd.stems[i];
            if st.toobig != 0 || (st.unit.y > -0.05 && st.unit.y < 0.05) || (st.unit.x > -0.05 && st.unit.x < 0.05) || st.lpcnt < 2 || st.rpcnt < 2 {
                continue;
            }
            let (mut prevlsp, mut prevrsp, mut prevlep, mut prevrep) = (1e4, 1e4, -1e4, -1e4);
            let (mut ls, mut rs, mut le, mut re) = (None, None, None, None);
            for c in &st.chunks {
                if let Some(l) = c.l {
                    let b = self.gd.points[l].base;
                    let lpos = (b.x - st.left.x).mul_add(st.unit.x, (b.y - st.left.y) * st.unit.y);
                    if lpos < prevlsp {
                        ls = Some(l);
                        prevlsp = lpos;
                    }
                    if lpos > prevlep {
                        le = Some(l);
                        prevlep = lpos;
                    }
                }
                if let Some(r) = c.r {
                    let b = self.gd.points[r].base;
                    let rpos = (b.x - st.right.x).mul_add(st.unit.x, (b.y - st.right.y) * st.unit.y);
                    if rpos < prevrsp {
                        rs = Some(r);
                        prevrsp = rpos;
                    }
                    if rpos > prevrep {
                        re = Some(r);
                        prevrep = rpos;
                    }
                }
            }
            // "Left" goes along the x axis, whatever the vector's direction.
            let up = st.unit.y > 0.0;
            let unit_y = st.unit.y;
            let (n1, n2) = if up { (0, 2) } else { (2, 0) };
            if !self.set_dstem_key_point(i, ls, n1) || !self.set_dstem_key_point(i, rs, n2) {
                continue;
            }
            let (n1, n2) = if up { (1, 3) } else { (3, 1) };
            if !self.set_dstem_key_point(i, le, n1) || !self.set_dstem_key_point(i, re, n2) {
                continue;
            }
            for j in 0..self.gd.pcnt {
                self.gd.points[j].ticked = false;
            }
            for j in 0..self.gd.pcnt {
                let Some(sp) = self.gd.points[j].sp else { continue };
                let idx = self.gd.points[j].ttfindex;
                if idx < self.gd.realcnt {
                    if self.gd.points[j].ticked || self.diagpts[idx].count >= 2 {
                        continue;
                    }
                    let psidx = self.gd.is_stem_assigned_to_point(j, i, false);
                    let nsidx = if psidx.is_none() { self.gd.is_stem_assigned_to_point(j, i, true) } else { None };
                    if psidx.is_none() && nsidx.is_none() {
                        continue;
                    }
                    let p = &self.gd.points[j];
                    let mut is_l = match nsidx {
                        Some(n) => p.next_is_l[n],
                        None => p.prev_is_l[psidx.unwrap()],
                    };
                    if unit_y < 0.0 {
                        is_l = !is_l;
                    }
                    self.assign_line_to_point(i, idx, is_l);
                    self.gd.points[j].ticked = true;
                } else {
                    let previdx = self.ncp(self.prev_pt(sp).unwrap());
                    let nextidx = self.ncp(sp);
                    if !self.gd.points[previdx].ticked && self.diagpts[previdx].count < 2 {
                        if let Some(n) = self.gd.is_stem_assigned_to_point(previdx, i, true) {
                            let mut is_l = self.gd.points[previdx].next_is_l[n];
                            if unit_y < 0.0 {
                                is_l = !is_l;
                            }
                            self.assign_line_to_point(i, previdx, is_l);
                            self.gd.points[previdx].ticked = true;
                        }
                    }
                    if !self.gd.points[nextidx].ticked && self.diagpts[nextidx].count < 2 {
                        if let Some(n) = self.gd.is_stem_assigned_to_point(nextidx, i, false) {
                            let mut is_l = self.gd.points[nextidx].prev_is_l[n];
                            if unit_y < 0.0 {
                                is_l = !is_l;
                            }
                            self.assign_line_to_point(i, nextidx, is_l);
                            self.gd.points[nextidx].ticked = true;
                        }
                    }
                }
            }
            cnt.push(i);
        }
        let mut keyed: Vec<(Bp, usize)> = cnt
            .iter()
            .map(|&s| {
                let k = if self.gd.stems[s].unit.y > 0.0 { self.keypt(s, 0) } else { self.keypt(s, 2) };
                (self.gd.points[k].base, s)
            })
            .collect();
        crate::splineutil::splineoverlap::c_qsort(&mut keyed, ds_cmp);
        self.diagstems = keyed.into_iter().map(|k| k.1).collect();
        self.diagcnt = self.diagstems.len();
    }

    /// `FindDiagStartPoint`.
    fn find_diag_start_point(&self, stem: usize) -> usize {
        let t = |i: usize| self.touched[self.kttf(stem, i) as usize];
        let u = self.gd.stems[stem].unit;
        (0..4)
            .find(|&i| t(i) & TF_X != 0 && t(i) & TF_Y != 0)
            .or_else(|| (0..4).find(|&i| (u.x > u.y && t(i) & TF_Y != 0) || (u.y > u.x && t(i) & TF_X != 0)))
            .or_else(|| (0..4).find(|&i| t(i) & (TF_X | TF_Y) != 0))
            .unwrap_or(0)
    }

    /// `SetFreedomVector`.
    fn set_freedom_vector(&mut self, pnum: usize, norm: Bp, fv: &mut Bp, pvset: bool, fpgm_ok: bool) -> bool {
        let t = self.touched[pnum];
        if t & TF_D != 0 && t & TF_X == 0 && t & TF_Y == 0 {
            let d = self.diagpts[pnum];
            let mut se = None;
            for l in &d.line[..d.count] {
                if l.done != 0 {
                    se = Some((l.pd1, l.pd2));
                }
            }
            let Some((s, e)) = se else { return false };
            let newfv = get_vector(self.gd.points[s].base, self.gd.points[e].base, false);
            if !units_parallel(*fv, newfv, true) {
                *fv = newfv;
                push_nums(&mut self.pt, &[self.gd.points[s].ttfindex as i32, self.gd.points[e].ttfindex as i32]);
                self.pt.push(0x08);
            }
            true
        } else if t & TF_X != 0 && t & TF_D == 0 && t & TF_Y == 0 {
            if !(real_near(fv.x, 0.0) && real_near(fv.y, 1.0)) {
                self.pt.push(0x04);
                *fv = Bp::new(0.0, 1.0);
            }
            true
        } else if t & TF_Y != 0 && t & TF_D == 0 && t & TF_X == 0 {
            if !(real_near(fv.x, 1.0) && real_near(fv.y, 0.0)) {
                self.pt.push(0x05);
                *fv = Bp::new(1.0, 0.0);
            }
            true
        } else if t & (TF_X | TF_Y | TF_D) == 0 {
            if !units_parallel(*fv, norm, true) {
                *fv = norm;
                if pvset {
                    self.pt.push(0x0e);
                } else {
                    let (a, b) = (ef2dot14(norm.x), ef2dot14(norm.y));
                    if fpgm_ok {
                        push_nums(&mut self.pt, &[a, b, 21]);
                        self.pt.push(CALL);
                    } else {
                        push_nums(&mut self.pt, &[a, b]);
                    }
                    self.pt.push(0x0b);
                }
            }
            true
        } else {
            false
        }
    }

    /// `MarkLineFinished`.
    fn mark_line_finished(&mut self, pnum: usize, startnum: i32, endnum: i32) -> bool {
        let n = self.diagpts[pnum].count;
        for i in 0..n {
            let l = self.diagpts[pnum].line[i];
            if self.gd.points[l.pd1].ttfindex as i32 == startnum && self.gd.points[l.pd2].ttfindex as i32 == endnum {
                self.diagpts[pnum].line[i].done = 2;
                return true;
            }
        }
        false
    }

    /// `FixDStemPoint`.
    fn fix_dstem_point(&mut self, stem: usize, pt: i32, refpt: i32, cvt: i32, fv: &mut Bp) {
        let fpgm_ok = self.gic.fpgm_done && self.gic.prep_done;
        let l_to_r = self.gd.stems[stem].l_to_r;
        if !self.set_freedom_vector(pt as usize, l_to_r, fv, true, fpgm_ok) {
            return;
        }
        let t = self.touched[pt as usize];
        if refpt == -1 {
            push_num(&mut self.pt, pt);
            self.pt.push(if (fv.x == 1.0 && t & TF_X == 0) || (fv.y == 1.0 && t & TF_Y == 0) { MDAP } else { SRP0 });
            self.rp0 = pt;
        } else {
            if refpt != self.rp0 {
                push_num(&mut self.pt, refpt);
                self.pt.push(SRP0);
                self.rp0 = refpt;
            }
            if cvt < 0 {
                push_num(&mut self.pt, pt);
                self.pt.push(MDRP_GREY);
            } else {
                push_nums(&mut self.pt, &[pt, cvt]);
                self.pt.push(MIRP_RP0_MIN_BLACK);
                self.rp0 = pt;
            }
        }
        self.touched[pt as usize] |= TF_D;
        let (k0, k1, k2, k3) = (self.kttf(stem, 0), self.kttf(stem, 1), self.kttf(stem, 2), self.kttf(stem, 3));
        if !self.mark_line_finished(pt as usize, k0, k1) {
            self.mark_line_finished(pt as usize, k2, k3);
        }
    }

    /// `DStemHasSnappableCorners`.
    fn dstem_has_snappable_corners(&self, pd1: usize, pd2: usize) -> bool {
        let (a, b) = (&self.gd.points[pd1], &self.gd.points[pd2]);
        if a.sp.is_none() || b.sp.is_none() {
            return false;
        }
        if (a.base.x - b.base.x).abs() <= self.gic.fudge || (a.base.y - b.base.y).abs() <= self.gic.fudge {
            return false;
        }
        let t = &self.touched;
        (a.x_corner == 1 && t[a.ttfindex] & TF_Y == 0 && b.y_corner == 1 && t[b.ttfindex] & TF_X == 0) || (a.y_corner == 1 && t[a.ttfindex] & TF_X == 0 && b.x_corner == 1 && t[b.ttfindex] & TF_Y == 0)
    }

    /// `SnapDStemCorners`.
    fn snap_dstem_corners(&mut self, pd1: usize, pd2: usize, fv: &mut Bp) {
        let (a, b) = (&self.gd.points[pd1], &self.gd.points[pd2]);
        let (xbase, ybase) = if a.x_corner != 0 && b.y_corner != 0 { (a.ttfindex, b.ttfindex) } else { (b.ttfindex, a.ttfindex) };
        self.pt.push(SVTCA_X);
        push_nums(&mut self.pt, &[ybase as i32, xbase as i32]);
        self.pt.push(if self.touched[xbase] & TF_X != 0 { MDAP } else { MDAP_RND });
        self.pt.push(MDRP_MIN_BLACK);
        self.pt.push(SVTCA_Y);
        push_nums(&mut self.pt, &[xbase as i32, ybase as i32]);
        self.pt.push(if self.touched[ybase] & TF_Y != 0 { MDAP } else { MDAP_RND });
        self.pt.push(MDRP_MIN_BLACK);
        self.touched[xbase] |= TF_X | TF_Y;
        self.touched[ybase] |= TF_X | TF_Y;
        *fv = Bp::new(0.0, 1.0);
    }

    /// `FixDstem`.
    fn fix_dstem(&mut self, ds: usize, fv: &mut Bp) {
        if self.gd.stems[ds].ldone && self.gd.stems[ds].rdone {
            return;
        }
        let k = |i: usize| self.keypt(ds, i);
        let (k0, k1, k2, k3) = (k(0), k(1), k(2), k(3));
        let dsc1 = self.dstem_has_snappable_corners(k0, k2);
        let dsc2 = self.dstem_has_snappable_corners(k1, k3);
        if dsc1 || dsc2 {
            push_f26dot6(&mut self.pt, 0.59662);
            self.pt.push(SMD);
            if dsc1 {
                self.snap_dstem_corners(k0, k2, fv);
            }
            if dsc2 {
                self.snap_dstem_corners(k1, k3, fv);
            }
            push_f26dot6(&mut self.pt, DIAG_MIN_DISTANCE);
            self.pt.push(SMD);
        }
        if !dsc1 || !dsc2 {
            let startnum = self.find_diag_start_point(ds);
            let kt = |i: usize| self.kttf(ds, i);
            let a1 = kt(startnum);
            let (v1, v2, a2, b1, b2) = if startnum == 0 || startnum == 1 {
                (k0, k1, if startnum == 1 { kt(0) } else { kt(1) }, if startnum == 1 { kt(3) } else { kt(2) }, if startnum == 1 { kt(2) } else { kt(3) })
            } else {
                (k2, k3, if startnum == 3 { kt(2) } else { kt(3) }, if startnum == 3 { kt(1) } else { kt(0) }, if startnum == 3 { kt(0) } else { kt(1) })
            };
            let _ = (v1, v2);
            // The stem's width goes into the cvt unless it is there.
            let cvt = self.gic.tables.cvt_abs_index(self.gd.stems[ds].width as i32);
            let l_to_r = self.gd.stems[ds].l_to_r;
            let (x, y) = (ef2dot14(l_to_r.x), ef2dot14(l_to_r.y));
            if self.gic.fpgm_done && self.gic.prep_done {
                push_nums(&mut self.pt, &[x, y, 21]);
                self.pt.push(CALL);
            } else {
                push_nums(&mut self.pt, &[x, y]);
            }
            self.pt.push(0x0a);
            let t = |p: i32, f: u8| self.touched[p as usize] & f != 0;
            let x_ldup = (t(a1, TF_X) && t(a2, TF_X)) || (t(b1, TF_X) && t(b2, TF_X));
            let y_ldup = (t(a1, TF_Y) && t(a2, TF_Y)) || (t(b1, TF_Y) && t(b2, TF_Y));
            let x_edup = (t(a1, TF_X) && t(b1, TF_X)) || (t(a2, TF_X) && t(b2, TF_X));
            let y_edup = (t(a1, TF_Y) && t(b1, TF_Y)) || (t(a2, TF_Y) && t(b2, TF_Y));
            if (x_ldup && !y_edup) || (y_ldup && !x_edup) {
                self.fix_dstem_point(ds, a1, -1, -1, fv);
                self.fix_dstem_point(ds, b2, -1, -1, fv);
                self.fix_dstem_point(ds, b1, a1, cvt, fv);
                self.fix_dstem_point(ds, a2, b2, cvt, fv);
            } else {
                self.fix_dstem_point(ds, a1, -1, -1, fv);
                self.fix_dstem_point(ds, a2, a1, -1, fv);
                self.fix_dstem_point(ds, b1, a1, cvt, fv);
                self.fix_dstem_point(ds, b2, b1, -1, fv);
            }
        }
        self.gd.stems[ds].ldone = true;
        self.gd.stems[ds].rdone = true;
    }

    /// `FixPointOnLine`.
    fn fix_point_on_line(&mut self, line: PointVector, pd: usize, fv: &mut Bp, pv: &mut Bp) {
        let (b1, b2) = (self.gd.points[line.pd1].base, self.gd.points[line.pd2].base);
        let newpv = get_vector(b1, b2, true);
        let fpgm_ok = self.gic.fpgm_done && self.gic.prep_done;
        let pt = self.gd.points[pd].ttfindex;
        if !self.set_freedom_vector(pt, newpv, fv, false, fpgm_ok) {
            return;
        }
        let (t1, t2) = (self.gd.points[line.pd1].ttfindex as i32, self.gd.points[line.pd2].ttfindex as i32);
        if self.rp0 != t1 {
            push_num(&mut self.pt, t1);
            self.pt.push(SRP0);
            self.rp0 = t1;
        }
        if self.gic.fpgm_done {
            *pv = newpv;
            push_nums(&mut self.pt, &[pt as i32, t1, t2, 19]);
            self.pt.push(CALL);
        } else {
            if !units_parallel(*pv, newpv, true) {
                *pv = newpv;
                push_nums(&mut self.pt, &[t1, t2]);
                self.pt.push(0x07);
            }
            push_num(&mut self.pt, pt as i32);
            self.pt.push(MDRP_GREY);
        }
    }

    /// `InterpolateAlongDiag`.
    fn interpolate_along_diag(&mut self, line: PointVector, pd: usize, fv: &mut Bp, pv: &mut Bp, rp1: &mut i32, rp2: &mut i32) {
        let pt = self.gd.points[pd].ttfindex;
        let d = self.diagpts[pt];
        if d.count != 1 || self.touched[pt] & (TF_X | TF_Y) != 0 || d.line[0].done > 1 {
            return;
        }
        let (b1, b2) = (self.gd.points[line.pd1].base, self.gd.points[line.pd2].base);
        let newpv = get_vector(b1, b2, false);
        let (t1, t2) = (self.gd.points[line.pd1].ttfindex as i32, self.gd.points[line.pd2].ttfindex as i32);
        // The C compares rp2 with the line's first point too.
        let moved = *rp1 != t1 || *rp2 != t1;
        if !units_parallel(*pv, newpv, false) || moved {
            push_nums(&mut self.pt, &[pt as i32, t1, t2]);
        } else {
            push_num(&mut self.pt, pt as i32);
        }
        if !units_parallel(*pv, newpv, true) {
            *pv = newpv;
            if moved {
                self.pt.extend([DUP, 0x8a, DUP, 0x8a, 0x23]);
            }
            self.pt.push(0x06);
        }
        if !units_parallel(*fv, newpv, true) {
            self.pt.push(0x0e);
            *fv = newpv;
        }
        if moved {
            *rp1 = t1;
            *rp2 = t1;
            self.pt.extend([SRP1, SRP2]);
        }
        self.pt.push(IP);
        self.touched[pt] |= TF_D;
        self.diagpts[pt].line[0].done = 2;
    }

    /// `MovePointsToIntersections`.
    fn move_points_to_intersections(&mut self, fv: &mut Bp) {
        let (mut rp1, mut rp2) = (-1, -1);
        let mut pv = Bp::new(1.0, 0.0);
        for i in 0..self.gd.realcnt {
            for j in 0..self.diagpts[i].count {
                if self.diagpts[i].line[j].done == 0 {
                    let line = self.diagpts[i].line[j];
                    self.fix_point_on_line(line, i, fv, &mut pv);
                    self.diagpts[i].line[j].done = 1;
                    self.touched[i] |= TF_D;
                }
            }
        }
        // Points on the lines, not at their ends, are interpolated along them.
        for i in 0..self.diagcnt {
            let ds = self.diagstems[i];
            for left in [true, false] {
                if !(if left { self.gd.stems[ds].ldone } else { self.gd.stems[ds].rdone }) {
                    continue;
                }
                for j in 0..self.gd.stems[ds].chunks.len() {
                    let c = self.gd.stems[ds].chunks[j];
                    let Some(curpd) = (if left { c.l } else { c.r }) else { continue };
                    let t = self.gd.points[curpd].ttfindex;
                    if t < self.ptcnt {
                        let line = self.diagpts[t].line[0];
                        self.interpolate_along_diag(line, curpd, fv, &mut pv, &mut rp1, &mut rp2);
                    } else {
                        let sp = self.gd.points[curpd].sp.unwrap();
                        let ppd = self.ncp(self.prev_pt(sp).unwrap());
                        let npd = self.ncp(sp);
                        if self.gd.is_stem_assigned_to_point(ppd, ds, true).is_some() {
                            let line = self.diagpts[self.gd.points[ppd].ttfindex].line[0];
                            self.interpolate_along_diag(line, ppd, fv, &mut pv, &mut rp1, &mut rp2);
                        }
                        if self.gd.is_stem_assigned_to_point(npd, ds, false).is_some() {
                            let line = self.diagpts[self.gd.points[npd].ttfindex].line[0];
                            self.interpolate_along_diag(line, npd, fv, &mut pv, &mut rp1, &mut rp2);
                        }
                    }
                }
            }
        }
    }

    /// `TouchControlPoint`.
    fn touch_control_point(&mut self, pd: usize, next: bool, fy: &mut Vec<i32>, fx: &mut Vec<i32>) {
        let idx = self.gd.points[pd].ttfindex;
        let sp = self.gd.points[pd].sp.unwrap();
        let cpidx = if next { self.ncp(sp) } else { self.ncp(self.prev_pt(sp).unwrap()) };
        if self.has_valid_dstem(cpidx, !next) == -1 {
            return;
        }
        if idx == 0xffff && self.touched[cpidx] & TF_D != 0 {
            if self.touched[cpidx] & TF_Y == 0 {
                fy.push(cpidx as i32);
                self.touched[cpidx] |= TF_Y;
            }
            if self.touched[cpidx] & TF_X == 0 {
                fx.push(cpidx as i32);
                self.touched[cpidx] |= TF_X;
            }
        } else if idx < self.gd.realcnt && self.touched[idx] & TF_D != 0 {
            self.affected[cpidx] |= TF_X | TF_Y;
        }
    }

    /// `TouchDStemPoints`.
    fn touch_dstem_points(&mut self, fv: &Bp) {
        let (mut fy, mut fx) = (Vec::new(), Vec::new());
        if fv.x == 1.0 && fv.y == 0.0 {
            self.pt.push(0x03);
        } else if fv.x == 0.0 && fv.y == 1.0 {
            self.pt.push(0x02);
        }
        for i in 0..self.gd.pcnt {
            let Some(sp) = self.gd.points[i].sp else { continue };
            if self.has_valid_dstem(i, false) == -1 && self.has_valid_dstem(i, true) == -1 {
                continue;
            }
            let idx = self.gd.points[i].ttfindex;
            if idx < self.gd.realcnt && self.touched[idx] & TF_D != 0 {
                if self.touched[idx] & TF_Y == 0 {
                    fy.push(idx as i32);
                    self.touched[idx] |= TF_Y;
                }
                if self.touched[idx] & TF_X == 0 {
                    fx.push(idx as i32);
                    self.touched[idx] |= TF_X;
                }
            }
            if !self.sp(sp).noprevcp {
                self.touch_control_point(i, false, &mut fy, &mut fx);
            }
            if !self.sp(sp).nonextcp {
                self.touch_control_point(i, true, &mut fy, &mut fx);
            }
        }
        if !fy.is_empty() {
            if !(fv.x == 0.0 && fv.y == 1.0) {
                self.pt.push(SVTCA_Y);
            }
            instruct_points(&mut self.pt, &fy, MDAP);
        }
        if !fx.is_empty() {
            if !(fv.x == 1.0 && fv.y == 0.0) || !fy.is_empty() {
                self.pt.push(SVTCA_X);
            }
            instruct_points(&mut self.pt, &fx, MDAP);
        }
        if fx.is_empty() && fy.is_empty() {
            self.pt.push(SVTCA_X);
        }
    }

    /// `DStemInfoGeninst`.
    fn dstem_info_geninst(&mut self) {
        if self.diagcnt == 0 {
            return;
        }
        let mut fv = Bp::new(1.0, 0.0);
        push_f26dot6(&mut self.pt, DIAG_MIN_DISTANCE);
        self.pt.push(SMD);
        for i in 0..self.diagcnt {
            let ds = self.diagstems[i];
            self.fix_dstem(ds, &mut fv);
        }
        self.move_points_to_intersections(&mut fv);
        self.touch_dstem_points(&fv);
        push_f26dot6(&mut self.pt, 1.0);
        self.pt.push(SMD);
        // An int in the C: only a freedom vector along x counts.
        self.xdir = fv.x as i32 != 0;
    }

    // ------------------------------------------------- strong points

    /// `AddEdge`.
    fn add_edge(&self, stem: usize, is_l: bool, list: &mut Vec<(i32, f64)>) {
        let st = &self.gd.stems[stem];
        if st.ghost && !((is_l && st.width == 20.0) || (!is_l && st.width == 21.0)) {
            return;
        }
        let coord = co_x(if is_l { st.left } else { st.right }, self.xdir);
        let refidx = if is_l { st.leftidx } else { st.rightidx };
        let skip = list.iter().any(|e| (coord - e.1).abs() <= self.gic.fudge || e.0 == refidx);
        if !skip && refidx != -1 {
            list.push((refidx, coord));
        }
    }

    /// `InterpolateStrongPoints`.
    fn interpolate_strong_points(&mut self) {
        let flag = self.flag();
        let bundle = if self.xdir { &self.gd.vbundle } else { &self.gd.hbundle };
        let Some(list) = bundle.as_ref().map(|b| b.stemlist.clone()).filter(|l| !l.is_empty()) else { return };
        let mut edges: Vec<(i32, f64)> = Vec::new();
        for &s in &list {
            self.add_edge(s, self.xdir, &mut edges);
            self.add_edge(s, !self.xdir, &mut edges);
        }
        if edges.len() < 2 {
            return;
        }
        edges.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let (mut lpoint, mut ledge) = (-1, 0usize);
        let mut nowrp1 = true;
        let mut ldone = false;
        for i in 0..edges.len() {
            let rpoint = edges[i].0;
            if rpoint == -1 || self.touched[rpoint as usize] & flag == 0 {
                continue;
            }
            if lpoint == -1 {
                lpoint = rpoint;
                ledge = i;
                continue;
            }
            let fudge = self.gic.fudge;
            self.gic.fudge = (edges[i].1 - edges[ledge].1) / 2.0;
            self.init_edge((edges[i].1 + edges[ledge].1) / 2.0, ALL_CONTOURS);
            let debug = std::env::var_os("FONTWORKS_AI_DEBUG").is_some();
            if debug {
                let o: Vec<String> = self.edge.others.iter().map(|v| v.to_string()).collect();
                eprintln!("STRONG base {} fudge {} pre {} refscore {}", crate::ffscript::format_g(self.edge.base), crate::ffscript::format_g(self.gic.fudge), o.join(" "), self.edge.refscore);
            }
            self.optimize_strongpts_step1();
            self.optimize_strongpts_step2();
            if debug {
                let o: Vec<String> = self.edge.others.iter().map(|v| v.to_string()).collect();
                eprintln!("STRONG post {}", o.join(" "));
            }
            self.gic.fudge = fudge;
            if self.edge.others.is_empty() {
                nowrp1 = true;
                lpoint = rpoint;
                ledge = i;
                ldone = false;
            } else if self.edge.refscore != 0 {
                if !ldone {
                    push_nums(&mut self.pt, &[rpoint, lpoint]);
                    self.pt.extend([SRP1, SRP2]);
                } else {
                    push_num(&mut self.pt, rpoint);
                    self.pt.push(if nowrp1 { SRP1 } else { SRP2 });
                    nowrp1 = !nowrp1;
                }
                lpoint = rpoint;
                ledge = i;
                ldone = true;
                let others = self.edge.others.clone();
                instruct_points(&mut self.pt, &others, IP);
                others.iter().for_each(|&o| self.touched[o as usize] |= flag);
            }
            self.edge.others.clear();
        }
    }

    /// `dogeninstructions`.
    fn generate(&mut self) {
        let stems: Vec<usize> = self.gd.hbundle.iter().chain(self.gd.vbundle.iter()).flat_map(|b| b.stemlist.clone()).collect();
        for s in stems {
            self.gd.stems[s].ldone = false;
            self.gd.stems[s].rdone = false;
        }
        if INSTRUCT_DIAGONAL_STEMS {
            self.diagpts = vec![DiagPointInfo::default(); self.ptcnt];
            self.init_dstem_data();
        }
        self.xdir = false;
        self.pt.push(SVTCA_Y);
        self.snap_to_blues();
        self.hstem_geninst();
        self.xdir = true;
        self.pt.push(SVTCA_X);
        self.vstem_geninst();
        if INSTRUCT_DIAGONAL_STEMS && self.diagcnt > 0 {
            self.dstem_info_geninst();
        }
        if INTERPOLATE_STRONG {
            if !self.xdir {
                self.pt.push(SVTCA_X);
            }
            self.xdir = true;
            self.interpolate_strong_points();
            self.xdir = false;
            self.pt.push(SVTCA_Y);
            self.interpolate_strong_points();
        }
        self.pt.push(IUP_Y);
        self.pt.push(IUP_X);
    }
}

// ------------------------------------------------------------ entry points

/// The diagonal hints a glyph keeps (left, right, unit), as fvtrans reads them.
fn glyph_dstems(g: &crate::font::Glyph) -> Vec<[f64; 6]> {
    crate::fvtrans::dhints(g).unwrap_or_default()
}

/// Why `NowakowskiSCAutoInstr` leaves a glyph alone, before anything else.
pub(crate) fn refuses(font: &Font, index: usize) -> Option<String> {
    let g = &font.glyphs[index];
    if !crate::order2::is_quadratic_font(font) {
        return Some(String::new());
    }
    if !g.components.is_empty() && !g.contours.is_empty() {
        return Some(format!("Can't instruct this glyph: TrueType does not support mixed references and contours.\nIf you want instructions for {} you should either:\n * Unlink the reference(s)\n * Copy the inline contours into their own (unencoded\n    glyph) and make a reference to that.", g.name));
    }
    if let Some(c) = g.components.iter().find(|c| c.transform[..4].iter().any(|&v| !(-2.0..2.0).contains(&v))) {
        return Some(format!("Can't instruct this glyph: TrueType does not support references which\nare scaled by more than 200%.  But {}\nhas been in {}. Any instructions\nadded would be meaningless.", c.base, g.name));
    }
    None
}

/// `NowakowskiSCAutoInstr` once the glyph has been autohinted as needed:
/// the instructions, or `None` when the glyph gets none.
pub(crate) fn instruct_glyph(font: &Font, index: usize, gic: &mut Gic) -> Option<Vec<u8>> {
    let g = &font.glyphs[index];
    let (hstem, vstem) = crate::splinesave::glyph_stem_lists(g);
    let dstem = glyph_dstems(g);
    if hstem.is_empty() && vstem.is_empty() && dstem.is_empty() {
        return None;
    }
    if g.contours.is_empty() {
        return None;
    }
    // The points as SSTtfNumberPoints and SSAddPoints give them.
    let mut sp = glyph_splines(g, true);
    if font.format == crate::Format::TrueType {
        sp.p.iter_mut().filter(|p| !p.implied).for_each(|p| p.dontinterpolate = true);
    }
    let cp_first = crate::order2::cp_first_list(g);
    let (ttf, ncp, cnt) = ttf_number_points(&sp, &cp_first, false);
    let mut bp = vec![Bp::default(); cnt];
    let mut touched = vec![0u8; cnt];
    let mut contourends = Vec::new();
    let mut clockwise = Vec::new();
    let mut n = 0usize;
    for ss in sp.sets.iter().flatten() {
        let start = n;
        if start < cnt {
            touched[start] |= TF_STARTCONTOUR;
        }
        // SSAddPoints.
        if let Some(pr) = sp.p[ss.first].prev {
            if ncp[sp.s[pr].from] == start {
                let c = sp.p[ss.first].prevcp;
                bp[n] = Bp::new(rint(c.x), rint(c.y));
                n += 1;
            }
        }
        let mut p = ss.first;
        loop {
            if ttf[p] != 0xffff {
                bp[n] = Bp::new(rint(sp.p[p].me.x), rint(sp.p[p].me.y));
                n += 1;
            }
            if ncp[p] == start {
                break;
            }
            if (ncp[p] != 0xffff && ncp[p] != 0xfffe) || !sp.p[p].nonextcp {
                let c = sp.p[p].nextcp;
                bp[n] = Bp::new(rint(c.x), rint(c.y));
                n += 1;
            }
            let Some(nx) = sp.p[p].next else { break };
            p = sp.s[nx].to;
            if p == ss.first {
                break;
            }
        }
        if n > 0 {
            touched[n - 1] |= TF_ENDCONTOUR;
        }
        contourends.push(n as i32 - 1);
        clockwise.push(sp.is_clockwise(*ss) != 0);
    }
    // 0 is a valid contour end, so -1 marks the end of the list.
    contourends.push(-1);
    for b in gic.blues.iter_mut().take(gic.bluecnt) {
        b.highest = -1;
        b.lowest = -1;
    }
    // GlyphDataBuild takes the blues from the context.
    let mut nbd = BlueData::default();
    for i in 0..gic.bluecnt {
        let b = gic.blues[i];
        nbd.blues[i] = if b.base < b.overshoot { [b.base, b.overshoot] } else { [b.overshoot, b.base] };
    }
    nbd.bluecnt = gic.bluecnt;
    let existing = Existing { hstem, vstem, dstem };
    let gd = glyph_data_build_with(font, index, &nbd, Some(&existing))?;
    let mut ct = Ct {
        gic,
        gd,
        width: g.advance,
        pt: Vec::new(),
        contourends,
        clockwise,
        ptcnt: cnt,
        bp,
        touched,
        affected: vec![0u8; cnt],
        diagcnt: 0,
        diagstems: Vec::new(),
        diagpts: vec![DiagPointInfo::default(); cnt],
        xdir: false,
        cdir: false,
        edge: Edge::default(),
        rp0: 0,
    };
    ct.generate();
    Some(ct.pt)
}

/// `NowakowskiSCAutoInstr`.
pub(crate) fn auto_instr(font: &mut Font, index: usize, gic: &mut Gic) {
    match refuses(font, index) {
        Some(m) if m.is_empty() => return,
        Some(m) => {
            eprintln!("{m}");
            return;
        }
        None => {}
    }
    // Cleared; for a font read from binary `None` would mean its glyf code.
    font.glyphs[index].instructions = matches!(font.source, crate::Source::Binary { .. }).then(Vec::new);
    // autohint_before_generate: hints for a glyph changed since hinted.
    let mut one = vec![false; font.glyphs.len()];
    one[index] = true;
    crate::splinesave::autohint_changed_among(font, &one);
    let reached = !font.glyphs[index].contours.is_empty();
    if let Some(code) = instruct_glyph(font, index, gic) {
        font.glyphs[index].instructions = Some(code);
    }
    // GlyphDataBuild ran on the glyph itself, dropping its zero-length splines.
    if reached {
        let (h, v) = crate::splinesave::glyph_stem_lists(&font.glyphs[index]);
        if !h.is_empty() || !v.is_empty() || !glyph_dstems(&font.glyphs[index]).is_empty() {
            crate::splineutil::splineoverlap::remove_null_splines(&mut font.glyphs[index], true);
        }
    }
}
