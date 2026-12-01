//! FontForge's stem database, ported from stemdb.c (`GlyphDataBuild` and
//! everything it calls): for each point the edges its normals meet, lines
//! of points that lie on one line, stems between opposite edges with their
//! chunks and active zones, ghost and bounding-box hints, and the bundles
//! autohint.c reads its hints from.
//!
//! The C's pointer graph becomes indices: points by their point number
//! (`ptindex`), splines and spline points by their place in the glyph's
//! [`Splines`] arena, lines and stems by their place in the glyph data.
//! Arithmetic keeps the C's doubles and fuses multiply-adds where clang
//! contracts them (one product per `+`/`-`, the left one first).

#[path = "nowakowski.rs"]
pub(crate) mod nowakowski;

use super::splineoverlap::{Mid, Ov};
use super::*;
use crate::font::Font;

/// `hint_diagonal_ends`, `hint_diagonal_intersections` and
/// `hint_bounding_boxes` (stemdb.c's globals).
pub(crate) const HINT_DIAGONAL_ENDS: bool = false;
pub(crate) const HINT_DIAGONAL_INTERSECTIONS: bool = false;
pub(crate) const HINT_BOUNDING_BOXES: bool = true;

thread_local! {
    /// Set while [`with_detect_diagonal_stems`] runs.
    static DETECT_DIAGONAL_OVERRIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `detect_diagonal_stems` (stemdb.c's global): the DetectDiagonalStems
/// preference, or on inside [`with_detect_diagonal_stems`].
pub(crate) fn detect_diagonal_stems() -> bool {
    DETECT_DIAGONAL_OVERRIDE.get() || !matches!(crate::prefs::get("DetectDiagonalStems"), None | Some(crate::prefs::Pref::Int(0)))
}

/// Runs `f` with `detect_diagonal_stems` on, as MakeItalic and
/// ChangeXHeight set it around their work.
pub(crate) fn with_detect_diagonal_stems<R>(f: impl FnOnce() -> R) -> R {
    let old = DETECT_DIAGONAL_OVERRIDE.replace(true);
    let r = f();
    DETECT_DIAGONAL_OVERRIDE.set(old);
    r
}

/// 2.9 degrees: `stem_slope_error` (a float in the C).
const STEM_SLOPE_ERROR: f64 = 0.050_614_548_307_835_56_f32 as f64;
/// 18.2 degrees: `stub_slope_error` (a float in the C).
const STUB_SLOPE_ERROR: f64 = 0.317_649_923_862_967_98_f32 as f64;
const FF_PI: f64 = 3.141_592_653_589_793_2;
const CURVATURE_ERROR: f64 = f64::INFINITY;

/// The tolerances GlyphDataInit sets from the em size (static globals in
/// the C, so the last glyph's values stay for the next).
#[derive(Clone, Copy, Debug)]
pub(super) struct DistErrors {
    pub hv: f64,
    pub diag: f64,
    pub curve: f64,
}

impl Default for DistErrors {
    fn default() -> Self {
        DistErrors { hv: 3.5, diag: 5.5, curve: 22.0 }
    }
}

/// `BlueData`: the alignment zones QuickBlues finds.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct BlueData {
    pub xheight: f64,
    pub xheighttop: f64,
    pub caph: f64,
    pub caphtop: f64,
    pub base: f64,
    pub basebelow: f64,
    pub ascent: f64,
    pub descent: f64,
    pub numh: f64,
    pub numhtop: f64,
    pub blues: [[f64; 2]; 12],
    pub bluecnt: usize,
}

/// `struct segment`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Segment {
    pub start: f64,
    pub end: f64,
    pub sbase: f64,
    pub ebase: f64,
    pub curved: i32,
    pub scurved: i32,
    pub ecurved: i32,
}

/// `struct pointdata`.
#[derive(Clone, Debug, Default)]
pub(super) struct PointData {
    pub sp: Option<Pid>,
    pub ss: usize,
    pub ttfindex: usize,
    pub base: Bp,
    pub nextunit: Bp,
    pub prevunit: Bp,
    pub nextline: Option<usize>,
    pub prevline: Option<usize>,
    pub nextedges: [Option<Sid>; 2],
    pub prevedges: [Option<Sid>; 2],
    pub bothedge: Option<Sid>,
    pub next_e_t: [f64; 2],
    pub prev_e_t: [f64; 2],
    pub both_e_t: f64,
    pub next_e_cnt: usize,
    pub prev_e_cnt: usize,
    pub next_dist: [f64; 2],
    pub prev_dist: [f64; 2],
    pub nextstems: Vec<usize>,
    pub prevstems: Vec<usize>,
    pub next_is_l: Vec<bool>,
    pub prev_is_l: Vec<bool>,
    pub nextlen: f64,
    pub prevlen: f64,
    pub value: i32,
    pub nextlinear: bool,
    pub nextzero: bool,
    pub prevlinear: bool,
    pub prevzero: bool,
    pub colinear: bool,
    pub symetrical_h: bool,
    pub symetrical_v: bool,
    pub next_hor: bool,
    pub next_ver: bool,
    pub prev_hor: bool,
    pub prev_ver: bool,
    pub ticked: bool,
    pub touched: u8,
    pub affected: u8,
    pub x_extr: u8,
    pub y_extr: u8,
    pub x_corner: u8,
    pub y_corner: u8,
    pub newpos: Bp,
    pub newnext: Bp,
    pub newprev: Bp,
    pub posdir: Bp,
    pub projection: f64,
}

impl PointData {
    pub fn nextcnt(&self) -> usize {
        self.nextstems.len()
    }
    pub fn prevcnt(&self) -> usize {
        self.prevstems.len()
    }
}

/// `struct linedata`.
#[derive(Clone, Debug, Default)]
pub(super) struct LineData {
    pub unit: Bp,
    pub online: Bp,
    pub is_left: bool,
    pub length: f64,
    pub points: Vec<usize>,
}

/// `struct stem_chunk`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Chunk {
    pub parent: usize,
    pub l: Option<usize>,
    pub r: Option<usize>,
    pub lpotential: bool,
    pub rpotential: bool,
    /// The side of the point the chunk uses: 0 previous, 1 next, 2 both.
    pub lnext: u8,
    pub rnext: u8,
    pub ltick: bool,
    pub rtick: bool,
    pub stub: u8,
    pub stemcheat: u8,
    pub is_ball: bool,
    pub ball_m: Option<usize>,
    pub l_e_idx: usize,
    pub r_e_idx: usize,
}

/// `struct dependent_stem`.
#[derive(Clone, Copy, Debug)]
pub(super) struct DependentStem {
    pub stem: usize,
    pub lbase: bool,
    pub dep_type: u8,
}

/// `struct dependent_serif`.
#[derive(Clone, Copy, Debug)]
pub(super) struct DependentSerif {
    pub stem: usize,
    pub width: f64,
    pub lbase: bool,
    pub is_ball: bool,
}

/// `struct stemdata`.
#[derive(Clone, Debug, Default)]
pub(super) struct StemData {
    pub unit: Bp,
    pub l_to_r: Bp,
    pub left: Bp,
    pub right: Bp,
    pub newunit: Bp,
    pub newleft: Bp,
    pub newright: Bp,
    pub leftidx: i32,
    pub rightidx: i32,
    pub keypts: [Option<usize>; 4],
    pub lmin: f64,
    pub lmax: f64,
    pub rmin: f64,
    pub rmax: f64,
    pub width: f64,
    pub chunks: Vec<Chunk>,
    /// The active zones: the first `activecnt` are merged; the C copies
    /// the unmerged count, and its length sums run over all of them.
    pub active: Vec<Segment>,
    pub activecnt: usize,
    pub toobig: u8,
    pub positioned: bool,
    pub ticked: bool,
    pub ghost: bool,
    pub bbox: bool,
    pub ldone: bool,
    pub rdone: bool,
    pub italic: bool,
    pub blue: i32,
    pub len: f64,
    pub clen: f64,
    pub bundle: Option<Bundle>,
    pub lpcnt: i32,
    pub rpcnt: i32,
    pub leftline: Option<usize>,
    pub rightline: Option<usize>,
    pub master: Option<usize>,
    pub next_c_m: Option<usize>,
    pub prev_c_m: Option<usize>,
    pub confl_cnt: i32,
    pub dependent: Vec<DependentStem>,
    pub serifs: Vec<DependentSerif>,
}

/// Which of the glyph data's bundles a stem is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bundle {
    H,
    V,
    I,
}

/// `struct stembundle`.
#[derive(Clone, Debug, Default)]
pub(super) struct StemBundle {
    pub unit: Bp,
    pub l_to_r: Bp,
    pub bp: Bp,
    pub stemlist: Vec<usize>,
}

/// `struct vchunk`.
#[derive(Clone, Copy, Debug, Default)]
struct VChunk {
    chunk: Option<(usize, usize)>,
    dist: f64,
    parallel: bool,
    value: i32,
}

/// `struct st`: a spline crossing a test line, at `st`, `lt` along it.
#[derive(Clone, Copy, Debug, Default)]
struct St {
    s: Sid,
    st: f64,
    lt: f64,
}

/// `struct glyphdata`.
pub(super) struct GlyphData {
    pub sp: Splines,
    /// Per spline point: its point number (`ptindex`), TrueType number
    /// (`ttfindex`) and its next control point's (`nextcpindex`).
    pub ptindex: Vec<usize>,
    pub ttfindex: Vec<usize>,
    pub nextcpindex: Vec<usize>,
    pub bd: BlueData,
    pub fuzz: i32,
    pub emsize: f64,
    pub order2: bool,
    pub has_slant: bool,
    pub slant_unit: Bp,
    pub italic_angle: f64,
    pub contourends: Vec<i32>,
    pub realcnt: usize,
    pub norefpcnt: usize,
    pub pcnt: usize,
    pub points: Vec<PointData>,
    pub stems: Vec<StemData>,
    pub lines: Vec<LineData>,
    pub hbundle: Option<StemBundle>,
    pub vbundle: Option<StemBundle>,
    pub ibundle: Option<StemBundle>,
    /// The monotonics SSsToMContours made, with their first.
    pub mono: Vec<super::splineoverlap::Mono>,
    pub ms: Option<Mid>,
    /// MakeVirtualLine's bounds: the glyph's, 10 units out.
    pub size: DBounds,
    /// SplineCharFindBounds of the glyph, references included.
    pub bounds: DBounds,
    pub only_hv: bool,
    pub err: DistErrors,
    /// FONTWORKS_GLYPH_DATA_DEBUG names this glyph: trace as GLYPH_DATA_DEBUG does.
    pub debug: bool,
    lspace: Vec<Segment>,
    rspace: Vec<Segment>,
    bothspace: Vec<Segment>,
    activespace: Vec<Segment>,
    sspace: Vec<Sid>,
    stspace: Vec<St>,
}

const NONE16: usize = 0xffff;

// ------------------------------------------------------ small helpers

fn atan2(y: f64, x: f64) -> f64 {
    y.atan2(x)
}

/// `sqrt(pow(x,2) + pow(y,2))`: pow does not contract.
fn hypot_pow(x: f64, y: f64) -> f64 {
    (x.powi(2) + y.powi(2)).sqrt()
}

/// `IsUnitHV`: 2 vertical, 1 horizontal, 0 neither.
pub(super) fn is_unit_hv(unit: Bp, strict: bool) -> i32 {
    let angle = atan2(unit.y, unit.x);
    let deviation = if strict { STEM_SLOPE_ERROR } else { STUB_SLOPE_ERROR };
    if angle.abs() >= FF_PI / 2.0 - deviation && angle.abs() <= FF_PI / 2.0 + deviation {
        2
    } else if angle.abs() <= deviation || angle.abs() >= FF_PI - deviation {
        1
    } else {
        0
    }
}

/// `UnitCloserToHV`.
fn unit_closer_to_hv(u1: Bp, u2: Bp) -> i32 {
    let mut adiff1 = atan2(u1.y, u1.x).abs();
    let mut adiff2 = atan2(u2.y, u2.x).abs();
    if adiff1 > FF_PI * 0.25 && adiff1 < FF_PI * 0.75 {
        adiff1 = (adiff1 - FF_PI * 0.5).abs();
    } else if adiff1 >= FF_PI * 0.75 {
        adiff1 = FF_PI - adiff1;
    }
    if adiff2 > FF_PI * 0.25 && adiff2 < FF_PI * 0.75 {
        adiff2 = (adiff2 - FF_PI * 0.5).abs();
    } else if adiff2 >= FF_PI * 0.75 {
        adiff2 = FF_PI - adiff2;
    }
    if adiff1 < adiff2 {
        1
    } else if adiff1 > adiff2 {
        -1
    } else {
        0
    }
}

/// `GetUnitAngle`.
fn get_unit_angle(u1: Bp, u2: Bp) -> f64 {
    let dy = u1.x.mul_add(u2.y, -(u1.y * u2.x));
    let dx = u1.x.mul_add(u2.x, u1.y * u2.y);
    atan2(dy, dx)
}

/// `UnitsOrthogonal`.
fn units_orthogonal(u1: Bp, u2: Bp, strict: bool) -> bool {
    let deviation = if strict { STEM_SLOPE_ERROR } else { STUB_SLOPE_ERROR };
    let angle = get_unit_angle(u1, u2);
    angle.abs() >= FF_PI / 2.0 - deviation && angle.abs() <= FF_PI / 2.0 + deviation
}

/// `UnitsParallel`.
pub(super) fn units_parallel(u1: Bp, u2: Bp, strict: bool) -> bool {
    let deviation = if strict { STEM_SLOPE_ERROR } else { STUB_SLOPE_ERROR };
    let angle = get_unit_angle(u1, u2);
    angle.abs() <= deviation || angle.abs() >= FF_PI - deviation
}

/// `RealNear`.
fn real_near(a: f64, b: f64) -> bool {
    crate::autowidth::real_near(a, b)
}

/// `SplineCurvature`.
fn spline_curvature(sl: &Sl, t: f64) -> f64 {
    let [x, y] = sl.s;
    let dxdt = (3.0 * x.a).mul_add(t, 2.0 * x.b).mul_add(t, x.c);
    let dydt = (3.0 * y.a).mul_add(t, 2.0 * y.b).mul_add(t, y.c);
    let d2xdt2 = (6.0 * x.a).mul_add(t, 2.0 * x.b);
    let d2ydt2 = (6.0 * y.a).mul_add(t, 2.0 * y.b);
    let denom = dxdt.mul_add(dxdt, dydt * dydt).powf(3.0 / 2.0);
    let numer = dxdt.mul_add(d2ydt2, -(dydt * d2xdt2));
    if numer == 0.0 {
        return 0.0;
    }
    if denom == 0.0 {
        return CURVATURE_ERROR;
    }
    numer / denom
}

/// `SplineLength`: 128 chords, the constant term left out.
fn spline_length(sl: &Sl) -> f64 {
    let [x, y] = sl.s;
    let (mut len, mut lastx, mut lasty) = (0.0f64, 0.0f64, 0.0f64);
    let mut t = 1.0 / 128.0;
    while t <= 1.0001 {
        let curx = x.a.mul_add(t, x.b).mul_add(t, x.c) * t;
        let cury = y.a.mul_add(t, y.b).mul_add(t, y.c) * t;
        len += (curx - lastx).mul_add(curx - lastx, (cury - lasty) * (cury - lasty)).sqrt();
        (lastx, lasty) = (curx, cury);
        t += 1.0 / 128.0;
    }
    len
}

/// The `[which]` coordinate of a point (`(&bp.x)[which]`).
fn co(b: Bp, which: usize) -> f64 {
    b.get(which)
}

fn real_within(a: f64, b: f64, f: f64) -> bool {
    a - b <= f && b - a <= f
}

extern "C" fn stcmp(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[St]`.
    let (a, b) = unsafe { (&*a.cast::<St>(), &*b.cast::<St>()) };
    if a.lt > b.lt {
        1
    } else if a.lt < b.lt {
        -1
    } else {
        0
    }
}

// ------------------------------------------------- points and edges

impl GlyphData {
    fn sl(&self, s: Sid) -> &Sl {
        &self.sp.s[s]
    }
    fn me(&self, p: Pid) -> Bp {
        self.sp.p[p].me
    }
    fn pt(&self, p: Pid) -> &Sp {
        &self.sp.p[p]
    }
    fn s_from(&self, s: Sid) -> Pid {
        self.sp.s[s].from
    }
    fn s_to(&self, s: Sid) -> Pid {
        self.sp.s[s].to
    }

    /// Runs `f` with the arena and the monotonics as splineoverlap's `Ov`.
    fn with_ov<R>(&mut self, f: impl FnOnce(&mut Ov) -> R) -> R {
        let m = std::mem::take(&mut self.mono);
        let mut ov = Ov::new(&mut self.sp, m);
        let r = f(&mut ov);
        self.mono = ov.take_monos();
        r
    }

    /// `MonotonicFindAt` into `gd->space`.
    fn find_at(&mut self, which: usize, test: f64) -> Vec<Option<Mid>> {
        let ms = self.ms;
        self.with_ov(|ov| ov.find_at(ms, which, test))
    }

    /// `IsInflectionPoint`.
    pub(super) fn is_inflection_point(&self, pd: usize) -> bool {
        const CURVATURE_THRESHOLD: f64 = 1e-9;
        let Some(sp) = self.points[pd].sp else { return false };
        let (Some(sprev), Some(snext)) = (self.pt(sp).prev, self.pt(sp).next) else { return false };
        if !self.points[pd].colinear {
            return false;
        }
        // A single-point contour's point is no inflection.
        if self.s_from(sprev) == sp {
            return false;
        }
        let mut prev = Some(sprev);
        let mut inn = 0.0f64;
        while let Some(p) = prev.filter(|_| inn.abs() < CURVATURE_THRESHOLD) {
            inn = spline_curvature(self.sl(p), 1.0);
            if inn.abs() < CURVATURE_THRESHOLD {
                inn = spline_curvature(self.sl(p), 0.0);
            }
            if inn.abs() < CURVATURE_THRESHOLD {
                prev = self.pt(self.s_from(p)).prev;
            }
            // The C reads the new spline's end without checking it.
            let Some(p) = prev else { break };
            if self.points[self.ptindex[self.s_to(p)]].colinear {
                break;
            }
        }
        let mut next = Some(snext);
        let mut out = 0.0f64;
        while let Some(n) = next.filter(|_| out.abs() < CURVATURE_THRESHOLD) {
            out = spline_curvature(self.sl(n), 0.0);
            if out.abs() < CURVATURE_THRESHOLD {
                out = spline_curvature(self.sl(n), 1.0);
            }
            if out.abs() < CURVATURE_THRESHOLD {
                next = self.pt(self.s_to(n)).next;
            }
            let Some(n) = next else { break };
            if self.points[self.ptindex[self.s_from(n)]].colinear {
                break;
            }
        }
        if inn == 0.0 || out == 0.0 || (prev != Some(sprev) && next != Some(snext)) {
            return false;
        }
        inn /= inn.abs();
        out /= out.abs();
        inn * out < 0.0
    }

    /// `SplineFigureOpticalSlope`: a straightish spline with tiny control
    /// points gets the direction it looks to have.
    fn spline_figure_optical_slope(&self, s: Sid, start_at_from: bool, dir: &mut Bp) -> bool {
        if is_unit_hv(*dir, true) != 0 {
            return false;
        }
        let sl = self.sl(s);
        let (incr, base) = if start_at_from { (-0.1, self.me(sl.from)) } else { (0.1, self.me(sl.to)) };
        let mut t = 0.5 - incr;
        let mut average_dir = Bp::default();
        while t > 0.0 && t < 1.0 {
            let pos = Bp::new(sl.s[0].at(t), sl.s[1].at(t));
            average_dir.x += pos.x - base.x;
            average_dir.y += pos.y - base.y;
            t += incr;
        }
        let len = hypot_pow(average_dir.x, average_dir.y);
        if len == 0.0 {
            return false;
        }
        average_dir.x /= len;
        average_dir.y /= len;
        let normal = Bp::new(average_dir.y, -average_dir.x);
        let mut t = 0.5 - incr;
        while t > 0.0 && t < 1.0 {
            let pos = Bp::new(sl.s[0].at(t), sl.s[1].at(t));
            let off = (pos.x - base.x).mul_add(normal.x, (pos.y - base.y) * normal.y);
            if off < -self.err.hv || off > self.err.hv {
                return false;
            }
            t += incr;
        }
        if units_parallel(*dir, normal, true) {
            // Prefer the direction closer to horizontal or vertical.
            let (dx, dy) = (dir.x.abs(), dir.y.abs());
            let d = if dx < dy { dx } else { dy };
            let (ax, ay) = (average_dir.x.abs(), average_dir.y.abs());
            let a = if ax < ay { ax } else { ay };
            if d < a {
                return false;
            }
        }
        *dir = average_dir;
        true
    }

    /// `PointInit`.
    fn point_init(&mut self, sp: Pid, ss: usize) {
        let idx = self.ptindex[sp];
        if idx >= self.pcnt {
            return;
        }
        let set = self.sp.sets[ss].unwrap();
        let p = self.pt(sp).clone();
        let mut nextpd: Option<usize> = None;
        let prevpd: Option<usize> = None;
        {
            let pd = &mut self.points[idx];
            pd.sp = Some(sp);
            pd.ss = ss;
            pd.x_extr = 0;
            pd.y_extr = 0;
            pd.base = p.me;
            pd.ttfindex = self.ttfindex[sp];
            pd.nextstems.clear();
            pd.prevstems.clear();
            pd.next_is_l.clear();
            pd.prev_is_l.clear();
        }
        if !p.nonextcp && self.order2 && self.nextcpindex[sp] < self.realcnt {
            let n = self.nextcpindex[sp];
            nextpd = Some(n);
            let tt = self.nextcpindex[sp];
            let npd = &mut self.points[n];
            npd.ss = ss;
            npd.x_extr = 0;
            npd.y_extr = 0;
            npd.base = p.nextcp;
            npd.ttfindex = tt;
        }
        if !p.noprevcp && self.order2 {
            if let Some(pr) = p.prev {
                let pf = self.s_from(pr);
                if self.nextcpindex[pf] < self.realcnt {
                    // The C stores the previous control point's data in
                    // `nextpd` too, so the next unit below goes to it.
                    let n = self.nextcpindex[pf];
                    nextpd = Some(n);
                    let npd = &mut self.points[n];
                    npd.ss = ss;
                    npd.x_extr = 0;
                    npd.y_extr = 0;
                    npd.base = p.prevcp;
                    npd.ttfindex = n;
                }
            }
        }

        // The next direction.
        let mut nextunit;
        let mut nextlinear = false;
        match p.next {
            None => {
                let f = self.me(set.first);
                nextunit = Bp::new(f.x - p.me.x, f.y - p.me.y);
                nextlinear = true;
            }
            Some(n) if self.sl(n).knownlinear => {
                let t = self.me(self.s_to(n));
                nextunit = Bp::new(t.x - p.me.x, t.y - p.me.y);
                nextlinear = true;
            }
            Some(n) if p.nonextcp => {
                let t = self.pt(self.s_to(n)).prevcp;
                nextunit = Bp::new(t.x - p.me.x, t.y - p.me.y);
            }
            Some(_) => {
                nextunit = Bp::new(p.nextcp.x - p.me.x, p.nextcp.y - p.me.y);
            }
        }
        self.points[idx].nextlinear = nextlinear;
        let len = hypot_pow(nextunit.x, nextunit.y);
        if len == 0.0 {
            self.points[idx].nextzero = true;
            self.points[idx].nextunit = nextunit;
        } else {
            self.points[idx].nextlen = len;
            nextunit.x /= len;
            nextunit.y /= len;
            if let Some(n) = p.next.filter(|&n| !self.sl(n).knownlinear) {
                self.spline_figure_optical_slope(n, true, &mut nextunit);
            }
            let hv = is_unit_hv(nextunit, true);
            if hv == 2 {
                nextunit.x = 0.0;
                nextunit.y = if nextunit.y > 0.0 { 1.0 } else { -1.0 };
            } else if hv == 1 {
                nextunit.y = 0.0;
                nextunit.x = if nextunit.x > 0.0 { 1.0 } else { -1.0 };
            }
            let pd = &mut self.points[idx];
            pd.nextunit = nextunit;
            if nextunit.y == 0.0 {
                pd.next_hor = true;
            } else if nextunit.x == 0.0 {
                pd.next_ver = true;
            }
            if let Some(n) = nextpd {
                self.points[n].prevunit = Bp::new(-nextunit.x, -nextunit.y);
            }
        }

        // The previous direction.
        let mut prevunit;
        let mut prevlinear = false;
        match p.prev {
            None => {
                let l = self.me(set.last);
                prevunit = Bp::new(l.x - p.me.x, l.y - p.me.y);
                prevlinear = true;
            }
            Some(n) if self.sl(n).knownlinear => {
                let f = self.me(self.s_from(n));
                prevunit = Bp::new(f.x - p.me.x, f.y - p.me.y);
                prevlinear = true;
            }
            Some(n) if p.noprevcp => {
                let f = self.pt(self.s_from(n)).nextcp;
                prevunit = Bp::new(f.x - p.me.x, f.y - p.me.y);
            }
            Some(_) => {
                prevunit = Bp::new(p.prevcp.x - p.me.x, p.prevcp.y - p.me.y);
            }
        }
        self.points[idx].prevlinear = prevlinear;
        let len = hypot_pow(prevunit.x, prevunit.y);
        if len == 0.0 {
            self.points[idx].prevzero = true;
            self.points[idx].prevunit = prevunit;
        } else {
            self.points[idx].prevlen = len;
            prevunit.x /= len;
            prevunit.y /= len;
            if let Some(n) = p.prev.filter(|&n| !self.sl(n).knownlinear) {
                self.spline_figure_optical_slope(n, false, &mut prevunit);
            }
            let hv = is_unit_hv(prevunit, true);
            if hv == 2 {
                prevunit.x = 0.0;
                prevunit.y = if prevunit.y > 0.0 { 1.0 } else { -1.0 };
            } else if hv == 1 {
                prevunit.y = 0.0;
                prevunit.x = if prevunit.x > 0.0 { 1.0 } else { -1.0 };
            }
            let pd = &mut self.points[idx];
            pd.prevunit = prevunit;
            if prevunit.y == 0.0 {
                pd.prev_hor = true;
            } else if prevunit.x == 0.0 {
                pd.prev_ver = true;
            }
            // `prevpd` is never set in the C.
            if let Some(n) = prevpd {
                self.points[n].nextunit = Bp::new(-prevunit.x, -prevunit.y);
            }
        }
        {
            let pd = &mut self.points[idx];
            let same = pd.prevunit.x.mul_add(pd.nextunit.x, pd.prevunit.y * pd.nextunit.y);
            if same < -0.95 {
                pd.colinear = true;
            }
        }
        let pd = self.points[idx].clone();
        if (pd.prev_hor || pd.next_hor) && pd.colinear {
            if self.is_spline_peak(idx, false, false, 1) != 0 {
                self.points[idx].y_extr = 1;
            } else if self.is_spline_peak(idx, true, false, 1) != 0 {
                self.points[idx].y_extr = 2;
            }
        } else if (pd.prev_ver || pd.next_ver) && pd.colinear {
            if self.is_spline_peak(idx, true, true, 1) != 0 {
                self.points[idx].x_extr = 1;
            } else if self.is_spline_peak(idx, false, true, 1) != 0 {
                self.points[idx].x_extr = 2;
            }
        } else {
            if (pd.nextunit.y < 0.0 && pd.prevunit.y < 0.0) || (pd.nextunit.y > 0.0 && pd.prevunit.y > 0.0) {
                if self.is_spline_peak(idx, false, false, 2) != 0 {
                    self.points[idx].y_corner = 1;
                } else if self.is_spline_peak(idx, true, false, 2) != 0 {
                    self.points[idx].y_corner = 2;
                }
            }
            if (pd.nextunit.x < 0.0 && pd.prevunit.x < 0.0) || (pd.nextunit.x > 0.0 && pd.prevunit.x > 0.0) {
                if self.is_spline_peak(idx, true, true, 2) != 0 {
                    self.points[idx].x_corner = 1;
                } else if self.is_spline_peak(idx, false, true, 2) != 0 {
                    self.points[idx].x_corner = 2;
                }
            }
        }
        if self.debug {
            let (pd, q) = (&self.points[idx], self.pt(sp).clone());
            eprintln!("PI {idx} me {:.4} {:.4} ttf {} ncp {} nonext {} noprev {} nextcp {:.4} {:.4} prevcp {:.4} {:.4} nu {:.6} {:.6} pu {:.6} {:.6} nz {} pz {} nlin {} plin {} col {} xe {} ye {} xc {} yc {}", q.me.x, q.me.y, self.ttfindex[sp], self.nextcpindex[sp], q.nonextcp as i32, q.noprevcp as i32, q.nextcp.x, q.nextcp.y, q.prevcp.x, q.prevcp.y, pd.nextunit.x, pd.nextunit.y, pd.prevunit.x, pd.prevunit.y, pd.nextzero as i32, pd.prevzero as i32, pd.nextlinear as i32, pd.prevlinear as i32, pd.colinear as i32, pd.x_extr, pd.y_extr, pd.x_corner, pd.y_corner);
        }
        if HINT_DIAGONAL_INTERSECTIONS {
            let pd = &mut self.points[idx];
            if (pd.y_corner != 0 || pd.y_extr != 0) && real_near(pd.nextunit.x, -pd.prevunit.x) && real_near(pd.nextunit.y, pd.prevunit.y) && !pd.nextzero {
                pd.symetrical_h = true;
            } else if (pd.x_corner != 0 || pd.x_extr != 0) && real_near(pd.nextunit.y, -pd.prevunit.y) && real_near(pd.nextunit.x, pd.prevunit.x) && !pd.nextzero {
                pd.symetrical_v = true;
            }
        }
    }

    /// `IsSplinePeak`: whether the point is a top (or bottom) of the
    /// outline in `!is_x`, as the winding at it says; the sign it gives.
    pub(super) fn is_spline_peak(&mut self, pd: usize, outer: bool, is_x: bool, flags: i32) -> i32 {
        let ix = is_x as usize;
        let nx = (!is_x) as usize;
        let Some(sp) = self.points[pd].sp else { return 0 };
        let p = self.pt(sp).clone();
        let base = co(p.me, nx);
        let nextctl = if p.nonextcp { base } else { co(p.nextcp, nx) };
        let prevctl = if p.noprevcp { base } else { co(p.prevcp, nx) };
        let (mut next, mut prev) = (base, base);
        let (Some(mut snext), Some(mut sprev)) = (p.next, p.prev) else { return 0 };
        if flags & 2 == 0 && (p.nonextcp || p.noprevcp) {
            return 0;
        } else if flags & 1 == 0 && self.points[pd].colinear {
            return 0;
        }
        if flags & 4 != 0 {
            while self.pt(self.s_to(snext)).next.is_some() && self.s_to(snext) != sp && next == base {
                next = co(self.me(self.s_to(snext)), nx);
                snext = self.pt(self.s_to(snext)).next.unwrap();
            }
            while self.pt(self.s_from(sprev)).prev.is_some() && self.s_from(sprev) != sp && prev == base {
                prev = co(self.me(self.s_from(sprev)), nx);
                sprev = self.pt(self.s_from(sprev)).prev.unwrap();
            }
        } else {
            next = co(self.me(self.s_to(snext)), nx);
            prev = co(self.me(self.s_from(sprev)), nx);
        }
        let desired = if prev < base && next < base && nextctl <= base && prevctl <= base {
            if outer { -1 } else { 1 }
        } else if prev > base && next > base && prevctl >= base && nextctl >= base {
            if outer { 1 } else { -1 }
        } else {
            return 0;
        };
        let space = self.find_at(ix, co(p.me, ix));
        let (mut wprev, mut wnext) = (0, 0);
        for m in space.iter().map_while(|m| *m) {
            let mo = &self.mono[m];
            let s = mo.s;
            let w = if mo.up(ix) { 1 } else { -1 };
            if self.s_from(s) == sp {
                wnext = w;
            } else if self.s_to(s) == sp {
                wprev = w;
            }
        }
        if wnext != 0 && wprev != 0 && wnext != wprev {
            let unit_p = co(self.points[pd].prevunit, nx);
            let unit_n = co(self.points[pd].nextunit, nx);
            if unit_p < unit_n && ((outer && wprev == 1) || (!outer && wprev == -1)) {
                return desired;
            } else if unit_p > unit_n && ((outer && wnext == 1) || (!outer && wnext == -1)) {
                return desired;
            }
        } else if wnext == desired || wprev == desired {
            return desired;
        }
        0
    }

    /// `BBoxIntersectsLine`.
    fn bbox_intersects_line(&self, s: Sid, line: Sid) -> bool {
        let sl = self.sl(s);
        let (fm, tm) = (self.me(sl.from), self.me(sl.to));
        let (tp, fnc) = (self.pt(sl.to).prevcp, self.pt(sl.from).nextcp);
        let mut b = DBounds { minx: fm.x, maxx: fm.x, miny: fm.y, maxy: fm.y };
        for q in [tm, tp, fnc] {
            if q.x < b.minx {
                b.minx = q.x;
            } else if q.x > b.maxx {
                b.maxx = q.x;
            }
            if q.y < b.miny {
                b.miny = q.y;
            } else if q.y > b.maxy {
                b.maxy = q.y;
            }
        }
        let l = self.sl(line).s;
        if l[0].c != 0.0 {
            let t = (b.minx - l[0].d) / l[0].c;
            let y = l[1].c.mul_add(t, l[1].d);
            if y >= b.miny && y <= b.maxy {
                return true;
            }
            let t = (b.maxx - l[0].d) / l[0].c;
            let y = l[1].c.mul_add(t, l[1].d);
            if y >= b.miny && y <= b.maxy {
                return true;
            }
        }
        if l[1].c != 0.0 {
            let t = (b.miny - l[1].d) / l[1].c;
            let x = l[0].c.mul_add(t, l[0].d);
            if x >= b.minx && x <= b.maxx {
                return true;
            }
            let t = (b.maxy - l[1].d) / l[1].c;
            let x = l[0].c.mul_add(t, l[0].d);
            if x >= b.minx && x <= b.maxx {
                return true;
            }
        }
        false
    }

    /// `LineType`: 0 a normal crossing, 1 this and the next are one
    /// crossing through an end point, 2 both are a touch to be ignored.
    fn line_type(&self, st: &[St], i: usize, cnt: usize, line: Sid) -> i32 {
        if st[i].st > 0.01 && st[i].st < 0.99 {
            return 0;
        }
        if i + 1 >= cnt {
            return 0;
        }
        if st[i + 1].st > 0.01 && st[i + 1].st < 0.99 {
            return 0;
        }
        let sp = if st[i].st < 0.5 && st[i + 1].st > 0.5 {
            if self.pt(self.s_to(st[i + 1].s)).next != Some(st[i].s) {
                return 0;
            }
            self.s_from(st[i].s)
        } else if st[i].st > 0.5 && st[i + 1].st < 0.5 {
            if self.pt(self.s_to(st[i].s)).next != Some(st[i + 1].s) {
                return 0;
            }
            self.s_to(st[i].s)
        } else {
            return 0;
        };
        let p = self.pt(sp);
        let mut nextcp = if !p.nonextcp { p.nextcp } else { self.me(self.s_to(p.next.unwrap())) };
        let mut prevcp = if !p.noprevcp { p.prevcp } else { self.me(self.s_from(p.prev.unwrap())) };
        let l = self.sl(line).s;
        // `c*(st+st)/2 + d`: the product is divided, so only the
        // division's result is added (no contraction across the division).
        let here = Bp::new(l[0].c * (st[i].st + st[i + 1].st) / 2.0 + l[0].d, l[1].c * (st[i].st + st[i + 1].st) / 2.0 + l[1].d);
        nextcp.x -= here.x;
        nextcp.y -= here.y;
        prevcp.x -= here.x;
        prevcp.y -= here.y;
        let dn = nextcp.x.mul_add(l[1].c, -(nextcp.y * l[0].c));
        let dp = prevcp.x.mul_add(l[1].c, -(prevcp.y * l[0].c));
        if dn * dp < 0.0 { 1 } else { 2 }
    }

    /// `MonotonicOrder`: the splines the line crosses, ordered along it.
    fn monotonic_order(&mut self, line: Sid) -> usize {
        let mut st = Vec::new();
        let sspace = self.sspace.clone();
        for s in sspace {
            if !self.bbox_intersects_line(s, line) {
                continue;
            }
            // Lines along the test direction add nothing.
            let (ls, ss) = (self.sl(line).s, self.sl(s).s);
            if self.sl(s).islinear && real_near(ls[0].c * ss[1].c, ls[1].c * ss[0].c) {
                continue;
            }
            let x = self.with_ov(|ov| ov.splines_intersect_pub(line, s));
            if x.found <= 0 {
                continue;
            }
            for k in 0..10 {
                if x.t2s[k] == -1.0 {
                    break;
                }
                if x.t2s[k] >= 0.0 && x.t2s[k] <= 1.0 {
                    st.push(St { s, lt: x.t1s[k], st: x.t2s[k] });
                }
            }
        }
        super::splineoverlap::c_qsort(&mut st, stcmp);
        let cnt = st.len();
        self.stspace = st;
        cnt
    }

    /// `MonotonicFindAlong`: the spline across from `findme` on the line.
    fn monotonic_find_along(&self, line: Sid, cnt: usize, findme: Sid, other_t: &mut f64) -> Option<Sid> {
        let st = &self.stspace;
        let mut eo = 0;
        let mut i = 0;
        while i < cnt {
            let s = st[i].s;
            if s == findme {
                if eo & 1 != 0 && i > 0 {
                    *other_t = st[i - 1].st;
                    return Some(st[i - 1].s);
                } else if eo & 1 == 0 && i + 1 < cnt {
                    *other_t = st[i + 1].st;
                    return Some(st[i + 1].s);
                }
                return None;
            }
            if i + 1 < cnt && st[i + 1].s == findme {
                eo += 1;
            } else {
                match self.line_type(st, i, cnt, line) {
                    0 => eo += 1,
                    1 => {
                        eo += 1;
                        i += 1;
                    }
                    2 => i += 1,
                    _ => {}
                }
            }
            i += 1;
        }
        None
    }

    /// `MonotonicFindStemBounds`: whether the line still crosses the stem's
    /// two edges near where they were.
    fn monotonic_find_stem_bounds(&self, line: Sid, cnt: usize, fudge: f64, stem: &StemData) -> bool {
        let st = &self.stspace;
        let l = self.sl(line).s;
        let mut lmin = if stem.lmin < -fudge { stem.lmin } else { -fudge };
        let mut lmax = if stem.lmax > fudge { stem.lmax } else { fudge };
        let mut rmin = if stem.rmin < -fudge { stem.rmin } else { -fudge };
        let mut rmax = if stem.rmax > fudge { stem.rmax } else { fudge };
        lmin -= 0.0001;
        lmax += 0.0001;
        rmin -= 0.0001;
        rmax += 0.0001;
        let proj = |lt: f64, base: Bp| {
            // ((c*lt + d - left.x)*l_to_r.x + (c*lt + d - left.y)*l_to_r.y
            let ax = l[0].c.mul_add(lt, l[0].d) - base.x;
            let ay = l[1].c.mul_add(lt, l[1].d) - base.y;
            ax.mul_add(stem.l_to_r.x, ay * stem.l_to_r.y)
        };
        let mut eo = 0;
        let mut i = 0;
        while i < cnt {
            let pos = proj(st[i].lt, stem.left);
            let npos = if i + 1 < cnt { proj(st[i + 1].lt, stem.left) } else { 1e4 };
            if pos >= lmin && pos <= lmax {
                let j = if eo & 1 != 0 && i > 0 {
                    i - 1
                } else if eo & 1 == 0 && i + 1 < cnt {
                    i + 1
                } else {
                    return false;
                };
                let pos = proj(st[j].lt, stem.right);
                if pos >= rmin && pos <= rmax {
                    return true;
                }
            }
            if i + 1 < cnt && npos >= lmin && npos <= lmax {
                eo += 1;
            } else {
                match self.line_type(st, i, cnt, line) {
                    0 => eo += 1,
                    1 => {
                        eo += 1;
                        i += 1;
                    }
                    2 => i += 1,
                    _ => {}
                }
            }
            i += 1;
        }
        false
    }
}

/// `MatchWinding`: the `idx`th monotonic past `i` where the winding
/// returns to zero, searching back or forward as the winding says.
fn match_winding(gd: &GlyphData, space: &[Option<Mid>], i: usize, nw: i32, winding: i32, which: usize, idx: i32) -> Option<usize> {
    let mut cnt = 0;
    let w = |m: Mid| if gd.mono[m].up(which) { 1 } else { -1 };
    let mut winding_now = nw;
    if (nw < 0 && winding > 0) || (nw > 0 && winding < 0) {
        for j in (0..i).rev() {
            winding_now += w(space[j].unwrap());
            if winding_now == 0 {
                if cnt == idx {
                    return Some(j);
                }
                cnt += 1;
            }
        }
    } else {
        let mut j = i + 1;
        while let Some(Some(m)) = space.get(j) {
            winding_now += w(*m);
            if winding_now == 0 {
                if cnt == idx {
                    return Some(j);
                }
                cnt += 1;
            }
            j += 1;
        }
    }
    None
}

/// `(stem_slope_error + stub_slope_error)/2`, computed in float as the C
/// does with two floats.
fn mid_err() -> f64 {
    ((STEM_SLOPE_ERROR as f32 + STUB_SLOPE_ERROR as f32) / 2.0f32) as f64
}

/// One point to sort along a line (`line_pt_cmp`): its lines and place.
#[derive(Clone, Copy)]
struct LinePt {
    pd: usize,
    prevline: i64,
    nextline: i64,
    me: Bp,
}

thread_local! {
    /// The lines' `online` and `unit`, for `line_pt_cmp`.
    static LINES: std::cell::RefCell<Vec<(Bp, Bp)>> = const { std::cell::RefCell::new(Vec::new()) };
}

extern "C" fn line_pt_cmp(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[LinePt]`.
    let (p1, p2) = unsafe { (&*a.cast::<LinePt>(), &*b.cast::<LinePt>()) };
    // A line both points share, looked for from both sides so the
    // comparison is symmetric.
    let line = if p1.prevline >= 0 && (p1.prevline == p2.prevline || p1.prevline == p2.nextline) {
        p1.prevline
    } else if p1.nextline >= 0 && (p1.nextline == p2.prevline || p1.nextline == p2.nextline) {
        p1.nextline
    } else if p2.prevline >= 0 && (p2.prevline == p1.prevline || p2.prevline == p1.nextline) {
        p2.prevline
    } else if p2.nextline >= 0 && (p2.nextline == p1.prevline || p2.nextline == p1.nextline) {
        p2.nextline
    } else {
        return 0;
    };
    let (online, unit) = LINES.with(|l| l.borrow()[line as usize]);
    let ppos1 = (p1.me.x - online.x).mul_add(unit.x, (p1.me.y - online.y) * unit.y);
    let ppos2 = (p2.me.x - online.x).mul_add(unit.x, (p2.me.y - online.y) * unit.y);
    if ppos1 > ppos2 {
        1
    } else if ppos1 < ppos2 {
        -1
    } else {
        0
    }
}

fn opt_i64(v: Option<usize>) -> i64 {
    v.map_or(-1, |x| x as i64)
}

/// `CornerCorrectSide`.
fn corner_correct_side(pd: &PointData, x_dir: bool, is_l: bool) -> bool {
    let corner = if x_dir { pd.x_corner } else { pd.y_corner };
    let start = (x_dir && is_l) || (!x_dir && !is_l);
    let nx = (!x_dir) as usize;
    let unit_p = co(pd.prevunit, nx);
    let unit_n = co(pd.nextunit, nx);
    (start && ((corner == 1 && unit_p > 0.0 && unit_n > 0.0) || (corner == 2 && unit_p < 0.0 && unit_n < 0.0)))
        || (!start && ((corner == 1 && unit_p < 0.0 && unit_n < 0.0) || (corner == 2 && unit_p > 0.0 && unit_n > 0.0)))
}

/// `MiddleUnit`.
fn middle_unit(unit1: Bp, unit2: Bp) -> Bp {
    let u1 = unit1;
    let mut u2 = unit2;
    if u1.x.mul_add(u2.x, u1.y * u2.y) < 0.0 {
        u2 = Bp::new(-u2.x, -u2.y);
    }
    let mut ret = Bp::new((u1.x + u2.x) / 2.0, (u1.y + u2.y) / 2.0);
    let hyp = hypot_pow(ret.x, ret.y);
    ret.x /= hyp;
    ret.y /= hyp;
    let hv = is_unit_hv(ret, true);
    if hv != 0 {
        ret.x = if hv == 1 { 1.0 } else { 0.0 };
        ret.y = if hv == 1 { 0.0 } else { 1.0 };
    }
    ret
}

/// `(a.x - b.x)*u.y - (a.y - b.y)*u.x`: the distance across `u`.
fn cross_off(a: Bp, b: Bp, u: Bp) -> f64 {
    (a.x - b.x).mul_add(u.y, -((a.y - b.y) * u.x))
}

/// `(a.x - b.x)*u.x + (a.y - b.y)*u.y`: the distance along `u`.
fn along_off(a: Bp, b: Bp, u: Bp) -> f64 {
    (a.x - b.x).mul_add(u.x, (a.y - b.y) * u.y)
}

impl GlyphData {
    /// `PerturbAlongSpline`.
    fn perturb_along_spline(&self, s: Sid, bp: Bp, mut t: f64) -> Bp {
        let sl = self.sl(s);
        loop {
            let perturbed = Bp::new(sl.s[0].at(t), sl.s[1].at(t));
            if !real_within(perturbed.x, bp.x, 0.01) || !real_within(perturbed.y, bp.y, 0.01) {
                return perturbed;
            }
            if t < 0.5 {
                t *= 2.0;
                if t > 0.5 {
                    return perturbed;
                }
            } else {
                t = 1.0 - 2.0 * (1.0 - t);
                if t < 0.5 {
                    return perturbed;
                }
            }
        }
    }

    /// `MakeVirtualLine`: a line through `perturbed` normal to `dir`
    /// across the glyph, added to the arena until
    /// [`Self::drop_virtual_line`].
    fn make_virtual_line(&mut self, perturbed: Bp, dir: Bp) -> Sid {
        let norm = Bp::new(-dir.y, dir.x);
        let absnorm = Bp::new(norm.x.abs(), norm.y.abs());
        let mut sl = Sl { knownlinear: true, islinear: true, ..Default::default() };
        let size = self.size;
        if absnorm.x > absnorm.y {
            let t1 = (size.minx - perturbed.x) / norm.x;
            let t2 = (size.maxx - perturbed.x) / norm.x;
            sl.s[0].d = size.minx;
            sl.s[0].c = size.maxx - size.minx;
            sl.s[1].d = t1.mul_add(norm.y, perturbed.y);
            sl.s[1].c = (t2 - t1) * norm.y;
        } else {
            let t1 = (size.miny - perturbed.y) / norm.y;
            let t2 = (size.maxy - perturbed.y) / norm.y;
            sl.s[1].d = size.miny;
            sl.s[1].c = size.maxy - size.miny;
            sl.s[0].d = t1.mul_add(norm.x, perturbed.x);
            sl.s[0].c = (t2 - t1) * norm.x;
        }
        let e1 = Bp::new(sl.s[0].d, sl.s[1].d);
        let e2 = Bp::new(sl.s[0].d + sl.s[0].c, sl.s[1].d + sl.s[1].c);
        let (p1, p2, s) = (self.sp.p.len(), self.sp.p.len() + 1, self.sp.s.len());
        self.sp.p.push(Sp { next: Some(s), ..Sp::create(e1) });
        self.sp.p.push(Sp { prev: Some(s), ..Sp::create(e2) });
        sl.from = p1;
        sl.to = p2;
        self.sp.s.push(sl);
        s
    }

    fn drop_virtual_line(&mut self, s: Sid) {
        self.sp.s.truncate(s);
        let p = self.sp.p.len() - 2;
        self.sp.p.truncate(p);
    }

    /// `FindMatchingHVEdge`: the edges across from a point along a
    /// horizontal or vertical direction, by winding number.
    fn find_matching_hv_edge(&mut self, pd: usize, is_next: i32, edges: &mut [Option<Sid>; 2], other_t: &mut [f64], dist: &mut [f64; 2]) -> usize {
        let p = self.points[pd].clone();
        let sp = p.sp.unwrap();
        let (dir, t, s) = if is_next == 2 {
            // The bottom of a circumflex: a funky stem between its two
            // symmetrical sides.
            (Bp::new(if p.symetrical_h { 1.0 } else { 0.0 }, if p.symetrical_v { 1.0 } else { 0.0 }), 0.001, self.pt(sp).next)
        } else if is_next != 0 {
            (p.nextunit, 0.001, self.pt(sp).next)
        } else {
            (p.prevunit, 0.999, self.pt(sp).prev)
        };
        let d = Bp::new(dir.x.abs(), dir.y.abs());
        let which = (d.x < d.y) as usize;
        let Some(s) = s else { return 0 };
        let test = self.sl(s).s[which].at(t);
        let space = self.find_at(which, test);
        let mut winding = 0;
        let mut nw = 0;
        let mut found = None;
        let mut start = 0.0;
        for (i, m) in space.iter().enumerate() {
            let Some(m) = *m else { break };
            let mo = &self.mono[m];
            nw = if mo.up(which) { 1 } else { -1 };
            if mo.s == s && t >= mo.tstart && t <= mo.tend {
                start = mo.other;
                found = Some(i);
                break;
            }
            winding += nw;
        }
        let Some(i) = found else { return 0 };
        let mut ret = 0;
        if let Some(j) = match_winding(self, &space, i, nw, winding, which, 0) {
            let mj = &self.mono[space[j].unwrap()];
            other_t[0] = mj.t;
            dist[0] = (mj.other - start).abs();
            edges[0] = Some(mj.s);
            ret += 1;
        }
        if ret > 0 && is_next != 2 && (p.x_extr == 1 || p.y_extr == 1) {
            if let Some(j) = match_winding(self, &space, i, nw, winding, which, 1) {
                let mj = &self.mono[space[j].unwrap()];
                other_t[ret] = mj.t;
                dist[ret] = (mj.other - start).abs();
                edges[ret] = Some(mj.s);
                ret += 1;
            }
        }
        ret
    }

    /// `FindMatchingEdge`: the edges across from a point (`is_next` 0 for
    /// its previous side, 1 next, 2 both for a symmetrical corner).
    fn find_matching_edge(&mut self, pd: usize, is_next: i32) -> usize {
        let mut edges = [None, None];
        let mut other_t = [0.0f64; 2];
        let mut dist = [0.0f64; 2];
        let p = self.points[pd].clone();
        let cnt = if (is_next == 1 && (p.next_hor || p.next_ver)) || (is_next == 0 && (p.prev_hor || p.prev_ver)) || is_next == 2 {
            self.find_matching_hv_edge(pd, is_next, &mut edges, &mut other_t, &mut dist)
        } else {
            let sp = p.sp.unwrap();
            let (mut dir, t, s) = if is_next != 0 { (p.nextunit, 0.001, self.pt(sp).next) } else { (p.prevunit, 0.999, self.pt(sp).prev) };
            // Splines along the italic slant look across horizontally, so
            // serifs of italic fonts are found.
            if self.has_slant && units_parallel(dir, self.slant_unit, true) {
                dir = Bp::new(0.0, 1.0);
            }
            match s {
                None => 0,
                Some(_) if self.only_hv && is_unit_hv(dir, false) == 0 => 0,
                Some(s) => {
                    let (f, to) = (self.me(self.s_from(s)), self.me(self.s_to(s)));
                    let diff = Bp::new(to.x - f.x, to.y - f.y);
                    if diff.x < 0.03 && diff.x > -0.03 && diff.y < 0.03 && diff.y > -0.03 {
                        0
                    } else {
                        // Perturbed a little along the spline, as lines through
                        // the point itself miss it by rounding.
                        let perturbed = self.perturb_along_spline(s, self.me(sp), t);
                        let line = self.make_virtual_line(perturbed, dir);
                        let cnt = self.monotonic_order(line);
                        edges[0] = self.monotonic_find_along(line, cnt, s, &mut other_t[0]);
                        self.drop_virtual_line(line);
                        edges[0].is_some() as usize
                    }
                }
            }
        };
        let pd = &mut self.points[pd];
        match is_next {
            2 => {
                pd.bothedge = edges[0];
                pd.both_e_t = other_t[0];
                pd.next_dist = dist;
            }
            1 => {
                pd.nextedges = edges;
                pd.next_e_t = other_t;
                pd.next_dist = dist;
            }
            _ => {
                pd.prevedges = edges;
                pd.prev_e_t = other_t;
                pd.prev_dist = dist;
            }
        }
        cnt
    }

    /// `StillStem`.
    fn still_stem(&mut self, fudge: f64, pos: Bp, stem: usize) -> bool {
        let unit = self.stems[stem].unit;
        let line = self.make_virtual_line(pos, unit);
        let cnt = self.monotonic_order(line);
        let st = self.stems[stem].clone();
        let ret = self.monotonic_find_stem_bounds(line, cnt, fudge, &st);
        self.drop_virtual_line(line);
        ret
    }

    /// `IsCorrectSide`: whether the outline's inside lies on the asked side
    /// of the point along `dir`.
    fn is_correct_side(&mut self, pd: usize, is_next: bool, is_l: bool, dir: Bp) -> bool {
        let hv = is_unit_hv(dir, true);
        let p = self.points[pd].clone();
        if (hv == 2 && p.x_corner != 0) || (hv == 1 && p.y_corner != 0) {
            return corner_correct_side(&p, hv == 2, is_l);
        }
        let sp = p.sp.unwrap();
        let sbase = if is_next { self.pt(sp).next } else { self.pt(sp).prev }.unwrap();
        let t = if is_next { 0.001 } else { 0.999 };
        let perturbed = self.perturb_along_spline(sbase, self.me(sp), t);
        if hv != 0 {
            let is_x = hv == 2;
            let test = if is_x { perturbed.y } else { perturbed.x };
            let space = self.find_at(is_x as usize, test);
            let mut winding = 0;
            for m in space.iter().map_while(|m| *m) {
                let mo = &self.mono[m];
                winding = if mo.up(is_x as usize) { 1 } else { -1 };
                if mo.s == sbase {
                    return (is_l && winding == 1) || (!is_l && winding == -1);
                }
            }
            let _ = winding;
            false
        } else {
            let line = self.make_virtual_line(perturbed, dir);
            let cnt = self.monotonic_order(line) as i64;
            self.drop_virtual_line(line);
            let mut eo = -1;
            let is_x = dir.y.abs() > dir.x.abs();
            // A diagonal stem nearer vertical gets a line from left to
            // right, which meets the left side first when the stem points
            // north-east; otherwise the right side comes first.
            let fwd = is_x && dir.y > 0.0;
            let mut i: i64 = if fwd { 0 } else { cnt - 1 };
            while i >= 0 && i <= cnt - 1 {
                eo = if eo != 1 { 1 } else { 0 };
                if self.stspace[i as usize].s == sbase {
                    break;
                }
                if fwd {
                    i += 1;
                } else {
                    i -= 1;
                }
            }
            is_l as i32 == eo
        }
    }

    /// `BuildLine`: the other points on the line through `pd` along its
    /// next (or previous) direction, as TrueType must keep them in line.
    fn build_line(&mut self, pd: usize, is_next: bool) -> Option<usize> {
        let p = self.points[pd].clone();
        let dir = if is_next { p.nextunit } else { p.prevunit };
        let is_l = self.is_correct_side(pd, is_next, true, dir);
        let dist_error = if is_unit_hv(dir, true) != 0 { self.err.hv } else { self.err.diag };
        if dir.x == 0.0 && dir.y == 0.0 {
            return None;
        }
        let sp = p.sp.unwrap();
        let base = self.me(sp);
        let (mut lmin, mut lmax) = (0.0f64, 0.0f64);
        let mut pspace = Vec::new();
        for i in pd + 1..self.pcnt {
            let Some(sp2) = self.points[i].sp else { continue };
            let off = cross_off(self.me(sp2), base, dir);
            if off <= lmax - 2.0 * dist_error || off >= lmin + 2.0 * dist_error {
                continue;
            }
            if off < 0.0 && off < lmin {
                lmin = off;
            } else if off > 0.0 && off > lmax {
                lmax = off;
            }
            let p2 = self.points[i].clone();
            if (units_parallel(dir, p2.nextunit, true) && p2.nextline.is_none() && self.is_correct_side(i, true, is_l, dir))
                || (units_parallel(dir, p2.prevunit, true) && p2.prevline.is_none() && self.is_correct_side(i, false, is_l, dir))
            {
                pspace.push(i);
            }
        }
        if pspace.is_empty() {
            return None;
        }
        if pspace.len() == 1 {
            // Two points make a line only when one follows the other.
            let other = self.points[pspace[0]].sp;
            let (n, pr) = (self.pt(sp).next.unwrap(), self.pt(sp).prev.unwrap());
            if (Some(self.s_to(n)) != other || !self.sl(n).knownlinear) && (Some(self.s_from(pr)) != other || !self.sl(pr).knownlinear) {
                return None;
            }
        }
        let li = self.lines.len();
        let mut unit = dir;
        if dir.x < 0.0 || dir.y == -1.0 {
            unit = Bp::new(-unit.x, -unit.y);
        }
        self.lines.push(LineData { unit, online: base, is_left: is_l, length: 0.0, points: vec![pd] });
        if is_next {
            self.points[pd].nextline = Some(li);
            if p.colinear {
                self.points[pd].prevline = Some(li);
            }
        } else {
            self.points[pd].prevline = Some(li);
            if p.colinear {
                self.points[pd].nextline = Some(li);
            }
        }
        for &q in &pspace {
            let q2 = &mut self.points[q];
            if units_parallel(dir, q2.nextunit, true) && q2.nextline.is_none() {
                q2.nextline = Some(li);
                if q2.colinear {
                    q2.prevline = Some(li);
                }
            }
            if units_parallel(dir, q2.prevunit, true) && q2.prevline.is_none() {
                q2.prevline = Some(li);
                if q2.colinear {
                    q2.nextline = Some(li);
                }
            }
            self.lines[li].points.push(q);
        }
        LINES.with(|l| *l.borrow_mut() = self.lines.iter().map(|l| (l.online, l.unit)).collect());
        let mut sorted: Vec<LinePt> = self.lines[li]
            .points
            .iter()
            .map(|&q| LinePt { pd: q, prevline: opt_i64(self.points[q].prevline), nextline: opt_i64(self.points[q].nextline), me: self.me(self.points[q].sp.unwrap()) })
            .collect();
        super::splineoverlap::c_qsort(&mut sorted, line_pt_cmp);
        self.lines[li].points = sorted.iter().map(|x| x.pd).collect();
        let pcnt = pspace.len();
        let start = self.me(self.points[self.lines[li].points[0]].sp.unwrap());
        let end = self.me(self.points[self.lines[li].points[pcnt]].sp.unwrap());
        // The unit again, from the line's first and last points.
        let line = &mut self.lines[li];
        line.unit = Bp::new(end.x - start.x, end.y - start.y);
        line.length = hypot_pow(line.unit.x, line.unit.y);
        line.unit.x /= line.length;
        line.unit.y /= line.length;
        let hv = is_unit_hv(line.unit, true);
        if hv == 2 {
            line.unit = Bp::new(0.0, 1.0);
        } else if hv == 1 {
            line.unit = Bp::new(1.0, 0.0);
        } else if self.has_slant && units_parallel(line.unit, self.slant_unit, true) {
            let firstoff = cross_off(start, base, self.slant_unit);
            let lastoff = cross_off(end, base, self.slant_unit);
            if firstoff.abs() < 2.0 * dist_error && lastoff.abs() < 2.0 * dist_error {
                self.lines[li].unit = self.slant_unit;
            }
        }
        Some(li)
    }

    /// `IsStubOrIntersection`: 1 a serif end or feature stub, 2 or 4 a
    /// curve meeting a straight stem, 0 neither.
    fn is_stub_or_intersection(&self, dir1: Bp, pd1: usize, pd2: usize, is_next1: bool, is_next2: bool) -> u8 {
        let mid_err = mid_err();
        let (a, b) = (&self.points[pd1], &self.points[pd2]);
        let (sp1, sp2) = (a.sp.unwrap(), b.sp.unwrap());
        let mut dir2 = if is_next2 { b.nextunit } else { b.prevunit };
        let hvdir = Bp::new(dir1.x.round_ties_even() as i32 as f64, dir1.y.round_ties_even() as i32 as f64);
        let line = if is_next2 { b.nextline } else { b.prevline };
        if is_unit_hv(dir2, true) == 0 {
            if let Some(l) = line {
                dir2 = self.lines[l].unit;
            }
        }
        let odir1 = if is_next1 { a.prevunit } else { a.nextunit };
        let odir2 = if is_next2 { b.prevunit } else { b.nextunit };
        let angle = get_unit_angle(dir1, dir2).abs();
        if angle > STUB_SLOPE_ERROR * 1.5 && angle < FF_PI - STUB_SLOPE_ERROR * 1.5 {
            return 0;
        }
        // A slanted line or a curve joining a straight stem near a right
        // angle (Greek Psi, Cyrillic Yu) is worth a hint.
        let (m1, m2) = (self.me(sp1), self.me(sp2));
        let norm1 = along_off(m1, m2, odir2);
        let norm2 = along_off(m2, m1, odir1);
        // Both sides of a real stub point the same way.
        let opp = dir1.x.mul_add(dir2.x, dir1.y * dir2.y);
        if (angle <= mid_err || angle >= FF_PI - mid_err)
            && opp > 0.0
            && norm1 < 0.0
            && norm2 < 0.0
            && units_parallel(odir1, odir2, true)
            && (units_orthogonal(dir1, odir1, false) || units_orthogonal(dir2, odir1, false))
        {
            return 2;
        }
        if (angle <= mid_err || angle >= FF_PI - mid_err)
            && opp > 0.0
            && ((norm1 < 0.0 && a.colinear && is_unit_hv(dir1, true) != 0 && units_orthogonal(dir1, odir2, false))
                || (norm2 < 0.0 && b.colinear && is_unit_hv(dir2, true) != 0 && units_orthogonal(dir2, odir1, false)))
        {
            return 4;
        }
        // A serif end or feature stub: both points on one contour with at
        // most three points between, inside the stem and none parallel.
        if !units_parallel(dir1, hvdir, false) {
            return 0;
        }
        let dist = cross_off(m1, m2, dir1);
        let mut nsp = sp1;
        let mut exc = 0;
        for i in 0..4 {
            let n = self.pt(nsp);
            if (is_next1 && n.prev.is_none()) || (!is_next1 && n.next.is_none()) {
                return 0;
            }
            nsp = if is_next1 { self.s_from(n.prev.unwrap()) } else { self.s_to(n.next.unwrap()) };
            if (i > 0 && nsp == sp1) || nsp == sp2 {
                break;
            }
            let npd = &self.points[self.ptindex[nsp]];
            if units_parallel(npd.nextunit, hvdir, false) || units_parallel(npd.prevunit, hvdir, false) {
                break;
            }
            let ext = along_off(m1, self.me(nsp), hvdir).abs();
            if (dist > 0.0 && ext > dist) || (dist < 0.0 && ext < dist) {
                break;
            }
            let off = cross_off(m1, self.me(nsp), hvdir);
            if (dist > 0.0 && (off <= 0.0 || off >= dist)) || (dist < 0.0 && (off >= 0.0 || off <= dist)) {
                exc += 1;
            }
        }
        if nsp == sp2 && exc == 0 {
            return 1;
        }
        0
    }
}

// ---------------------------------------------------------- stem edges

impl GlyphData {
    fn pd_me(&self, pd: usize) -> Bp {
        self.me(self.points[pd].sp.unwrap())
    }

    /// `SwapEdges`: a stem's left and right sides exchanged.
    fn swap_edges(&mut self, stem: usize) {
        let st = &mut self.stems[stem];
        std::mem::swap(&mut st.left, &mut st.right);
        let toff = st.lmin;
        st.lmin = st.rmax;
        st.rmax = toff;
        let toff = st.rmin;
        st.rmin = st.lmax;
        st.lmax = toff;
        std::mem::swap(&mut st.leftline, &mut st.rightline);
        for i in 0..self.stems[stem].chunks.len() {
            let c = &mut self.stems[stem].chunks[i];
            std::mem::swap(&mut c.l, &mut c.r);
            std::mem::swap(&mut c.lpotential, &mut c.rpotential);
            std::mem::swap(&mut c.lnext, &mut c.rnext);
            std::mem::swap(&mut c.ltick, &mut c.rtick);
            let (l, r) = (c.l, c.r);
            for (side, val) in [(l, true), (r, false)] {
                let Some(t) = side else { continue };
                let tpd = &mut self.points[t];
                for j in 0..tpd.nextstems.len() {
                    if tpd.nextstems[j] == stem {
                        tpd.next_is_l[j] = val;
                    }
                }
                for j in 0..tpd.prevstems.len() {
                    if tpd.prevstems[j] == stem {
                        tpd.prev_is_l[j] = val;
                    }
                }
            }
        }
        // Quadratic contours: the control points' sides swap too.
        if self.order2 {
            for i in 0..self.realcnt {
                if self.points[i].sp.is_some() {
                    continue;
                }
                let tpd = &mut self.points[i];
                for j in 0..tpd.nextstems.len() {
                    if tpd.nextstems[j] == stem {
                        tpd.next_is_l[j] = !tpd.next_is_l[j];
                    }
                }
                for j in 0..tpd.prevstems.len() {
                    if tpd.prevstems[j] == stem {
                        tpd.prev_is_l[j] = !tpd.prev_is_l[j];
                    }
                }
            }
        }
    }

    /// `StemFitsHV`.
    fn stem_fits_hv(&self, stem: usize, is_x: bool, mask: u8) -> bool {
        let st = &self.stems[stem];
        if !st.chunks.iter().any(|c| c.stub & mask != 0) {
            return false;
        }
        if st.chunks.len() == 1 {
            return true;
        }
        let (nx, x) = ((!is_x) as i32 as f64, is_x as i32 as f64);
        let (mut lmin, mut lmax, mut rmin, mut rmax) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for c in &st.chunks {
            if let Some(l) = c.l {
                let m = self.pd_me(l);
                let loff = (m.x - st.left.x).mul_add(nx, -((m.y - st.left.y) * x));
                if loff < lmin {
                    lmin = loff;
                } else if loff > lmax {
                    lmax = loff;
                }
            }
            if let Some(r) = c.r {
                let m = self.pd_me(r);
                let roff = (m.x - st.right.x).mul_add(nx, -((m.y - st.right.y) * x));
                if roff < rmin {
                    rmin = roff;
                } else if roff > rmax {
                    rmax = roff;
                }
            }
        }
        (lmax - lmin) < 2.0 * self.err.hv && (rmax - rmin) < 2.0 * self.err.hv
    }

    /// `LineFitsHV`.
    fn line_fits_hv(&self, line: usize) -> bool {
        let l = &self.lines[line];
        if is_unit_hv(l.unit, true) != 0 {
            return true;
        }
        let hv = is_unit_hv(l.unit, false);
        if hv == 0 {
            return false;
        }
        let is_x = hv == 1;
        let (nx, x) = ((!is_x) as i32 as f64, is_x as i32 as f64);
        let (mut min, mut max) = (0.0f64, 0.0f64);
        for &pd in &l.points {
            let b = self.points[pd].base;
            let off = (b.x - l.online.x).mul_add(nx, -((b.y - l.online.y) * x));
            if off < min {
                min = off;
            } else if off > max {
                max = off;
            }
        }
        (max - min) < 2.0 * self.err.hv
    }

    /// `OnStem`.
    fn on_stem(&self, stem: usize, test: Bp, left: bool) -> bool {
        let st = &self.stems[stem];
        let dir = st.unit;
        // Diagonals are harder to align.
        let mut dist_error = if is_unit_hv(dir, true) != 0 { self.err.hv } else { self.err.diag };
        if !st.positioned {
            dist_error *= 2.0;
        }
        if dist_error > st.width / 2.0 {
            dist_error = st.width / 2.0;
        }
        let (off, max, min) = if left { (cross_off(test, st.left, dir), st.lmax, st.lmin) } else { (cross_off(test, st.right, dir), st.rmax, st.rmin) };
        off > (max - dist_error) && off < (min + dist_error)
    }

    /// `BothOnStem`.
    fn both_on_stem(&self, stem: usize, test1: Bp, test2: Bp, force_hv: i32, strict: bool, cove: bool) -> bool {
        let st = &self.stems[stem];
        let mut dir = st.unit;
        let hv = if force_hv != 0 { is_unit_hv(dir, false) } else { is_unit_hv(dir, true) };
        let hv_strict = if force_hv != 0 { is_unit_hv(dir, true) } else { hv };
        if force_hv != 0 {
            if force_hv != hv {
                return false;
            }
            if hv_strict == 0 && !self.stem_fits_hv(stem, hv == 1, 7) {
                return false;
            }
            if hv_strict == 0 {
                dir = if force_hv == 2 { Bp::new(0.0, 1.0) } else { Bp::new(1.0, 0.0) };
            }
        }
        // Diagonals are harder to align.
        let mut dist_error = if hv != 0 { self.err.hv } else { self.err.diag };
        let (mut lmax, mut lmin, mut rmax, mut rmin) = (0.0, 0.0, 0.0, 0.0);
        if !strict {
            dist_error *= 2.0;
            lmax = st.lmax;
            lmin = st.lmin;
            rmax = st.rmax;
            rmin = st.rmin;
        }
        if dist_error > st.width / 2.0 {
            dist_error = st.width / 2.0;
        }
        let off1 = cross_off(test1, st.left, dir);
        let off2 = cross_off(test2, st.right, dir);
        if off1 > (lmax - dist_error) && off1 < (lmin + dist_error) && off2 > (rmax - dist_error) && off2 < (rmin + dist_error) {
            // A bend off the stem edge is only refused for exact stems.
            if !cove || force_hv != 0 || off1 == 0.0 || off2 == 0.0 {
                return true;
            }
        }
        let off2 = cross_off(test2, st.left, dir);
        let off1 = cross_off(test1, st.right, dir);
        if off2 > (lmax - dist_error) && off2 < (lmin + dist_error) && off1 > (rmax - dist_error) && off1 < (rmin + dist_error) && (!cove || force_hv != 0 || off1 == 0.0 || off2 == 0.0) {
            return true;
        }
        false
    }

    /// `RecalcStemOffsets`.
    fn recalc_stem_offsets(&mut self, stem: usize, dir: Bp, left: bool, right: bool) -> bool {
        if !left && !right {
            return false;
        }
        let err = if is_unit_hv(dir, true) != 0 { self.err.hv } else { self.err.diag };
        let (mut lmin, mut lmax, mut rmin, mut rmax) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let st = &self.stems[stem];
        if st.chunks.len() > 1 {
            for c in &st.chunks {
                if let Some(l) = c.l.filter(|_| left) {
                    let off = cross_off(self.pd_me(l), st.left, dir);
                    if off < lmin {
                        lmin = off;
                    } else if off > lmax {
                        lmax = off;
                    }
                }
                if let Some(r) = c.r.filter(|_| right) {
                    // The C adds here where the left side subtracts.
                    let m = self.pd_me(r);
                    let off = (m.x - st.right.x).mul_add(dir.y, (m.y - st.right.y) * dir.x);
                    if off < rmin {
                        rmin = off;
                    } else if off > rmax {
                        rmax = off;
                    }
                }
            }
        }
        if lmax - lmin < 2.0 * err && rmax - rmin < 2.0 * err {
            let st = &mut self.stems[stem];
            st.lmin = lmin;
            st.lmax = lmax;
            st.rmin = rmin;
            st.rmax = rmax;
            return true;
        }
        false
    }

    /// `SetStemUnit`.
    fn set_stem_unit(&mut self, stem: usize, mut dir: Bp) {
        let st = &mut self.stems[stem];
        let mut width = (st.right.x - st.left.x).mul_add(dir.y, -((st.right.y - st.left.y) * dir.x));
        if width < 0.0 {
            width = -width;
            dir = Bp::new(-dir.x, -dir.y);
        }
        st.unit = dir;
        st.width = width;
        // Guess the normal, and take the other if wrong.
        st.l_to_r = Bp::new(dir.y, -dir.x);
        if (st.right.x - st.left.x).mul_add(st.l_to_r.x, (st.right.y - st.left.y) * st.l_to_r.y) < 0.0 {
            st.l_to_r = Bp::new(-st.l_to_r.x, -st.l_to_r.y);
        }
        // Offsets again against the new vectors.
        self.recalc_stem_offsets(stem, dir, true, true);
    }
}

// ------------------------------------------------------------- stems

impl GlyphData {
    /// `AssignStemToPoint`.
    fn assign_stem_to_point(&mut self, pd: usize, stem: usize, is_next: bool, left: bool) {
        let p = &mut self.points[pd];
        let (stems, is_l) = if is_next { (&mut p.nextstems, &mut p.next_is_l) } else { (&mut p.prevstems, &mut p.prev_is_l) };
        if stems.contains(&stem) {
            return;
        }
        stems.push(stem);
        is_l.push(left);
    }

    /// `IsStemAssignedToPoint`.
    pub(super) fn is_stem_assigned_to_point(&self, pd: usize, stem: usize, is_next: bool) -> Option<usize> {
        let p = &self.points[pd];
        let stems = if is_next { &p.nextstems } else { &p.prevstems };
        stems.iter().position(|&s| s == stem)
    }

    /// `GetValidPointDataIndex`.
    pub(super) fn get_valid_point_data_index(&self, sp: Option<Pid>, stem: usize) -> Option<usize> {
        let sp = sp?;
        if self.ttfindex[sp] < self.realcnt {
            return Some(self.ttfindex[sp]);
        }
        let p = self.pt(sp);
        if !p.nonextcp && self.nextcpindex[sp] < self.realcnt {
            let tpd = self.nextcpindex[sp];
            if self.is_stem_assigned_to_point(tpd, stem, false).is_some() {
                return Some(tpd);
            }
        }
        if !p.noprevcp {
            if let Some(pr) = p.prev {
                let pf = self.s_from(pr);
                if self.nextcpindex[pf] < self.realcnt {
                    let tpd = self.nextcpindex[pf];
                    if self.is_stem_assigned_to_point(tpd, stem, true).is_some() {
                        return Some(tpd);
                    }
                }
            }
        }
        None
    }

    /// `AddToStem`: a pair of points (either may be missing) as a chunk
    /// of the stem; the chunk's index.
    fn add_to_stem(&mut self, stem: usize, mut pd1: Option<usize>, mut pd2: Option<usize>, mut is_next1: i32, mut is_next2: i32, cheat: i32) -> usize {
        let mut is_potential1 = false;
        let mut is_potential2 = true;
        let st = self.stems[stem].clone();
        let dir = st.unit;
        if cheat != 0 || st.positioned {
            is_potential2 = false;
        }
        // Diagonals are harder to align.
        let mut dist_error = if is_unit_hv(dir, true) != 0 { 2.0 * self.err.hv } else { 2.0 * self.err.diag };
        if dist_error > st.width / 2.0 {
            dist_error = st.width / 2.0;
        }
        let (max, min) = (st.lmax, st.lmin);
        // Swap the points when the check started from the wrong edge.
        if let Some(p1) = pd1 {
            let test = self.points[p1].base;
            let off = cross_off(test, st.left, dir);
            if (!st.ghost && (off < (max - dist_error) || off > (min + dist_error))) || (real_near(st.unit.x, 1.0) && st.ghost && st.width == 21.0) || (real_near(st.unit.x, 0.0) && st.ghost && st.width == 20.0) {
                std::mem::swap(&mut pd1, &mut pd2);
                std::mem::swap(&mut is_next1, &mut is_next2);
                std::mem::swap(&mut is_potential1, &mut is_potential2);
            }
        }
        let mut lincr = pd1.is_some() as i32;
        let mut rincr = pd2.is_some() as i32;
        // A chunk already there with these points is updated instead.
        let mut found = None;
        for i in (0..self.stems[stem].chunks.len()).rev() {
            let c = &mut self.stems[stem].chunks[i];
            if c.l == pd1 {
                lincr = 0;
            }
            if c.r == pd2 {
                rincr = 0;
            }
            if (c.l == pd1 || pd1.is_none()) && (c.r == pd2 || pd2.is_none()) {
                if !is_potential1 {
                    c.lpotential = false;
                }
                if !is_potential2 {
                    c.rpotential = false;
                }
                found = Some(i);
                break;
            } else if (c.l == pd1 && c.r.is_none()) || (c.r == pd2 && c.l.is_none()) {
                if c.l.is_none() {
                    c.l = pd1;
                    c.lpotential = is_potential1;
                    c.lnext = is_next1 as u8;
                    c.ltick = lincr != 0;
                } else if c.r.is_none() {
                    c.r = pd2;
                    c.rpotential = is_potential2;
                    c.rnext = is_next2 as u8;
                    c.rtick = rincr != 0;
                }
                found = Some(i);
                break;
            }
        }
        let chunk = match found {
            Some(i) => i,
            None => {
                let c = Chunk {
                    parent: stem,
                    l: pd1,
                    lpotential: is_potential1,
                    r: pd2,
                    rpotential: is_potential2,
                    ltick: lincr != 0,
                    rtick: rincr != 0,
                    lnext: is_next1 as u8,
                    rnext: is_next2 as u8,
                    stemcheat: cheat as u8,
                    ..Default::default()
                };
                self.stems[stem].chunks.push(c);
                self.stems[stem].chunks.len() - 1
            }
        };
        let (mut loff, mut roff) = (0.0f64, 0.0f64);
        let st = self.stems[stem].clone();
        if let Some(p1) = pd1 {
            let p = self.points[p1].clone();
            let sp = p.sp.unwrap();
            loff = along_off(p.base, st.left, st.l_to_r);
            if is_next1 == 1 || is_next1 == 2 || p.colinear {
                self.assign_stem_to_point(p1, stem, true, true);
                // Quadratic layers: the control points get the stem too,
                // which TrueType instructions may need.
                if self.order2 && !self.pt(sp).nonextcp && self.nextcpindex[sp] < self.realcnt {
                    let npd = self.nextcpindex[sp];
                    if self.on_stem(stem, self.points[npd].base, true) {
                        self.assign_stem_to_point(npd, stem, false, true);
                    }
                }
            }
            if is_next1 == 0 || is_next1 == 2 || p.colinear {
                self.assign_stem_to_point(p1, stem, false, true);
                if self.order2 && !self.pt(sp).noprevcp {
                    if let Some(pr) = self.pt(sp).prev {
                        let pf = self.s_from(pr);
                        if self.nextcpindex[pf] < self.realcnt {
                            let ppd = self.nextcpindex[pf];
                            if self.on_stem(stem, self.points[ppd].base, true) {
                                self.assign_stem_to_point(ppd, stem, true, true);
                            }
                        }
                    }
                }
            }
        }
        if let Some(p2) = pd2 {
            let p = self.points[p2].clone();
            let sp = p.sp.unwrap();
            roff = along_off(p.base, st.right, st.l_to_r);
            if is_next2 == 1 || is_next2 == 2 || p.colinear {
                self.assign_stem_to_point(p2, stem, true, false);
                if self.order2 && !self.pt(sp).nonextcp && self.nextcpindex[sp] < self.realcnt {
                    let npd = self.nextcpindex[sp];
                    if self.on_stem(stem, self.points[npd].base, false) {
                        self.assign_stem_to_point(npd, stem, false, false);
                    }
                }
            }
            if is_next2 == 0 || is_next2 == 2 || p.colinear {
                self.assign_stem_to_point(p2, stem, false, false);
                if self.order2 && !self.pt(sp).noprevcp {
                    if let Some(pr) = self.pt(sp).prev {
                        let pf = self.s_from(pr);
                        if self.nextcpindex[pf] < self.realcnt {
                            let ppd = self.nextcpindex[pf];
                            if self.on_stem(stem, self.points[ppd].base, false) {
                                self.assign_stem_to_point(ppd, stem, true, false);
                            }
                        }
                    }
                }
            }
        }
        let st = &mut self.stems[stem];
        if loff < st.lmin {
            st.lmin = loff;
        } else if loff > st.lmax {
            st.lmax = loff;
        }
        if roff < st.rmin {
            st.rmin = roff;
        } else if roff > st.rmax {
            st.rmax = roff;
        }
        st.lpcnt += lincr;
        st.rpcnt += rincr;
        chunk
    }

    /// `FindStem`: a stem the pair of points already fits.
    fn find_stem(&mut self, pd: usize, pd2: usize, dir: Bp, is_next2: bool, de: bool) -> Option<usize> {
        let p2 = self.points[pd2].clone();
        let (stems, is_l) = if is_next2 { (&p2.nextstems, &p2.next_is_l) } else { (&p2.prevstems, &p2.prev_is_l) };
        let me = self.pd_me(pd);
        for (i, &stem) in stems.iter().enumerate() {
            let test_left = !is_l[i];
            if units_parallel(self.stems[stem].unit, dir, true) && self.on_stem(stem, me, test_left) {
                return Some(stem);
            }
        }
        let p = &self.points[pd];
        let cove = (dir.x == 0.0 && p.x_extr + p2.x_extr == 3) || (dir.y == 0.0 && p.y_extr + p2.y_extr == 3);
        let me2 = self.pd_me(pd2);
        // Strict matches first, then looser ones. Ghost and bounding-box
        // hints only exist here for a predefined hint layout; they are
        // left out.
        for strict in [true, false] {
            for i in 0..self.stems.len() {
                let st = &self.stems[i];
                if st.ghost || st.bbox {
                    continue;
                }
                if units_parallel(st.unit, dir, true) && self.both_on_stem(i, me, me2, 0, strict, cove) {
                    return Some(i);
                }
            }
        }
        if de {
            return None;
        }
        let hv = is_unit_hv(dir, false);
        if hv == 0 {
            return None;
        }
        let (b1, b2) = (self.points[pd].base, p2.base);
        for i in 0..self.stems.len() {
            let st = &self.stems[i];
            if st.ghost || st.bbox {
                continue;
            }
            if self.both_on_stem(i, b1, b2, hv, false, cove) {
                let newdir = if hv == 2 { Bp::new(0.0, 1.0) } else { Bp::new(1.0, 0.0) };
                if hv == 2 && self.stems[i].unit.y < 0.0 {
                    self.swap_edges(i);
                }
                if self.stems[i].unit.x != newdir.x {
                    self.set_stem_unit(i, newdir);
                }
                return Some(i);
            }
        }
        None
    }

    /// `NewStem`.
    fn new_stem(&mut self, dir: Bp, pos1: Bp, pos2: Bp) -> usize {
        let mut st = StemData { unit: dir, ..Default::default() };
        if dir.x < 0.0 || dir.y == -1.0 {
            st.unit = Bp::new(-st.unit.x, -st.unit.y);
        }
        let width = (pos2.x - pos1.x).mul_add(st.unit.y, -((pos2.y - pos1.y) * st.unit.x));
        if width > 0.0 {
            st.left = pos1;
            st.right = pos2;
            st.width = width;
        } else {
            st.left = pos2;
            st.right = pos1;
            st.width = -width;
        }
        // Guess the normal (from `dir`, as the C does), and take the other
        // if wrong.
        st.l_to_r = Bp::new(dir.y, -dir.x);
        if (st.right.x - st.left.x).mul_add(st.l_to_r.x, (st.right.y - st.left.y) * st.l_to_r.y) < 0.0 {
            st.l_to_r = Bp::new(-st.l_to_r.x, -st.l_to_r.y);
        }
        st.leftidx = -1;
        st.rightidx = -1;
        st.blue = -1;
        self.stems.push(st);
        self.stems.len() - 1
    }
}

impl GlyphData {
    /// `ParallelToDir`: the point's side runs along `dir` and lies on the
    /// same side of the base as `opposite`.
    fn parallel_to_dir(&self, pd: usize, checknext: bool, dir: Bp, opposite: Bp, basesp: Pid, is_stub: u8) -> bool {
        let base = self.me(basesp);
        let mid_err = mid_err();
        let p = &self.points[pd];
        let sp = p.sp.unwrap();
        let n = if checknext { p.nextunit } else { p.prevunit };
        let angle = get_unit_angle(dir, n).abs();
        if (is_stub == 0 && angle > STEM_SLOPE_ERROR && angle < FF_PI - STEM_SLOPE_ERROR)
            || (is_stub & 1 != 0 && angle > STUB_SLOPE_ERROR * 1.5 && angle < FF_PI - STUB_SLOPE_ERROR * 1.5)
            || (is_stub & 6 != 0 && angle > mid_err && angle < FF_PI - mid_err)
        {
            return false;
        }
        let o = Bp::new(opposite.x - base.x, opposite.y - base.y);
        let m = self.me(sp);
        let n = Bp::new(m.x - base.x, m.y - base.y);
        if o.x.mul_add(dir.y, -(o.y * dir.x)) * n.x.mul_add(dir.y, -(n.y * dir.x)) < 0.0 {
            return false;
        }
        true
    }

    /// `NearlyParallel`.
    fn nearly_parallel(&self, dir: Bp, other: Sid, t: f64) -> bool {
        let [x, y] = self.sl(other).s;
        let mut odir = Bp::new((3.0 * x.a).mul_add(t, 2.0 * x.b).mul_add(t, x.c), (3.0 * y.a).mul_add(t, 2.0 * y.b).mul_add(t, y.c));
        let olen = hypot_pow(odir.x, odir.y);
        if olen == 0.0 {
            return false;
        }
        odir.x /= olen;
        odir.y /= olen;
        units_parallel(dir, odir, false)
    }

    /// `FindOrMakeHVStem`.
    fn find_or_make_hv_stem(&mut self, pd: usize, pd2: Option<usize>, is_h: bool, require_existing: bool) -> Option<usize> {
        let dir = if is_h { Bp::new(1.0, 0.0) } else { Bp::new(0.0, 1.0) };
        let mut cove = false;
        if let Some(p2) = pd2 {
            let (a, b) = (&self.points[pd], &self.points[p2]);
            cove = (dir.x == 0.0 && a.x_extr + b.x_extr == 3) || (dir.y == 0.0 && a.y_extr + b.y_extr == 3);
        }
        let me = self.pd_me(pd);
        let mut stem = None;
        if let Some(p2) = pd2 {
            let me2 = self.pd_me(p2);
            stem = (0..self.stems.len()).find(|&i| is_unit_hv(self.stems[i].unit, true) != 0 && self.both_on_stem(i, me, me2, 0, false, cove));
        }
        if stem.is_none() && !require_existing {
            if let Some(p2) = pd2 {
                let me2 = self.pd_me(p2);
                stem = Some(self.new_stem(dir, me, me2));
            }
        }
        stem
    }

    /// `IsDiagonalEnd`: for the end of a slash, which hint (1 vertical
    /// position, 2 horizontal) to add between its two corners; 0 none.
    fn is_diagonal_end(&self, pd1: usize, pd2: usize, is_next: bool) -> i32 {
        let (a, b) = (&self.points[pd1], &self.points[pd2]);
        if a.colinear || b.colinear {
            return 0;
        }
        let (sp1, sp2) = (a.sp.unwrap(), b.sp.unwrap());
        let (pt1, pt2) = (self.me(sp1), self.me(sp2));
        // The key points must line up in x or y to know the axis.
        let (width, hv) = if pt1.x >= pt2.x - self.err.hv && pt1.x <= pt2.x + self.err.hv {
            (pt1.y - pt2.y, 1)
        } else if pt1.y >= pt2.y - self.err.hv && pt1.y <= pt2.y + self.err.hv {
            (pt1.x - pt2.x, 2)
        } else {
            return 0;
        };
        let dir1 = if is_next { a.nextunit } else { a.prevunit };
        let dir2 = if is_next { b.prevunit } else { b.nextunit };
        if is_unit_hv(dir1, true) != 0 {
            return 0;
        }
        let prevsp1 = if is_next { self.s_to(self.pt(sp1).next.unwrap()) } else { self.s_from(self.pt(sp1).prev.unwrap()) };
        let prevsp2 = if is_next { self.s_from(self.pt(sp2).prev.unwrap()) } else { self.s_to(self.pt(sp2).next.unwrap()) };
        let (pp1, pp2) = (&self.points[self.ptindex[prevsp1]], &self.points[self.ptindex[prevsp2]]);
        let prevdir1 = if is_next { pp1.prevunit } else { pp1.nextunit };
        let prevdir2 = if is_next { pp2.nextunit } else { pp2.prevunit };
        // A real diagonal has parallel sides.
        if !units_parallel(dir1, dir2, true) || !units_parallel(prevdir1, prevdir2, true) {
            return 0;
        }
        // Its width is smaller than its length.
        let (q1, q2) = (self.me(prevsp1), self.me(prevsp2));
        let mut length1 = (q1.x - pt1.x).powi(2) + (q1.y - pt1.y).powi(2);
        let length2 = (q2.x - pt2.x).powi(2) + (q2.y - pt2.y).powi(2);
        if length2 < length1 {
            length1 = length2;
        }
        if width.powi(2) > length1 {
            return 0;
        }
        // Too short diagonals may turn into HV stems later and make two
        // coincident hints.
        let dist1 = (if hv == 1 { q1.y - pt1.y } else { q1.x - pt1.x }).abs();
        let dist2 = (if hv == 1 { q2.y - pt2.y } else { q2.x - pt2.x }).abs();
        if dist1 < 2.0 * self.err.hv && dist2 < 2.0 * self.err.hv {
            return 0;
        }
        hv
    }

    /// `TestStem`: a stem between `pd` and the point `match_`, found or
    /// made, with the lines along its edges attached.
    #[allow(clippy::too_many_arguments)]
    fn test_stem(&mut self, pd: usize, dir_in: Bp, match_: Pid, is_next: bool, is_next2: bool, require_existing: bool, is_stub: u8, eidx: usize) -> Option<usize> {
        let sp = self.points[pd].sp.unwrap();
        let mm = self.me(match_);
        let width = cross_off(mm, self.me(sp), dir_in).abs();
        if width < 0.5 {
            return None;
        }
        // No stem between two splines that meet.
        if (is_next && self.s_to(self.pt(sp).next.unwrap()) == match_) || (!is_next && self.s_from(self.pt(sp).prev.unwrap()) == match_) {
            return None;
        }
        let pd2 = self.ptindex[match_];
        let p = self.points[pd].clone();
        let p2 = self.points[pd2].clone();
        let line = if is_next { p.nextline } else { p.prevline };
        let mut mdir = if is_next2 { p2.nextunit } else { p2.prevunit };
        let line2 = if is_next2 { p2.nextline } else { p2.prevline };
        if is_unit_hv(mdir, true) == 0 {
            if let Some(l2) = line2 {
                mdir = self.lines[l2].unit;
            }
        }
        if mdir.x == 0.0 && mdir.y == 0.0 {
            return None;
        }
        // Edges must be parallel, unless this is a serif.
        if !units_parallel(mdir, dir_in, true) && is_stub == 0 {
            return None;
        }
        let mut dir = dir_in;
        let mut de = 0;
        if is_stub & 1 != 0 && is_unit_hv(dir, true) == 0 {
            // Serifs prefer the direction nearer horizontal or vertical.
            let middle = middle_unit(dir, mdir);
            if unit_closer_to_hv(middle, dir) == 1 && unit_closer_to_hv(middle, mdir) == 1 {
                dir = middle;
            } else if unit_closer_to_hv(mdir, dir) == 1 {
                dir = mdir;
            }
            if is_unit_hv(dir, true) == 0 && (HINT_DIAGONAL_ENDS || require_existing) {
                de = self.is_diagonal_end(pd, pd2, is_next);
            }
        }
        let mut stem = self.find_stem(pd, pd2, dir, is_next2, de != 0);
        let destem = if de != 0 { self.find_or_make_hv_stem(pd, Some(pd2), de == 1, require_existing) } else { None };
        if stem.is_none() && !require_existing {
            stem = Some(self.new_stem(dir, self.me(sp), mm));
        }
        if let Some(stem) = stem {
            let chunk = self.add_to_stem(stem, Some(pd), Some(pd2), is_next as i32, is_next2 as i32, 0);
            {
                let c = &mut self.stems[stem].chunks[chunk];
                c.stub = is_stub;
                c.l_e_idx = eidx;
                c.r_e_idx = eidx;
            }
            if !self.lines.is_empty() {
                let hv = is_unit_hv(self.stems[stem].unit, true);
                // HV stems only take lines that are exactly HV too.
                for (ln, lp) in [(line, pd), (line2, pd2)] {
                    let Some(ln) = ln else { continue };
                    let lunit = self.lines[ln].unit;
                    let sunit = self.stems[stem].unit;
                    let fits = (hv == 0 && units_parallel(sunit, lunit, true) && self.recalc_stem_offsets(stem, lunit, true, true)) || (hv != 0 && lunit.x == sunit.x && lunit.y == sunit.y);
                    if !fits {
                        continue;
                    }
                    let llen = self.lines[ln].length;
                    let c = self.stems[stem].chunks[chunk];
                    let st = &self.stems[stem];
                    let (mut otherline, mut l_changed) = (None, false);
                    if (st.leftline.is_none_or(|l| self.lines[l].length < llen)) && c.l == Some(lp) {
                        otherline = st.rightline;
                        self.stems[stem].leftline = Some(ln);
                        l_changed = true;
                    } else if (st.rightline.is_none_or(|l| self.lines[l].length < llen)) && c.r == Some(lp) {
                        otherline = st.leftline;
                        self.stems[stem].rightline = Some(ln);
                        l_changed = true;
                    }
                    // Lines on both sides of a diagonal: the longer wins.
                    if hv == 0 && l_changed && !self.stems[stem].positioned && otherline.is_none_or(|o| self.lines[o].length < llen) {
                        self.set_stem_unit(stem, lunit);
                    }
                }
            }
        }
        if let Some(d) = destem {
            self.add_to_stem(d, Some(pd), Some(pd2), is_next as i32, (!is_next) as i32, 1);
        }
        stem
    }
}

/// `FindSameSlope`: where the spline runs along `dir`, nearest
/// `close_to`; -1e4 when nowhere.
fn find_same_slope(sl: Option<&Sl>, dir: Bp, close_to: f64) -> f64 {
    let Some(sl) = sl else { return -1e4 };
    let [x, y] = sl.s;
    let a = (dir.x * y.a).mul_add(3.0, -(dir.y * x.a * 3.0));
    let b = (dir.x * y.b).mul_add(2.0, -(dir.y * x.b * 2.0));
    let c = dir.x.mul_add(y.c, -(dir.y * x.c));
    let mut t1;
    if a != 0.0 {
        let desc = b.mul_add(b, -(4.0 * a * c));
        if desc < 0.0 {
            return -1e4;
        }
        let desc = desc.sqrt();
        t1 = (-b + desc) / (2.0 * a);
        let t2 = (-b - desc) / (2.0 * a);
        let d1 = (t1 - close_to).abs();
        let d2 = (t2 - close_to).abs();
        if d2 < d1 && t2 >= -0.001 && t2 <= 1.001 {
            t1 = t2;
        }
    } else if b != 0.0 {
        t1 = -c / b;
    } else {
        return -1e4;
    }
    t1
}

impl GlyphData {
    /// `HalfStemNoOpposite`: for a known hint layout, the point joins the
    /// positioned stems it lies on, without an opposite point.
    fn half_stem_no_opposite(&mut self, pd: usize, stem: Option<usize>, dir: Bp, is_next: i32) -> i32 {
        let mut ret = 0;
        let me = self.pd_me(pd);
        for i in 0..self.stems.len() {
            let t = &self.stems[i];
            if t.bbox || !t.positioned || Some(i) == stem {
                continue;
            }
            let allowleft = !t.ghost || t.width == 20.0;
            let allowright = !t.ghost || t.width == 21.0;
            let hv = is_unit_hv(t.unit, true);
            let p = &self.points[pd];
            let corner = (p.x_corner != 0 && hv == 2) || (p.y_corner != 0 && hv == 1);
            let (tunit, tghost) = (t.unit, t.ghost);
            if units_parallel(tunit, dir, true) || tghost || corner {
                if self.on_stem(i, me, true) && allowleft {
                    if self.is_correct_side(pd, is_next != 0, true, tunit) {
                        self.add_to_stem(i, Some(pd), None, is_next, 0, 0);
                        ret += 1;
                    }
                } else if self.on_stem(i, me, false) && allowright && self.is_correct_side(pd, is_next != 0, false, tunit) {
                    self.add_to_stem(i, None, Some(pd), 0, is_next, 0);
                    ret += 1;
                }
            }
        }
        ret
    }

    /// `HalfStem`: a stem to where the other edge runs along `dir`.
    fn half_stem(&mut self, pd: usize, dir: Bp, mut other: Sid, other_t: f64, is_next: bool, eidx: usize) -> Option<usize> {
        let mut t1 = find_same_slope(Some(self.sl(other)), dir, other_t);
        if t1 == -1e4 {
            return None;
        }
        let (of, ot) = (self.s_from(other), self.s_to(other));
        if t1 < 0.0 && self.pt(of).prev.is_some() && self.points[self.ptindex[of]].colinear {
            other = self.pt(of).prev.unwrap();
            t1 = find_same_slope(Some(self.sl(other)), dir, 1.0);
        } else if t1 > 1.0 && self.pt(ot).next.is_some() && self.points[self.ptindex[ot]].colinear {
            other = self.pt(ot).next.unwrap();
            t1 = find_same_slope(Some(self.sl(other)), dir, 0.0);
        }
        if !(-0.001..=1.001).contains(&t1) {
            return None;
        }
        // The opposite edge has the slope at t1: a one-sided stem.
        let sl = self.sl(other);
        let mtch = Bp::new(sl.s[0].at(t1), sl.s[1].at(t1));
        let me = self.pd_me(pd);
        let width = cross_off(mtch, me, dir);
        if width < 0.5 && width > -0.5 {
            return None;
        }
        {
            let p = &mut self.points[pd];
            if is_next {
                p.nextedges[eidx] = Some(other);
                p.next_e_t[eidx] = t1;
            } else {
                p.prevedges[eidx] = Some(other);
                p.prev_e_t[eidx] = t1;
            }
        }
        // A real point there, overlooked before, makes a normal chunk.
        let pd2 = (0..self.pcnt).find(|&i| self.points[i].sp.is_some_and(|s| self.me(s).x == mtch.x && self.me(s).y == mtch.y));
        let base = self.points[pd].base;
        let mut stem = (0..self.stems.len()).find(|&i| units_parallel(self.stems[i].unit, dir, true) && self.both_on_stem(i, base, mtch, 0, false, false));
        if stem.is_none() {
            stem = Some(self.new_stem(dir, me, mtch));
        }
        let stem = stem.unwrap();
        self.add_to_stem(stem, Some(pd), pd2, is_next as i32, 0, 0);
        Some(stem)
    }

    /// `ConnectsAcross`.
    fn connects_across(&self, sp: Pid, is_next: bool, findme: Option<Sid>, eidx: usize) -> bool {
        let pd = &self.points[self.ptindex[sp]];
        let other = if is_next { pd.nextedges[eidx] } else { pd.prevedges[eidx] };
        if other == findme {
            return true;
        }
        let Some(other) = other else { return false };
        let dir = if is_next { Bp::new(-pd.nextunit.x, -pd.nextunit.y) } else { pd.prevunit };
        let mut test = self.pt(self.s_to(other)).next;
        while let Some(t) = test.filter(|&t| t != other) {
            let u = self.points[self.ptindex[self.s_from(t)]].nextunit;
            if u.x.mul_add(dir.x, u.y * dir.y) <= 0.0 {
                break;
            }
            if Some(t) == findme {
                return true;
            }
            test = self.pt(self.s_to(t)).next;
        }
        let dir = if is_next { pd.nextunit } else { Bp::new(-pd.prevunit.x, -pd.prevunit.y) };
        let mut test = self.pt(self.s_from(other)).prev;
        while let Some(t) = test.filter(|&t| t != other) {
            let u = self.points[self.ptindex[self.s_to(t)]].prevunit;
            if u.x.mul_add(dir.x, u.y * dir.y) <= 0.0 {
                break;
            }
            if Some(t) == findme {
                return true;
            }
            test = self.pt(self.s_from(t)).prev;
        }
        false
    }

    /// `ConnectsAcrossToStem`.
    pub(super) fn connects_across_to_stem(&mut self, pd: usize, is_next: bool, target: usize, is_l: bool, eidx: usize) -> bool {
        let p = self.points[pd].clone();
        let ecnt = if is_next { p.next_e_cnt } else { p.prev_e_cnt };
        if ecnt < eidx + 1 {
            return false;
        }
        let Some(other) = (if is_next { p.nextedges[eidx] } else { p.prevedges[eidx] }) else { return false };
        // `rint(unit.y)` for both `outer` and `is_x`; -1 (a diagonal
        // pointing down) indexes outside the point in the C.
        let ry = self.stems[target].unit.y.round_ties_even() as i32;
        let peak = |gd: &mut GlyphData, tpd: usize| ry >= 0 && gd.is_spline_peak(tpd, ry != 0, ry != 0, 7) != 0;
        let dir = if is_next { p.nextunit } else { Bp::new(-p.prevunit.x, -p.prevunit.y) };
        let mut test = Some(other);
        loop {
            let t = test.unwrap();
            let tpd = self.ptindex[self.s_to(t)];
            let stemidx = self.is_stem_assigned_to_point(tpd, target, false);
            if let Some(si) = stemidx {
                if self.points[tpd].prev_is_l[si] == !is_l && peak(self, tpd) {
                    return true;
                }
            }
            test = self.pt(self.s_to(t)).next;
            let u = self.points[tpd].prevunit;
            if !(test.is_some_and(|x| x != other) && stemidx.is_none() && u.x.mul_add(dir.x, u.y * dir.y) >= 0.0) {
                break;
            }
        }
        let dir = if is_next { Bp::new(-p.nextunit.x, -p.nextunit.y) } else { p.prevunit };
        let mut test = Some(other);
        loop {
            let t = test.unwrap();
            let tpd = self.ptindex[self.s_from(t)];
            let stemidx = self.is_stem_assigned_to_point(tpd, target, true);
            if let Some(si) = stemidx {
                if self.points[tpd].next_is_l[si] == !is_l && peak(self, tpd) {
                    return true;
                }
            }
            test = self.pt(self.s_from(t)).prev;
            let u = self.points[tpd].nextunit;
            if !(test.is_some_and(|x| x != other) && stemidx.is_none() && u.x.mul_add(dir.x, u.y * dir.y) >= 0.0) {
                break;
            }
        }
        false
    }

    /// `RecalcT`: `curt` on `base` as a share of the run from `from` to
    /// `to` by length.
    fn recalc_t(&self, base: Sid, from: Pid, to: Pid, curt: f64) -> f64 {
        let baselen = spline_length(self.sl(base));
        let mut fromlen = baselen * curt;
        let mut tolen = baselen * (1.0 - curt);
        let mut cur = self.pt(self.s_from(base)).prev;
        while let Some(c) = cur.filter(|&c| self.s_to(c) != from) {
            fromlen += spline_length(self.sl(c));
            cur = self.pt(self.s_from(c)).prev;
        }
        let mut cur = self.pt(self.s_to(base)).next;
        while let Some(c) = cur.filter(|&c| self.s_from(c) != to) {
            tolen += spline_length(self.sl(c));
            cur = self.pt(self.s_to(c)).next;
        }
        fromlen / (fromlen + tolen)
    }

    /// `BuildStem`: a stem from the point to the edge across from it.
    fn build_stem(&mut self, pd: usize, is_next: bool, require_existing: bool, has_existing: bool, eidx: usize) -> i32 {
        let p = self.points[pd].clone();
        let sp = p.sp.unwrap();
        let (mut dir, other, cur, mut t, dist) = if is_next {
            (p.nextunit, p.nextedges[eidx], self.pt(sp).next, p.next_e_t[eidx], p.next_dist[eidx])
        } else {
            (p.prevunit, p.prevedges[eidx], self.pt(sp).prev, p.prev_e_t[eidx], p.prev_dist[eidx])
        };
        let Some(other) = other else { return 0 };
        let (mut topt, mut frompt) = (self.s_to(other), self.s_from(other));
        let mut topd = self.ptindex[topt];
        let mut frompd = self.ptindex[frompt];
        let line = if is_next { p.nextline } else { p.prevline };
        if is_unit_hv(dir, true) == 0 {
            if let Some(l) = line {
                dir = self.lines[l].unit;
            }
        }
        let osl = self.sl(other);
        let opposite = Bp::new(osl.s[0].at(t), osl.s[1].at(t));
        let (mut tstub, mut fstub) = (0u8, 0u8);
        if eidx == 0 {
            tstub = self.is_stub_or_intersection(dir, pd, topd, is_next, false);
            fstub = self.is_stub_or_intersection(dir, pd, frompd, is_next, true);
        }
        let mut tp = self.parallel_to_dir(topd, false, dir, opposite, sp, tstub);
        let mut fp = self.parallel_to_dir(frompd, true, dir, opposite, sp, fstub);
        let mut t_needs_recalc = false;
        // When neither opposite point runs along dir, look past them along
        // a colinear run without bends (outlines with too many points).
        if !tp && (!fp || t > 0.5) && self.points[topd].colinear && self.pt(topt).next.is_some() {
            let mut testpt = self.s_to(self.pt(topt).next.unwrap());
            let mut testpd = self.ptindex[testpt];
            let initdir = self.points[topd].prevunit;
            while !tp && self.points[topd].colinear && sp != testpt && self.s_from(other) != testpt && {
                let u = self.points[testpd].prevunit;
                u.x.mul_add(initdir.x, u.y * initdir.y) > 0.0
            } {
                topt = testpt;
                topd = testpd;
                tp = self.parallel_to_dir(topd, false, dir, opposite, sp, 0);
                testpt = self.s_to(self.pt(topt).next.unwrap());
                testpd = self.ptindex[testpt];
            }
            if tp {
                t_needs_recalc = true;
            }
        }
        // (The C tests `!fp` twice here.)
        if !fp && (!fp || t < 0.5) && self.points[frompd].colinear && self.pt(frompt).prev.is_some() {
            let mut testpt = self.s_from(self.pt(frompt).prev.unwrap());
            let mut testpd = self.ptindex[testpt];
            let initdir = self.points[frompd].prevunit;
            while !fp && self.points[frompd].colinear && sp != testpt && self.s_to(other) != testpt && {
                let u = self.points[testpd].prevunit;
                u.x.mul_add(initdir.x, u.y * initdir.y) > 0.0
            } {
                frompt = testpt;
                frompd = testpd;
                fp = self.parallel_to_dir(frompd, true, dir, opposite, sp, 0);
                testpt = self.s_from(self.pt(frompt).prev.unwrap());
                testpd = self.ptindex[testpt];
            }
            if fp {
                t_needs_recalc = true;
            }
        }
        if t_needs_recalc {
            t = self.recalc_t(other, frompt, topt, t);
        }
        if !tp && !fp {
            return if has_existing { self.half_stem_no_opposite(pd, None, dir, is_next as i32) } else { 0 };
        }
        // Prefer the narrower stem, and the point nearer the crossing.
        let me = self.me(sp);
        let tod = (1.0 - t) * cross_off(self.me(topt), me, dir).abs();
        let fromd = t * cross_off(self.me(frompt), me, dir).abs();
        let mut stem = None;
        if tp && (tod < fromd || (!fp && (tod < 2.0 * fromd || dist < self.points[topd].prev_dist[eidx] || self.connects_across(frompt, true, cur, eidx) || self.nearly_parallel(dir, other, t)))) {
            stem = self.test_stem(pd, dir, topt, is_next, false, require_existing, tstub, eidx);
        }
        if stem.is_none() && fp && (fromd < tod || (!tp && (fromd < 2.0 * tod || dist < self.points[frompd].next_dist[eidx] || self.connects_across(topt, false, cur, eidx) || self.nearly_parallel(dir, other, t)))) {
            stem = self.test_stem(pd, dir, frompt, is_next, true, require_existing, fstub, eidx);
        }
        if eidx == 0 && stem.is_none() && !require_existing {
            if let Some(c) = cur {
                if !self.sl(other).knownlinear && !self.sl(c).knownlinear {
                    stem = self.half_stem(pd, dir, other, t, is_next, eidx);
                }
            }
        }
        let mut ret = stem.is_some() as i32;
        if has_existing {
            ret += self.half_stem_no_opposite(pd, stem, dir, is_next as i32);
        }
        ret
    }

    /// `AssignLinePointsToStems`: points on a stem's edge lines join it.
    fn assign_line_points_to_stems(&mut self) {
        for i in 0..self.stems.len() {
            if self.stems[i].toobig != 0 {
                continue;
            }
            let st = &self.stems[i];
            let stem_hv = is_unit_hv(st.unit, true);
            let needs_hv = stem_hv != 0 || (st.chunks.len() == 1 && st.chunks[0].stub != 0 && is_unit_hv(st.unit, false) != 0);
            for left in [true, false] {
                let Some(line) = (if left { self.stems[i].leftline } else { self.stems[i].rightline }) else { continue };
                let line_hv = needs_hv && self.line_fits_hv(line);
                if needs_hv && !line_hv {
                    if left {
                        self.stems[i].leftline = None;
                    } else {
                        self.stems[i].rightline = None;
                    }
                    continue;
                }
                let pts = self.lines[line].points.clone();
                for pd in pts {
                    let base = self.points[pd].base;
                    for is_next in [false, true] {
                        let on_line = if is_next { self.points[pd].nextline } else { self.points[pd].prevline } == Some(line);
                        if on_line && self.on_stem(i, base, left) && self.is_stem_assigned_to_point(pd, i, is_next).is_none() {
                            let c = if left { self.add_to_stem(i, Some(pd), None, is_next as i32, 0, 0) } else { self.add_to_stem(i, None, Some(pd), 0, is_next as i32, 0) };
                            if left {
                                self.stems[i].chunks[c].lpotential = true;
                            } else {
                                self.stems[i].chunks[c].rpotential = true;
                            }
                        }
                    }
                }
            }
        }
    }

    /// `DiagonalCornerStem`: the bottom of a circumflex as an HV stem.
    fn diagonal_corner_stem(&mut self, pd: usize, require_existing: bool) -> Option<usize> {
        let p = self.points[pd].clone();
        let other = p.bothedge?;
        let pfrom = self.ptindex[self.s_from(other)];
        let pto = self.ptindex[self.s_to(other)];
        let (a, b) = (&self.points[pfrom], &self.points[pto]);
        let osl = self.sl(other);
        let (pd2, pd3) = if p.symetrical_h && b.symetrical_h && p.both_e_t > 0.9 {
            (pto, None)
        } else if p.symetrical_h && a.symetrical_h && p.both_e_t < 0.1 {
            (pfrom, None)
        } else if p.symetrical_v && b.symetrical_v && p.both_e_t > 0.9 {
            (pto, None)
        } else if p.symetrical_v && a.symetrical_v && p.both_e_t < 0.1 {
            (pfrom, None)
        } else if p.symetrical_h && osl.islinear && osl.s[1].c == 0.0 {
            (pfrom, Some(pto))
        } else if p.symetrical_v && osl.islinear && osl.s[0].c == 0.0 {
            (pfrom, Some(pto))
        } else {
            return None;
        };
        let me = self.pd_me(pd);
        let me2 = self.pd_me(pd2);
        let width = if p.symetrical_v { me.x - me2.x } else { me.y - me2.y };
        let nt = self.me(self.s_to(self.pt(p.sp.unwrap()).next.unwrap()));
        let length = (nt.x - me.x).mul_add(nt.x - me.x, (nt.y - me.y) * (nt.y - me.y));
        if width * width > length {
            return None;
        }
        let stem = self.find_or_make_hv_stem(pd, Some(pd2), p.symetrical_h, require_existing);
        if let Some(stem) = stem {
            match pd3 {
                None => {
                    self.add_to_stem(stem, Some(pd), Some(pd2), 2, 2, 2);
                }
                Some(pd3) => {
                    self.add_to_stem(stem, Some(pd), Some(pd2), 2, 2, 3);
                    self.add_to_stem(stem, Some(pd), Some(pd3), 2, 2, 3);
                }
            }
        }
        stem
    }
}

/// A sort entry with two keys and the index it stands for: `chunk_cmp`
/// (offsets along the stem) and `stem_cmp` (start and end across).
#[derive(Clone, Copy)]
struct Key2 {
    a: f64,
    b: f64,
    idx: usize,
}

extern "C" fn key2_cmp(p1: *const std::ffi::c_void, p2: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[Key2]`.
    let (x, y) = unsafe { (&*p1.cast::<Key2>(), &*p2.cast::<Key2>()) };
    if x.a > y.a {
        1
    } else if x.a < y.a {
        -1
    } else if x.b > y.b {
        1
    } else if x.b < y.b {
        -1
    } else {
        0
    }
}

impl GlyphData {
    /// `qsort(stem->chunks, ..., chunk_cmp)`.
    fn sort_chunks(&mut self, stem: usize) {
        let st = &self.stems[stem];
        let mut keys: Vec<Key2> = st
            .chunks
            .iter()
            .enumerate()
            .map(|(i, c)| Key2 {
                a: c.l.map_or(0.0, |l| along_off(self.pd_me(l), st.left, st.unit)),
                b: c.r.map_or(0.0, |r| along_off(self.pd_me(r), st.right, st.unit)),
                idx: i,
            })
            .collect();
        super::splineoverlap::c_qsort(&mut keys, key2_cmp);
        let old = std::mem::take(&mut self.stems[stem].chunks);
        self.stems[stem].chunks = keys.iter().map(|k| old[k.idx]).collect();
    }

    /// `qsort(stemlist, ..., stem_cmp)`.
    fn sort_stems(&self, list: &mut [usize]) {
        let mut keys: Vec<Key2> = list
            .iter()
            .map(|&s| {
                let st = &self.stems[s];
                let (a, b) = if st.unit.x.abs() > st.unit.y.abs() { (st.right.y, st.left.y) } else { (st.left.x, st.right.x) };
                Key2 { a, b, idx: s }
            })
            .collect();
        super::splineoverlap::c_qsort(&mut keys, key2_cmp);
        list.iter_mut().zip(&keys).for_each(|(s, k)| *s = k.idx);
    }

    /// A line from `a` to `b` in the arena, until dropped.
    fn push_line(&mut self, a: Bp, b: Bp) -> Sid {
        let (p1, p2, s) = (self.sp.p.len(), self.sp.p.len() + 1, self.sp.s.len());
        self.sp.p.push(Sp { next: Some(s), ..Sp::create(a) });
        self.sp.p.push(Sp { prev: Some(s), ..Sp::create(b) });
        let mut sl = Sl { from: p1, to: p2, knownlinear: true, islinear: true, ..Default::default() };
        sl.s[0].d = a.x;
        sl.s[0].c = b.x - a.x;
        sl.s[1].d = a.y;
        sl.s[1].c = b.y - a.y;
        self.sp.s.push(sl);
        s
    }

    /// `FixupT`: the t where the point's normal meets its edge, exactly.
    fn fixup_t(&mut self, pd: Option<usize>, stemidx: Option<usize>, isnext: bool, eidx: usize) {
        let (Some(pd), Some(si)) = (pd, stemidx) else { return };
        let p = self.points[pd].clone();
        let stem = if isnext { p.nextstems[si] } else { p.prevstems[si] };
        let st = self.stems[stem].clone();
        let width = (st.right.x - st.left.x).mul_add(st.unit.y, -((st.right.y - st.left.y) * st.unit.x));
        let Some(s) = (if isnext { p.nextedges[eidx] } else { p.prevedges[eidx] }) else { return };
        let (f, to) = (self.me(self.s_from(s)), self.me(self.s_to(s)));
        let diff = Bp::new(to.x - f.x, to.y - f.y);
        // Zero length splines give NaNs.
        if diff.x < 0.001 && diff.x > -0.001 && diff.y < 0.001 && diff.y > -0.001 {
            return;
        }
        let len = hypot_pow(diff.x, diff.y);
        let dot = diff.x.mul_add(st.unit.x, diff.y * st.unit.y) / len;
        // Orthogonal to the stem.
        if dot < 0.0004 && dot > -0.0004 {
            return;
        }
        let me = self.pd_me(pd);
        let t = if (st.unit.x == 1.0 || st.unit.x == -1.0) && self.sl(s).knownlinear {
            (me.x - f.x) / (to.x - f.x)
        } else if (st.unit.y == 1.0 || st.unit.y == -1.0) && self.sl(s).knownlinear {
            (me.y - f.y) / (to.y - f.y)
        } else {
            let is_l = if isnext { p.next_is_l[si] } else { p.prev_is_l[si] };
            let sign = if is_l { 1.0 } else { -1.0 };
            let k = 1.1 * sign * width;
            let e2 = Bp::new(k.mul_add(st.l_to_r.x, me.x), k.mul_add(st.l_to_r.y, me.y));
            let line = self.push_line(me, e2);
            let x = self.with_ov(|ov| ov.splines_intersect_pub(line, s));
            self.drop_virtual_line(line);
            if x.found <= 0 {
                return;
            }
            x.t2s[0]
        };
        let p = &mut self.points[pd];
        if isnext {
            p.next_e_t[eidx] = t;
        } else {
            p.prev_e_t[eidx] = t;
        }
    }

    /// `FindClosestOpposite`: the chunk of the stem pairing `sp` with the
    /// nearest opposite point, and that point's side.
    fn find_closest_opposite(&self, stem: usize, sp: Pid) -> Option<(usize, usize, u8)> {
        let st = &self.stems[stem];
        let mut ret = None;
        let mut proj = 1e4;
        let me = self.me(sp);
        for (i, c) in st.chunks.iter().enumerate() {
            let (pd, is_l) = if c.l.is_some_and(|l| self.points[l].sp == Some(sp)) {
                (c.r, false)
            } else if c.r.is_some_and(|r| self.points[r].sp == Some(sp)) {
                (c.l, true)
            } else {
                (None, false)
            };
            if let Some(pd) = pd {
                let test = along_off(self.pd_me(pd), me, st.unit).abs();
                if test < proj {
                    ret = Some((i, pd, if is_l { c.lnext } else { c.rnext }));
                    proj = test;
                }
            }
        }
        ret
    }

    /// `ValueChunk`: how much reason there is to keep this chunk when
    /// chunks of several stems share its base point.
    fn value_chunk(&self, vchunks: &[VChunk], idx: usize, l_base: bool) -> i32 {
        let (cs, ci) = vchunks[idx].chunk.unwrap();
        let chunk = self.stems[cs].chunks[ci];
        let st = &self.stems[cs];
        let mut val = 0;
        // A stem there before the glyph data was built wins conflicts.
        if st.positioned || chunk.stemcheat != 0 {
            val += 1;
        }
        let (base, opp, base_next, opp_next) = if l_base { (chunk.l, chunk.r, chunk.lnext, chunk.rnext) } else { (chunk.r, chunk.l, chunk.rnext, chunk.lnext) };
        let (base, opp) = (base.unwrap(), opp.unwrap());
        let bsp = self.points[base].sp.unwrap();
        let osp = self.points[opp].sp.unwrap();
        let sbase = if base_next != 0 { self.pt(bsp).next } else { self.pt(bsp).prev }.unwrap();
        let sopp = if opp_next != 0 { self.pt(osp).next } else { self.pt(osp).prev };
        let other = if opp_next != 0 { self.points[opp].nextedges[0] } else { self.points[opp].prevedges[0] };
        // +1 for an HV stem curved the same way on both sides, for being
        // narrower and closer than the other stem, and for an opposite
        // point that projects onto the common straight side.
        if is_unit_hv(st.unit, true) != 0 && !self.sl(sbase).knownlinear {
            let is_x = st.unit.y.round_ties_even() as i32;
            let (b, o) = (&self.points[base], &self.points[opp]);
            let peak1 = if is_x != 0 { b.x_extr } else { b.y_extr };
            let peak2 = if is_x != 0 { o.x_extr } else { o.y_extr };
            let dist = along_off(b.base, o.base, st.unit);
            // Any narrower stem on the same base point than these two
            // points are apart?
            let mut i = 0;
            while i < vchunks.len() {
                let skip = match vchunks[i].chunk {
                    None => true,
                    Some(tc) => tc == (cs, ci) || chunk.l.is_none() || chunk.r.is_none(),
                };
                if !skip {
                    let (ts, _) = vchunks[i].chunk.unwrap();
                    if self.stems[ts].width < dist.abs() {
                        break;
                    }
                }
                i += 1;
            }
            // Both curved the same way: the line of sight must be clear.
            if i == vchunks.len() && peak1 + peak2 == 3 && self.connects_across(bsp, opp_next != 0, sopp, 0) {
                val += 1;
            }
        }
        let frompd = self.ptindex[self.s_from(sbase)];
        let topd = self.ptindex[self.s_to(sbase)];
        if self.is_stem_assigned_to_point(frompd, cs, true).is_some() && self.is_stem_assigned_to_point(topd, cs, false).is_some() && other == Some(sbase) {
            val += 1;
        }
        let dist = vchunks[idx].dist;
        let mut i = 0;
        while i < vchunks.len() {
            let skip = match vchunks[i].chunk {
                None => true,
                Some(tc) => tc == (cs, ci) || (vchunks[idx].parallel && !vchunks[i].parallel),
            };
            if !skip {
                let (ts, _) = vchunks[i].chunk.unwrap();
                if vchunks[i].dist <= dist || self.stems[ts].width <= st.width {
                    break;
                }
            }
            i += 1;
        }
        if i == vchunks.len() {
            val += 1;
        }
        // One chunk with both sides along the stem is always worth output,
        // so a feature's end does not beat the stem of its body.
        if vchunks[idx].parallel {
            let mut i = 0;
            while i < vchunks.len() {
                let skip = vchunks[i].chunk.is_none_or(|tc| tc == (cs, ci));
                if !skip && vchunks[i].parallel {
                    break;
                }
                i += 1;
            }
            if i == vchunks.len() {
                val += 1;
            }
        }
        val
    }

    /// `CheckPotential`: of several stems on one point, the ones worth it
    /// keep the point for real; the rest only potentially.
    fn check_potential(&mut self, pd: usize, is_next: bool) {
        let p = self.points[pd].clone();
        let (stems, is_ls) = if is_next { (&p.nextstems, &p.next_is_l) } else { (&p.prevstems, &p.prev_is_l) };
        let sp = p.sp.unwrap();
        let mut vchunks = vec![VChunk::default(); stems.len()];
        let mut val_cnt = 0;
        let mut is_l = false;
        for i in 0..stems.len() {
            is_l = is_ls[i];
            let Some((ci, _, _)) = self.find_closest_opposite(stems[i], sp) else { continue };
            vchunks[i].chunk = Some((stems[i], ci));
            if vchunks[i].value > 0 {
                val_cnt += 1;
            }
            let cur = self.stems[stems[i]].chunks[ci];
            let (l, r) = (&self.points[cur.l.unwrap()], &self.points[cur.r.unwrap()]);
            vchunks[i].dist = (l.base.x - r.base.x).powi(2) + (l.base.y - r.base.y).powi(2);
            let lunit = if cur.lnext != 0 { l.nextunit } else { l.prevunit };
            let runit = if cur.rnext != 0 { r.nextunit } else { r.prevunit };
            let su = self.stems[stems[i]].unit;
            vchunks[i].parallel = units_parallel(lunit, su, true) && units_parallel(runit, su, true);
        }
        // The C passes the last iteration's `is_l` for every chunk.
        for i in 0..stems.len() {
            if vchunks[i].chunk.is_some() {
                vchunks[i].value = self.value_chunk(&vchunks, i, is_l);
                if vchunks[i].value != 0 {
                    val_cnt += 1;
                }
            }
        }
        // With no reason to keep any of them, leave the flags as they are.
        if val_cnt > 0 {
            for i in 0..stems.len() {
                if vchunks[i].chunk.is_none() {
                    continue;
                }
                let is_l = is_ls[i];
                let val = vchunks[i].value;
                for c in self.stems[stems[i]].chunks.iter_mut() {
                    if is_l && c.l == Some(pd) {
                        c.lpotential = val <= 0;
                    } else if !is_l && c.r == Some(pd) {
                        c.rpotential = val <= 0;
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------ active zones

impl GlyphData {
    /// `StemIsActiveAt`: whether both edges of the stem are there at
    /// `stempos` along it.
    fn stem_is_active_at(&mut self, stem: usize, stempos: f64) -> bool {
        let st = self.stems[stem].clone();
        let pos = Bp::new(stempos.mul_add(st.unit.x, st.left.x), stempos.mul_add(st.unit.y, st.left.y));
        if is_unit_hv(st.unit, true) == 0 {
            return self.still_stem(self.err.diag, pos, stem);
        }
        let which = (st.unit.x == 0.0) as usize;
        let space = self.find_at(which, co(pos, which));
        let test = co(pos, 1 - which);
        let e = self.err.hv;
        let lmin = if (-2.0f64).mul_add(e, st.lmax) < -e { (-2.0f64).mul_add(e, st.lmax) } else { -e };
        let lmax = if 2.0f64.mul_add(e, st.lmin) > e { 2.0f64.mul_add(e, st.lmin) } else { e };
        let rmin = if (-2.0f64).mul_add(e, st.rmax) < -e { (-2.0f64).mul_add(e, st.rmax) } else { -e };
        let rmax = if 2.0f64.mul_add(e, st.rmin) > e { 2.0f64.mul_add(e, st.rmin) } else { e };
        let minoff = test + lmin.mul_add(st.unit.y, -(lmax * st.unit.x));
        let maxoff = test + lmax.mul_add(st.unit.y, -(lmin * st.unit.x));
        let (mut winding, mut nw) = (0, 0);
        let mut closest = None;
        for (i, m) in space.iter().enumerate() {
            let Some(m) = *m else { break };
            let mo = &self.mono[m];
            nw = if mo.up(which) { 1 } else { -1 };
            if mo.other >= minoff && mo.other <= maxoff && nw == 1 {
                closest = Some(i);
                break;
            } else if mo.other > maxoff {
                break;
            }
            winding += nw;
        }
        let Some(i) = closest else { return false };
        let other = self.mono[space[i].unwrap()].other;
        let cpos = if which == 1 { Bp::new(other, pos.y) } else { Bp::new(pos.x, other) };
        let loff = cross_off(cpos, st.left, st.unit);
        if loff > lmax || loff < lmin {
            return false;
        }
        let Some(j) = match_winding(self, &space, i, nw, winding, which, 0) else { return false };
        let other = self.mono[space[j].unwrap()].other;
        let mpos = if which == 1 { Bp::new(other, pos.y) } else { Bp::new(pos.x, other) };
        let roff = cross_off(mpos, st.right, st.unit);
        roff >= rmin && roff <= rmax
    }

    /// `WalkSpline`: how far along the spline from the point the stem's
    /// edge stays near it (into `res`); whether the spline is curved.
    fn walk_spline(&mut self, pd: usize, gonext: bool, stem: usize, is_l: bool, force_ac: bool, res: &mut Bp) -> bool {
        let st = self.stems[stem].clone();
        let mut err = if is_unit_hv(st.unit, true) != 0 { self.err.hv } else { self.err.diag };
        let width = st.width;
        let ratio = self.emsize / (6.0 * width);
        if err > width / 2.0 {
            err = width / 2.0;
        }
        let sp = self.points[pd].sp.unwrap();
        let base = if is_l { st.left } else { st.right };
        let mut min = if is_l { st.lmax - 2.0 * err } else { st.rmax - 2.0 * err };
        let mut max = if is_l { st.lmin + 2.0 * err } else { st.rmin + 2.0 * err };
        let mut s = if gonext { self.pt(sp).next } else { self.pt(sp).prev }.unwrap();
        let nsp = if gonext { self.s_to(s) } else { self.s_from(s) };
        let npd = self.ptindex[nsp];
        let nunit = if gonext { self.points[npd].prevunit } else { self.points[npd].nextunit };
        let mut good = self.me(sp);
        let off = along_off(self.me(nsp), base, st.l_to_r);
        // A spline is flat when it stays near the edge and both its ends
        // snap to the same hint; otherwise the hint is active as far as
        // the spline stays close.
        let curved = self.is_stem_assigned_to_point(npd, stem, gonext).is_none() && (off < min || off > max || !units_parallel(st.unit, nunit, true));
        let me = self.me(sp);
        let wide = width.mul_add(ratio, width);
        if curved {
            max = self.err.curve;
            err = self.err.curve;
            min = -self.err.curve;
            // Arcs and bends get an active zone even when every check fails.
            if force_ac {
                good = if gonext { self.pt(sp).nextcp } else { self.pt(sp).prevcp };
            }
            // Nearer the other edge than this one ends the stem.
            if err > width / 2.0 {
                err = width / 2.0;
            }
            let t = if gonext { 0.9999 } else { 0.0001 };
            loop {
                let sl = self.sl(s);
                let pos = Bp::new(sl.s[0].at(t), sl.s[1].at(t));
                let off = along_off(pos, base, st.l_to_r);
                let dist = along_off(pos, me, st.unit);
                let nsp = if gonext { self.s_to(s) } else { self.s_from(s) };
                let npd = self.ptindex[nsp];
                let np = &self.points[npd];
                if off.abs() < max && dist.abs() <= wide && nsp != sp && np.colinear && np.x_extr == 0 && np.y_extr == 0 && self.still_stem(err, pos, stem) {
                    good = pos;
                } else {
                    break;
                }
                // The C steps on without checking for an open end.
                let Some(n) = (if gonext { self.pt(self.s_to(s)).next } else { self.pt(self.s_from(s)).prev }) else { break };
                s = n;
            }
        }
        let mut t = 0.5;
        let mut incr = if gonext { 0.25 } else { -0.25 };
        for _ in 0..6 {
            let sl = self.sl(s);
            let pos = Bp::new(sl.s[0].at(t), sl.s[1].at(t));
            let off = along_off(pos, base, st.l_to_r);
            let dist = along_off(pos, me, st.unit);
            // Straight segments are not checked here: projections test them.
            if off > min && off < max && (!curved || (dist.abs() < wide && self.still_stem(err, pos, stem))) {
                good = pos;
                t += incr;
            } else {
                t -= incr;
            }
            incr /= 2.0;
        }
        *res = good;
        curved
    }

    /// `AdjustForImperfectSlopeMatch`.
    fn adjust_for_imperfect_slope_match(&self, sp: Pid, pos: Bp, newpos: &mut Bp, stem: usize, is_l: bool) -> bool {
        let st = &self.stems[stem];
        let base = if is_l { st.left } else { st.right };
        let mut err = if is_unit_hv(st.unit, true) != 0 { self.err.hv } else { self.err.diag };
        let mut min = if is_l { st.lmax - 2.0 * err } else { st.rmax - 2.0 * err };
        let mut max = if is_l { st.lmin + 2.0 * err } else { st.rmin + 2.0 * err };
        // Possible when the stem unit came from a line.
        if min > max {
            min = st.lmin;
            max = st.lmax;
        }
        let poff = along_off(pos, base, st.l_to_r);
        if poff > min && poff < max {
            *newpos = pos;
            return false;
        } else if poff <= min {
            err = min.abs();
        } else if poff >= max {
            err = max.abs();
        }
        let me = self.me(sp);
        *newpos = Bp::new(me.x + err * (pos.x - me.x) / poff.abs(), me.y + err * (pos.y - me.y) / poff.abs());
        true
    }

    /// `AddLineSegment`: the stretch of the stem's edge around the point.
    fn add_line_segment(&mut self, stem: usize, space: &mut Vec<Segment>, is_l: bool, pd: Option<usize>, base_next: bool) {
        let Some(pd) = pd else { return };
        let Some(sp) = self.points[pd].sp else { return };
        let p = self.pt(sp).clone();
        if p.ticked || p.next.is_none() || p.prev.is_none() {
            return;
        }
        let pdd = self.points[pd].clone();
        let st = self.stems[stem].clone();
        let mut end = p.me;
        let mut start = p.me;
        let par_unit = if base_next { pdd.nextunit } else { pdd.prevunit };
        // Do the spline and the stem point the same way?
        let dot = st.unit.x.mul_add(par_unit.x, st.unit.y * par_unit.y);
        let same_dir = (dot > 0.0 && base_next) || (dot < 0.0 && !base_next);
        let corner = if st.unit.x == 1.0 {
            pdd.y_corner
        } else if st.unit.y == 1.0 {
            pdd.x_corner
        } else {
            0
        };
        let (mut scurved, mut ecurved) = (0i32, 0i32);
        let dot = st.unit.x.mul_add(pdd.nextunit.x, st.unit.y * pdd.nextunit.y);
        // Directions first, then (for straight splines) parallelism.
        if (dot > 0.0 && same_dir) || (dot < 0.0 && !same_dir) {
            let par = units_parallel(st.unit, pdd.nextunit, false);
            let mut etemp = Bp::default();
            if !self.sl(p.next.unwrap()).knownlinear {
                ecurved = self.walk_spline(pd, true, stem, is_l, par, &mut etemp) as i32;
                // Mergeable, but curved for projections.
                if ecurved == 0 {
                    ecurved = 2;
                }
                end = etemp;
            } else if par || corner != 0 {
                let nsp = self.s_to(p.next.unwrap());
                ecurved = self.adjust_for_imperfect_slope_match(sp, self.me(nsp), &mut etemp, stem, is_l) as i32;
                end = etemp;
            }
        }
        let dot = st.unit.x.mul_add(pdd.prevunit.x, st.unit.y * pdd.prevunit.y);
        if (dot < 0.0 && same_dir) || (dot > 0.0 && !same_dir) {
            let par = units_parallel(st.unit, pdd.prevunit, false);
            let mut stemp = Bp::default();
            if !self.sl(p.prev.unwrap()).knownlinear {
                scurved = self.walk_spline(pd, false, stem, is_l, par, &mut stemp) as i32;
                if scurved == 0 {
                    scurved = 2;
                }
                start = stemp;
            } else if par || corner != 0 {
                let psp = self.s_from(p.prev.unwrap());
                scurved = self.adjust_for_imperfect_slope_match(sp, self.me(psp), &mut stemp, stem, is_l) as i32;
                start = stemp;
            }
        }
        self.sp.p[sp].ticked = true;
        let mut s = along_off(start, st.left, st.unit);
        let mut e = along_off(end, st.left, st.unit);
        let b = along_off(p.me, st.left, st.unit);
        if s == e {
            return;
        }
        if s > e {
            std::mem::swap(&mut s, &mut e);
            std::mem::swap(&mut scurved, &mut ecurved);
        }
        let hv = is_unit_hv(st.unit, true);
        // HV stems: `curved` marks a key point on a prominent curve, 1 for
        // the curve's inside within the contour, 2 otherwise. Diagonals:
        // curved when both ends are.
        let curved = if hv != 0 {
            (if hv == 1 { pdd.y_extr } else { pdd.x_extr }) as i32
        } else {
            (scurved != 0 && ecurved != 0) as i32
        };
        space.push(Segment { start: s, end: e, sbase: b, ebase: b, curved, scurved, ecurved });
    }
}

extern "C" fn segment_cmp(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[Segment]`.
    let (s1, s2) = unsafe { (&*a.cast::<Segment>(), &*b.cast::<Segment>()) };
    if s1.start < s2.start {
        -1
    } else if s1.start > s2.start {
        1
    } else {
        0
    }
}

/// `InActive`.
fn in_active(projection: f64, segments: &[Segment]) -> bool {
    segments.iter().any(|s| projection >= s.start && projection <= s.end)
}

/// `MergeSegments`: overlapping segments join, unless a curved end meets
/// them, when the overlap is cut instead. The new count.
fn merge_segments(space: &mut [Segment], cnt: usize) -> usize {
    let cnt = cnt as isize;
    let (mut i, mut j) = (0isize, 0isize);
    while i < cnt {
        if i != j {
            space[j as usize] = space[i as usize];
        }
        while i + 1 < cnt && space[(i + 1) as usize].start < space[j as usize].end {
            let (ju, ni) = (j as usize, (i + 1) as usize);
            if space[ni].end >= space[ju].end {
                if space[ju].ecurved != 1 && space[ni].scurved != 1 {
                    space[ju].end = space[ni].end;
                    space[ju].ebase = space[ni].ebase;
                    space[ju].ecurved = space[ni].ecurved;
                    space[ju].curved = 0;
                } else if space[ju].ecurved != 1 && space[ni].scurved == 1 {
                    space[ni].start = space[ju].end;
                    i -= 1;
                } else if space[ju].ecurved == 1 && space[ni].scurved != 1 {
                    space[ju].end = space[ni].start;
                    i -= 1;
                } else {
                    let middle = (space[ju].end + space[ni].start) / 2.0;
                    space[ju].end = middle;
                    space[ni].start = middle;
                    i -= 1;
                }
            }
            i += 1;
        }
        i += 1;
        j += 1;
    }
    j as usize
}

/// `MergeSegmentsFinal`.
fn merge_segments_final(space: &mut [Segment], cnt: usize) -> usize {
    let (mut i, mut j) = (0usize, 0usize);
    while i < cnt {
        if i != j {
            space[j] = space[i];
        }
        while i + 1 < cnt && space[i + 1].start <= space[j].end {
            if space[i + 1].end > space[j].end {
                space[j].end = space[i + 1].end;
                space[j].ebase = space[i + 1].ebase;
                space[j].ecurved = space[i + 1].ecurved;
                space[j].curved = 0;
            }
            i += 1;
        }
        i += 1;
        j += 1;
    }
    j
}

impl GlyphData {
    /// `FigureStemActive`: where along the stem both its edges are.
    fn figure_stem_active(&mut self, stem: usize) {
        let width = self.stems[stem].width;
        for i in 0..self.pcnt {
            if let Some(sp) = self.points[i].sp {
                self.sp.p[sp].ticked = false;
            }
        }
        let mut lspace = Vec::new();
        let mut rspace = Vec::new();
        for i in 0..self.stems[stem].chunks.len() {
            let c = self.stems[stem].chunks[i];
            if c.stemcheat != 0 {
                continue;
            }
            self.add_line_segment(stem, &mut lspace, true, c.l, c.lnext != 0);
            self.add_line_segment(stem, &mut rspace, false, c.r, c.rnext != 0);
        }
        let (mut lcnt, mut rcnt) = (lspace.len(), rspace.len());
        let mut bothspace: Vec<Segment> = Vec::new();
        if lcnt != 0 && rcnt != 0 {
            // Curved segments may stretch a little so left and right overlap.
            if rcnt == lcnt && self.stems[stem].chunks.len() == lcnt {
                for i in 0..lcnt {
                    // A feature bend: more liberal tests.
                    let cove = rspace[i].curved + lspace[i].curved == 3;
                    let gap = if lspace[i].start > rspace[i].end && lspace[i].scurved != 0 && rspace[i].ecurved != 0 {
                        lspace[i].start - rspace[i].end
                    } else if rspace[i].start > lspace[i].end && rspace[i].scurved != 0 && lspace[i].ecurved != 0 {
                        rspace[i].start - lspace[i].end
                    } else if !cove {
                        continue;
                    } else {
                        0.0
                    };
                    let lseg = lspace[i].end - lspace[i].start;
                    let rseg = rspace[i].end - rspace[i].start;
                    if (cove && gap < (if lseg > rseg { lseg } else { rseg })) || (gap < (lseg + rseg) / 2.0 && self.stems[stem].chunks[i].stub == 0) {
                        if lspace[i].ebase < rspace[i].start {
                            rspace[i].start = lspace[i].ebase;
                        } else if lspace[i].sbase > rspace[i].end {
                            rspace[i].end = lspace[i].sbase;
                        }
                        if rspace[i].ebase < lspace[i].start {
                            lspace[i].start = rspace[i].ebase;
                        } else if rspace[i].sbase > lspace[i].end {
                            lspace[i].end = rspace[i].sbase;
                        }
                    }
                }
            }
            super::splineoverlap::c_qsort(&mut lspace, segment_cmp);
            super::splineoverlap::c_qsort(&mut rspace, segment_cmp);
            lcnt = merge_segments(&mut lspace, lcnt);
            rcnt = merge_segments(&mut rspace, rcnt);
            let mut j = 0;
            let mut i = 0;
            while i < lcnt && j < rcnt {
                while j < rcnt && rspace[j].end <= lspace[i].start {
                    j += 1;
                }
                while j < rcnt && rspace[j].start <= lspace[i].end {
                    let (l, r) = (lspace[i], rspace[j]);
                    let cove = r.curved + l.curved == 3;
                    let s = if r.start > l.start { r.start } else { l.start };
                    let e = if r.end < l.end { r.end } else { l.end };
                    let sbase = if r.start > l.start { l.sbase } else { r.sbase };
                    let ebase = if r.end < l.end { l.ebase } else { r.ebase };
                    let mut b = Segment::default();
                    let middle = (l.start + r.start) / 2.0;
                    b.start = if cove && middle < s { middle } else { s };
                    b.scurved = if r.start > l.start {
                        if r.scurved != 0 || sbase < s { r.scurved } else { l.scurved }
                    } else if l.scurved != 0 || sbase < s {
                        l.scurved
                    } else {
                        r.scurved
                    };
                    let middle = (l.end + r.end) / 2.0;
                    b.end = if cove && middle > e { middle } else { e };
                    b.ecurved = if r.end < l.end {
                        if r.ecurved != 0 || ebase > e { r.ecurved } else { l.ecurved }
                    } else if l.ecurved != 0 || ebase > e {
                        l.ecurved
                    } else {
                        r.ecurved
                    };
                    let mut sbase = if r.sbase > l.sbase { r.sbase } else { l.sbase };
                    let mut ebase = if r.ebase < l.ebase { r.ebase } else { l.ebase };
                    if sbase > b.end {
                        sbase = b.end;
                        ebase = b.end;
                    } else if ebase < b.start {
                        sbase = b.start;
                        ebase = b.start;
                    } else if ebase < sbase {
                        ebase = (ebase + sbase) / 2.0;
                        sbase = ebase;
                    }
                    b.sbase = sbase;
                    b.ebase = ebase;
                    b.curved = (r.curved != 0 || l.curved != 0) as i32;
                    bothspace.push(b);
                    if r.end > l.end {
                        break;
                    }
                    j += 1;
                }
                i += 1;
            }
        }
        let bcnt = bothspace.len();
        if self.debug {
            let st = &self.stems[stem];
            let mut o = format!("Active zones for stem l={:.2},{:.2} r={:.2},{:.2} dir={:.2},{:.2}:\n", st.left.x, st.left.y, st.right.x, st.right.y, st.unit.x, st.unit.y);
            let seg = |o: &mut String, tag: &str, s: &Segment, both: bool| {
                if both {
                    *o += &format!("\t{tag} space\n");
                } else {
                    *o += &format!("\t{tag} space curved={}\n", s.curved);
                }
                *o += &format!("\t\tstart={:.2},base={:.2},curved={}\n\t\tend={:.2},base={:.2},curved={}\n", s.start, s.sbase, s.scurved, s.end, s.ebase, s.ecurved);
            };
            lspace.iter().take(lcnt).for_each(|s| seg(&mut o, "left", s, false));
            rspace.iter().take(rcnt).for_each(|s| seg(&mut o, "right", s, false));
            bothspace.iter().for_each(|s| seg(&mut o, "both", s, true));
            eprintln!("{o}");
        }
        let st = self.stems[stem].clone();
        let err = if st.unit.x == 0.0 || st.unit.y == 0.0 { self.err.hv } else { self.err.diag };
        let lmin = if st.lmin < -err { st.lmin } else { -err };
        let rmax = if st.rmax > err { st.rmax } else { err };
        let mut acnt = 0usize;
        // The scratch array the C reuses across stems.
        let mut act = std::mem::take(&mut self.activespace);
        if act.len() < 3 * self.pcnt + 8 {
            act.resize(3 * self.pcnt + 8, Segment::default());
        }
        if bcnt != 0 {
            // A rectangle inside a stem still lets the stem be aligned.
            let mut pspace: Vec<Key2> = Vec::new();
            for i in 0..self.pcnt {
                let Some(sp) = self.points[i].sp else { continue };
                let me = self.me(sp);
                let loff = cross_off(me, st.left, st.unit);
                let roff = cross_off(me, st.right, st.unit);
                if loff >= lmin && roff <= rmax {
                    let proj = along_off(me, st.left, st.unit);
                    self.points[i].projection = proj;
                    if in_active(proj, &bothspace) {
                        pspace.push(Key2 { a: proj, b: 0.0, idx: i });
                    }
                }
            }
            super::splineoverlap::c_qsort(&mut pspace, key2_cmp);
            let pcnt = pspace.len();
            let proj = |k: usize| pspace[k].a;
            let (mut bpos, mut i) = (0usize, 0usize);
            while bpos < bcnt {
                let bs = bothspace[bpos];
                if bs.curved != 0 || pcnt == 0 {
                    act[acnt] = bs;
                    acnt += 1;
                    bpos += 1;
                    continue;
                }
                let mut last = bs.start;
                let (mut startset, mut endset) = (false, false);
                if bs.scurved != 0 || self.stem_is_active_at(stem, bs.start + 0.0015) {
                    act[acnt].scurved = bs.scurved;
                    act[acnt].start = bs.start;
                    startset = true;
                }
                // After a curved segment, start from the next point rather
                // than the active space's start.
                if bs.scurved != 0 {
                    while pcnt > i && proj(i) < bs.sbase {
                        i += 1;
                    }
                    if pcnt > i && proj(i) >= bs.sbase {
                        last = proj(i);
                        act[acnt].end = last;
                        act[acnt].ecurved = 0;
                        act[acnt].curved = 0;
                        endset = true;
                    }
                }
                while i < pcnt && ((bs.ecurved == 0 && proj(i) < bs.end) || (bs.ecurved != 0 && proj(i) <= bs.ebase)) {
                    let pj = proj(i);
                    let mid = last + 1.001f64.mul_add(pj, -last) / 2.001;
                    if last == act[acnt].start && pj >= last {
                        if !self.stem_is_active_at(stem, mid) {
                            last = pj;
                            act[acnt].start = pj;
                            act[acnt].scurved = 0;
                            startset = true;
                            endset = false;
                        } else {
                            last = pj;
                            act[acnt].end = pj;
                            act[acnt].ecurved = 0;
                            act[acnt].curved = 0;
                            endset = true;
                        }
                    } else if (last == act[acnt].end || !startset) && pj >= last {
                        if !self.stem_is_active_at(stem, mid) || !startset {
                            if startset {
                                acnt += 1;
                            }
                            last = pj;
                            act[acnt].start = pj;
                            act[acnt].scurved = 0;
                            startset = true;
                            endset = false;
                        } else {
                            last = pj;
                            act[acnt].end = pj;
                            act[acnt].ecurved = 0;
                            act[acnt].curved = 0;
                            endset = true;
                        }
                    }
                    i += 1;
                }
                if (bs.ecurved != 0 || self.stem_is_active_at(stem, bs.end - 0.0015)) && startset {
                    act[acnt].end = bs.end;
                    act[acnt].ecurved = bs.ecurved;
                    act[acnt].curved = bs.curved;
                    endset = true;
                }
                bpos += 1;
                if endset {
                    acnt += 1;
                }
            }
        }
        // stemcheat 1: diagonal edge stem; 2: diagonal corner, sharp top;
        // 3: flat top; 4: bounding box hint.
        let chunks = self.stems[stem].chunks.clone();
        let mut i = 0;
        while i < chunks.len() {
            let c = chunks[i];
            if c.stemcheat == 3 && c.l.is_some() && c.r.is_some() && i + 1 < chunks.len() && chunks[i + 1].stemcheat == 3 && (c.l == chunks[i + 1].l || c.r == chunks[i + 1].r) {
                let samel = c.l == chunks[i + 1].l;
                let sp = if samel { c.l } else { c.r }.unwrap();
                let proj = along_off(self.pd_me(sp), st.left, st.unit);
                let sp2 = if samel { c.r } else { c.l }.unwrap();
                let sp3 = if samel { chunks[i + 1].r } else { chunks[i + 1].l }.unwrap();
                let mut proj2 = along_off(self.pd_me(sp2), st.left, st.unit);
                let mut proj3 = along_off(self.pd_me(sp3), st.left, st.unit);
                if proj2 > proj3 {
                    std::mem::swap(&mut proj2, &mut proj3);
                }
                if (proj3 - proj2) < width {
                    act[acnt].curved = 1;
                    proj2 -= width / 2.0;
                    proj3 += width / 2.0;
                } else {
                    act[acnt].curved = 0;
                }
                act[acnt].start = proj2;
                act[acnt].end = proj3;
                act[acnt].sbase = proj;
                act[acnt].ebase = proj;
                acnt += 1;
                i += 1;
            } else if c.stemcheat != 0 && c.l.is_some() && c.r.is_some() {
                let sp = self.points[c.l.unwrap()].sp.unwrap();
                let mut proj = along_off(self.me(sp), st.left, st.unit);
                let orig_proj = proj;
                let other = if c.lnext != 0 { self.s_to(self.pt(sp).next.unwrap()) } else { self.s_from(self.pt(sp).prev.unwrap()) };
                let len = along_off(self.me(other), self.me(sp), st.unit);
                if c.stemcheat == 2 {
                    proj -= width / 2.0;
                } else if len < 0.0 {
                    proj -= width;
                }
                act[acnt].curved = 1;
                act[acnt].start = proj;
                act[acnt].end = proj + width;
                act[acnt].sbase = orig_proj;
                act[acnt].ebase = orig_proj;
                acnt += 1;
            }
            i += 1;
        }
        if acnt != 0 {
            let n = merge_segments_final(&mut act, acnt);
            self.stems[stem].activecnt = n;
            self.stems[stem].active = act[..acnt].to_vec();
        }
        let (mut len, mut clen) = (0.0f64, 0.0f64);
        for a in self.stems[stem].active.iter().take(acnt) {
            if a.curved != 0 {
                clen += a.end - a.start;
            } else {
                len += a.end - a.start;
            }
        }
        self.stems[stem].len = len;
        self.stems[stem].clen = len + clen;
        if self.debug {
            let st = &self.stems[stem];
            eprintln!("ACTIVE l={:.2},{:.2} acnt {acnt} activecnt {} len {len:.4} clen {:.4}", st.left.x, st.left.y, st.activecnt, len + clen);
            st.active.iter().take(acnt).for_each(|a| eprintln!("  seg {:.4} {:.4} curved {}", a.start, a.end, a.curved));
        }
        self.activespace = act;
    }
}

impl GlyphData {
    /// `GDStemsFixupIntersects`.
    fn stems_fixup_intersects(&mut self) {
        for i in 0..self.stems.len() {
            for j in 0..self.stems[i].chunks.len() {
                let c = self.stems[i].chunks[j];
                for (side, eidx) in [(c.l, c.l_e_idx), (c.r, c.r_e_idx)] {
                    let Some(pd) = side else { continue };
                    let si = self.is_stem_assigned_to_point(pd, i, true);
                    self.fixup_t(Some(pd), si, true, eidx);
                    let si = self.is_stem_assigned_to_point(pd, i, false);
                    self.fixup_t(Some(pd), si, false, eidx);
                }
            }
        }
    }

    /// `StemsWouldConflict`.
    pub(super) fn stems_would_conflict(&self, s1: usize, s2: usize) -> bool {
        let (a, b) = (&self.stems[s1], &self.stems[s2]);
        if s1 == s2 || !units_parallel(a.unit, b.unit, true) {
            return false;
        }
        let loff = cross_off(b.left, a.left, a.unit).abs();
        let roff = cross_off(b.right, a.right, a.unit).abs();
        if loff > a.width || roff > a.width {
            return false;
        }
        let (acnt1, acnt2) = (a.activecnt, b.activecnt);
        if acnt1 == 0 || acnt2 == 0 {
            return false;
        }
        let (st1, e1) = (a.active[0].start, a.active[acnt1 - 1].end);
        let (st2, e2) = (b.active[0].start, b.active[acnt2 - 1].end);
        let loff = along_off(b.left, a.left, a.unit);
        (st2 + loff >= st1 && st2 + loff <= e1) || (e2 + loff >= st1 && e2 + loff <= e1) || (st2 + loff <= st1 && e2 + loff >= e1) || (e2 + loff <= st1 && st2 + loff >= e1)
    }

    /// `GDNormalizeStubs`: one-chunk diagonal stubs that fit HV become HV,
    /// before active zones are measured along the units.
    fn normalize_stubs(&mut self) {
        for i in 0..self.stems.len() {
            if self.stems[i].positioned || is_unit_hv(self.stems[i].unit, true) != 0 {
                continue;
            }
            let hv = is_unit_hv(self.stems[i].unit, false);
            if hv == 0 || !self.stem_fits_hv(i, hv == 1, 3) {
                continue;
            }
            if hv == 2 && self.stems[i].unit.y < 0.0 {
                self.swap_edges(i);
            }
            let u = self.stems[i].unit;
            let newdir = Bp::new(u.x.round_ties_even().abs(), u.y.round_ties_even().abs());
            self.set_stem_unit(i, newdir);
            let mut j = 0;
            while j < self.stems[i].chunks.len() && self.stems[i].leftidx == -1 && self.stems[i].rightidx == -1 {
                let c = self.stems[i].chunks[j];
                if self.stems[i].leftidx == -1 {
                    if let Some(l) = c.l {
                        self.stems[i].leftidx = self.get_valid_point_data_index(self.points[l].sp, i).map_or(-1, |v| v as i32);
                    }
                }
                if self.stems[i].rightidx == -1 {
                    if let Some(r) = c.r {
                        self.stems[i].rightidx = self.get_valid_point_data_index(self.points[r].sp, i).map_or(-1, |v| v as i32);
                    }
                }
                j += 1;
            }
        }
    }

    /// Walking from a stub's edge point along its side, the first stem
    /// list on the way with a stem other than `stem` (`GDFindUnlikelyStems`).
    fn other_stems_along(&self, stem: usize, chunk: &Chunk, left: bool, sunit: Bp) -> Option<Vec<usize>> {
        let (start, other, cnext) = if left { (chunk.l.unwrap(), chunk.r, chunk.lnext != 0) } else { (chunk.r.unwrap(), chunk.l, chunk.rnext != 0) };
        let mut pd = start;
        let mut sp = self.points[pd].sp.unwrap();
        loop {
            let usenext = (cnext && pd == start) || (!cnext && pd != start);
            let list = if usenext { &self.points[pd].nextstems } else { &self.points[pd].prevstems };
            if list.iter().any(|&t| t != stem) {
                return Some(list.clone());
            }
            let s = if cnext { self.pt(sp).next } else { self.pt(sp).prev };
            let Some(s) = s else { return None };
            sp = if cnext { self.s_to(s) } else { self.s_from(s) };
            pd = self.ptindex[sp];
            let unit = if cnext { self.points[pd].prevunit } else { self.points[pd].nextunit };
            if !(pd != start && Some(pd) != other && units_parallel(unit, sunit, false)) {
                return None;
            }
        }
    }

    /// `GDFindUnlikelyStems`: stems wider than they are long, stubs where
    /// another hint holds the feature, and diagonals that cannot be
    /// instructed are marked too big.
    fn find_unlikely_stems(&mut self) {
        self.stems_fixup_intersects();
        for i in 0..self.stems.len() {
            let st = &mut self.stems[i];
            // A stem there before the glyph data is never too big.
            if st.positioned {
                continue;
            }
            // Straight edges and wider than tall: unlikely a real stem.
            let width = st.width;
            let ratio = if is_unit_hv(st.unit, true) != 0 { self.emsize / (6.0 * width) } else { -0.25 };
            st.toobig = (st.clen.mul_add(ratio, st.clen) < width) as u8;
        }
        // A lone curved active segment with no conflicts: long enough that
        // stems across a circle are always kept.
        for i in 0..self.stems.len() {
            if self.stems[i].toobig == 0 {
                continue;
            }
            let st = &self.stems[i];
            let width = st.width;
            if is_unit_hv(st.unit, true) != 0 && st.activecnt == 1 && st.active[0].curved != 0 && width / 2.0 > self.err.curve {
                let conflict = (0..self.stems.len()).any(|j| self.stems[j].toobig == 0 && self.stems_would_conflict(i, j));
                if !conflict {
                    let minl = ((width / 2.0).powi(2) - (width / 2.0 - self.err.curve).powi(2)).sqrt();
                    if self.stems[i].clen >= minl {
                        self.stems[i].toobig = 0;
                    }
                }
            }
        }
        // Stubs and feature ends get no hint of their own when another
        // hint holds the middle of the feature.
        for i in 0..self.stems.len() {
            if self.stems[i].positioned {
                continue;
            }
            let chunks = self.stems[i].chunks.clone();
            if chunks.len() == 1 && chunks[0].stub & 3 != 0 {
                let c = chunks[0];
                let (l, r) = (&self.points[c.l.unwrap()], &self.points[c.r.unwrap()]);
                let slunit = if c.lnext != 0 { l.nextunit } else { l.prevunit };
                let srunit = if c.rnext != 0 { r.nextunit } else { r.prevunit };
                // Only for features not exactly HV, judged by the points'
                // units as the stem's may already be HV.
                if is_unit_hv(slunit, true) != 0 && is_unit_hv(srunit, true) != 0 {
                    continue;
                }
                let sunit = if unit_closer_to_hv(srunit, slunit) > 0 { srunit } else { slunit };
                let lstems = self.other_stems_along(i, &c, true, sunit);
                let rstems = self.other_stems_along(i, &c, false, sunit);
                if let (Some(ls), Some(rs)) = (lstems, rstems) {
                    'out: for &a in &ls {
                        for &b in &rs {
                            if a == b && is_unit_hv(self.stems[a].unit, true) != 0 {
                                self.stems[i].toobig = 1;
                                break 'out;
                            }
                        }
                    }
                }
            } else if chunks.len() == 2 && ((chunks[0].stub & 7 != 0 && chunks[1].stub & 6 != 0) || (chunks[0].stub & 6 != 0 && chunks[1].stub & 7 != 0)) {
                // A curve crossed by two bars (the Euro): the middle of the
                // curve has its own stem already.
                if (0..self.stems.len()).any(|j| self.stems[j].toobig == 0 && self.stems_would_conflict(i, j)) {
                    self.stems[i].toobig = 1;
                }
            }
        }
        for i in 0..self.stems.len() {
            let st = &self.stems[i];
            if is_unit_hv(st.unit, true) != 0 {
                continue;
            }
            // A diagonal needs two points on each edge, unless the single
            // points are inflections (useful for METAFONT).
            if st.lpcnt < 2 || st.rpcnt < 2 {
                let (mut lpd, mut rpd) = (None, None);
                for c in &st.chunks {
                    if lpd.is_some() || rpd.is_some() {
                        break;
                    }
                    if c.l.is_some() {
                        lpd = c.l;
                    }
                    if c.r.is_some() {
                        rpd = c.r;
                    }
                }
                let (clen, width) = (st.clen, st.width);
                if lpd.is_none() || rpd.is_none() || !self.is_inflection_point(lpd.unwrap()) || !self.is_inflection_point(rpd.unwrap()) || clen < width {
                    self.stems[i].toobig = 2;
                }
            } else if st.activecnt >= st.chunks.len() {
                self.stems[i].toobig = 2;
            }
        }
        // A predefined stem and a detected one, nearly parallel and sharing
        // points on both sides: one of them goes.
        for i in 0..self.stems.len() {
            if !self.stems[i].positioned || is_unit_hv(self.stems[i].unit, true) != 0 {
                continue;
            }
            for j in 0..self.stems.len() {
                if j == i || self.stems[j].toobig != 0 || !units_parallel(self.stems[i].unit, self.stems[j].unit, false) {
                    continue;
                }
                let (mut ltick, mut rtick) = (false, false);
                for c in &self.stems[i].chunks {
                    if ltick && rtick {
                        break;
                    }
                    if let Some(l) = c.l {
                        if self.is_stem_assigned_to_point(l, i, c.lnext != 0).is_some() && self.is_stem_assigned_to_point(l, j, c.lnext != 0).is_some() {
                            ltick = true;
                        }
                    }
                    if let Some(r) = c.r {
                        if self.is_stem_assigned_to_point(r, i, c.rnext != 0).is_some() && self.is_stem_assigned_to_point(r, j, c.rnext != 0).is_some() {
                            rtick = true;
                        }
                    }
                }
                if ltick && rtick {
                    self.stems[j].toobig = 2;
                }
            }
        }
    }
}

impl GlyphData {
    /// `StemPointOnDiag`.
    fn stem_point_on_diag(&self, stem: usize, pd: usize) -> bool {
        let p = &self.points[pd];
        if self.only_hv || p.colinear {
            return false;
        }
        let is_next = self.is_stem_assigned_to_point(pd, stem, false).is_some();
        let list = if is_next { &p.nextstems } else { &p.prevstems };
        list.iter().any(|&t| {
            let ts = &self.stems[t];
            is_unit_hv(ts.unit, true) == 0 && ts.lpcnt >= 2 && ts.rpcnt >= 2
        })
    }

    /// A point's coordinate across an HV stem, as the C's `int` keeps it.
    fn int_pos(&self, pd: usize, nx: usize) -> i32 {
        co(self.pd_me(pd), nx) as i32
    }

    /// `FindRefPointsExisting`.
    fn find_ref_points_existing(&mut self, stem: usize) {
        let st = self.stems[stem].clone();
        let is_x = st.unit.y.round_ties_even() as i32;
        let nx = (is_x == 0) as usize;
        let lbase = co(st.left, nx) as i32;
        let rbase = co(st.right, nx) as i32;
        for c in &st.chunks {
            for (tick, side, base) in [(c.ltick, c.l, lbase), (c.rtick, c.r, rbase)] {
                if !tick {
                    continue;
                }
                let pd = side.unwrap();
                if self.int_pos(pd, nx) == base {
                    let sp = self.points[pd].sp.unwrap();
                    let mut v = 1;
                    if self.ptindex[sp] < self.realcnt {
                        v += 1;
                    }
                    if self.stem_point_on_diag(stem, pd) {
                        v += 1;
                    }
                    self.points[pd].value += v;
                }
            }
        }
    }

    /// `FindRefPointsNew`: points whose positions repeat along the stem's
    /// edges, and extrema, are valued higher.
    fn find_ref_points_new(&mut self, stem: usize) {
        let st = self.stems[stem].clone();
        let is_x = st.unit.y.round_ties_even() as i32;
        let nx = (is_x == 0) as usize;
        let lpos = co(st.left, nx) as i32;
        let rpos = co(st.right, nx) as i32;
        let (mut lmost, mut rmost): (Option<(usize, usize)>, Option<(usize, usize)>) = (None, None);
        let (mut prevllen, mut prevrlen) = (0.0f64, 0.0f64);
        let chunks = st.chunks.clone();
        for i in 0..chunks.len() {
            let c = chunks[i];
            for left in [true, false] {
                let (tick, side) = if left { (c.ltick, c.l) } else { (c.rtick, c.r) };
                if !tick {
                    continue;
                }
                let pd = side.unwrap();
                let sp = self.points[pd].sp.unwrap();
                let pos = self.int_pos(pd, nx);
                let mut val = 0;
                for cj in chunks.iter().take(i) {
                    let (jtick, jside) = if left { (cj.ltick, cj.l) } else { (cj.rtick, cj.r) };
                    if !jtick {
                        continue;
                    }
                    let tpd = jside.unwrap();
                    let tsp = self.points[tpd].sp.unwrap();
                    if pos == self.int_pos(tpd, nx) {
                        val = self.points[tpd].value;
                        self.points[tpd].value += 1;
                        // A bonus for points that together make a longer
                        // stretch of the edge.
                        if self.s_to(self.pt(sp).next.unwrap()) == tsp || self.s_from(self.pt(sp).prev.unwrap()) == tsp {
                            let len = along_off(self.me(sp), self.me(tsp), st.unit).abs();
                            let prev = if left { &mut prevllen } else { &mut prevrlen };
                            if len > *prev {
                                if left {
                                    lmost = Some((tpd, pd));
                                } else {
                                    rmost = Some((tpd, pd));
                                }
                                *prev = len;
                            }
                        }
                    }
                }
                self.points[pd].value = val + 1;
                let (smin, smax, epos) = if left { (st.lmin, st.lmax, lpos) } else { (st.rmin, st.rmax, rpos) };
                let d = (pos - epos) as f64;
                if val == 0 && (smin - d > -self.err.hv) && (smax - d < self.err.hv) {
                    self.points[pd].value += 1;
                }
            }
        }
        for (a, b) in [lmost, rmost].into_iter().flatten() {
            self.points[a].value += 1;
            self.points[b].value += 1;
        }
        // Extrema get a bonus, more when opposite another extremum, so
        // curved segments get the right points.
        let extr = |p: &PointData| if is_x != 0 { p.x_extr } else { p.y_extr };
        for c in &chunks {
            if c.ltick && extr(&self.points[c.l.unwrap()]) != 0 {
                self.points[c.l.unwrap()].value += 1;
            }
            if c.rtick && extr(&self.points[c.r.unwrap()]) != 0 {
                self.points[c.r.unwrap()].value += 1;
            }
            if c.ltick && c.rtick && extr(&self.points[c.l.unwrap()]) != 0 && extr(&self.points[c.r.unwrap()]) != 0 {
                self.points[c.l.unwrap()].value += 1;
                self.points[c.r.unwrap()].value += 1;
            }
        }
    }

    /// `NormalizeStem`: the stem's edges move to its most typical chunk.
    fn normalize_stem(&mut self, stem: usize) {
        self.sort_chunks(stem);
        if is_unit_hv(self.stems[stem].unit, true) != 0 {
            for c in self.stems[stem].chunks.clone() {
                if c.ltick {
                    self.points[c.l.unwrap()].value = 0;
                }
                if c.rtick {
                    self.points[c.r.unwrap()].value = 0;
                }
            }
            if self.stems[stem].positioned {
                self.find_ref_points_existing(stem);
            } else {
                self.find_ref_points_new(stem);
            }
            let st = self.stems[stem].clone();
            let (mut best, mut val) = (None, 0);
            for (i, c) in st.chunks.iter().enumerate() {
                let lval = c.l.map_or(0, |l| self.points[l].value);
                let rval = c.r.map_or(0, |r| self.points[r].value);
                let lok = c.l.is_some_and(|l| self.points[l].value > 0 && self.get_valid_point_data_index(self.points[l].sp, stem).is_some()) || (st.ghost && st.width == 21.0);
                let rok = c.r.is_some_and(|r| self.points[r].value > 0 && self.get_valid_point_data_index(self.points[r].sp, stem).is_some()) || (st.ghost && st.width == 20.0);
                if lok && rok && lval + rval > val {
                    best = Some(i);
                    val = lval + rval;
                }
            }
            let idx = |v: Option<usize>| v.map_or(-1, |x| x as i32);
            if let Some(b) = best {
                let c = st.chunks[b];
                if !st.ghost || st.width == 20.0 {
                    let lold = st.left;
                    let lbest = self.points[c.l.unwrap()].sp.unwrap();
                    let li = idx(self.get_valid_point_data_index(Some(lbest), stem));
                    let s = &mut self.stems[stem];
                    s.left = self.sp.p[lbest].me;
                    s.leftidx = li;
                    // The edges, width and offsets come from this chunk.
                    let loff = cross_off(s.left, lold, s.unit);
                    s.lmin -= loff;
                    s.lmax -= loff;
                }
                if !st.ghost || st.width == 21.0 {
                    let rold = st.right;
                    let rbest = self.points[c.r.unwrap()].sp.unwrap();
                    let ri = idx(self.get_valid_point_data_index(Some(rbest), stem));
                    let s = &mut self.stems[stem];
                    s.right = self.sp.p[rbest].me;
                    s.rightidx = ri;
                    let roff = cross_off(s.right, rold, s.unit);
                    s.rmin -= roff;
                    s.rmax -= roff;
                }
                if !st.ghost {
                    let s = &mut self.stems[stem];
                    s.width = cross_off(s.right, s.left, s.unit);
                }
            } else {
                for c in &st.chunks {
                    if let Some(l) = c.l.filter(|_| !st.ghost || st.width == 20.0) {
                        self.stems[stem].leftidx = idx(self.get_valid_point_data_index(self.points[l].sp, stem));
                    }
                    if let Some(r) = c.r.filter(|_| !st.ghost || st.width == 21.0) {
                        self.stems[stem].rightidx = idx(self.get_valid_point_data_index(self.points[r].sp, stem));
                    }
                }
            }
        } else {
            // A pair of points with really parallel sides is the base; a
            // feature end may have passed looser tests.
            let st = self.stems[stem].clone();
            let mut found = false;
            for c in &st.chunks {
                let (Some(l), Some(r)) = (c.l, c.r) else { continue };
                let (lp, rp) = (&self.points[l], &self.points[r]);
                let lu = if c.lnext != 0 { lp.nextunit } else { lp.prevunit };
                let ru = if c.rnext != 0 { rp.nextunit } else { rp.prevunit };
                if units_parallel(lu, ru, true) {
                    let (lm, rm) = (self.pd_me(l), self.pd_me(r));
                    let loff = along_off(lm, st.left, st.l_to_r);
                    let roff = along_off(rm, st.right, st.l_to_r);
                    self.stems[stem].left = lm;
                    self.stems[stem].right = rm;
                    let unit = self.stems[stem].unit;
                    self.recalc_stem_offsets(stem, unit, loff != 0.0, roff != 0.0);
                    found = true;
                    break;
                }
            }
            // Otherwise the first point on each edge.
            if !found {
                let (mut lset, mut rset) = (false, false);
                let (mut loff, mut roff) = (0.0f64, 0.0f64);
                for c in &st.chunks {
                    if !lset {
                        if let Some(l) = c.l {
                            let lm = self.pd_me(l);
                            loff = along_off(lm, self.stems[stem].left, st.l_to_r);
                            self.stems[stem].left = lm;
                            lset = true;
                        }
                    }
                    if !rset {
                        if let Some(r) = c.r {
                            let rm = self.pd_me(r);
                            roff = along_off(rm, self.stems[stem].right, st.l_to_r);
                            self.stems[stem].right = rm;
                            rset = true;
                        }
                    }
                    if lset && rset {
                        let unit = self.stems[stem].unit;
                        self.recalc_stem_offsets(stem, unit, loff != 0.0, roff != 0.0);
                        break;
                    }
                }
            }
        }
    }
}

// ------------------------------------------------- bbox and ghost hints

impl GlyphData {
    /// `AssignPointsToBBoxHint`.
    fn assign_points_to_bbox_hint(&mut self, bounds: DBounds, stem: Option<usize>, is_v: bool) {
        let dir = Bp::new((!is_v) as i32 as f64, is_v as i32 as f64);
        let (mut lpoints, mut rpoints) = (Vec::new(), Vec::new());
        for i in 0..self.pcnt {
            let Some(sp) = self.points[i].sp else { continue };
            let min = if is_v { bounds.minx } else { bounds.miny };
            let max = if is_v { bounds.maxx } else { bounds.maxy };
            let b = self.points[i].base;
            let test = if is_v { b.x } else { b.y };
            if test >= min && test < min + self.err.hv && (self.is_correct_side(i, true, is_v, dir) || self.is_correct_side(i, false, is_v, dir)) {
                lpoints.push(sp);
            } else if test > max - self.err.hv && test <= max && (self.is_correct_side(i, true, !is_v, dir) || self.is_correct_side(i, false, !is_v, dir)) {
                rpoints.push(sp);
            }
        }
        if lpoints.is_empty() || rpoints.is_empty() {
            return;
        }
        let stem = match stem {
            Some(s) => s,
            None => {
                let s = self.new_stem(dir, self.me(lpoints[0]), self.me(rpoints[0]));
                self.stems[s].bbox = true;
                self.stems[s].len = self.stems[s].width;
                self.stems[s].leftidx = self.get_valid_point_data_index(Some(lpoints[0]), s).map_or(-1, |v| v as i32);
                self.stems[s].rightidx = self.get_valid_point_data_index(Some(rpoints[0]), s).map_or(-1, |v| v as i32);
                s
            }
        };
        for &lp in &lpoints {
            let mut closest = 0usize;
            let mut prevdist = 1e4;
            for (j, &rp) in rpoints.iter().enumerate() {
                let left = if is_v { self.me(lp).y } else { self.me(lp).x };
                let right = if is_v { self.me(rp).y } else { self.me(rp).x };
                let dist = (left - right).abs();
                if dist < prevdist {
                    closest = j;
                    prevdist = dist;
                }
            }
            let (pd1, pd2) = (self.ptindex[lp], self.ptindex[rpoints[closest]]);
            self.add_to_stem(stem, Some(pd1), Some(pd2), 0, 1, 4);
        }
        self.sort_chunks(stem);
    }

    /// `CheckForBoundingBoxHints`: glyphs without hints in a direction get
    /// one at their bounding box, as Adobe's fonts have.
    fn check_for_bounding_box_hints(&mut self) {
        let bounds = self.bounds;
        let (mut hcnt, mut vcnt) = (0, 0);
        let (mut hstem, mut vstem) = (None, None);
        for i in 0..self.stems.len() {
            let st = &self.stems[i];
            let hv = is_unit_hv(st.unit, true);
            if hv == 0 {
                continue;
            }
            if st.toobig != 0 {
                if st.left.x == bounds.minx && st.right.x == bounds.maxx {
                    vstem = Some(i);
                } else if st.right.y == bounds.miny && st.left.y == bounds.maxy {
                    hstem = Some(i);
                }
                continue;
            }
            if hv == 1 {
                if st.bbox {
                    hstem = Some(i);
                } else {
                    hcnt += 1;
                }
            } else if hv == 2 {
                if st.bbox {
                    vstem = Some(i);
                } else {
                    vcnt += 1;
                }
            }
        }
        let positioned = |s: Option<usize>, gd: &GlyphData| s.is_some_and(|s| gd.stems[s].positioned);
        if hcnt != 0 && vcnt != 0 && !positioned(hstem, self) && !positioned(vstem, self) {
            return;
        }
        let ch = bounds.maxy - bounds.miny;
        let cw = bounds.maxx - bounds.minx;
        // `gd->emsize` is an int: `emsize/3` divides as integers.
        let third = (self.emsize as i32 / 3) as f64;
        if ch > 0.0 && (positioned(hstem, self) || (hcnt == 0 && ch < third)) {
            if let Some(h) = hstem.filter(|&h| self.stems[h].toobig != 0) {
                self.stems[h].toobig = 0;
            }
            self.assign_points_to_bbox_hint(bounds, hstem, false);
            if let Some(h) = hstem {
                self.normalize_stem(h);
            }
        }
        if cw > 0.0 && (positioned(vstem, self) || (vcnt == 0 && cw < third)) {
            if let Some(v) = vstem.filter(|&v| self.stems[v].toobig != 0) {
                self.stems[v].toobig = 0;
            }
            self.assign_points_to_bbox_hint(bounds, vstem, true);
            if let Some(v) = vstem {
                self.normalize_stem(v);
            }
        }
    }

    /// `FindOrMakeGhostStem`.
    fn find_or_make_ghost_stem(&mut self, sp: Pid, blue: i32, width: f64) -> usize {
        let y = self.me(sp).y;
        let e = self.err.hv;
        let mut stem = None;
        for i in 0..self.stems.len() {
            let t = &self.stems[i];
            if t.blue == blue && t.ghost && t.width == width {
                stem = Some(i);
                break;
            } else if t.blue == blue && !t.ghost && t.toobig == 0 {
                // A real stem on the zone takes the point only if it has
                // points on both edges (so a rejected stem gets none).
                let min = if width == 20.0 { t.left.y - t.lmin - 2.0 * e } else { t.right.y - t.rmin - 2.0 * e };
                let max = if width == 20.0 { t.left.y - t.lmax + 2.0 * e } else { t.right.y - t.rmax + 2.0 * e };
                if y <= min || y >= max {
                    continue;
                }
                let (mut hasl, mut hasr) = (false, false);
                for c in &t.chunks {
                    if hasl && hasr {
                        break;
                    }
                    if c.l.is_some() && !c.lpotential {
                        hasl = true;
                    }
                    if c.r.is_some() && !c.rpotential {
                        hasr = true;
                    }
                }
                if hasl && hasr {
                    stem = Some(i);
                    break;
                }
            }
        }
        if let Some(s) = stem {
            return s;
        }
        let x = self.me(sp).x;
        let left = Bp::new(x, if width == 21.0 { y + 21.0 } else { y });
        let right = Bp::new(x, if width == 21.0 { y } else { y - 20.0 });
        let s = self.new_stem(Bp::new(1.0, 0.0), left, right);
        let st = &mut self.stems[s];
        st.ghost = true;
        st.width = width;
        st.blue = blue;
        s
    }

    /// `AddGhostSegment`.
    fn add_ghost_segment(&self, pd: usize, base: f64, space: &mut Vec<Segment>) {
        let sp = self.points[pd].sp.unwrap();
        let p = self.pt(sp);
        let pos = p.me.y;
        let (mut nsp, mut psp) = (sp, sp);
        // Points further along the same line.
        if let Some(n) = p.next {
            if self.me(self.s_to(n)).y == pos {
                nsp = self.s_to(n);
            }
        }
        if let Some(pr) = p.prev {
            if self.me(self.s_from(pr)).y == pos {
                psp = self.s_from(pr);
            }
        }
        let me = p.me;
        let pp = self.pt(psp);
        let s = if psp != sp {
            pp.me.x
        } else if pp.noprevcp {
            let p2 = self.me(self.s_from(pp.prev.unwrap()));
            if p2.y != pp.me.y {
                let s = ((pp.me.x - p2.x) / (pp.me.y - p2.y) * 20.0).abs();
                if p2.x < pp.me.x {
                    if pp.me.x - p2.x < s { p2.x } else { pp.me.x - s }
                } else if p2.x - pp.me.x < s {
                    p2.x
                } else {
                    pp.me.x + s
                }
            } else {
                pp.me.x
            }
        } else {
            (me.x + pp.prevcp.x) / 2.0
        };
        let np = self.pt(nsp);
        let e = if nsp != sp {
            np.me.x
        } else if np.nonextcp {
            let n2 = self.me(self.s_to(np.next.unwrap()));
            if n2.y != np.me.y {
                let e = ((np.me.x - n2.x) / (np.me.y - n2.y) * 20.0).abs();
                if n2.x < np.me.x {
                    if np.me.x - n2.x < e { n2.x } else { np.me.x - e }
                } else if n2.x - np.me.x < e {
                    n2.x
                } else {
                    np.me.x + e
                }
            } else {
                np.me.x
            }
        } else {
            (me.x + np.nextcp.x) / 2.0
        };
        let (mut s, mut e) = (s, e);
        let (mut spos, mut epos) = (pp.me.x, np.me.x);
        if s > e {
            std::mem::swap(&mut s, &mut e);
            std::mem::swap(&mut spos, &mut epos);
        }
        space.push(Segment { start: s - base, end: e - base, sbase: spos - base, ebase: epos - base, curved: 0, scurved: 0, ecurved: 0 });
    }

    /// `FigureGhostActive`.
    fn figure_ghost_active(&mut self, stem: usize) {
        if !self.stems[stem].ghost {
            return;
        }
        let mut space = Vec::new();
        let left = self.stems[stem].left.x;
        for c in self.stems[stem].chunks.clone() {
            let valid = if c.l.is_some() { c.l } else { c.r };
            self.add_ghost_segment(valid.unwrap(), left, &mut space);
        }
        super::splineoverlap::c_qsort(&mut space, segment_cmp);
        let n = space.len();
        let acnt = merge_segments(&mut space, n);
        // The C merges in the shared scratch array.
        let mut act = std::mem::take(&mut self.activespace);
        if act.len() < n {
            act.resize(n, Segment::default());
        }
        act[..n].copy_from_slice(&space);
        self.activespace = act;
        self.stems[stem].activecnt = acnt;
        if acnt != 0 {
            self.stems[stem].active = space[..acnt].to_vec();
        }
        let mut l = 0.0;
        for a in self.stems[stem].active.iter().take(acnt) {
            l += a.end - a.start;
        }
        self.stems[stem].clen = l;
        self.stems[stem].len = l;
    }

    /// `CheckForGhostHints`: stems from a bottom zone to a top zone go;
    /// edges in zones with no horizontal hint get ghost hints (-20 at the
    /// top, -21 at the bottom).
    fn check_for_ghost_hints(&mut self) {
        let bd = self.bd;
        let fuzz = self.fuzz as f64;
        for i in 0..self.stems.len() {
            let st = &self.stems[i];
            if is_unit_hv(st.unit, true) != 1 {
                continue;
            }
            let (mut leftfound, mut rightfound) = (-1i32, -1i32);
            for j in 0..bd.bluecnt {
                if st.left.y >= bd.blues[j][0] - fuzz && st.left.y <= bd.blues[j][1] + fuzz {
                    leftfound = j as i32;
                } else if st.right.y >= bd.blues[j][0] - fuzz && st.right.y <= bd.blues[j][1] + fuzz {
                    rightfound = j as i32;
                }
            }
            let (ly, ry) = (st.left.y, st.right.y);
            // 2: ignored for TrueType instructions too.
            if leftfound != -1 && rightfound != -1 && (ly > 0.0 && ry <= 0.0) {
                self.stems[i].toobig = 2;
            } else if leftfound != -1 && (rightfound == -1 || ly > 0.0) {
                self.stems[i].blue = leftfound;
            } else if rightfound != -1 && (leftfound == -1 || ry <= 0.0) {
                self.stems[i].blue = rightfound;
            }
        }
        // Edges in the zones without a horizontal hint; the winding tells
        // top from bottom.
        for i in 0..self.pcnt {
            let Some(sp) = self.points[i].sp else { continue };
            let p = &self.points[i];
            let hhint = |s: &usize| self.stems[*s].toobig == 0 && is_unit_hv(self.stems[*s].unit, true) == 1;
            if p.prevstems.iter().any(hhint) || p.nextstems.iter().any(hhint) {
                continue;
            }
            let base = self.me(sp).y;
            for j in 0..bd.bluecnt {
                if base >= bd.blues[j][0] - fuzz && base <= bd.blues[j][1] + fuzz {
                    let peak = self.is_spline_peak(i, false, false, 7);
                    if peak > 0 {
                        let stem = self.find_or_make_ghost_stem(sp, j as i32, 20.0);
                        self.add_to_stem(stem, Some(i), None, 2, 0, 0);
                    } else if peak < 0 {
                        let stem = self.find_or_make_ghost_stem(sp, j as i32, 21.0);
                        self.add_to_stem(stem, None, Some(i), 2, 0, 0);
                    }
                }
            }
        }
        for i in 0..self.stems.len() {
            if !self.stems[i].ghost {
                continue;
            }
            self.normalize_stem(i);
            self.figure_ghost_active(i);
        }
    }
}

// ------------------------------------------------------------ building

impl GlyphData {
    /// `GDBundleStems` without dependencies (`needs_deps` false): the
    /// stems PostScript may use, sorted into horizontal, vertical and
    /// italic bundles.
    fn bundle_stems(&mut self, maxtoobig: u8, needs_deps: bool) {
        // HV stems with only potential points on an edge are not for
        // PostScript hints.
        for i in 0..self.stems.len() {
            let st = &self.stems[i];
            if is_unit_hv(st.unit, true) != 0 && st.toobig == 0 && !st.ghost && !st.positioned {
                let (mut hasl, mut hasr) = (false, false);
                for c in &st.chunks {
                    if hasl && hasr {
                        break;
                    }
                    if c.l.is_some() && !c.lpotential {
                        hasl = true;
                    }
                    if c.r.is_some() && !c.rpotential {
                        hasr = true;
                    }
                }
                if !hasl || !hasr {
                    self.stems[i].toobig = 1;
                }
            }
        }
        // HV stems whose both edges narrower HV stems hold.
        for i in 0..self.stems.len() {
            let hv = is_unit_hv(self.stems[i].unit, true);
            if hv == 0 {
                continue;
            }
            let (mut hasl, mut hasr) = (false, false);
            for j in 0..self.stems[i].chunks.len() {
                let c = self.stems[i].chunks[j];
                let st = &self.stems[i];
                let holds = |pd: usize, next: bool| {
                    let p = &self.points[pd];
                    let list = if next { &p.nextstems } else { &p.prevstems };
                    list.iter().any(|&t| {
                        let ts = &self.stems[t];
                        t != i && ts.toobig == 0 && ts.positioned >= st.positioned && ts.width < st.width && hv == is_unit_hv(ts.unit, true)
                    })
                };
                if let Some(l) = c.l {
                    if holds(l, c.lnext != 0) {
                        hasl = true;
                    }
                }
                if let Some(r) = c.r {
                    if holds(r, c.rnext != 0) {
                        hasr = true;
                    }
                }
                if hasl && hasr {
                    self.stems[i].toobig = 2;
                    break;
                }
            }
        }
        let mut h = StemBundle { unit: Bp::new(1.0, 0.0), l_to_r: Bp::new(0.0, -1.0), ..Default::default() };
        let mut v = StemBundle { unit: Bp::new(0.0, 1.0), l_to_r: Bp::new(1.0, 0.0), ..Default::default() };
        let italic = self.has_slant && !self.only_hv;
        let mut ib = italic.then(|| StemBundle { unit: self.slant_unit, l_to_r: Bp::new(-self.slant_unit.y, self.slant_unit.x), ..Default::default() });
        let bounds = self.bounds;
        for i in 0..self.stems.len() {
            if self.stems[i].toobig > maxtoobig {
                continue;
            }
            let hv = is_unit_hv(self.stems[i].unit, true);
            if hv == 1 {
                h.stemlist.push(i);
                self.stems[i].bundle = Some(Bundle::H);
            } else if hv == 2 {
                v.stemlist.push(i);
                self.stems[i].bundle = Some(Bundle::V);
            } else if italic && real_near(self.stems[i].unit.x, self.slant_unit.x) && real_near(self.stems[i].unit.y, self.slant_unit.y) {
                // Base points moved to the baseline, to order and place
                // stems against each other.
                let st = &mut self.stems[i];
                st.left.x -= ((st.left.y - bounds.miny) * st.unit.x) / st.unit.y;
                st.right.x -= ((st.right.y - bounds.miny) * st.unit.x) / st.unit.y;
                let dmove = (st.left.y - bounds.miny) / st.unit.y;
                st.left.y = bounds.miny;
                st.right.y = bounds.miny;
                let n = st.activecnt;
                for a in st.active.iter_mut().take(n) {
                    a.start += dmove;
                    a.end += dmove;
                }
                ib.as_mut().unwrap().stemlist.push(i);
                st.bundle = Some(Bundle::I);
                st.italic = true;
            }
        }
        self.sort_stems(&mut h.stemlist);
        self.sort_stems(&mut v.stemlist);
        if let Some(b) = ib.as_mut() {
            let mut l = std::mem::take(&mut b.stemlist);
            self.sort_stems(&mut l);
            b.stemlist = l;
        }
        self.hbundle = Some(h);
        self.vbundle = Some(v);
        self.ibundle = ib;
        if !needs_deps {
            return;
        }
        for b in [Bundle::H, Bundle::V] {
            let list = if b == Bundle::H { self.hbundle.as_ref() } else { self.vbundle.as_ref() }.unwrap().stemlist.clone();
            list.iter().for_each(|&st| self.look_for_master_hv_stem(st));
            list.iter().for_each(|&st| self.clear_unneeded_deps(st));
        }
    }
}

// ------------------------------------ what only the autoinstructor needs

impl GlyphData {
    fn bundle_list(&self, b: Option<Bundle>) -> Vec<usize> {
        match b {
            Some(Bundle::H) => self.hbundle.as_ref().map(|b| b.stemlist.clone()),
            Some(Bundle::V) => self.vbundle.as_ref().map(|b| b.stemlist.clone()),
            Some(Bundle::I) => self.ibundle.as_ref().map(|b| b.stemlist.clone()),
            None => None,
        }
        .unwrap_or_default()
    }

    /// `MarkDStemCorner`: a ghost-like HV stem for a diagonal stem's
    /// corner point that has none.
    fn mark_dstem_corner(&mut self, pd: usize) {
        let x_dir = self.points[pd].x_corner;
        let has_stem = {
            let p = &self.points[pd];
            p.prevstems.iter().chain(p.nextstems.iter()).any(|&st| {
                let s = &self.stems[st];
                let hv = is_unit_hv(s.unit, true);
                s.toobig == 0 && ((x_dir != 0 && hv == 1) || (x_dir == 0 && hv == 2))
            })
        };
        if has_stem {
            return;
        }
        let peak = self.is_spline_peak(pd, x_dir != 0, x_dir != 0, 2);
        let unit = Bp::new((x_dir == 0) as i32 as f64, x_dir as f64);
        let me = self.me(self.points[pd].sp.unwrap());
        // The C leaves both edges unset when the point is no peak.
        let (mut left, mut right) = (Bp::default(), Bp::default());
        if peak > 0 {
            left = Bp::new(if x_dir != 0 { me.x + 21.0 } else { me.x }, me.y);
            right = Bp::new(me.x, if x_dir != 0 { me.y } else { me.y - 20.0 });
        } else if peak < 0 {
            left = Bp::new(me.x, if x_dir != 0 { me.y } else { me.y + 21.0 });
            right = Bp::new(if x_dir != 0 { me.x - 20.0 } else { me.x }, me.y);
        }
        let is_l = self.is_correct_side(pd, true, true, unit);
        let found = (0..self.stems.len()).find(|&i| self.stems[i].toobig == 0 && units_parallel(unit, self.stems[i].unit, true) && self.on_stem(i, me, is_l));
        let stem = found.unwrap_or_else(|| {
            let st = self.new_stem(unit, left, right);
            self.stems[st].ghost = true;
            st
        });
        self.add_to_stem(stem, Some(pd), None, 2, 0, 0);
    }

    /// `MarkDStemCorners`.
    fn mark_dstem_corners(&mut self) {
        let e = self.err.hv;
        for i in 0..self.stems.len() {
            if self.stems[i].toobig != 0 || is_unit_hv(self.stems[i].unit, true) != 0 || self.stems[i].chunks.is_empty() {
                continue;
            }
            let n = self.stems[i].chunks.len();
            for c in [self.stems[i].chunks[0], self.stems[i].chunks[n - 1]] {
                let (Some(l), Some(r)) = (c.l, c.r) else { continue };
                let (pl, pr) = (&self.points[l], &self.points[r]);
                if (pl.base.x - pr.base.x).abs() > e && (pl.base.y - pr.base.y).abs() > e && ((pl.x_corner == 1 && pr.y_corner == 1) || (pl.y_corner == 1 && pr.x_corner == 1)) {
                    self.mark_dstem_corner(l);
                    self.mark_dstem_corner(r);
                }
            }
        }
    }

    /// `ValidConflictingStem`.
    fn valid_conflicting_stem(&self, s1: usize, s2: usize) -> bool {
        let (a, b) = (&self.stems[s1], &self.stems[s2]);
        let x_dir = a.unit.y.abs() > a.unit.x.abs();
        let (ix, nx) = (x_dir as usize, (!x_dir) as usize);
        let at = |p: Bp, u: Bp| co(p, nx) - (co(p, ix) * co(u, nx)) / co(u, ix);
        let (mut st1, mut e1) = (at(a.left, a.unit), at(a.right, a.unit));
        let (mut st2, mut e2) = (at(b.left, b.unit), at(b.right, b.unit));
        if st1 > e1 {
            std::mem::swap(&mut st1, &mut e1);
        }
        if st2 > e2 {
            std::mem::swap(&mut st2, &mut e2);
        }
        if st2 >= e1 || st1 >= e2 {
            return false;
        }
        if (a.lpcnt > 0 || a.rpcnt > 0) && b.lpcnt == 0 && b.rpcnt == 0 && !b.ghost {
            return false;
        }
        if a.bbox && !b.bbox {
            return false;
        }
        if a.blue >= 0 && b.blue < 0 {
            return false;
        }
        if a.blue >= 0 && b.blue >= 0 && a.blue != b.blue {
            return false;
        }
        !(a.ghost && !b.ghost)
    }

    /// `HasDependentStem`.
    fn has_dependent_stem(&self, master: usize, slave: usize) -> bool {
        self.stems[slave].master.is_some() && self.stems[master].dependent.iter().any(|d| d.stem == slave || self.has_dependent_stem(d.stem, slave))
    }

    /// `PreferEndDep`.
    fn prefer_end_dep(&self, stem: usize, smaster: usize, emaster: usize, s_type: u8, e_type: u8) -> bool {
        let st = &self.stems[stem];
        let hv = is_unit_hv(st.unit, true);
        if hv == 0 {
            return false;
        }
        if (s_type == b'a' && e_type != b'a') || (s_type == b'm' && e_type == b'i') {
            return false;
        } else if (e_type == b'a' && s_type != b'a') || (e_type == b'm' && s_type == b'i') {
            return true;
        }
        let (sm, em) = (&self.stems[smaster], &self.stems[emaster]);
        if s_type == b'm' && s_type == e_type {
            let sdist = if hv == 1 { (sm.right.y - st.right.y).abs() } else { (sm.left.x - st.left.x).abs() };
            let edist = if hv == 1 { (em.left.y - st.left.y).abs() } else { (em.right.x - st.right.x).abs() };
            edist < sdist
        } else {
            em.clen > sm.clen
        }
    }

    /// The edge positions and their allowed ranges LookForMasterHVStem
    /// compares: start, end, smin, smax, emin, emax.
    fn hv_edge_ranges(&self, stem: usize, is_x: bool) -> [f64; 6] {
        let st = &self.stems[stem];
        let e2 = 2.0 * self.err.hv;
        if is_x {
            let (start, end) = (st.right.y, st.left.y);
            [start, end, start - st.rmin - e2, start - st.rmax + e2, end - st.lmin - e2, end - st.lmax + e2]
        } else {
            let (start, end) = (st.left.x, st.right.x);
            [start, end, start + st.lmax - e2, start + st.lmin + e2, end + st.rmax - e2, end + st.rmin + e2]
        }
    }

    /// `LookForMasterHVStem`: the stem this one should be positioned
    /// from, and how ('a' aligned edges, 'm' linked, 'i' interpolated).
    fn look_for_master_hv_stem(&mut self, stem: usize) {
        let bundle = self.stems[stem].bundle;
        let is_x = bundle == Some(Bundle::H);
        let [start, end, smin, smax, emin, emax] = self.hv_edge_ranges(stem, is_x);
        let (mut smaster, mut emaster): (Option<usize>, Option<usize>) = (None, None);
        let (mut stype, mut etype) = (0u8, 0u8);
        let list = self.bundle_list(bundle);
        let blue = self.stems[stem].blue;
        let bd_blue = |b: i32| self.bd.blues[b as usize][0];
        for &tstem in &list {
            let [tstart, tend, tsmin, tsmax, temin, temax] = self.hv_edge_ranges(tstem, is_x);
            if stem == tstem || tend < start || tstart > end || !self.valid_conflicting_stem(stem, tstem) || self.has_dependent_stem(stem, tstem) {
                continue;
            }
            let (st, ts) = (&self.stems[stem], &self.stems[tstem]);
            if st.clen > ts.clen && self.valid_conflicting_stem(tstem, stem) {
                continue;
            }
            let (ts_ghost, ts_width, ts_clen, ts_blue) = (ts.ghost, ts.width, ts.clen, ts.blue);
            let st_width = st.width;
            self.stems[stem].confl_cnt += 1;
            let allow_s = (!ts_ghost || ts_width == 21.0) && (blue == -1 || blue != ts_blue || bd_blue(blue) < 0.0);
            let allow_e = (!ts_ghost || ts_width == 20.0) && (blue == -1 || blue != ts_blue || bd_blue(blue) > 0.0);
            let clen = |m: Option<usize>| m.map_or(0.0, |m| self.stems[m].clen);
            if allow_s && tstart > smin && tstart < smax && start > tsmin && start < tsmax && (blue == -1 || real_near(tstart, start)) {
                if smaster.is_none() || stype != b'a' || clen(smaster) < ts_clen {
                    smaster = Some(tstem);
                    stype = b'a';
                }
            } else if allow_e && tend > emin && tend < emax && end > temin && end < temax && (blue == -1 || real_near(tend, end)) {
                if emaster.is_none() || etype != b'a' || clen(emaster) < ts_clen {
                    emaster = Some(tstem);
                    etype = b'a';
                }
            } else if tstart > start && tend < end {
                if allow_s && (smaster.is_none() || stype == b'i' || (stype == b'm' && clen(smaster) < ts_clen)) {
                    smaster = Some(tstem);
                    stype = b'm';
                }
                if allow_e && (emaster.is_none() || etype == b'i' || (etype == b'm' && clen(emaster) < ts_clen)) {
                    emaster = Some(tstem);
                    etype = b'm';
                }
            } else if tstart < start && tend > end {
                let link_to_s = allow_s && (start - tstart < tend - end);
                if link_to_s && (smaster.is_none() || (stype == b'i' && clen(smaster) < ts_clen)) {
                    smaster = Some(tstem);
                    stype = b'i';
                } else if !link_to_s && (emaster.is_none() || (etype == b'i' && clen(emaster) < ts_clen)) {
                    emaster = Some(tstem);
                    etype = b'i';
                }
            } else if (tstart < start && start < tend && tend < end) || (start < tstart && tstart < end && end < tend) {
                let ssdist = (start - tstart).abs();
                let sedist = (start - tend).abs();
                let esdist = (end - tstart).abs();
                let eedist = (end - tend).abs();
                if allow_s
                    && (!allow_e || (st_width < ts_width / 3.0 && ssdist < eedist) || (ssdist <= eedist && ssdist <= sedist && ssdist <= esdist))
                    && (smaster.is_none() || (stype == b'i' || (stype == b'm' && clen(smaster) < ts_clen)))
                {
                    smaster = Some(tstem);
                    stype = b'm';
                } else if allow_e
                    && (!allow_s || (st_width < ts_width / 3.0 && eedist < ssdist) || (eedist <= ssdist && eedist <= sedist && eedist <= esdist))
                    && (emaster.is_none() || (etype == b'i' || (etype == b'm' && clen(emaster) < ts_clen)))
                {
                    emaster = Some(tstem);
                    etype = b'm';
                } else if allow_s && allow_e && (smaster.is_none() || (stype == b'i' && clen(smaster) < ts_clen)) && sedist <= esdist && sedist <= ssdist && sedist <= eedist {
                    smaster = Some(tstem);
                    stype = b'i';
                } else if allow_s && allow_e && (emaster.is_none() || (etype == b'i' && clen(emaster) < ts_clen)) && esdist <= sedist && esdist <= ssdist && esdist <= eedist {
                    emaster = Some(tstem);
                    etype = b'i';
                }
            }
        }
        if let (Some(sm), Some(em)) = (smaster, emaster) {
            if self.prefer_end_dep(stem, sm, em, stype, etype) {
                smaster = None;
            } else {
                emaster = None;
            }
        }
        if let Some(m) = smaster {
            self.stems[stem].master = Some(m);
            self.stems[m].dependent.push(DependentStem { stem, dep_type: stype, lbase: !is_x });
        } else if let Some(m) = emaster {
            self.stems[stem].master = Some(m);
            self.stems[m].dependent.push(DependentStem { stem, dep_type: etype, lbase: is_x });
        }
    }

    /// `ClearUnneededDeps`.
    fn clear_unneeded_deps(&mut self, stem: usize) {
        let Some(master) = self.stems[stem].master else { return };
        if self.stems[stem].confl_cnt == 1 && self.stems[master].master.is_some() {
            self.stems[stem].master = None;
            if let Some(k) = self.stems[master].dependent.iter().position(|d| d.stem == stem) {
                self.stems[master].dependent.remove(k);
            }
        }
    }

    /// `AddSerifOrBall`.
    fn add_serif_or_ball(&mut self, master: usize, slave: usize, lbase: bool, is_ball: bool) {
        let (m, sl) = (&self.stems[master], &self.stems[slave]);
        let e2 = 2.0 * self.err.hv;
        let (width, min, max) = if lbase {
            let w = (sl.right.x - m.left.x).mul_add(m.unit.y, -((sl.right.y - m.left.y) * m.unit.x)).abs();
            (w, w + sl.rmax - e2, w + sl.rmin + e2)
        } else {
            let w = (m.right.x - sl.left.x).mul_add(m.unit.y, -((m.right.y - sl.left.y) * m.unit.x)).abs();
            (w, w - sl.lmin - e2, w - sl.lmax + e2)
        };
        let serifs = self.stems[master].serifs.clone();
        for ts in &serifs {
            if ts.stem == slave && ts.lbase == lbase {
                return;
            } else if ts.width > min && ts.width < max && ts.lbase == lbase {
                for j in 0..self.stems[slave].chunks.len() {
                    let c = self.stems[slave].chunks[j];
                    let (spd, next) = if lbase { (c.r, c.rnext) } else { (c.l, c.lnext) };
                    if let Some(spd) = spd {
                        if self.is_stem_assigned_to_point(spd, ts.stem, next != 0).is_none() {
                            self.add_to_stem(ts.stem, Some(spd), None, next as i32, 0, 0);
                        }
                    }
                }
                return;
            }
        }
        self.stems[master].serifs.push(DependentSerif { stem: slave, width, lbase, is_ball });
        // The dependent stem belongs to the bundle without being listed.
        self.stems[slave].bundle = self.stems[master].bundle;
    }

    /// `IsBall`.
    fn is_ball(&self, pd: Option<usize>, master: usize, lbase: bool) -> bool {
        let Some(pd) = pd else { return false };
        let p = &self.points[pd];
        if p.x_extr != 1 && p.y_extr != 1 {
            return false;
        }
        let m = &self.stems[master];
        let is_x = is_unit_hv(m.unit, true) == 1;
        let (lbp, rbp) = if lbase { (m.left, p.base) } else { (p.base, m.right) };
        let min = if is_x { rbp.y } else { lbp.x };
        let max = if is_x { lbp.y } else { rbp.x };
        let sp = p.sp.unwrap();
        let mut ends = [None, None];
        for (k, forward) in [true, false].into_iter().enumerate() {
            let mut peak_passed = false;
            let start = if forward { self.pt(sp).next } else { self.pt(sp).prev };
            let mut test = start;
            let mut dir = if forward { p.nextunit } else { p.prevunit };
            while let Some(t) = test {
                let tp = if forward { self.s_to(t) } else { self.s_from(t) };
                let tpd = self.ptindex[tp];
                if self.is_stem_assigned_to_point(tpd, master, forward).is_some() {
                    ends[k] = Some(tpd);
                    break;
                }
                let q = &self.points[tpd];
                let coord = if is_x { q.base.y } else { q.base.x };
                let u = if forward { q.nextunit } else { q.prevunit };
                let mut dot = u.x.mul_add(dir.x, u.y * dir.y);
                if dot == 0.0 && !peak_passed {
                    dir = u;
                    dot = 1.0;
                    peak_passed = true;
                }
                test = if forward { self.pt(tp).next } else { self.pt(tp).prev };
                if !(test.is_some() && test != start && dot > 0.0 && coord >= min && coord <= max) {
                    break;
                }
            }
        }
        let (Some(nbase), Some(pbase)) = (ends[0], ends[1]) else { return false };
        m.chunks.iter().any(|c| (c.l == Some(nbase) && c.r == Some(pbase)) || (c.l == Some(pbase) && c.r == Some(nbase)))
    }

    /// `GetSerifData`: the stem a serif or ball terminal hangs from.
    fn get_serif_data(&mut self, stem: usize) {
        let st = self.stems[stem].clone();
        let is_x = is_unit_hv(st.unit, true) == 1;
        let list = self.bundle_list(Some(if is_x { Bundle::H } else { Bundle::V }));
        let start = if is_x { st.right.y } else { st.left.x };
        let end = if is_x { st.left.y } else { st.right.x };
        let (mut allow_s, mut allow_e) = (true, true);
        let (mut s_ball, mut e_ball) = (false, false);
        let (mut smaster, mut emaster): (Option<usize>, Option<usize>) = (None, None);
        let (mut smend, mut emstart) = (0.0, 0.0);
        for i in 0..st.chunks.len() {
            if !(allow_s || allow_e) {
                break;
            }
            let c = self.stems[stem].chunks[i];
            let (spd, snext) = if is_x { (c.r, c.rnext) } else { (c.l, c.lnext) };
            let (epd, enext) = if is_x { (c.l, c.lnext) } else { (c.r, c.rnext) };
            if let Some(s) = spd.filter(|_| allow_e) {
                let tl = if snext != 0 { self.points[s].nextstems.clone() } else { self.points[s].prevstems.clone() };
                for t in tl {
                    let ts = &self.stems[t];
                    if real_near(ts.unit.x, st.unit.x) && real_near(ts.unit.y, st.unit.y) && ts.toobig == 0 {
                        e_ball = self.is_ball(epd, t, !is_x);
                        self.stems[stem].chunks[i].is_ball = e_ball;
                        if e_ball {
                            self.stems[stem].chunks[i].ball_m = Some(t);
                            emaster = Some(t);
                            emstart = if is_x { self.stems[t].right.y } else { self.stems[t].left.x };
                        }
                        allow_s = false;
                    }
                }
            }
            if let Some(e) = epd.filter(|_| allow_s) {
                let tl = if enext != 0 { self.points[e].nextstems.clone() } else { self.points[e].prevstems.clone() };
                for t in tl {
                    let ts = &self.stems[t];
                    if ts.unit.x == st.unit.x && ts.unit.y == st.unit.y && ts.toobig == 0 {
                        s_ball = self.is_ball(spd, t, is_x);
                        self.stems[stem].chunks[i].is_ball = s_ball;
                        if s_ball {
                            self.stems[stem].chunks[i].ball_m = Some(t);
                            smaster = Some(t);
                            smend = if is_x { self.stems[t].left.y } else { self.stems[t].right.x };
                        }
                        allow_e = false;
                    }
                }
            }
        }
        for &t in &list {
            let ts = self.stems[t].clone();
            if ts.unit.x != st.unit.x || ts.unit.y != st.unit.y || ts.toobig != 0 || ts.width >= st.width {
                continue;
            }
            let tstart = if is_x { ts.right.y } else { ts.left.x };
            let tend = if is_x { ts.left.y } else { ts.right.x };
            if tstart >= start && tend <= end {
                if allow_s && tstart > start {
                    for j in 0..ts.chunks.len() {
                        if smaster == Some(t) {
                            break;
                        }
                        let c = ts.chunks[j];
                        let (spd, snext, eidx) = if is_x { (c.l, c.lnext, c.l_e_idx) } else { (c.r, c.rnext, c.r_e_idx) };
                        if let Some(spd) = spd {
                            if self.connects_across_to_stem(spd, snext != 0, stem, is_x, eidx) && (smaster.is_none() || smend - start > tend - start) {
                                smaster = Some(t);
                                smend = tend;
                            }
                        }
                    }
                }
                if allow_e && tend < end {
                    for j in 0..ts.chunks.len() {
                        if emaster == Some(t) {
                            break;
                        }
                        let c = ts.chunks[j];
                        let (epd, enext, eidx) = if is_x { (c.r, c.rnext, c.r_e_idx) } else { (c.l, c.lnext, c.l_e_idx) };
                        if let Some(epd) = epd {
                            if self.connects_across_to_stem(epd, enext != 0, stem, !is_x, eidx) && (emaster.is_none() || end - emstart > end - tstart) {
                                emaster = Some(t);
                                emstart = tstart;
                            }
                        }
                    }
                }
            }
        }
        if let Some(m) = smaster {
            self.add_serif_or_ball(m, stem, is_x, s_ball);
        }
        if let Some(m) = emaster {
            self.add_serif_or_ball(m, stem, !is_x, e_ball);
        }
    }

    /// `ActiveOverlap`.
    fn active_overlap(&self, s1: usize, s2: usize) -> f64 {
        let (a, b) = (&self.stems[s1], &self.stems[s2]);
        let is_x = (is_unit_hv(a.unit, true) == 2) as usize;
        let (base1, base2) = (co(a.left, is_x), co(b.left, is_x));
        let mut len = 0.0;
        let mut j = 0;
        for i in 0..a.activecnt {
            let (s1, e1) = (base1 + a.active[i].start, base1 + a.active[i].end);
            while j < b.activecnt {
                let (s2, e2) = (base2 + b.active[j].start, base2 + b.active[j].end);
                if s2 > e1 {
                    break;
                }
                j += 1;
                if e2 < s1 {
                    continue;
                }
                let s = if s2 < s1 { s1 } else { s2 };
                let e = if e2 > e1 { e1 } else { e2 };
                if e < s {
                    continue;
                }
                len += e - s;
            }
        }
        len
    }

    /// `StemPairsSimilar`.
    fn stem_pairs_similar(&self, s1: usize, s2: usize, ts1: usize, ts2: usize) -> bool {
        let e = self.err.hv;
        let w = |i: usize| self.stems[i].width;
        let c = |i: usize| self.stems[i].clen;
        let near = |a: f64, b: f64| a >= b - e && a <= b + e;
        let normal = near(w(ts1), w(s1)) && near(w(ts2), w(s2));
        let reversed = near(w(ts1), w(s2)) && near(w(ts2), w(s1));
        if normal {
            let (o1, o2) = (self.active_overlap(s1, ts1), self.active_overlap(s2, ts2));
            o1 > c(s1) / 3.0 && o1 > c(ts1) / 3.0 && o2 > c(s2) / 3.0 && o2 > c(ts2) / 3.0
        } else if reversed {
            let (o1, o2) = (self.active_overlap(s1, ts2), self.active_overlap(s2, ts1));
            o1 > c(s1) / 3.0 && o1 > c(ts2) / 3.0 && o2 > c(s2) / 3.0 && o2 > c(ts1) / 3.0
        } else {
            false
        }
    }

    /// `FindCounterGroups`.
    fn find_counter_groups(&mut self, is_v: bool) {
        let list = self.bundle_list(Some(if is_v { Bundle::V } else { Bundle::H }));
        let e = self.err.hv;
        let gap = |a: &StemData, b: &StemData| if is_v { a.left.x - b.right.x } else { a.right.y - b.left.y };
        let mut prevm: Option<usize> = None;
        for i in 0..list.len() {
            let curm = list[i];
            let mut prev = curm;
            if self.stems[curm].master.is_some() {
                continue;
            }
            let Some(pm) = prevm.filter(|_| self.stems[curm].prev_c_m.is_none()) else {
                prevm = Some(curm);
                continue;
            };
            let mdist = gap(&self.stems[curm], &self.stems[pm]);
            for &cur in &list[i + 1..] {
                if self.stems[cur].master.is_some() {
                    continue;
                }
                if self.stems[cur].prev_c_m.is_some() {
                    prev = cur;
                    continue;
                }
                let dist = gap(&self.stems[cur], &self.stems[prev]);
                if mdist > dist - e && mdist < dist + e && self.stem_pairs_similar(pm, curm, prev, cur) {
                    self.stems[prev].next_c_m = Some(pm);
                    self.stems[cur].prev_c_m = Some(curm);
                }
                prev = cur;
            }
            prevm = Some(curm);
        }
    }
}

/// `GetBlueFuzz`: the font's BlueFuzz when it starts with a digit, else 1.
pub(super) fn blue_fuzz(font: &Font) -> i32 {
    crate::psdict::entries(font)
        .into_iter()
        .find(|(k, _)| k == "BlueFuzz")
        .map(|(_, v)| v)
        .filter(|v| v.as_bytes().first().is_some_and(u8::is_ascii_digit))
        .map_or(1, |v| crate::splinesave::strtod(&v).0 as i32)
}

/// `GlyphDataInit` and `GlyphDataBuild` (`use_existing` false, as the
/// autohinter calls it) for a glyph's foreground.
/// The hints a glyph already has, which `GlyphDataBuild` starts from when
/// `use_existing` is set (the TrueType autoinstructor).
pub(super) struct Existing {
    pub hstem: Vec<crate::splinesave::Stem>,
    pub vstem: Vec<crate::splinesave::Stem>,
    /// Diagonal hints: left, right, unit.
    pub dstem: Vec<[f64; 6]>,
}

pub(super) fn glyph_data_build(font: &Font, index: usize, bd: &BlueData) -> Option<GlyphData> {
    glyph_data_build_with(font, index, bd, None)
}

/// `SSTtfNumberPoints` (or, with references, the 0xfffe marks
/// SCNumberPoints gives the splines): each point's `ttfindex` and
/// `nextcpindex`, and the point count. `cp_first` says, per spline set,
/// that its TrueType contour starts on the control point before the first
/// on-curve point, as the numbers read from the file had it.
pub(super) fn ttf_number_points(sp: &Splines, cp_first: &[bool], has_refs: bool) -> (Vec<usize>, Vec<usize>, usize) {
    let np = sp.p.len();
    let (mut ttf, mut ncp) = (vec![0xfffe; np], vec![0xfffe; np]);
    let mut pnum = 0usize;
    for (si, set) in sp.sets.iter().enumerate() {
        let Some(ss) = *set else { continue };
        let first = ss.first;
        if has_refs {
            let mut p = first;
            loop {
                ttf[p] = 0xfffe;
                if !sp.p[p].nonextcp {
                    ncp[p] = 0xfffe;
                }
                let Some(n) = sp.p[p].next else { break };
                p = sp.s[n].to;
                if p == first {
                    break;
                }
            }
            continue;
        }
        let starts_with_cp = !sp.p[first].noprevcp && (cp_first.get(si).copied().unwrap_or(false) || sp.sp_interpolate(first));
        if starts_with_cp {
            if let Some(pr) = sp.p[first].prev {
                ncp[sp.s[pr].from] = pnum;
                pnum += 1;
            }
        }
        let mut p = first;
        loop {
            if sp.sp_interpolate(p) {
                ttf[p] = 0xffff;
            } else {
                ttf[p] = pnum;
                pnum += 1;
            }
            let next_to = sp.p[p].next.map(|n| sp.s[n].to);
            if sp.p[p].nonextcp && ncp[p] != pnum && !sp.p[p].keepcp {
                ncp[p] = 0xffff;
            } else if !starts_with_cp || next_to.is_some_and(|t| t != first) {
                ncp[p] = pnum;
                pnum += 1;
            }
            let Some(t) = next_to else { break };
            p = t;
            if p == first {
                break;
            }
        }
    }
    (ttf, ncp, if has_refs { 0 } else { pnum })
}

/// `GlyphDataBuild`, from the glyph's own hints when `existing` is given.
pub(super) fn glyph_data_build_with(font: &Font, index: usize, bd: &BlueData, existing: Option<&Existing>) -> Option<GlyphData> {
    let use_existing = existing.is_some();
    let only_hv = !detect_diagonal_stems() && (!use_existing || existing.is_some_and(|e| e.dstem.is_empty()));
    let mut gd = glyph_data_init(font, index, bd, only_hv)?;
    let g = &font.glyphs[index];
    glyph_data_build_rest(&mut gd, existing);
    debug_dump(&gd, &g.name);
    Some(gd)
}

/// `GlyphDataInit` for a glyph's foreground (with the blues GlyphDataBuild
/// sets right after).
fn glyph_data_init(font: &Font, index: usize, bd: &BlueData, only_hv: bool) -> Option<GlyphData> {
    let g = &font.glyphs[index];
    // Only one layer is hinted, and references are not.
    if g.contours.is_empty() {
        return None;
    }
    let order2 = crate::order2::is_quadratic_font(font);
    // An int in the C (ascent + descent).
    let emsize = (font.info.units_per_em as i32) as f64;
    let mut sp = glyph_splines(g, order2);
    let err = DistErrors { hv: 0.0035 * emsize, diag: 0.0065 * emsize, curve: 0.022 * emsize };
    let italic = font.info.italic_angle;
    let (has_slant, slant_unit) = if italic != 0.0 {
        let iangle = 90.0 + italic;
        (true, Bp::new((iangle * (FF_PI / 180.0)).cos(), (iangle * (FF_PI / 180.0)).sin()))
    } else {
        (false, Bp::new(0.0, 1.0))
    };
    // Points read from glyf are never interpolated.
    if order2 && font.format == crate::Format::TrueType {
        sp.p.iter_mut().filter(|p| !p.implied).for_each(|p| p.dontinterpolate = true);
    }
    // SSsToMContours cleans the contours (zero-length splines), so it
    // runs before anything else looks at them.
    let mut ov = Ov::new(&mut sp, Vec::new());
    let ms = ov.sss_to_mcontours_pub();
    let mono = ov.take_monos();
    let np = sp.p.len();
    let (mut ptindex, ttfindex, nextcpindex, realcnt, mut pcnt);
    if order2 {
        // SCNumberPoints for TrueType: SSTtfNumberPoints.
        let cp_first = crate::order2::cp_first_list(g);
        let (t, n, cnt) = ttf_number_points(&sp, &cp_first, !g.components.is_empty());
        ttfindex = t;
        nextcpindex = n;
        realcnt = cnt;
        pcnt = cnt;
        ptindex = vec![NONE16; np];
        // Temporary numbers for the implied points, then for the 0xfffe
        // ones of a glyph with references.
        for mark in [0xffff, 0xfffe] {
            for si in 0..sp.sets.len() {
                let Some(ss) = sp.sets[si] else { continue };
                let mut p = ss.first;
                loop {
                    if mark == 0xffff && ttfindex[p] < realcnt {
                        ptindex[p] = ttfindex[p];
                    } else if ttfindex[p] == mark {
                        ptindex[p] = pcnt;
                        pcnt += 1;
                    }
                    let Some(n) = sp.p[p].next else { break };
                    p = sp.s[n].to;
                    if p == ss.first {
                        break;
                    }
                }
            }
        }
    } else {
        // SCNumberPoints for cubic contours: each point, and two more for
        // control points towards the next. (The references FontForge numbers
        // first only shift these numbers, which nothing here compares.)
        let (mut pi, mut ti) = (vec![NONE16; np], vec![NONE16; np]);
        let mut pnum = 0usize;
        for si in 0..sp.sets.len() {
            let Some(ss) = sp.sets[si] else { continue };
            let mut p = ss.first;
            loop {
                ti[p] = pnum;
                pnum += 1;
                let Some(n) = sp.p[p].next else { break };
                let to = sp.s[n].to;
                if !sp.p[p].nonextcp || !sp.p[to].noprevcp {
                    pnum += 2;
                }
                p = to;
                if p == ss.first {
                    break;
                }
            }
        }
        for p in 0..np {
            if ti[p] < pnum {
                pi[p] = ti[p];
            }
        }
        ptindex = pi;
        ttfindex = ti;
        nextcpindex = vec![NONE16; np];
        realcnt = pnum;
        pcnt = pnum;
    }
    let norefpcnt = if order2 && !g.components.is_empty() { realcnt } else { pcnt };
    let contourends: Vec<i32> = sp
        .sets
        .iter()
        .flatten()
        .map(|ss| {
            let last = sp.p[ss.first].prev.map_or(ss.last, |pr| sp.s[pr].from);
            (if ttfindex[last] == 0xffff { nextcpindex[last] } else { ttfindex[last] }) as i32
        })
        .chain(std::iter::once(-1))
        .collect();
    let (minx, miny, maxx, maxy) = font.exact_bounds(index).unwrap_or_default();
    let bounds = DBounds { minx, maxx, miny, maxy };
    let mut sspace = Vec::new();
    for si in 0..sp.sets.len() {
        let Some(ss) = sp.sets[si] else { continue };
        if sp.p[ss.first].prev.is_none() {
            continue;
        }
        let mut first = None;
        let mut s = sp.p[ss.first].next;
        while let Some(x) = s.filter(|&x| Some(x) != first) {
            first.get_or_insert(x);
            sspace.push(x);
            s = sp.p[sp.s[x].to].next;
        }
    }
    let mut gd = GlyphData {
        sp,
        ptindex,
        ttfindex,
        nextcpindex,
        bd: *bd,
        fuzz: blue_fuzz(font),
        emsize,
        order2,
        has_slant,
        slant_unit,
        italic_angle: italic,
        contourends,
        realcnt,
        norefpcnt,
        pcnt,
        points: vec![PointData::default(); pcnt],
        stems: Vec::new(),
        lines: Vec::new(),
        hbundle: None,
        vbundle: None,
        ibundle: None,
        mono,
        ms,
        size: DBounds { minx: minx - 10.0, maxx: maxx + 10.0, miny: miny - 10.0, maxy: maxy + 10.0 },
        bounds,
        only_hv,
        err,
        debug: std::env::var("FONTWORKS_GLYPH_DATA_DEBUG").is_ok_and(|v| v == "*" || v == g.name),
        lspace: Vec::new(),
        rspace: Vec::new(),
        bothspace: Vec::new(),
        activespace: vec![Segment::default(); 3 * pcnt + 8],
        sspace,
        stspace: Vec::new(),
    };
    for si in 0..gd.sp.sets.len() {
        let Some(ss) = gd.sp.sets[si] else { continue };
        if gd.sp.p[ss.first].prev.is_none() {
            continue;
        }
        let mut p = ss.first;
        loop {
            gd.point_init(p, si);
            let Some(n) = gd.sp.p[p].next else { break };
            p = gd.sp.s[n].to;
            if p == ss.first {
                break;
            }
        }
    }
    for i in 0..gd.pcnt {
        if gd.points[i].sp.is_none() {
            continue;
        }
        if !gd.points[i].nextzero {
            let n = gd.find_matching_edge(i, 1);
            gd.points[i].next_e_cnt = n;
        }
        if !gd.points[i].prevzero {
            let n = gd.find_matching_edge(i, 0);
            gd.points[i].prev_e_cnt = n;
        }
        let p = &gd.points[i];
        if (p.symetrical_h || p.symetrical_v) && (p.x_corner != 0 || p.y_corner != 0) {
            gd.find_matching_edge(i, 2);
        }
    }

    Some(gd)
}

/// The rest of `GlyphDataBuild`, after GlyphDataInit.
fn glyph_data_build_rest(gd: &mut GlyphData, existing: Option<&Existing>) {
    let use_existing = existing.is_some();
    for i in 0..gd.pcnt {
        if gd.points[i].sp.is_none() {
            continue;
        }
        let p = gd.points[i].clone();
        if (!gd.only_hv || p.next_hor || p.next_ver) && p.nextline.is_none() {
            let l = gd.build_line(i, true);
            gd.points[i].nextline = l;
            if gd.points[i].colinear {
                gd.points[i].prevline = l;
            }
        }
        let p = gd.points[i].clone();
        if (!gd.only_hv || p.prev_hor || p.prev_ver) && p.prevline.is_none() {
            let l = gd.build_line(i, false);
            gd.points[i].prevline = l;
            if gd.points[i].colinear && gd.points[i].nextline.is_none() {
                gd.points[i].nextline = l;
            }
        }
    }
    if let Some(e) = existing {
        // _StemInfoToStemData for the vertical, then the horizontal hints,
        // then _DStemInfoToStemData.
        let b = gd.bounds;
        let hv = gd.err.hv;
        for (is_v, list) in [(true, &e.vstem), (false, &e.hstem)] {
            for si in list {
                let dir = Bp::new(if is_v { 0.0 } else { 1.0 }, if is_v { 1.0 } else { 0.0 });
                let left = if is_v { Bp::new(si.start, 0.0) } else { Bp::new(0.0, si.start + si.width) };
                let right = if is_v { Bp::new(si.start + si.width, 0.0) } else { Bp::new(0.0, si.start) };
                let st = gd.new_stem(dir, left, right);
                gd.stems[st].ghost = si.ghost;
                if (is_v && left.x >= b.minx && left.x < b.minx + hv && right.x > b.maxx - hv && right.x <= b.maxx)
                    || (!is_v && right.y >= b.miny && right.y < b.miny + hv && left.y > b.maxy - hv && left.y <= b.maxy)
                {
                    gd.stems[st].bbox = true;
                }
                gd.stems[st].positioned = true;
            }
        }
        for d in &e.dstem {
            let st = gd.new_stem(Bp::new(d[4], d[5]), Bp::new(d[0], d[1]), Bp::new(d[2], d[3]));
            gd.stems[st].positioned = true;
        }
    }
    for i in 0..gd.pcnt {
        if gd.points[i].sp.is_none() {
            continue;
        }
        if gd.points[i].prev_e_cnt > 0 {
            let ecnt = gd.build_stem(i, false, false, use_existing, 0);
            if ecnt == 0 && gd.points[i].prev_e_cnt > 1 {
                gd.build_stem(i, false, false, false, 1);
            }
        }
        if gd.points[i].next_e_cnt > 0 {
            let ecnt = gd.build_stem(i, true, false, use_existing, 0);
            if ecnt == 0 && gd.points[i].next_e_cnt > 1 {
                gd.build_stem(i, true, false, false, 1);
            }
        }
        if gd.points[i].bothedge.is_some() {
            gd.diagonal_corner_stem(i, false);
        }
        // Corner extrema snap to the hints already there, if no stem has
        // taken them (only for the autoinstructor).
        let p = &gd.points[i];
        if use_existing && (p.x_corner != 0 || p.y_corner != 0) {
            let (xc, yc) = (p.x_corner != 0, p.y_corner != 0);
            let (mut has_h, mut has_v) = (false, false);
            for list in [&p.prevstems, &p.nextstems] {
                for &st in list {
                    if !((xc && !has_v) || (yc && !has_h)) {
                        break;
                    }
                    match is_unit_hv(gd.stems[st].unit, true) {
                        1 => has_h = true,
                        2 => has_v = true,
                        _ => {}
                    }
                }
            }
            if xc && !has_v {
                gd.half_stem_no_opposite(i, None, Bp::new(0.0, 1.0), 2);
            } else if yc && !has_h {
                gd.half_stem_no_opposite(i, None, Bp::new(1.0, 0.0), 2);
            }
        }
    }
    gd.assign_line_points_to_stems();
    // Stems normalized before their active zones, which need the edges.
    for i in 0..gd.stems.len() {
        gd.normalize_stem(i);
    }
    gd.normalize_stubs();
    for i in 0..gd.stems.len() {
        gd.figure_stem_active(i);
    }
    // Before conflicts are resolved, so an excluded stem is not preferred.
    gd.find_unlikely_stems();
    // Low-quality matches still unassigned go to the stem they nearly fit.
    for i in 0..gd.stems.len() {
        for j in 0..gd.stems[i].chunks.len() {
            let c = gd.stems[i].chunks[j];
            if let Some(l) = c.l.filter(|_| c.lpotential) {
                let cnt = if c.lnext != 0 { gd.points[l].nextcnt() } else { gd.points[l].prevcnt() };
                if cnt == 1 {
                    gd.stems[i].chunks[j].lpotential = false;
                }
            }
            if let Some(r) = c.r.filter(|_| c.rpotential) {
                let cnt = if c.rnext != 0 { gd.points[r].nextcnt() } else { gd.points[r].prevcnt() };
                if cnt == 1 {
                    gd.stems[i].chunks[j].rpotential = false;
                }
            }
        }
    }
    // Of several stems on a point, the closest.
    for i in 0..gd.pcnt {
        if gd.points[i].sp.is_none() {
            continue;
        }
        if gd.points[i].prevcnt() > 1 {
            gd.check_potential(i, false);
        }
        if gd.points[i].nextcnt() > 1 {
            gd.check_potential(i, true);
        }
    }
    if HINT_BOUNDING_BOXES {
        gd.check_for_bounding_box_hints();
    }
    gd.check_for_ghost_hints();
    if use_existing {
        gd.mark_dstem_corners();
    }
    gd.bundle_stems(0, use_existing);
    if use_existing {
        for i in 0..gd.stems.len() {
            if gd.stems[i].toobig == 1 && is_unit_hv(gd.stems[i].unit, true) != 0 {
                gd.get_serif_data(i);
            }
        }
        gd.find_counter_groups(true);
    }
}

/// `SCGuessHintInstancesList` for horizontal and vertical stems (no
/// diagonals, nothing forced): stems without instances get them from the
/// active zones GlyphDataInit and AssignPointsToStems find, as an old SFD
/// is read.
pub(crate) fn guess_hint_instances(font: &Font, index: usize, h: &mut [Stem], v: &mut [Stem]) {
    let (hneeds, vneeds) = (h.iter().any(|s| s.r#where.is_empty()), v.iter().any(|s| s.r#where.is_empty()));
    if !hneeds && !vneeds {
        return;
    }
    let Some(mut gd) = glyph_data_init(font, index, &BlueData::default(), true) else { return };
    let (minx, miny, maxx, maxy) = font.exact_bounds(index).unwrap_or_default();
    let bounds = DBounds { minx, maxx, miny, maxy };
    for (is_v, list, needs) in [(false, h, hneeds), (true, v, vneeds)] {
        if list.is_empty() || !needs {
            continue;
        }
        // _StemInfoToStemData.
        let start = gd.stems.len();
        let hv = gd.err.hv;
        for si in list.iter() {
            let dir = Bp::new(if is_v { 0.0 } else { 1.0 }, if is_v { 1.0 } else { 0.0 });
            let left = if is_v { Bp::new(si.start, 0.0) } else { Bp::new(0.0, si.start + si.width) };
            let right = if is_v { Bp::new(si.start + si.width, 0.0) } else { Bp::new(0.0, si.start) };
            let st = gd.new_stem(dir, left, right);
            gd.stems[st].ghost = si.ghost;
            if (is_v && left.x >= bounds.minx && left.x < bounds.minx + hv && right.x > bounds.maxx - hv && right.x <= bounds.maxx)
                || (!is_v && right.y >= bounds.miny && right.y < bounds.miny + hv && left.y > bounds.maxy - hv && left.y <= bounds.maxy)
            {
                gd.stems[st].bbox = true;
            }
            gd.stems[st].positioned = true;
        }
        gd.assign_points_to_stems(start, bounds);
        for (k, si) in list.iter_mut().enumerate() {
            if si.r#where.is_empty() && start + k < gd.stems.len() {
                si.r#where = stem_add_hi_from_active(&gd.stems[start + k], usize::from(is_v));
            }
        }
    }
}

impl GlyphData {
    /// `AssignPointsToStems`. The stem a corner point's half stems are
    /// tied to carries over from point to point, as in the C.
    fn assign_points_to_stems(&mut self, start: usize, bounds: DBounds) {
        let mut stem: Option<usize> = None;
        for i in 0..self.pcnt {
            if self.points[i].sp.is_none() {
                continue;
            }
            if self.points[i].prev_e_cnt > 0 {
                self.build_stem(i, false, true, true, 0);
            } else {
                let u = self.points[i].prevunit;
                self.half_stem_no_opposite(i, stem, u, 0);
            }
            if self.points[i].next_e_cnt > 0 {
                self.build_stem(i, true, true, true, 0);
            } else {
                let u = self.points[i].nextunit;
                self.half_stem_no_opposite(i, stem, u, 1);
            }
            let (xc, yc) = (self.points[i].x_corner != 0, self.points[i].y_corner != 0);
            if xc || yc {
                if self.points[i].bothedge.is_some() {
                    stem = self.diagonal_corner_stem(i, true);
                }
                let dir = if xc { Bp::new(0.0, 1.0) } else { Bp::new(1.0, 0.0) };
                self.half_stem_no_opposite(i, stem, dir, 2);
            }
        }
        for i in start..self.stems.len() {
            self.normalize_stem(i);
            if self.stems[i].ghost {
                self.figure_ghost_active(i);
            } else if self.stems[i].bbox {
                let is_v = self.stems[i].unit.y == 1.0;
                self.assign_points_to_bbox_hint(bounds, Some(i), is_v);
            } else {
                self.figure_stem_active(i);
            }
        }
    }
}

// ------------------------------------------- autohint.c's PostScript hints

use crate::splinesave::{merge_dstem, DStem, Sc, Stem};

/// `StemAddHIFromActive`: the stem's active zones as hint instances.
fn stem_add_hi_from_active(st: &StemData, major: usize) -> Vec<(f64, f64)> {
    let dir: f64 = if co(st.unit, major) < 0.0 { -1.0 } else { 1.0 };
    let base = co(st.left, major);
    let mut head: Vec<(f64, f64)> = Vec::new();
    for a in st.active.iter().take(st.activecnt) {
        let mino = dir.mul_add(a.start, base);
        let maxo = dir.mul_add(a.end, base);
        if dir > 0.0 {
            head.push((mino, maxo));
        } else {
            head.insert(0, (maxo, mino));
        }
    }
    head
}

/// `DStemAddHIFromActive`: a diagonal stem's active zones as they are.
fn dstem_add_hi_from_active(st: &StemData) -> Vec<(f64, f64)> {
    st.active.iter().take(st.activecnt).map(|a| (a.start, a.end)).collect()
}

/// `GDFindDStems`: the glyph's diagonal stems, ordered left to right.
/// `em` is the font's ascent + descent.
fn gd_find_dstems(gd: &GlyphData, em: f64) -> Vec<DStem> {
    let mut head: Vec<DStem> = Vec::new();
    for st in &gd.stems {
        if st.toobig != 0 {
            continue;
        }
        if (st.unit.y > -0.05 && st.unit.y < 0.05) || (st.unit.x > -0.05 && st.unit.x < 0.05) {
            continue;
        }
        if st.lpcnt < 2 || st.rpcnt < 2 {
            continue;
        }
        let cur = DStem { left: (st.left.x, st.left.y), right: (st.right.x, st.right.y), unit: (st.unit.x, st.unit.y), r#where: dstem_add_hi_from_active(st) };
        merge_dstem(em, &mut head, cur);
    }
    head
}

/// `StemRemoveFlexCandidates`: of a flex candidate's two hints (its ends
/// and its middle point), the second goes.
fn stem_remove_flex_candidates(stems: &mut Vec<Stem>) {
    const BLUE_SHIFT: f64 = 7.0;
    let mut i = 0;
    while i + 1 < stems.len() {
        let (s, sn) = (&stems[i], &stems[i + 1]);
        if s.start + BLUE_SHIFT > sn.start
            && s.width > 0.0
            && sn.width > 0.0
            && s.start + s.width - BLUE_SHIFT < sn.start + sn.width
            && s.start + s.width + BLUE_SHIFT > sn.start + sn.width
            && !s.r#where.is_empty()
            && !sn.r#where.is_empty()
            && s.r#where.len() > 1
            && sn.r#where.len() == 1
        {
            stems.remove(i + 1);
            // The C goes on from the stem after the removed one.
            if i + 1 >= stems.len() {
                break;
            }
        }
        i += 1;
    }
}

/// `GDFindStems`: a bundle's stems as StemInfo, by start (a new stem goes
/// before equal starts).
fn gd_find_stems(gd: &GlyphData, major: usize) -> Vec<Stem> {
    let bundle = if major == 1 { gd.vbundle.as_ref() } else { gd.hbundle.as_ref() };
    let other = 1 - major;
    let mut head: Vec<Stem> = Vec::new();
    for &si in bundle.map_or(&[][..], |b| &b.stemlist[..]) {
        let st = &gd.stems[si];
        let (l, r) = (co(st.left, other), co(st.right, other));
        let (start, width) = if l < r { (l, r - l) } else { (r, l - r) };
        let cur = Stem { start, width, ghost: st.ghost, r#where: stem_add_hi_from_active(st, major), hasconflicts: false };
        let at = head.iter().position(|t| cur.start <= t.start).unwrap_or(head.len());
        head.insert(at, cur);
    }
    stem_remove_flex_candidates(&mut head);
    head
}

/// `HICopyTrans`.
fn hi_copy_trans(hi: &[(f64, f64)], mul: f64, offset: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &(b, e) in hi {
        if mul > 0.0 {
            out.push((b.mul_add(mul, offset), e.mul_add(mul, offset)));
        } else {
            let cur = (e.mul_add(mul, offset), b.mul_add(mul, offset));
            if out.is_empty() || cur.0 < out[0].0 {
                out.insert(0, cur);
            } else {
                // After the first, before the first later instance that
                // does not start before it.
                let mut k = 1;
                while k < out.len() && cur.0 > out[k].0 {
                    k += 1;
                }
                // The C links it right after the first element whatever
                // `k` it found (`p` stays the first).
                let _ = k;
                let rest = out.split_off(1);
                out.push(cur);
                let mut tail: Vec<(f64, f64)> = rest;
                // `cur->next = last`: the element the scan stopped at and
                // everything after it; those it passed are dropped.
                let skip = k - 1;
                tail.drain(..skip.min(tail.len()));
                out.extend(tail);
            }
        }
    }
    out
}

/// `HIMerge`.
fn hi_merge(into: Vec<(f64, f64)>, hi: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    let (mut a, mut b) = (into.into_iter().peekable(), hi.into_iter().peekable());
    let mut out = Vec::new();
    while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
        if x.0 < y.0 {
            out.push(a.next().unwrap());
        } else {
            out.push(b.next().unwrap());
        }
    }
    out.extend(a);
    out.extend(b);
    out
}

/// `RefHintsMerge`: a reference's hints, moved, into the glyph's.
fn ref_hints_merge(into: &mut Vec<Stem>, rh: &[Stem], mul: f64, offset: f64, omul: f64, oofset: f64) {
    for r in rh {
        let mut start = r.start.mul_add(mul, offset);
        let mut width = r.width * mul;
        if width < 0.0 {
            start += width;
            width = -width;
        }
        let at = into.iter().position(|h| !(start > h.start || (start == h.start && width > h.width))).unwrap_or(into.len());
        match into.get_mut(at).filter(|h| h.start == start && h.width == width) {
            Some(h) => {
                let w = std::mem::take(&mut h.r#where);
                h.r#where = hi_merge(w, hi_copy_trans(&r.r#where, omul, oofset));
            }
            None => into.insert(at, Stem { start, width, ghost: r.ghost, r#where: hi_copy_trans(&r.r#where, omul, oofset), hasconflicts: false }),
        }
    }
}

/// `RefDHintsMerge`: a reference's diagonal hints, moved and scaled, into
/// the glyph's.
fn ref_dhints_merge(em: f64, into: &mut Vec<DStem>, rh: &[DStem], xmul: f64, xoffset: f64, ymul: f64, yoffset: f64) {
    for r in rh {
        let mut new = r.clone();
        new.left.0 = xmul.mul_add(new.left.0, xoffset);
        new.right.0 = xmul.mul_add(new.right.0, xoffset);
        new.left.1 = ymul.mul_add(new.left.1, yoffset);
        new.right.1 = ymul.mul_add(new.right.1, yoffset);
        if (xmul < 0.0 && ymul > 0.0) || (xmul > 0.0 && ymul < 0.0) {
            new.unit.1 = -new.unit.1;
        }
        new.unit.0 *= xmul.abs();
        new.unit.1 *= ymul.abs();
        // pow(x, 2) is x*x; the C's sum of two pow calls is not fused.
        let mut dmul = (new.unit.0 * new.unit.0 + new.unit.1 * new.unit.1).sqrt();
        new.unit.0 /= dmul;
        new.unit.1 /= dmul;
        if xmul < 0.0 {
            dmul = -dmul;
        }
        new.r#where = hi_copy_trans(&r.r#where, dmul, 0.0);
        merge_dstem(em, into, new);
    }
}

/// `isalnum` on a Unicode value, as FontForge's locale answers it.
fn is_alnum(u: i32) -> bool {
    u >= 0 && char::from_u32(u as u32).is_some_and(|c| if (c as u32) < 128 { c.is_ascii_alphanumeric() } else { c.is_alphanumeric() })
}

/// `PVAddBlues`: zones from a Private dict array, kept sorted by bottom.
fn pv_add_blues(bd: &mut BlueData, mut bcnt: usize, pt: Option<&str>) -> usize {
    let Some(pt) = pt else { return bcnt };
    let b = pt.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'[') {
        i += 1;
    }
    while i < b.len() && b[i] != b']' {
        let (val1, n1) = crate::splinesave::strtod(&pt[i..]);
        if n1 == 0 || i + n1 >= b.len() {
            break;
        }
        i += n1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let (val2, n2) = crate::splinesave::strtod(&pt[i..]);
        if n2 == 0 {
            break;
        }
        let at = if bcnt == 0 || val1 > bd.blues[bcnt - 1][0] {
            bcnt
        } else {
            let at = (0..bcnt).find(|&k| val1 <= bd.blues[k][0]).unwrap_or(bcnt);
            for j in (at + 1..=bcnt).rev() {
                bd.blues[j] = bd.blues[j - 1];
            }
            at
        };
        bd.blues[at] = [val1, val2];
        bcnt += 1;
        if bcnt >= bd.blues.len() {
            break;
        }
        i += n2;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
    }
    bcnt
}

/// `QuickBlues`: the Latin, Greek and Cyrillic alignment zones from a few
/// letters' extents, or the Private dict's when it has them.
pub(super) fn quick_blues(font: &Font) -> BlueData {
    quick_blues_layer(font, false)
}

/// [`quick_blues`] on the background layer when `background` (QuickBlues
/// with `layer` 0); the model keeps no references there.
pub(super) fn quick_blues_layer(font: &Font, background: bool) -> BlueData {
    let (mut xheight, mut caph, mut ascent, mut descent) = (-1e10f64, -1e10f64, -1e10f64, 1e10f64);
    let (mut xheighttop, mut caphtop) = (-1e10f64, -1e10f64);
    let (mut numh, mut numhtop) = (-1e10f64, -1e10f64);
    let (mut base, mut basebelow) = (-1e10f64, 1e10f64);
    const LIST: &[i32] = &[
        'I' as i32, 'O' as i32, 'x' as i32, 'o' as i32, 'p' as i32, 'l' as i32, 'A' as i32, 0x391, 0x410, 'V' as i32, 'u' as i32, 'v' as i32, 'w' as i32, 'y' as i32, 'z' as i32, '7' as i32, '8' as i32, 0x399, 0x39f, 0x3ba, 0x3bf,
        0x3c1, 0x3be, 0x3c7, 0x41f, 0x41e, 0x43e, 0x43f, 0x440, 0x452, 0x445,
    ];
    for g in &font.glyphs {
        let enc = g.unicode().map_or(-1, |c| c as i32);
        if !LIST.contains(&enc) {
            continue;
        }
        // A glyph of references: the first reference's own outline.
        let mut t = g;
        let mut depth = 0;
        while !background && t.contours.is_empty() && !t.components.is_empty() && depth < 32 {
            match font.index_of(&t.components[0].base) {
                Some(i) => t = &font.glyphs[i],
                None => break,
            }
            depth += 1;
        }
        let outline = if background { &t.background } else { &t.contours };
        if outline.is_empty() {
            continue;
        }
        let (mut max, mut min) = (-1e10f64, 1e10f64);
        for p in outline.iter().flat_map(|c| &c.points).filter(|p| p.on_curve()) {
            if p.y > max {
                max = p.y;
            }
            if p.y < min {
                min = p.y;
            }
        }
        let c = |ch: char| ch as i32;
        if enc > 0x400 {
            // Only when nothing better is there.
            match enc {
                0x41f => {
                    caph = max;
                    base = min;
                }
                0x41e => {
                    if max > caphtop {
                        caphtop = max;
                    }
                    basebelow = min;
                }
                0x410 => {
                    if max > caphtop {
                        caphtop = max;
                    }
                }
                0x43f if xheight < 0.0 => xheight = max,
                0x445 if xheight < 0.0 => xheight = max,
                0x43e => xheighttop = max,
                0x452 if ascent < 0.0 => ascent = max,
                0x440 if descent > 0.0 => descent = min,
                _ => {}
            }
        } else if enc > 0x300 {
            match enc {
                0x399 => {
                    caph = max;
                    base = min;
                }
                0x391 => {
                    if max > caphtop {
                        caphtop = max;
                    }
                }
                0x39f => {
                    if max > caphtop {
                        caphtop = max;
                    }
                    basebelow = min;
                }
                0x3ba if xheight < 0.0 => xheight = max,
                0x3c7 if xheight < 0.0 => xheight = max,
                0x3bf => xheighttop = max,
                0x3be if ascent < 0.0 => ascent = max,
                0x3c1 if descent > 0.0 => descent = min,
                _ => {}
            }
        } else if enc == c('I') {
            caph = max;
            base = min;
        } else if enc == c('O') {
            if max > caphtop {
                caphtop = max;
            }
            if basebelow < min {
                basebelow = min;
            }
        } else if enc == c('V') {
            if basebelow < min {
                basebelow = min;
            }
        } else if enc == c('A') {
            if max > caphtop {
                caphtop = max;
            }
        } else if enc == c('7') {
            numh = max;
        } else if enc == c('0') {
            numhtop = max;
        } else if [c('x'), c('o'), c('u'), c('v'), c('w'), c('y'), c('z')].contains(&enc) {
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
            if enc == c('y') && descent == 1e10 {
                descent = min;
            }
        } else if enc == c('l') {
            ascent = max;
        } else {
            descent = min;
        }
    }
    if basebelow == 1e10 {
        basebelow = -1e10;
    }
    if caphtop < caph {
        caphtop = caph;
    } else if caph == -1e10 {
        caph = caphtop;
    }
    if basebelow > base {
        basebelow = base;
    } else if base == -1e10 {
        base = basebelow;
    }
    if base == -1e10 {
        base = 0.0;
        basebelow = 0.0;
    }
    if xheighttop < xheight {
        xheighttop = xheight;
    } else if xheight == -1e10 {
        xheight = xheighttop;
    }
    let mut bd = BlueData { xheight, xheighttop, caph, caphtop, numh, numhtop, ascent, descent, base, basebelow, ..Default::default() };
    let private = crate::psdict::entries(font);
    let entry = |k: &str| private.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let mut bcnt = 0;
    bcnt = pv_add_blues(&mut bd, bcnt, entry("BlueValues").as_deref());
    bcnt = pv_add_blues(&mut bd, bcnt, entry("OtherBlues").as_deref());
    if bcnt == 0 {
        if basebelow == -1e10 {
            basebelow = base;
        }
        if base == -1e10 {
            base = basebelow;
        }
        if xheight == -1e10 {
            xheight = xheighttop;
        }
        if xheighttop == -1e10 {
            xheighttop = xheight;
        }
        if caph == -1e10 {
            caph = caphtop;
        }
        if caphtop == -1e10 {
            caphtop = caph;
        }
        if numh == -1e10 {
            numh = numhtop;
        }
        if numhtop == -1e10 {
            numhtop = numh;
        }
        if numh != -1e10 && (numhtop > caph - 2.0 && numh < caphtop + 2.0) {
            if numh < caph {
                caph = numh;
            }
            if numhtop > caphtop {
                caphtop = numhtop;
            }
            numh = -1e10;
            numhtop = -1e10;
        }
        if ascent != -1e10 && (ascent > caph - 2.0 && ascent < caphtop + 2.0) {
            if ascent < caph {
                caph = ascent;
            }
            if ascent > caphtop {
                caphtop = ascent;
            }
            ascent = -1e10;
        }
        if ascent != -1e10 && (ascent > numh - 2.0 && ascent < numhtop + 2.0) {
            if ascent < numh {
                numh = ascent;
            }
            if ascent > numhtop {
                numhtop = ascent;
            }
            ascent = -1e10;
            if numhtop > caph - 2.0 && numh < caphtop + 2.0 {
                if numh < caph {
                    caph = numh;
                }
                if numhtop > caphtop {
                    caphtop = numhtop;
                }
                numh = -1e10;
                numhtop = -1e10;
            }
        }
        if descent != 1e10 {
            bd.blues[0] = [descent, descent];
            bcnt += 1;
        }
        if basebelow != -1e10 {
            bd.blues[bcnt] = [basebelow, base];
            bcnt += 1;
        }
        if xheight != -1e10 {
            bd.blues[bcnt] = [xheight, xheighttop];
            bcnt += 1;
        }
        if numh != -1e10 {
            bd.blues[bcnt] = [numh, numhtop];
            bcnt += 1;
        }
        if caph != -1e10 {
            bd.blues[bcnt] = [caph, caphtop];
            bcnt += 1;
        }
        if ascent != -1e10 {
            bd.blues[bcnt] = [ascent, ascent];
            bcnt += 1;
        }
    }
    bd.bluecnt = bcnt;
    bd
}

/// Per glyph, what `SplineFontAutoHint` reads and changes.
struct HintState {
    changed: Vec<bool>,
    manual: Vec<bool>,
    ticked: Vec<bool>,
    /// Glyphs hinted on this pass.
    hinted: Vec<bool>,
}

/// `_SplineCharAutoHint` and `AutoHintRefs`.
fn spline_char_autohint(font: &Font, scs: &mut [Sc], st: &mut HintState, bd: &BlueData, i: usize) {
    scs[i].vstem.clear();
    scs[i].hstem.clear();
    scs[i].dstem.clear();
    scs[i].countermasks.clear();
    st.changed[i] = false;
    st.manual[i] = false;
    st.hinted[i] = true;
    // MergeDStemInfo's `sf->ascent + sf->descent`.
    let em = (font.info.units_per_em as i32) as f64;
    if let Some(gd) = glyph_data_build(font, i, bd) {
        scs[i].vstem = gd_find_stems(&gd, 1);
        scs[i].hstem = gd_find_stems(&gd, 0);
        if !gd.only_hv {
            scs[i].dstem = gd_find_dstems(&gd, em);
        }
    }
    // Widths a hair off 20 or 21 are ghost widths.
    let clamp = |exact: f64, fluffy: f64| if exact - 0.005 < fluffy && fluffy < exact + 0.005 { exact } else { fluffy };
    for s in scs[i].hstem.iter_mut() {
        s.width = clamp(20.0, s.width);
        s.width = clamp(21.0, s.width);
    }
    // Base glyphs' hints before accents', so the base wins conflicts.
    let refs: Vec<(usize, [f64; 6])> = scs[i].refs.iter().map(|r| (r.sc, r.transform)).collect();
    for &(r, t) in &refs {
        if t[1] == 0.0 && t[2] == 0.0 {
            if !st.manual[r] && st.changed[r] {
                full_autohint(font, scs, st, bd, r);
            }
            if is_alnum(scs[r].unicode) {
                let (rh, rv, rd) = (scs[r].hstem.clone(), scs[r].vstem.clone(), scs[r].dstem.clone());
                ref_hints_merge(&mut scs[i].hstem, &rh, t[3], t[5], t[0], t[4]);
                ref_hints_merge(&mut scs[i].vstem, &rv, t[0], t[4], t[3], t[5]);
                ref_dhints_merge(em, &mut scs[i].dstem, &rd, t[0], t[4], t[3], t[5]);
            }
        }
    }
    for &(r, t) in &refs {
        if t[1] == 0.0 && t[2] == 0.0 && !is_alnum(scs[r].unicode) {
            let (rh, rv, rd) = (scs[r].hstem.clone(), scs[r].vstem.clone(), scs[r].dstem.clone());
            ref_hints_merge(&mut scs[i].hstem, &rh, t[3], t[5], t[0], t[4]);
            ref_hints_merge(&mut scs[i].vstem, &rv, t[0], t[4], t[3], t[5]);
            ref_dhints_merge(em, &mut scs[i].dstem, &rd, t[0], t[4], t[3], t[5]);
        }
    }
    scs[i].vconflicts = crate::splinesave::mark_conflicts(&mut scs[i].vstem);
    scs[i].hconflicts = crate::splinesave::mark_conflicts(&mut scs[i].hstem);
}

/// `__SplineCharAutoHint` (no Multiple Master): hints, then hint masks.
fn full_autohint(font: &Font, scs: &mut [Sc], st: &mut HintState, bd: &BlueData, i: usize) {
    spline_char_autohint(font, scs, st, bd, i);
    crate::splinesave::figure_hint_masks(&mut scs[i]);
}

/// `SFSCAutoHint`: references' glyphs first.
fn sfsc_autohint(font: &Font, scs: &mut [Sc], st: &mut HintState, bd: &BlueData, i: usize) {
    if st.ticked[i] {
        return;
    }
    let refs: Vec<usize> = scs[i].refs.iter().map(|r| r.sc).collect();
    for r in refs {
        if !st.ticked[r] {
            sfsc_autohint(font, scs, st, bd, r);
        }
    }
    st.ticked[i] = true;
    full_autohint(font, scs, st, bd, i);
}

fn lib_flag(g: &crate::font::Glyph, key: &str) -> bool {
    g.lib.get(&format!("{}{key}", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_boolean) == Some(true)
}

/// Which glyphs to autohint.
pub(crate) enum Which<'a> {
    /// `SplineFontAutoHint`: those changed since last hinted, not manual.
    Changed,
    /// `FVAutoHint`: the selected glyphs worth outputting.
    Selected(&'a [bool]),
    /// `SplineCharAutoHint` on one glyph.
    One(usize),
    /// `SplineCharAutoHint`, in order, on each listed glyph changed since
    /// last hinted and not manually hinted (what the autoinstructor does
    /// before instructing a glyph).
    ChangedAmong(&'a [bool]),
}

/// FontForge's autohinter on `which` glyphs: their new stems go into
/// `scs`, then their hint masks. The glyphs it hinted.
pub(crate) fn autohint(font: &Font, scs: &mut [Sc], which: Which) -> Vec<bool> {
    let none = vec![false; font.glyphs.len()];
    let changed: Vec<bool> = font.glyphs.iter().map(|g| lib_flag(g, "changedsincelasthinted")).collect();
    let manual: Vec<bool> = font.glyphs.iter().map(|g| lib_flag(g, "manualHints")).collect();
    let n = scs.len().min(font.glyphs.len());
    match which {
        Which::Changed => {
            if crate::order2::is_quadratic_font(font) || !changed.iter().zip(&manual).any(|(c, m)| *c && !*m) {
                return none;
            }
            let bd = quick_blues(font);
            let ticked = changed.iter().zip(&manual).map(|(c, m)| !*c || *m).collect();
            let mut st = HintState { changed, manual, ticked, hinted: none };
            for i in 0..n {
                if st.changed[i] && !st.manual[i] {
                    sfsc_autohint(font, scs, &mut st, &bd, i);
                }
            }
            st.hinted
        }
        Which::Selected(sel) => {
            let bd = quick_blues(font);
            let pick: Vec<bool> = (0..font.glyphs.len()).map(|i| i < n && sel.get(i).copied().unwrap_or(false) && scs[i].worth).collect();
            let ticked = pick.iter().map(|p| !*p).collect();
            let mut st = HintState { changed, manual, ticked, hinted: none };
            for i in 0..n {
                if pick[i] {
                    st.manual[i] = false;
                    sfsc_autohint(font, scs, &mut st, &bd, i);
                }
            }
            st.hinted
        }
        Which::ChangedAmong(sel) => {
            let bd = quick_blues(font);
            let ticked = vec![false; font.glyphs.len()];
            let mut st = HintState { changed, manual, ticked, hinted: none };
            for i in 0..n {
                if sel.get(i).copied().unwrap_or(false) && st.changed[i] && !st.manual[i] {
                    full_autohint(font, scs, &mut st, &bd, i);
                }
            }
            st.hinted
        }
        Which::One(i) => {
            // With no blue data GlyphDataBuild runs QuickBlues itself.
            let bd = quick_blues(font);
            let ticked = vec![false; font.glyphs.len()];
            let mut st = HintState { changed, manual, ticked, hinted: none };
            full_autohint(font, scs, &mut st, &bd, i);
            st.hinted
        }
    }
}

/// `SplineFontAutoHint` before PostScript output.
pub(crate) fn autohint_font(font: &Font, scs: &mut [Sc]) -> Vec<bool> {
    autohint(font, scs, Which::Changed)
}

impl GlyphData {
    /// `DumpGlyphData`'s lines and stems, as GLYPH_DATA_DEBUG prints them
    /// (set `FONTWORKS_GLYPH_DATA_DEBUG` to a glyph name, or `*`).
    fn dump(&self, name: &str) {
        let mut o = String::new();
        if !self.lines.is_empty() {
            o += &format!("\nDumping line data for {name}\n");
        }
        for (li, l) in self.lines.iter().enumerate() {
            o += &format!("line vector={:.4},{:.4} base={:.2},{:.2} length={:.4}\n", l.unit.x, l.unit.y, l.online.x, l.online.y, l.length);
            for &pd in &l.points {
                let p = &self.points[pd];
                let me = self.pd_me(pd);
                o += &format!("\tpoint num={}, x={:.2}, y={:.2}, prev={}, next={}\n", self.ttfindex[p.sp.unwrap()], me.x, me.y, (p.prevline == Some(li)) as i32, (p.nextline == Some(li)) as i32);
            }
            o += "\n";
        }
        if !self.stems.is_empty() {
            o += &format!("\nDumping stem data for {name}\n");
        }
        for st in &self.stems {
            o += &format!(
                "stem l={:.2},{:.2} idx={} r={:.2},{:.2} idx={} vector={:.4},{:.4}\n\twidth={:.2} chunk_cnt={} len={:.4} clen={:.4} ghost={} blue={} toobig={}\n\tlmin={:.2},lmax={:.2},rmin={:.2},rmax={:.2},lpcnt={},rpcnt={}\n",
                st.left.x, st.left.y, st.leftidx, st.right.x, st.right.y, st.rightidx, st.unit.x, st.unit.y, st.width, st.chunks.len(), st.len, st.clen, st.ghost as i32, st.blue, st.toobig, st.lmin, st.lmax, st.rmin, st.rmax, st.lpcnt, st.rpcnt
            );
            for c in &st.chunks {
                match (c.l, c.r) {
                    (Some(l), Some(r)) => {
                        let (a, b) = (self.pd_me(l), self.pd_me(r));
                        o += &format!("\tchunk l={:.2},{:.2} potential={} r={:.2},{:.2} potential={} stub={}\n", a.x, a.y, c.lpotential as i32, b.x, b.y, c.rpotential as i32, c.stub);
                    }
                    (Some(l), None) => {
                        let a = self.pd_me(l);
                        o += &format!("\tchunk l={:.2},{:.2} potential={}\n", a.x, a.y, c.lpotential as i32);
                    }
                    (None, Some(r)) => {
                        let b = self.pd_me(r);
                        o += &format!("\tchunk r={:.2},{:.2} potential={}\n", b.x, b.y, c.rpotential as i32);
                    }
                    (None, None) => {}
                }
            }
            o += "\n";
        }
        if self.hbundle.is_some() || self.vbundle.is_some() {
            o += &format!("\nDumping HV stem bundles for {name}\n");
        }
        for (tag, b) in [("H", &self.hbundle), ("V", &self.vbundle), ("I", &self.ibundle)] {
            if let Some(b) = b {
                for &st in &b.stemlist {
                    let s = &self.stems[st];
                    o += &format!("{tag} stem l={:.2},{:.2} r={:.2},{:.2} slave={}\n", s.left.x, s.left.y, s.right.x, s.right.y, s.master.is_some() as i32);
                    for d in &s.dependent {
                        let t = &self.stems[d.stem];
                        o += &format!("\tslave l={:.2},{:.2} r={:.2},{:.2} mode={} left={}\n", t.left.x, t.left.y, t.right.x, t.right.y, d.dep_type as char, d.lbase as i32);
                    }
                    for d in &s.serifs {
                        let t = &self.stems[d.stem];
                        o += &format!("\tserif l={:.2},{:.2} r={:.2},{:.2} ball={} left={}\n", t.left.x, t.left.y, t.right.x, t.right.y, d.is_ball as i32, d.lbase as i32);
                    }
                    if tag == "V" {
                        if let Some(m) = s.prev_c_m {
                            o += &format!("\tprev counter master: l={:.2} r={:.2}\n", self.stems[m].left.x, self.stems[m].right.x);
                        }
                        if let Some(m) = s.next_c_m {
                            o += &format!("\tnext counter master: l={:.2} r={:.2}\n", self.stems[m].left.x, self.stems[m].right.x);
                        }
                    }
                }
            }
            o += "\n";
        }
        eprint!("{o}");
    }
}

/// Dumps the glyph data when `FONTWORKS_GLYPH_DATA_DEBUG` names the glyph.
pub(super) fn debug_dump(gd: &GlyphData, name: &str) {
    if std::env::var("FONTWORKS_GLYPH_DATA_DEBUG").is_ok_and(|v| v == "*" || v == name) {
        gd.dump(name);
    }
}
