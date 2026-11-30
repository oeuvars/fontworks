//! FontForge's stroker (`splinestroke.c`, with the `utanvec.c` unit
//! tangent helpers and `ApproximateSplineSetFromGen` from `splinefit.c`):
//! a contour traced by a convex nib, with caps and joins, on the spline
//! sets of [`Splines`].

use super::{find_extrema, real_within, Bp, DBounds, FitPoint, Pid, Pt, Sid, Splines, Sp, Ss};
use crate::autowidth::{real_near, within_rounding, Spline1};
use crate::outline::Contour;

const PI: f64 = std::f64::consts::PI;
const CIRCOFF: f64 = 0.551915;
const LOG_MAXDIM_ADJ: f64 = 1.302585;
const INTERSPLINE_MARGIN: f64 = 1e-1;
const INTRASPLINE_MARGIN: f64 = 1e-8;
const FIXUP_MARGIN: f64 = 1e-1;
const CUSPD_MARGIN: f64 = 1e-5;
const COS_MARGIN: f64 = 1.5e-5;
const MIN_ACCURACY: f64 = 1e-5;
const UTMARGIN: f64 = 1e-7;
const UTSOFTMARGIN: f64 = 1e-5;
const UTRETRY: f64 = 1e-9;
const CURVATURE_ERROR: f64 = f64::INFINITY;
const BPUNINIT: Bp = Bp { x: f64::NEG_INFINITY, y: f64::INFINITY };
const UTZERO: Bp = Bp { x: 0.0, y: 1.0 };
const UTMIN: Bp = Bp { x: -1.0, y: -f64::MIN_POSITIVE };

// ------------------------------------------------------------- settings

/// `enum linejoin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    Miter,
    Round,
    Bevel,
    MiterClip,
    Nib,
    Arcs,
    Inherited,
}

/// `enum linecap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    Butt,
    Round,
    Square,
    Nib,
    Bevel,
    Inherited,
}

/// `enum stroke_rmov`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rmov {
    Layer,
    Contour,
    None,
}

/// `enum stroke_arclimit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArcLimit {
    Auto,
    Svg2,
    Ratio,
}

/// `enum si_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeType {
    Round,
    Calligraphic,
    Nib,
    Centerline,
}

/// FontForge's `StrokeInfo`.
#[derive(Clone, Debug)]
pub struct StrokeInfo {
    pub width: f64,
    pub join: Join,
    pub cap: Cap,
    pub stroke_type: StrokeType,
    pub rmov: Rmov,
    pub al: ArcLimit,
    pub removeinternal: bool,
    pub removeexternal: bool,
    pub simplify: bool,
    pub extrema: bool,
    pub leave_users_center: bool,
    pub jlrelative: bool,
    pub ecrelative: bool,
    pub penangle: f64,
    pub height: f64,
    pub extendcap: f64,
    pub joinlimit: f64,
    pub accuracy_target: f64,
    /// A convex nib's contours (cubic).
    pub nib: Option<Vec<Contour>>,
}

impl Default for StrokeInfo {
    /// InitializeStrokeInfo.
    fn default() -> Self {
        StrokeInfo {
            width: 50.0,
            join: Join::Nib,
            cap: Cap::Nib,
            stroke_type: StrokeType::Round,
            rmov: Rmov::Layer,
            al: ArcLimit::Auto,
            removeinternal: false,
            removeexternal: false,
            simplify: true,
            extrema: true,
            leave_users_center: true,
            jlrelative: true,
            ecrelative: true,
            penangle: 0.0,
            height: 0.0,
            extendcap: 0.0,
            joinlimit: 10.0,
            accuracy_target: 0.25,
            nib: None,
        }
    }
}

impl StrokeInfo {
    /// SITranslatePSArgs: PostScript caps and joins as the stroker's.
    pub fn translate_ps_args(&mut self, lj: Join, lc: Cap) {
        self.extendcap = 0.0;
        match lc {
            Cap::Round => self.cap = Cap::Nib,
            Cap::Square => {
                self.cap = Cap::Butt;
                self.extendcap = 0.5;
                self.ecrelative = true;
            }
            _ => self.cap = lc,
        }
        self.join = if lj == Join::Round { Join::Nib } else { lj };
    }
}

/// `enum ShapeType`: why a contour is not a usable nib.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeType {
    Convex,
    CcwTurn,
    Ccw,
    Quadratic,
    PointOnEdge,
    TooFewPoints,
    NotClosed,
    TinySpline,
    HalfLinear,
    BadCpR1,
    BadCpR2,
    BadCpR3,
    SelfIntersects,
}

impl ShapeType {
    /// NibShapeTypeMsg.
    pub fn message(self) -> &'static str {
        match self {
            ShapeType::Ccw => "The contour winds counter-clockwise; a nib must wind clockwise.",
            ShapeType::CcwTurn => "The contour bends or curves counter-clockwise at the selected point; all on-curve points must bend or curve clockwise.",
            ShapeType::PointOnEdge => "The selected point is on a line; all on-curve points must bend or curve clockwise.",
            ShapeType::TooFewPoints => "A nib must have at least three on-curve points.",
            ShapeType::Quadratic => "The contour is quadratic; a nib must be a cubic contour.",
            ShapeType::NotClosed => "The contour is open; a nib must be closed.",
            ShapeType::TinySpline => "The selected point is the start of a 'tiny' spline; splines that small may cause inaccurate calculations.",
            ShapeType::HalfLinear => "The selected point starts a spline with one control point; nib splines need a defined slope at both points.",
            ShapeType::BadCpR1 => "The selected control point's position violates Rule 1 (see documentation).",
            ShapeType::BadCpR2 => "The selected control point's position violates Rule 2 (see documentation).",
            ShapeType::BadCpR3 => "The selected control point's position violates Rule 3 (see documentation).",
            ShapeType::SelfIntersects => "The contour intersects itself; a nib must non-intersecting.",
            ShapeType::Convex => "Unrecognized nib shape error.",
        }
    }
}

fn log_error(msg: &str) {
    eprintln!("{msg}");
}

// --------------------------------------------------------- BasePoint math

fn bp_within(a: Bp, b: Bp, f: f64) -> bool {
    real_within(a.x, b.x, f) && real_within(a.y, b.y, f)
}
fn bp_near(a: Bp, b: Bp) -> bool {
    bp_within(a, b, INTRASPLINE_MARGIN)
}
fn ut_near(a: Bp, b: Bp) -> bool {
    bp_within(a, b, UTMARGIN)
}
fn len_sq(v: Bp) -> f64 {
    v.x * v.x + v.y * v.y
}
fn dist(a: Bp, b: Bp) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    (dx * dx + dy * dy).sqrt()
}
fn rev(v: Bp) -> Bp {
    Bp::new(-v.x, -v.y)
}
fn rev_if(t: bool, v: Bp) -> Bp {
    if t {
        rev(v)
    } else {
        v
    }
}
fn add(a: Bp, b: Bp) -> Bp {
    Bp::new(a.x + b.x, a.y + b.y)
}
fn sub(a: Bp, b: Bp) -> Bp {
    Bp::new(a.x - b.x, a.y - b.y)
}
fn scale(v: Bp, f: f64) -> Bp {
    Bp::new(f * v.x, f * v.y)
}
fn avg(a: Bp, b: Bp) -> Bp {
    Bp::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)
}
fn dot(a: Bp, b: Bp) -> f64 {
    a.x * b.x + a.y * b.y
}
fn cross(a: Bp, b: Bp) -> f64 {
    a.x * b.y - a.y * b.x
}
fn is_uninit(b: Bp) -> bool {
    b.x == f64::NEG_INFINITY && b.y == f64::INFINITY
}
fn ccw90(v: Bp) -> Bp {
    Bp::new(-v.y, v.x)
}
fn cw90(v: Bp) -> Bp {
    Bp::new(v.y, -v.x)
}
fn neg(v: Bp) -> Bp {
    Bp::new(v.x, -v.y)
}
fn norm_angle(a: f64) -> f64 {
    if a > PI {
        a - 2.0 * PI
    } else if a <= -PI {
        a + 2.0 * PI
    } else {
        a
    }
}

/// MakeUTanVec.
fn make_utan(x: f64, y: f64) -> Bp {
    let len = x * x + y * y;
    if len != 0.0 {
        let len = len.sqrt();
        Bp::new(x / len, y / len)
    } else {
        Bp::new(0.0, 0.0)
    }
}
fn norm_vec(v: Bp) -> Bp {
    make_utan(v.x, v.y)
}

/// UTanVecGreater.
fn utan_greater(a: Bp, b: Bp) -> bool {
    if a.y >= 0.0 {
        if b.y < 0.0 {
            return true;
        }
        return a.x < b.x && !ut_near(a, b);
    }
    if b.y >= 0.0 {
        return false;
    }
    a.x > b.x && !ut_near(a, b)
}

/// UTanVecsSequent.
fn utan_sequent(mut ut1: Bp, ut2: Bp, mut ut3: Bp, ccw: bool) -> bool {
    if ut_near(ut1, ut2) {
        return true;
    }
    if ut_near(ut2, ut3) || ut_near(ut1, ut3) {
        return false;
    }
    if ccw {
        std::mem::swap(&mut ut1, &mut ut3);
    }
    if utan_greater(ut1, ut3) {
        utan_greater(ut1, ut2) && utan_greater(ut2, ut3)
    } else {
        (utan_greater(ut1, ut2) && utan_greater(ut3, ut2)) || (utan_greater(ut2, ut1) && utan_greater(ut2, ut3))
    }
}

/// JointBendsCW.
fn joint_bends_cw(r: Bp, v: Bp) -> bool {
    let c = r.x * v.y - r.y * v.x;
    if real_within(c, 0.0, UTMARGIN) {
        return false;
    }
    c > 0.0
}

/// LineSameSide.
fn line_same_side(l1: Bp, l2: Bp, p: Bp, r: Bp, on_line_ok: bool) -> bool {
    let tp = (l2.x - l1.x) * (p.y - l1.y) - (p.x - l1.x) * (l2.y - l1.y);
    let tr = (l2.x - l1.x) * (r.y - l1.y) - (r.x - l1.x) * (l2.y - l1.y);
    if real_within(tp, 0.0, 1e-5) {
        return on_line_ok;
    }
    if on_line_ok && real_within(tp, 0.0, 1.0) {
        return true;
    }
    tr.is_sign_negative() == tp.is_sign_negative()
}

fn project_point_on_line(p: Bp, lp: Bp, lut: Bp) -> Bp {
    let t = sub(p, lp);
    add(lp, scale(lut, dot(t, lut)))
}

/// CirclesTest.
fn circles_test(c1: Bp, r1: f64, c2: Bp, r2: f64) -> i32 {
    let c_dist = dist(c1, c2);
    if (c_dist - r1 - r2).abs() < 1e-3 {
        1
    } else if c_dist > r1 + r2 {
        0
    } else if c_dist < (r1 - r2).abs() {
        if r1 > r2 {
            -1
        } else {
            -2
        }
    } else {
        2
    }
}

fn line_circle_test(lp: Bp, lut: Bp, c1: Bp, r1: f64) -> i32 {
    let t = project_point_on_line(c1, lp, lut);
    let cl = dist(c1, t);
    if (cl - r1).abs() < 1e-3 {
        1
    } else if cl > r1 {
        0
    } else {
        2
    }
}

/// IntersectLinesSlopes: the lines through p1 along s1 and p2 along s2.
fn intersect_lines_slopes(p1: Bp, s1: Bp, p2: Bp, s2: Bp) -> Option<Bp> {
    let denom = s1.y * s2.x - s1.x * s2.y;
    if denom == 0.0 {
        return None;
    }
    if p1.x == p2.x && p1.y == p2.y {
        return Some(p1);
    }
    let x = (s1.y * s2.x * p1.x - s2.y * s1.x * p2.x + s2.x * s1.x * (p2.y - p1.y)) / denom;
    let y = if s1.x == 0.0 { s2.y * (x - p2.x) / s2.x + p2.y } else { s1.y * (x - p1.x) / s1.x + p1.y };
    if !(-16000.0..=16000.0).contains(&x) || !(-16000.0..=16000.0).contains(&y) {
        return None;
    }
    Some(Bp::new(x, y))
}

/// IntersectLines: the lines through l1a, l1b and l2a, l2b.
fn intersect_lines(l1a: Bp, l1b: Bp, l2a: Bp, l2b: Bp) -> Option<Bp> {
    super::intersect_lines(l1a, l1b, l2a, l2b)
}

/// PVPCircle.
fn pvp_circle(p1: Bp, ut1: Bp, p2: Bp) -> (i32, Bp, f64) {
    let cv1 = ccw90(ut1);
    let p3 = avg(p1, p2);
    let cv3 = ccw90(sub(p2, p1));
    let Some(c) = intersect_lines_slopes(p1, cv1, p3, cv3) else { return (0, Bp::default(), 0.0) };
    let cv3 = sub(p1, c);
    let r = len_sq(cv3).sqrt();
    (if dot(cv3, cv1) < 0.0 { -1 } else { 1 }, c, r)
}

fn closer_point(r: Bp, p1: Bp, p2: Bp) -> Bp {
    if len_sq(sub(p1, r)) > len_sq(sub(p2, r)) {
        p2
    } else {
        p1
    }
}

fn closer_intersection(p1: Bp, p2: Bp, i1: Bp, i2: Bp, refp: Bp) -> Bp {
    if line_same_side(p1, p2, i1, refp, false) {
        if line_same_side(p1, p2, i2, refp, false) {
            closer_point(p1, i1, i2)
        } else {
            i1
        }
    } else {
        i2
    }
}

fn intersect_line_circle(lp: Bp, lut: Bp, c1: Bp, r1: f64) -> (Bp, Bp) {
    let pp = project_point_on_line(c1, lp, lut);
    let t = sub(c1, pp);
    let sqdiff = r1 * r1 - len_sq(t);
    if sqdiff.abs() < 1e-4 {
        return (pp, pp);
    }
    let perp = scale(lut, sqdiff.sqrt());
    (add(pp, perp), sub(pp, perp))
}

fn intersect_circles(c1: Bp, r1: f64, c2: Bp, r2: f64) -> (Bp, Bp) {
    let c_dist = dist(c1, c2);
    let (r2s, r1s) = (r2 * r2, r1 * r1);
    let cds = c_dist * c_dist;
    let t1 = add(scale(sub(c1, c2), (r2s - r1s) / (2.0 * cds)), avg(c2, c1));
    let tmp = 2.0 * (r2s + r1s) / cds - (r2s - r1s).powf(2.0) / (cds * cds) - 1.0;
    if real_within(tmp, 0.0, 1e-8) {
        return (t1, BPUNINIT);
    }
    let t2 = scale(Bp::new(c1.y - c2.y, c2.x - c1.x), tmp.sqrt() / 2.0);
    (add(t1, t2), sub(t1, t2))
}

fn line_dist(l1: Bp, l2: Bp, p: Bp) -> f64 {
    ((l2.y - l1.y) * p.x - (l2.x - l1.x) * p.y + l2.x * l1.y - l2.y * l1.x).abs() / dist(l1, l2)
}

fn adjust_line_circle(lp: Bp, lut: Bp, cp1: Bp, cv1: Bp) -> f64 {
    let d_ = cross(lut, sub(lp, cp1));
    let e = cross(cv1, lut);
    let a = 1.0 - e * e;
    let b = -2.0 * d_ * e;
    let c = -d_ * d_;
    let mut d = b * b - 4.0 * a * c;
    if (d * a * a).abs() < 1e-4 {
        d = 0.0;
    } else {
        d = d.sqrt();
    }
    let mut r = (-b + d) / (2.0 * a);
    if r < 0.0 {
        r = (-b - d) / (2.0 * a);
    }
    r
}

fn adjust_circles(cp1: Bp, cv1: Bp, r1: &mut f64, cp2: Bp, cv2: Bp, r2: &mut f64, ins: bool) {
    let fac = if ins { -1.0 } else { 1.0 };
    let a_ = add(sub(cp1, cp2), sub(scale(cv1, *r1), scale(cv2, *r2)));
    let b_ = sub(scale(cv1, fac), cv2);
    let c_ = *r1 + *r2 * fac;
    let d_ = 2.0 * fac;
    let a = len_sq(b_) - d_ * d_;
    let b = 2.0 * (dot(a_, b_) - c_ * d_);
    let c = len_sq(a_) - c_ * c_;
    let mut d = b * b - 4.0 * a * c;
    if (d * a * a).abs() < 1e-4 {
        d = 0.0;
    } else {
        d = d.sqrt();
    }
    let mut e = (-b + d) / (2.0 * a);
    if e < 0.0 {
        e = (-b - d) / (2.0 * a);
    }
    *r1 += fac * e;
    *r2 += e;
}

fn svg_arc_clip(lp: Bp, lut: Bp, center: Bp, r: f64, p1: Bp, p2: Bp, pr: Bp) -> Bp {
    if line_circle_test(lp, lut, center, r) > 0 {
        let (i, i2) = intersect_line_circle(lp, lut, center, r);
        let i = closer_point(lp, i, i2);
        if !line_same_side(p1, p2, i, pr, false) {
            return p1;
        }
        i
    } else {
        p1
    }
}

fn arc_clip(center: Bp, r: f64, neg: bool, p: Bp, i: Bp, clip_ratio: f64) -> Bp {
    let s = if neg { -1.0 } else { 1.0 };
    let start_angle = (p.y - center.y).atan2(p.x - center.x);
    let end_angle = (i.y - center.y).atan2(i.x - center.x);
    let mut angle_diff = norm_angle(s * (end_angle - start_angle));
    if angle_diff < 0.0 {
        angle_diff += 2.0 * PI;
    }
    let end_angle = norm_angle(start_angle + s * angle_diff * clip_ratio);
    add(center, scale(Bp::new(end_angle.cos(), end_angle.sin()), r))
}

/// CalcExtend.
fn calc_extend(refp: Bp, ut: Bp, op1: Bp, op2: Bp, min: f64) -> (Bp, Bp) {
    let mut extra = 0.0;
    let (cop1, cop2) = (add(op1, ut), add(op2, ut));
    let mut clip1 = add(refp, scale(ut, min));
    let cliput = cw90(ut);
    let mut clip2 = add(clip1, cliput);
    if !line_same_side(clip1, clip2, op1, refp, false) {
        extra = line_dist(clip1, clip2, op1);
    }
    if !line_same_side(clip1, clip2, op2, refp, false) {
        let tmp = line_dist(clip1, clip2, op2);
        if tmp > extra {
            extra = tmp;
        }
    }
    if extra > 0.0 {
        clip1 = add(refp, scale(ut, min + extra));
        clip2 = add(clip1, cliput);
    }
    let np1 = intersect_lines(op1, cop1, clip1, clip2).unwrap_or(op1);
    let np2 = intersect_lines(op2, cop2, clip1, clip2).unwrap_or(op2);
    (np1, np2)
}

// ------------------------------------------------------------ complex

#[derive(Clone, Copy, Debug)]
struct Cx {
    re: f64,
    im: f64,
}

impl Cx {
    fn new(re: f64, im: f64) -> Cx {
        Cx { re, im }
    }
    fn add(self, o: Cx) -> Cx {
        Cx::new(self.re + o.re, self.im + o.im)
    }
    fn sub(self, o: Cx) -> Cx {
        Cx::new(self.re - o.re, self.im - o.im)
    }
    fn mul(self, o: Cx) -> Cx {
        Cx::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
    fn scale(self, f: f64) -> Cx {
        Cx::new(self.re * f, self.im * f)
    }
    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }
    /// csqrt's principal root.
    fn sqrt(self) -> Cx {
        if self.re == 0.0 && self.im == 0.0 {
            return Cx::new(0.0, self.im);
        }
        let t = ((self.re.abs() + self.abs()) / 2.0).sqrt();
        if self.re >= 0.0 {
            Cx::new(t, self.im / (2.0 * t))
        } else {
            Cx::new(self.im.abs() / (2.0 * t), t.copysign(self.im))
        }
    }
}

// ------------------------------------------------------- the nib corners

#[derive(Clone, Copy, Debug)]
struct NibCorner {
    on_nib: Pid,
    utv: [Bp; 2],
    linear: bool,
}

const NC_IN: usize = 0;
const NC_OUT: usize = 1;

fn n_next(n: usize, i: usize) -> usize {
    (i + 1) % n
}
fn n_prev(n: usize, i: usize) -> usize {
    (n + i - 1) % n
}

#[derive(Clone, Copy, Debug, Default)]
struct NibOffset {
    utanvec: Bp,
    nci: [usize; 2],
    off: [Bp; 2],
    nt: f64,
    at_line: bool,
    curve: bool,
    reversed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NibType {
    Ellip,
    Rect,
    Convex,
}

struct Ctx {
    nibtype: NibType,
    join: Join,
    cap: Cap,
    rmov: Rmov,
    joinlimit: f64,
    extendcap: f64,
    acctarget: f64,
    nib: Ss,
    nibcorners: Vec<NibCorner>,
    pseudo_origin: Bp,
    log_maxdim: f64,
    jlrelative: bool,
    ecrelative: bool,
    remove_inner: bool,
    remove_outer: bool,
    ratio_al: bool,
    contour_was_ccw: bool,
}

impl Ctx {
    fn n(&self) -> usize {
        self.nibcorners.len()
    }
}

/// An output contour being built: `first` is unset until the first point.
#[derive(Clone, Copy, Debug)]
struct Cur {
    first: Option<Pid>,
    last: Pid,
}

fn spline1_tan(s: &Spline1, t: f64) -> f64 {
    (3.0 * s.a).mul_add(t, 2.0 * s.b).mul_add(t, s.c)
}

impl Splines {
    // -------------------------------------------------- spline queries

    fn pval(&self, s: Sid, t: f64) -> Bp {
        Bp::new(self.s[s].s[0].at(t), self.s[s].s[1].at(t))
    }
    fn ptan(&self, s: Sid, t: f64) -> Bp {
        Bp::new(spline1_tan(&self.s[s].s[0], t), spline1_tan(&self.s[s].s[1], t))
    }

    /// SplineIsLinearish.
    fn is_linearish(&mut self, s: Sid) -> bool {
        if self.is_linear(s) {
            return true;
        }
        let (sp, ep) = (self.p[self.s[s].from].me, self.p[self.s[s].to].me);
        let (ldx, ldy) = (ep.x - sp.x, ep.y - sp.y);
        let ln = (ldy * ldy + ldx * ldx).sqrt();
        let mut dmax = 0.0f64;
        for cp in [self.p[self.s[s].from].nextcp, self.p[self.s[s].to].prevcp] {
            let d = (ldy * cp.x - ldx * cp.y + ep.x * sp.y - ep.y * sp.x).abs() / ln;
            if d > dmax {
                dmax = d;
            }
        }
        ln / dmax >= 1000.0
    }

    /// SplineUTanVecAt.
    fn utan_at(&mut self, s: Sid, mut t: f64) -> Bp {
        let raw = if self.is_linearish(s) {
            sub(self.p[self.s[s].to].me, self.p[self.s[s].from].me)
        } else {
            let (f, to) = (&self.p[self.s[s].from], &self.p[self.s[s].to]);
            if real_within(t, 0.0, UTRETRY) && bp_within(f.me, f.nextcp, 1e-13) {
                t = UTRETRY;
            } else if real_within(t, 1.0, UTRETRY) && bp_within(to.me, to.prevcp, 1e-13) {
                t = 1.0 - UTRETRY;
            }
            let mut raw = self.ptan(s, t);
            if raw.x == 0.0 && raw.y == 0.0 {
                raw = self.ptan(s, if t + UTRETRY <= 1.0 { t + UTRETRY } else { t - UTRETRY });
            }
            raw
        };
        make_utan(raw.x, raw.y)
    }

    /// SplineSolveForUTanVec.
    fn solve_for_utan(&mut self, s: Sid, ut: Bp, min_t: f64, picky: bool) -> f64 {
        if self.is_linear(s) {
            return -1.0;
        }
        if min_t < 0.0 && ut_near(ut, self.utan_at(s, 0.0)) {
            return 0.0;
        }
        let roty = |p: Bp| -ut.y * p.x + ut.x * p.y;
        let zcheck = |v: f64| if real_within(v, 0.0, 1e-10) { 0.0 } else { v };
        let (f, to) = (self.p[self.s[s].from].clone(), self.p[self.s[s].to].clone());
        let mut ys = Spline1 { d: roty(f.me), ..Default::default() };
        let yto = roty(to.me);
        if self.s[s].order2 {
            ys.c = zcheck(2.0 * (roty(f.nextcp) - ys.d));
            ys.b = zcheck(yto - ys.d - ys.c);
            ys.a = 0.0;
        } else {
            let tmp = roty(f.nextcp);
            ys.c = zcheck(3.0 * (tmp - ys.d));
            ys.b = zcheck(3.0 * (roty(to.prevcp) - tmp) - ys.c);
            ys.a = zcheck(yto - ys.d - ys.c - ys.b);
        }
        if ys.a != 0.0 && (within_rounding(ys.a + ys.d, ys.d, 16.0) || within_rounding(ys.a + yto, yto, 16.0)) {
            ys.a = 0.0;
        }
        let (te1, te2) = find_extrema(&ys);
        if te1 != -1.0 && te1 > min_t + 1e-9 && ut_near(ut, self.utan_at(s, te1)) {
            return te1;
        }
        if te2 != -1.0 && te2 > min_t + 1e-9 && ut_near(ut, self.utan_at(s, te2)) {
            return te2;
        }
        if min_t + UTRETRY < 1.0 && ut_near(ut, self.utan_at(s, 1.0)) {
            return 1.0;
        }
        if picky {
            return -1.0;
        }
        if te1 != -1.0 && te1 > min_t + 1e-9 && bp_within(ut, self.utan_at(s, te1), UTSOFTMARGIN) {
            return te1;
        }
        if te2 != -1.0 && te2 > min_t + 1e-9 && bp_within(ut, self.utan_at(s, te2), UTSOFTMARGIN) {
            return te2;
        }
        if min_t + UTRETRY < 1.0 && bp_within(ut, self.utan_at(s, 1.0), UTSOFTMARGIN) {
            return 1.0;
        }
        -1.0
    }

    /// SplineTurningCCWAt.
    fn turning_ccw_at(&self, s: Sid, t: f64) -> bool {
        let mut tmp = self.second_derivative(s, t);
        if real_within(tmp, 0.0, 1e-9) {
            tmp = self.second_derivative(s, if t + 1e-8 <= 1.0 { t + 1e-8 } else { t - 1e-8 });
        }
        tmp > 0.0
    }

    /// SplineCurvature.
    fn curvature(&self, s: Option<Sid>, t: f64) -> f64 {
        let Some(s) = s else { return CURVATURE_ERROR };
        let [x, y] = self.s[s].s;
        let dxdt = (3.0 * x.a * t + 2.0 * x.b) * t + x.c;
        let dydt = (3.0 * y.a * t + 2.0 * y.b) * t + y.c;
        let d2xdt2 = 6.0 * x.a * t + 2.0 * x.b;
        let d2ydt2 = 6.0 * y.a * t + 2.0 * y.b;
        let denom = (dxdt * dxdt + dydt * dydt).powf(1.5);
        let numer = dxdt * d2ydt2 - dydt * d2xdt2;
        if numer == 0.0 {
            return 0.0;
        }
        if denom == 0.0 {
            return CURVATURE_ERROR;
        }
        numer / denom
    }

    /// SplineMinDistanceToPoint.
    fn min_distance_to_point(&self, s: Sid, p: Bp) -> f64 {
        let [x, y] = self.s[s].s;
        let off = [x.d - p.x, y.d - p.y];
        let mut w = [0.0f64; 7];
        w[6] = x.a * x.a + y.a * y.a;
        w[5] = 2.0 * (x.a * x.b + y.a * y.b);
        w[4] = x.b * x.b + 2.0 * (x.a * x.c) + y.b * y.b + 2.0 * (y.a * y.c);
        w[3] = 2.0 * (x.b * x.c + x.a * off[0] + y.b * y.c + y.a * off[1]);
        w[2] = x.c * x.c + 2.0 * (x.b * off[0]) + y.c * y.c + 2.0 * y.b * off[1];
        w[1] = 2.0 * (x.c * off[0] + y.c * off[1]);
        w[0] = off[0] * off[0] + off[1] * off[1];
        w[0] = w[1];
        w[1] = 2.0 * w[2];
        w[2] = 3.0 * w[3];
        w[3] = 4.0 * w[4];
        w[4] = 5.0 * w[5];
        w[5] = 6.0 * w[6];
        w[6] = 0.0;
        let poly5 = |t: f64| ((((w[5] * t + w[4]) * t + w[3]) * t + w[2]) * t + w[1]) * t + w[0];
        let poly3 = |t: f64| ((w[3] * t + w[2]) * t + w[1]) * t + w[0];
        let find_zero = |f: &dyn Fn(f64) -> f64, mut tlow: f64, mut thigh: f64| {
            let bot_negative = f(tlow) < 0.0;
            loop {
                let t = (thigh + tlow) / 2.0;
                if thigh == t || tlow == t {
                    return t;
                }
                let test = f(t);
                if test == 0.0 {
                    return t;
                }
                if bot_negative == (test < 0.0) {
                    tlow = t;
                } else {
                    thigh = t;
                }
            }
        };
        if w[5] != 0.0 {
            let mut tzeros = Vec::new();
            let incr = 1.0 / 1024.0;
            let mut lasttest = w[0];
            let mut t = incr;
            while t <= 1.0 {
                let test = poly5(t);
                if test == 0.0 {
                    tzeros.push(t);
                } else {
                    if lasttest != 0.0 && (test > 0.0) != (lasttest > 0.0) {
                        let z = find_zero(&poly5, t - incr, t);
                        if z > 0.0 {
                            tzeros.push(z);
                        }
                    }
                }
                lasttest = test;
                t += incr;
            }
            let mut best = off[0] * off[0] + off[1] * off[1];
            let test = (x.a + x.b + x.c + off[0]) * (x.a + x.b + x.c + off[0]) + (y.a + y.b + y.c + off[1]) * (y.a + y.b + y.c + off[1]);
            if best > test {
                best = test;
            }
            for &z in &tzeros {
                let tx = ((x.a * z + x.b) * z + x.c) * z + off[0];
                let ty = ((y.a * z + y.b) * z + y.c) * z + off[1];
                let test = tx * tx + ty * ty;
                if best > test {
                    best = test;
                }
            }
            best.sqrt()
        } else if w[4] == 0.0 && w[3] != 0.0 {
            // FontForge's own arithmetic here, quirks included.
            let quad = [w[1], 2.0 * w[2], 3.0 * w[3]];
            let mut disc = -quad[1] * quad[1] - 4.0 * quad[2] * quad[0];
            let mut e = vec![0.0];
            if disc >= 0.0 {
                disc = disc.sqrt();
            }
            let mut t1 = (-w[1] - disc) / (2.0 * w[2]);
            let mut t2 = (-w[1] + disc) / (2.0 * w[2]);
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            if t1 > 0.0 && t1 < 1.0 {
                e.push(t1);
            }
            if t2 > 0.0 && t2 < 1.0 && t1 != t2 {
                e.push(t2);
            }
            e.push(1.0);
            let mut tzeros = Vec::new();
            for i in 1..e.len() {
                let z = find_zero(&poly3, e[i - 1], e[i]);
                if z > 0.0 {
                    tzeros.push(z);
                }
            }
            let mut best = off[0] * off[0] + off[1] * off[1];
            let test = (x.b + x.c + off[0]) * (x.b + x.c + off[0]) + (y.b + y.c + off[1]) * (y.b + y.c + off[1]);
            if best > test {
                best = test;
            }
            for &z in &tzeros {
                let tx = (x.b * z + x.c) * z + off[0];
                let ty = (y.b * z + y.c) * z + off[1];
                let test = tx * tx + ty * ty;
                if best > test {
                    best = test;
                }
            }
            best.sqrt()
        } else if w[2] == 0.0 && w[1] != 0.0 {
            let t = -w[0] / w[1];
            let mut best = off[0] * off[0] + off[1] * off[1];
            let test = (x.c + off[0]) * (x.c + off[0]) + (y.c + off[1]) * (y.c + off[1]);
            if best > test {
                best = test;
            }
            if t > 0.0 && t < 1.0 {
                let test = (x.c * t + off[0]) * (x.c * t + off[0]) + (y.c * t + off[1]) * (y.c * t + off[1]);
                if best > test {
                    best = test;
                }
            }
            best.sqrt()
        } else if w[4] != 0.0 && w[3] != 0.0 && w[2] != 0.0 && w[1] != 0.0 {
            -1.0
        } else {
            (off[0] * off[0] + off[1] * off[1]).sqrt()
        }
    }

    // ------------------------------------------------- spline set tools

    fn new_point(&mut self, b: Bp) -> Pid {
        self.p.push(Sp::create(b));
        self.p.len() - 1
    }

    /// SplineSetLineTo.
    fn line_to(&mut self, cur: &mut Cur, xy: Bp) {
        let sp = self.new_point(xy);
        self.make3(cur.last, sp);
        cur.last = sp;
    }

    /// SplinePointListCopy of one contour.
    fn copy_set(&mut self, ss: Ss) -> Ss {
        let first = self.p.len();
        let mut map: Vec<(Pid, Pid)> = Vec::new();
        let mut sp = ss.first;
        loop {
            let mut q = self.p[sp].clone();
            q.next = None;
            q.prev = None;
            self.p.push(q);
            map.push((sp, self.p.len() - 1));
            let Some(n) = self.p[sp].next else { break };
            sp = self.s[n].to;
            if sp == ss.first {
                break;
            }
        }
        let find = |m: &[(Pid, Pid)], old: Pid| m.iter().find(|(o, _)| *o == old).map(|(_, n)| *n).expect("copied point");
        for &(old, new) in &map {
            if let Some(n) = self.p[old].next {
                let mut sl = self.s[n].clone();
                sl.from = new;
                sl.to = find(&map, sl.to);
                self.s.push(sl);
                let sid = self.s.len() - 1;
                self.p[new].next = Some(sid);
                let to = self.s[sid].to;
                self.p[to].prev = Some(sid);
            }
        }
        Ss { first, last: find(&map, ss.last) }
    }

    fn set_points(&self, ss: Ss) -> Vec<Pid> {
        let mut out = Vec::new();
        let mut sp = ss.first;
        loop {
            out.push(sp);
            let Some(n) = self.p[sp].next else { break };
            sp = self.s[n].to;
            if sp == ss.first {
                break;
            }
        }
        out
    }

    fn set_splines(&self, ss: Ss) -> Vec<Sid> {
        let mut out = Vec::new();
        let mut s = self.p[ss.first].next;
        while let Some(sid) = s {
            if out.first() == Some(&sid) {
                break;
            }
            out.push(sid);
            s = self.p[self.s[sid].to].next;
        }
        out
    }

    /// SplinePointListTransformExtended(tpt_AllPoints,
    /// tpmask_dontTrimValues).
    fn transform_set(&mut self, ss: Ss, t: &[f64; 6]) {
        let tr = |p: Bp| Bp::new(t[0] * p.x + t[2] * p.y + t[4], t[1] * p.x + t[3] * p.y + t[5]);
        for sp in self.set_points(ss) {
            let p = &mut self.p[sp];
            p.me = tr(p.me);
            p.nextcp = if !p.nonextcp { tr(p.nextcp) } else { p.me };
            p.prevcp = if !p.noprevcp { tr(p.prevcp) } else { p.me };
            if p.pointtype == Pt::HvCurve && !((p.nextcp.x == p.me.x && p.prevcp.x == p.me.x && p.nextcp.y != p.me.y) || (p.nextcp.y == p.me.y && p.prevcp.y == p.me.y && p.nextcp.x != p.me.x)) {
                p.pointtype = Pt::Curve;
            }
        }
        for s in self.set_splines(ss) {
            self.refigure(s);
        }
    }

    /// SplineSetFindBounds on some contours.
    fn sets_find_bounds(&self, sets: &[Ss]) -> DBounds {
        let mut b = DBounds::default();
        for &ss in sets {
            let Some(n) = self.p[ss.first].next else { continue };
            if self.s[n].to == ss.first {
                continue;
            }
            let f = self.p[ss.first].me;
            if b.minx == 0.0 && b.maxx == 0.0 && b.miny == 0.0 && b.maxy == 0.0 {
                b = DBounds { minx: f.x, maxx: f.x, miny: f.y, maxy: f.y };
            } else {
                b.minx = b.minx.min(f.x);
                b.maxx = b.maxx.max(f.x);
                b.miny = b.miny.min(f.y);
                b.maxy = b.maxy.max(f.y);
            }
            for s in self.set_splines(ss) {
                let to = self.p[self.s[s].to].me;
                for i in 0..2 {
                    let sp1 = self.s[s].s[i];
                    let (mut min, mut max) = if i == 0 {
                        if to.x < b.minx {
                            b.minx = to.x;
                        }
                        if to.x > b.maxx {
                            b.maxx = to.x;
                        }
                        (b.minx, b.maxx)
                    } else {
                        if to.y < b.miny {
                            b.miny = to.y;
                        }
                        if to.y > b.maxy {
                            b.maxy = to.y;
                        }
                        (b.miny, b.maxy)
                    };
                    let mut take = |t: f64, v: f64| {
                        if t > 0.0 && t < 1.0 {
                            if v < min {
                                min = v;
                            }
                            if v > max {
                                max = v;
                            }
                        }
                    };
                    if sp1.a != 0.0 {
                        let d = 4.0 * sp1.b * sp1.b - 12.0 * sp1.a * sp1.c;
                        if d >= 0.0 {
                            let d = d.sqrt();
                            let t = (-2.0 * sp1.b + d) / (6.0 * sp1.a);
                            take(t, sp1.at(t));
                            let t = (-2.0 * sp1.b - d) / (6.0 * sp1.a);
                            take(t, sp1.at(t));
                        }
                    } else if sp1.b != 0.0 {
                        let t = -sp1.c / (2.0 * sp1.b);
                        take(t, (sp1.b * t + sp1.c) * t + sp1.d);
                    }
                    if i == 0 {
                        b.minx = min;
                        b.maxx = max;
                    } else {
                        b.miny = min;
                        b.maxy = max;
                    }
                }
            }
        }
        b
    }

    /// Runs `f` with `sets` as the only contours, returning the contours
    /// it leaves; the arena's own contour list is restored.
    fn with_sets(&mut self, sets: Vec<Ss>, f: impl FnOnce(&mut Splines)) -> Vec<Ss> {
        let saved = std::mem::replace(&mut self.sets, sets.into_iter().map(Some).collect());
        f(self);
        let out = std::mem::replace(&mut self.sets, saved);
        out.into_iter().flatten().collect()
    }

    /// SplineSetsCorrect on some contours (the model's Correct Direction).
    fn sets_correct(&mut self, sets: Vec<Ss>) -> Vec<Ss> {
        let contours: Vec<Contour> = sets.iter().map(|&ss| self.set_contour(ss)).collect();
        let mut g = crate::font::Glyph { contours: contours.clone(), ..Default::default() };
        crate::ops::ff_correct_direction(&mut g);
        sets.into_iter()
            .zip(contours.iter().zip(&g.contours))
            .map(|(mut ss, (b, a))| {
                if b != a {
                    self.reverse_set(&mut ss);
                }
                ss
            })
            .collect()
    }

    // --------------------------------------------------------- the nib

    /// UnitShape.
    fn unit_shape(&mut self, n: i32) -> Ss {
        if n >= 3 || n <= -3 {
            let mut n = n;
            let mut angle = 2.0 * PI / (2.0 * n as f64);
            let mut factor = 1.0;
            if n < 0 {
                angle = -angle;
                n = -n;
                factor = 1.0 / angle.cos();
            }
            angle -= PI / 2.0;
            let first = self.new_point(Bp::new(factor * angle.cos(), factor * angle.sin()));
            self.p[first].pointtype = Pt::Corner;
            let mut sp1 = first;
            for i in 1..n {
                let a = 2.0 * PI / (2.0 * n as f64) + i as f64 * 2.0 * PI / n as f64 - PI / 2.0;
                let sp2 = self.new_point(Bp::new(factor * a.cos(), factor * a.sin()));
                self.p[sp2].pointtype = Pt::Corner;
                self.make3(sp1, sp2);
                sp1 = sp2;
            }
            self.make3(sp1, first);
            let mut ss = Ss { first, last: first };
            self.reverse_set(&mut ss);
            ss
        } else if n != 0 {
            const SQUARE: [(f64, f64); 4] = [(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)];
            let first = self.new_point(Bp::new(SQUARE[0].0, SQUARE[0].1));
            self.p[first].pointtype = Pt::Corner;
            let mut sp1 = first;
            for &(x, y) in &SQUARE[1..] {
                let sp2 = self.new_point(Bp::new(x, y));
                self.p[sp2].pointtype = Pt::Corner;
                self.make3(sp1, sp2);
                sp1 = sp2;
            }
            self.make3(sp1, first);
            Ss { first, last: first }
        } else {
            const CIRCLE: [((f64, f64), (f64, f64), (f64, f64)); 4] = [
                ((-1.0, 0.0), (-1.0, -CIRCOFF), (-1.0, CIRCOFF)),
                ((0.0, 1.0), (-CIRCOFF, 1.0), (CIRCOFF, 1.0)),
                ((1.0, 0.0), (1.0, CIRCOFF), (1.0, -CIRCOFF)),
                ((0.0, -1.0), (CIRCOFF, -1.0), (-CIRCOFF, -1.0)),
            ];
            let mk = |sp: &mut Splines, i: usize| {
                let (me, pc, nc) = CIRCLE[i];
                let p = sp.new_point(Bp::new(me.0, me.1));
                sp.p[p].pointtype = Pt::Curve;
                sp.p[p].prevcp = Bp::new(pc.0, pc.1);
                sp.p[p].nextcp = Bp::new(nc.0, nc.1);
                p
            };
            let first = mk(self, 0);
            let mut sp1 = first;
            for i in 1..4 {
                let sp2 = mk(self, i);
                self.make3(sp1, sp2);
                sp1 = sp2;
            }
            self.make3(sp1, first);
            Ss { first, last: first }
        }
    }

    /// NibIsValid.
    fn nib_is_valid(&mut self, ss: Ss) -> ShapeType {
        let Some(prev) = self.p[ss.first].prev else { return ShapeType::NotClosed };
        if self.is_clockwise(ss) != 1 {
            return ShapeType::Ccw;
        }
        let first_next = self.p[ss.first].next.expect("closed");
        if self.s[first_next].order2 {
            return ShapeType::Quadratic;
        }
        let (pf, pt) = (self.p[self.s[prev].from].me, self.p[self.s[prev].to].me);
        let mut last_angle = (pt.y - pf.y).atan2(pt.x - pf.x);
        let mut lref_cp = if self.is_linear(prev) { pf } else { self.p[self.s[prev].to].prevcp };
        let mut s = first_next;
        let mut n = 1;
        let mut anglesum = 0.0;
        loop {
            let (f, t) = (self.p[self.s[s].from].me, self.p[self.s[s].to].me);
            if bp_within(f, t, 1e-2) {
                return ShapeType::TinySpline;
            }
            let angle = (t.y - f.y).atan2(t.x - f.x);
            if real_within(angle, last_angle, 1e-4) {
                return ShapeType::PointOnEdge;
            }
            let d = norm_angle(last_angle - angle);
            if d < 0.0 {
                return ShapeType::CcwTurn;
            }
            anglesum += d;
            last_angle = angle;
            s = self.p[self.s[s].to].next.expect("closed");
            if s == first_next {
                break;
            }
            n += 1;
        }
        if n < 3 {
            return ShapeType::TooFewPoints;
        }
        if !real_within(anglesum, 2.0 * PI, 1e-1) {
            return ShapeType::SelfIntersects;
        }
        loop {
            if self.is_linear(s) {
                lref_cp = self.p[self.s[s].from].me;
            } else {
                let (from, to) = (self.p[self.s[s].from].clone(), self.p[self.s[s].to].clone());
                if from.nonextcp || bp_near(from.nextcp, from.me) || to.noprevcp || bp_near(to.prevcp, to.me) {
                    return ShapeType::HalfLinear;
                }
                let fprev = self.p[self.pfrom(self.s[s].from)].me;
                if line_same_side(from.me, to.me, from.nextcp, fprev, false) {
                    return ShapeType::BadCpR1;
                }
                if !line_same_side(lref_cp, from.me, from.nextcp, to.me, true) {
                    return ShapeType::BadCpR2;
                }
                if !line_same_side(to.me, to.prevcp, from.nextcp, from.me, true) {
                    return ShapeType::BadCpR3;
                }
                let tnext = self.p[self.nto(self.s[s].to)].me;
                if line_same_side(from.me, to.me, to.prevcp, tnext, false) {
                    return ShapeType::BadCpR1;
                }
                if !line_same_side(to.me, tnext, to.prevcp, from.me, true) {
                    return ShapeType::BadCpR2;
                }
                if !line_same_side(from.me, from.nextcp, to.prevcp, to.me, true) {
                    return ShapeType::BadCpR3;
                }
                lref_cp = to.prevcp;
            }
            s = self.p[self.s[s].to].next.expect("closed");
            if s == first_next {
                break;
            }
        }
        ShapeType::Convex
    }

    /// BuildNibCorners.
    fn build_nib_corners(&mut self, nib: Ss) -> Vec<NibCorner> {
        let mut nc = Vec::new();
        let mut max_i: Option<usize> = None;
        let mut max_angle = UTMIN;
        let mut sp = nib.first;
        loop {
            let (prev, next) = (self.p[sp].prev.expect("closed nib"), self.p[sp].next.expect("closed nib"));
            let linear = self.is_linear(next);
            let uin = self.utan_at(prev, 1.0);
            let mut uout = self.utan_at(next, 0.0);
            if joint_bends_cw(uin, uout) {
                uout = uin;
            }
            if utan_greater(uin, max_angle) || ut_near(uin, max_angle) {
                max_i = Some(nc.len());
                max_angle = uin;
            }
            nc.push(NibCorner { on_nib: sp, utv: [uin, uout], linear });
            sp = self.s[next].to;
            if sp == nib.first {
                break;
            }
        }
        let k = max_i.expect("a nib corner");
        nc.rotate_left(k);
        nc
    }

    // ------------------------------------------------------ offsets

    fn spline_offset_at(&mut self, c: &Ctx, s: Sid, t: f64, is_right: bool) -> Bp {
        let xy = self.pval(s, t);
        let is_ccw = self.turning_ccw_at(s, t);
        let ut = self.utan_at(s, t);
        let no = self.calc_nib_offset(&c.nibcorners, ut, is_right, None);
        add(xy, no.off[is_ccw as usize])
    }

    /// _CalcNibOffset.
    fn calc_nib_offset(&mut self, nc: &[NibCorner], ut: Bp, reverse: bool, hint: Option<usize>) -> NibOffset {
        let n = nc.len();
        let mut no = NibOffset { utanvec: ut, ..Default::default() };
        let ut = if reverse {
            no.reversed = true;
            rev(ut)
        } else {
            ut
        };
        let nci = index_for_utan(nc, ut, hint);
        no.nci = [nci, nci];
        let (ncpi, ncni) = (n_prev(n, nci), n_next(n, nci));
        if nc[nci].linear && ut_near(ut, nc[ncni].utv[NC_IN]) && ut_near(ut, nc[nci].utv[NC_IN]) {
            no.nt = 0.0;
            no.off[1] = self.p[nc[nci].on_nib].me;
            no.off[0] = self.p[nc[ncni].on_nib].me;
            no.nci[0] = ncni;
            no.at_line = true;
            no.curve = false;
        } else if nc[ncpi].linear && ut_near(ut, nc[ncpi].utv[NC_OUT]) {
            no.nt = 0.0;
            no.off[1] = self.p[nc[ncpi].on_nib].me;
            no.nci[1] = ncpi;
            no.off[0] = self.p[nc[nci].on_nib].me;
            no.at_line = true;
            no.curve = false;
        } else if utan_sequent(nc[nci].utv[NC_IN], ut, nc[nci].utv[NC_OUT], false) || ut_near(ut, nc[nci].utv[NC_OUT]) {
            no.nt = 0.0;
            let me = self.p[nc[nci].on_nib].me;
            no.off = [me, me];
            no.curve = false;
        } else {
            let ns = self.p[nc[nci].on_nib].next.expect("closed nib");
            no.nt = self.solve_for_utan(ns, ut, 0.0, false);
            if no.nt < 0.0 {
                no.nt = if len_sq(sub(nc[nci].utv[NC_OUT], ut)) < len_sq(sub(nc[ncni].utv[NC_IN], ut)) { 0.0 } else { 1.0 };
            }
            let v = self.pval(ns, no.nt);
            no.off = [v, v];
            no.curve = true;
        }
        no
    }

    /// SplineStrokeNextAngle.
    fn next_angle(&self, c: &Ctx, ut: Bp, is_ccw: bool, curved: &mut bool, reverse: bool, hint: Option<usize>) -> Bp {
        let nc = &c.nibcorners;
        let n = c.n();
        let ut = rev_if(reverse, ut);
        let mut nci = index_for_utan(nc, ut, hint);
        let ncni = n_next(n, nci);
        let ncpi = n_prev(n, nci);
        let inout;
        if ut_near(ut, nc[nci].utv[NC_IN]) {
            if is_ccw {
                if ut_near(nc[nci].utv[NC_IN], nc[ncpi].utv[NC_OUT]) {
                    if ut_near(nc[nci].utv[NC_IN], nc[ncpi].utv[NC_IN]) {
                        *curved = true;
                        inout = NC_OUT;
                        nci = n_prev(n, ncpi);
                    } else {
                        inout = NC_IN;
                        *curved = false;
                        nci = ncpi;
                    }
                } else {
                    inout = NC_OUT;
                    *curved = true;
                    nci = ncpi;
                }
            } else if ut_near(nc[nci].utv[NC_IN], nc[nci].utv[NC_OUT]) {
                if ut_near(nc[nci].utv[NC_IN], nc[ncni].utv[NC_IN]) {
                    inout = NC_OUT;
                    *curved = true;
                } else {
                    inout = NC_IN;
                    *curved = !nc[nci].linear;
                }
                nci = ncni;
            } else {
                inout = NC_OUT;
                *curved = false;
            }
        } else if ut_near(ut, nc[nci].utv[NC_OUT]) {
            if is_ccw {
                inout = NC_IN;
                *curved = false;
            } else {
                if ut_near(nc[nci].utv[NC_OUT], nc[ncni].utv[NC_IN]) {
                    inout = NC_OUT;
                    *curved = !nc[ncni].linear;
                } else {
                    inout = NC_IN;
                    *curved = true;
                }
                nci = ncni;
            }
        } else if utan_sequent(nc[nci].utv[NC_IN], ut, nc[nci].utv[NC_OUT], false) {
            inout = if is_ccw { NC_IN } else { NC_OUT };
            *curved = false;
        } else {
            if is_ccw {
                inout = NC_OUT;
            } else {
                nci = ncni;
                inout = NC_IN;
            }
            *curved = true;
        }
        rev_if(reverse, nc[nci].utv[inout])
    }

    // ------------------------------------------------ spline copying

    /// AppendCubicSplinePortion.
    fn append_portion(&mut self, s: Sid, t_fm: f64, t_to: f64, tailp: Pid) -> Pid {
        if real_within(t_fm, t_to, 1e-4) {
            return tailp;
        }
        let (u_fm, u_to) = (1.0 - t_fm, 1.0 - t_to);
        let (f, t) = (self.p[self.s[s].from].clone(), self.p[self.s[s].to].clone());
        let q = |k: usize, a: Bp, b: Bp, c: Bp, u: f64, tt: f64| a.get(k) * u * u + b.get(k) * 2.0 * tt * u + c.get(k) * tt * tt;
        let mut qf = Bp::default();
        let mut qcf = Bp::default();
        let mut qct = Bp::default();
        let mut qt = Bp::default();
        for k in 0..2 {
            qf.set(k, q(k, f.me, f.nextcp, t.prevcp, u_fm, t_fm));
            qcf.set(k, q(k, f.me, f.nextcp, t.prevcp, u_to, t_to));
            qct.set(k, q(k, f.nextcp, t.prevcp, t.me, u_fm, t_fm));
            qt.set(k, q(k, f.nextcp, t.prevcp, t.me, u_to, t_to));
        }
        let tm = self.p[tailp].me;
        let v = Bp::new(tm.x - (qf.x * u_fm + qct.x * t_fm), tm.y - (qf.y * u_fm + qct.y * t_fm));
        let sp = self.new_point(Bp::new(qcf.x * u_to + qt.x * t_to + v.x, qcf.y * u_to + qt.y * t_to + v.y));
        self.p[tailp].nextcp = Bp::new(qf.x * u_to + qct.x * t_to + v.x, qf.y * u_to + qct.y * t_to + v.y);
        self.p[sp].prevcp = Bp::new(qcf.x * u_fm + qt.x * t_fm + v.x, qcf.y * u_fm + qt.y * t_fm + v.y);
        let ns = self.make3(tailp, sp);
        if self.is_linear(ns) {
            self.p[tailp].nextcp = self.p[tailp].me;
            self.p[sp].prevcp = self.p[sp].me;
            self.refigure(ns);
        }
        sp
    }

    /// AppendCubicSplineSetPortion.
    #[allow(clippy::too_many_arguments)]
    fn append_set_portion(&mut self, mut spline_fm: Sid, mut t_fm: f64, mut spline_to: Sid, mut t_to: f64, mut tailp: Pid, backward: bool) -> Pid {
        if backward && real_within(t_fm, 0.0, 1e-4) && spline_fm != spline_to {
            t_fm = 1.0;
            spline_fm = self.p[self.s[spline_fm].from].prev.expect("closed");
        } else if !backward && real_within(t_fm, 1.0, 1e-4) && spline_fm != spline_to {
            t_fm = 0.0;
            spline_fm = self.p[self.s[spline_fm].to].next.expect("closed");
        }
        if backward && real_within(t_to, 1.0, 1e-4) && spline_fm != spline_to {
            t_to = 0.0;
            spline_to = self.p[self.s[spline_to].to].next.expect("closed");
        } else if !backward && real_within(t_to, 0.0, 1e-4) && spline_fm != spline_to {
            t_to = 1.0;
            spline_to = self.p[self.s[spline_to].from].prev.expect("closed");
        }
        let mut s = spline_fm;
        if s == spline_to && ((t_fm <= t_to && !backward) || (t_fm >= t_to && backward)) {
            return self.append_portion(s, t_fm, t_to, tailp);
        }
        tailp = self.append_portion(s, t_fm, if backward { 0.0 } else { 1.0 }, tailp);
        loop {
            s = if backward { self.p[self.s[s].from].prev } else { self.p[self.s[s].to].next }.expect("closed");
            if s == spline_to {
                break;
            }
            tailp = self.append_portion(s, if backward { 1.0 } else { 0.0 }, if backward { 0.0 } else { 1.0 }, tailp);
        }
        self.append_portion(s, if backward { 1.0 } else { 0.0 }, t_to, tailp)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_nib_portion(&mut self, nc: &[NibCorner], tailp: Pid, no_fm: &NibOffset, ccw_fm: usize, no_to: &NibOffset, ccw_to: usize, bk: bool) -> Pid {
        let nibp_fm = nc[no_fm.nci[ccw_fm]].on_nib;
        let nibp_to = nc[no_to.nci[ccw_to]].on_nib;
        let (sf, st) = (self.p[nibp_fm].next.expect("closed nib"), self.p[nibp_to].next.expect("closed nib"));
        self.append_set_portion(sf, no_fm.nt, st, no_to.nt, tailp, bk)
    }

    /// SSAppendArc.
    #[allow(clippy::too_many_arguments)]
    fn append_arc(&mut self, cur: &mut Cur, major: f64, mut minor: f64, mut ang: Bp, ut_fm: Bp, ut_to: Bp, mut bk: bool, limit: bool) {
        if ang.y == 0.0 {
            ang.x = 1.0;
        }
        if minor == 0.0 {
            minor = major;
        }
        let ellip = self.unit_shape(0);
        let trans = [ang.x * major, ang.y * major, -ang.y * minor, ang.x * minor, 0.0, 0.0];
        self.transform_set(ellip, &trans);
        let nc = self.build_nib_corners(ellip);
        let no_fm = self.calc_nib_offset(&nc, ut_fm, false, None);
        let no_to = self.calc_nib_offset(&nc, ut_to, false, None);
        if limit {
            if !bk && no_fm.nci[0] == no_to.nci[0] && no_fm.nt > no_to.nt {
                bk = true;
            } else if !bk && no_fm.nci[0] == (no_to.nci[0] + 1) % 4 {
                bk = true;
            } else if bk && no_fm.nci[0] == no_to.nci[0] && no_fm.nt < no_to.nt {
                bk = false;
            } else if bk && (no_fm.nci[0] + 1) % 4 == no_to.nci[0] {
                bk = false;
            }
        }
        cur.last = self.add_nib_portion(&nc, cur.last, &no_fm, 0, &no_to, 0, bk);
    }

    /// SplineStrokeSimpleFixup.
    fn simple_fixup(&mut self, tailp: Pid, p: Bp) {
        let dxy = sub(p, self.p[tailp].me);
        self.p[tailp].prevcp = add(self.p[tailp].prevcp, dxy);
        self.p[tailp].me = p;
        let pv = self.p[tailp].prev;
        self.refigure_opt(pv);
    }

    /// SplineStrokeAppendFixup.
    fn append_fixup(&mut self, tailp: Pid, sxy: Bp, no: &NibOffset, is_ccw: Option<usize>, fudge: f64) -> usize {
        let verify = |k: usize, tme: Bp| {
            let oxy = add(sxy, no.off[k]);
            let d = sub(oxy, tme);
            (oxy, d, d.x.abs().max(d.y.abs()))
        };
        let tme = self.p[tailp].me;
        let (oxy, dxy, mg, k) = match is_ccw {
            None => {
                let (o1, d1, m1) = verify(0, tme);
                let (o2, d2, m2) = verify(1, tme);
                if m2 < m1 {
                    (o2, d2, m2, 1)
                } else {
                    (o1, d1, m1, 0)
                }
            }
            Some(k) => {
                let (o, d, m) = verify(k, tme);
                (o, d, m, k)
            }
        };
        if mg > FIXUP_MARGIN * fudge {
            log_error(&format!("Warning: Coordinate diff {mg:.6} greater than margin {:.6}", FIXUP_MARGIN * fudge));
        }
        self.p[tailp].prevcp = add(self.p[tailp].prevcp, dxy);
        self.p[tailp].me = oxy;
        let pv = self.p[tailp].prev;
        self.refigure_opt(pv);
        k
    }

    /// OffsetOnCuspAt.
    fn offset_on_cusp_at(&mut self, c: &Ctx, s: Option<Sid>, t: f64, nop: Option<&NibOffset>, is_right: bool, is_ccw: usize) -> bool {
        let cs = self.curvature(s, t);
        if (cs > 0.0) == is_right {
            return false;
        }
        let no = match nop {
            Some(n) => *n,
            None => {
                let ut = self.utan_at(s.expect("spline"), t);
                self.calc_nib_offset(&c.nibcorners, ut, is_right, None)
            }
        };
        let ns = self.p[c.nibcorners[no.nci[is_ccw]].on_nib].next;
        let cn = self.curvature(ns, no.nt);
        if real_within(cn, 0.0, 1e-6) {
            false
        } else if is_right {
            cn >= cs
        } else {
            cn >= -cs
        }
    }

    /// GenStrokeTracePoints. `None` when the first pass found a cusp
    /// transition (recorded in `sti`).
    fn gen_trace_points(&mut self, c: &Ctx, sti: &mut TraceInfo, t_fm: f64, t_to: f64) -> Option<Vec<FitPoint>> {
        let n = sti.num_points;
        let mut fp = vec![FitPoint::default(); n];
        let nidiff = (t_to - t_fm) / (n - 1) as f64;
        let mut nib_ccw = self.turning_ccw_at(sti.s, t_fm) as usize;
        let mut no = NibOffset { nci: [sti.nci_hint.unwrap_or(0); 2], ..Default::default() };
        let mut hint_valid = sti.nci_hint.is_some();
        let mut t = t_fm;
        for i in 0..n {
            if i == n - 1 {
                nib_ccw = 1 - nib_ccw;
                t = t_to;
            }
            let xy = self.pval(sti.s, t);
            fp[i].ut = self.utan_at(sti.s, t);
            let hint = if hint_valid { Some(no.nci[nib_ccw]) } else { None };
            no = self.calc_nib_offset(&c.nibcorners, fp[i].ut, sti.is_right, hint);
            hint_valid = true;
            fp[i].p = add(xy, no.off[nib_ccw]);
            fp[i].t = t;
            if sti.first_pass {
                let on_cusp = self.offset_on_cusp_at(c, Some(sti.s), t, Some(&no), sti.is_right, nib_ccw);
                if on_cusp != sti.starts_on_cusp {
                    sti.found_trans = true;
                    // FontForge's binary search tests t_fm-t_to, which is
                    // negative, so it returns the later end at once.
                    sti.cusp_trans = t;
                    return None;
                }
            }
            if sti.starts_on_cusp {
                fp[i].ut = rev(fp[i].ut);
            }
            t += nidiff;
        }
        sti.first_pass = false;
        Some(fp)
    }

    /// _ApproximateSplineSetFromGen over the stroke trace.
    #[allow(clippy::too_many_arguments)]
    fn approx_set_from_gen(&mut self, c: &Ctx, sti: &mut TraceInfo, from: Pid, to: Option<Pid>, start_t: f64, end_t: f64, toler: f64, depth: i32) -> Option<Pid> {
        let mut fp = self.gen_trace_points(c, sti, start_t, end_t)?;
        let cnt = fp.len();
        if cnt < 2 {
            return None;
        }
        let (t0, tn) = (fp[0].t, fp[cnt - 1].t);
        for f in fp.iter_mut().take(cnt - 1).skip(1) {
            f.t = (f.t - t0) / (tn - t0);
        }
        fp[0].t = 0.0;
        fp[cnt - 1].t = 1.0;
        let fme = self.p[from].me;
        self.p[from].nextcp = Bp::new(fme.x + fp[0].ut.x, fme.y + fp[0].ut.y);
        self.p[from].nonextcp = false;
        let (to, created) = match to {
            Some(t) => {
                self.p[t].me = fp[cnt - 1].p;
                (t, false)
            }
            None => (self.new_point(fp[cnt - 1].p), true),
        };
        let tme = self.p[to].me;
        self.p[to].prevcp = Bp::new(tme.x - fp[cnt - 1].ut.x, tme.y - fp[cnt - 1].ut.y);
        self.p[to].noprevcp = false;
        let spline = self.approx_slopes_mt(from, to, &fp[1..cnt - 1], false, true);
        let (mut errsum, mut maxerr, mut maxerri) = (0.0, 0.0, 0usize);
        for (i, f) in fp.iter().enumerate() {
            let d = self.min_distance_to_point(spline, f.p);
            errsum += d * d;
            if d > maxerr {
                maxerr = d;
                maxerri = i;
            }
        }
        let _ = errsum;
        if maxerr > toler && depth < 6 {
            let mid_t = fp[maxerri].t * (end_t - start_t) + start_t;
            self.p[from].next = None;
            self.p[to].prev = None;
            let mid = self.approx_set_from_gen(c, sti, from, None, start_t, mid_t, toler, depth + 1);
            if let Some(mid) = mid {
                let r = self.approx_set_from_gen(c, sti, mid, Some(to), mid_t, end_t, toler, depth + 1);
                if r.is_some() {
                    return r;
                }
                if !created {
                    self.p[to].prev = None;
                }
                self.p[from].next = None;
                return None;
            }
            let _ = created;
            return None;
        }
        Some(to)
    }

    /// TraceAndFitSpline.
    #[allow(clippy::too_many_arguments)]
    fn trace_and_fit(&mut self, c: &Ctx, s: Sid, t_fm: f64, t_to: f64, tailp: Pid, nci_hint: Option<usize>, is_right: bool, on_cusp: bool) -> Pid {
        let mut sti = TraceInfo { s, cusp_trans: 0.0, nci_hint, num_points: 10, is_right, starts_on_cusp: on_cusp, first_pass: true, found_trans: false };
        let mut sp = None;
        if on_cusp {
            self.gen_trace_points(c, &mut sti, t_fm, t_to);
        } else {
            sp = self.approx_set_from_gen(c, &mut sti, tailp, None, t_fm, t_to, c.acctarget, 0);
        }
        if !sti.found_trans {
            return match sp {
                Some(p) => p,
                None => {
                    let xy = self.spline_offset_at(c, s, t_to, is_right);
                    let p = self.new_point(xy);
                    self.make3(tailp, p);
                    p
                }
            };
        }
        let sp = if on_cusp {
            let xy = self.spline_offset_at(c, s, sti.cusp_trans, is_right);
            let p = self.new_point(xy);
            self.make3(tailp, p);
            p
        } else {
            sti.first_pass = false;
            {
                let ct = sti.cusp_trans;
                self.approx_set_from_gen(c, &mut sti, tailp, None, t_fm, ct, c.acctarget, 0)
            }.expect("a traced spline")
        };
        self.p[sp].pointtype = Pt::Corner;
        if real_within(sti.cusp_trans, t_to, CUSPD_MARGIN) {
            return sp;
        }
        self.trace_and_fit(c, s, sti.cusp_trans, t_to, sp, nci_hint, is_right, !on_cusp)
    }

    /// SplineStrokeNextT.
    #[allow(clippy::too_many_arguments)]
    fn stroke_next_t(&mut self, c: &Ctx, s: Sid, cur_t: f64, is_ccw: bool, cur_ut: &mut Bp, curved: &mut bool, reverse: bool, hint: Option<usize>) -> f64 {
        let mut next_curved = false;
        let mut next_ut = self.next_angle(c, *cur_ut, is_ccw, &mut next_curved, reverse, hint);
        let mut next_t = self.solve_for_utan(s, next_ut, cur_t, false);
        let (icnt, poi) = self.points_of_inflection(s);
        if icnt > 0 {
            for &p in poi.iter().take(2) {
                if p > cur_t && !real_near(p, cur_t) && (next_t == -1.0 || p < next_t) {
                    next_t = p;
                    next_ut = self.utan_at(s, next_t);
                    break;
                }
            }
        }
        if real_within(next_t, 1.0, 1e-4) {
            next_t = 1.0;
        }
        if next_t == -1.0 {
            next_t = 1.0;
            *cur_ut = self.utan_at(s, next_t);
        } else {
            *cur_ut = next_ut;
        }
        *curved = next_curved;
        next_t
    }

    fn handle_flat(&mut self, cur: &mut Cur, sxy: Bp, noi: &NibOffset, is_ccw: usize) {
        let oxy = add(sxy, noi.off[is_ccw]);
        if !bp_near(self.p[cur.last].me, oxy) {
            self.line_to(cur, oxy);
        }
    }

    /// FalseStrokeWidth: the nib's height turned to `ut`.
    fn false_stroke_width(&mut self, c: &Ctx, ut: Bp) -> f64 {
        let tss = self.copy_set(c.nib);
        let trans = [ut.x, ut.y, -ut.y, ut.x, 0.0, 0.0];
        self.transform_set(tss, &trans);
        let b = self.sets_find_bounds(&[tss]);
        b.maxy - b.miny
    }

    // --------------------------------------------------- joins and caps

    fn double_back_jc(&mut self, c: &Ctx, cur: &mut Cur, sxy: Bp, oxy: Bp, ut: Bp, bk: bool, is_cap: bool) {
        let fsw = self.false_stroke_width(c, neg(ut));
        let ex = if is_cap {
            calc_cap_extend(c, fsw)
        } else if c.join == Join::MiterClip {
            calc_join_limit(c, fsw)
        } else {
            0.0
        };
        let p0 = add(sxy, c.pseudo_origin);
        let (p1, p2) = calc_extend(p0, ut, self.p[cur.last].me, oxy, ex);
        if bp_near(self.p[cur.last].me, p1) {
            self.p[cur.last].me = p1;
        } else {
            self.line_to(cur, p1);
        }
        if (is_cap && c.cap == Cap::Round) || (!is_cap && c.join == Join::Round) {
            let arcut = rev_if(bk, ut);
            self.append_arc(cur, fsw / 2.0, 0.0, UTZERO, arcut, rev(arcut), bk, false);
            self.p[cur.last].me = p2;
        } else {
            self.line_to(cur, p2);
        }
        if !bp_near(oxy, p2) {
            self.line_to(cur, oxy);
        }
    }

    fn nib_join(&mut self, j: &mut Jp) {
        let no_fm = self.calc_nib_offset(&j.c.nibcorners, j.ut_fm, j.is_right, None);
        let lmd = j.c.log_maxdim;
        let ccw_fm = self.append_fixup(j.cur.last, j.sxy, &no_fm, None, lmd);
        let sp = self.add_nib_portion(&j.c.nibcorners, j.cur.last, &no_fm, ccw_fm, &j.no_to, j.ccw_to, !j.bend_is_ccw);
        self.append_fixup(sp, j.sxy, &j.no_to, Some(j.ccw_to), lmd);
        j.cur.last = sp;
    }

    fn round_join(&mut self, j: &mut Jp, rv: bool) {
        let p0 = self.p[j.cur.last].me;
        let p2 = j.oxy;
        let h0 = rev_if(j.is_right, j.ut_fm);
        let h2 = rev_if(j.is_right, j.no_to.utanvec);
        if rv {
            self.double_back_jc(j.c, &mut j.cur, j.sxy, j.oxy, j.ut_fm, j.is_right, false);
            return;
        }
        let p1 = intersect_lines_slopes(p0, h0, p2, h2).unwrap_or(p0);
        let p1p = project_point_on_line(p1, p0, norm_vec(sub(p2, p0)));
        let p12a = avg(p0, p2);
        let p12d = dist(p0, p2);
        let x1 = 2.0 * dist(p1p, p12a) / p12d;
        let y1 = 2.0 * dist(p1p, p1) / p12d;
        let w = 1.0 / (x1 * x1 + y1 * y1 + 1.0).sqrt();
        let b0 = Cx::new(p0.x, p0.y);
        let b1 = Cx::new(p1.x, p1.y);
        let b2 = Cx::new(p2.x, p2.y);
        let alpha = 1.0 / (1.0 - w * w);
        let m = b0.add(b2).scale(0.5);
        let cc = b1.scale(1.0 - alpha).add(m.scale(alpha));
        let d = b1.mul(b1).scale(1.0 - alpha).add(b0.mul(b2).scale(alpha));
        let c = cc.mul(cc).sub(d).sqrt();
        let f1 = cc.add(c);
        let f2 = cc.sub(c);
        let major = (f1.sub(b0).abs() + f2.sub(b0).abs()) / 2.0;
        let minor = major * major - c.abs().powf(2.0);
        if real_within(minor, 0.0, 1e-8) || minor < 0.0 {
            self.miter_join(j);
            return;
        }
        let minor = minor.sqrt();
        let angle = make_utan(c.re, c.im);
        self.append_arc(&mut j.cur, major, minor, angle, h0, h2, j.is_right, true);
    }

    fn miter_join(&mut self, j: &mut Jp) {
        let last = self.p[j.cur.last].me;
        let cow = add(last, j.ut_fm);
        let coi = add(j.oxy, j.no_to.utanvec);
        let ixy = intersect_lines(last, cow, coi, j.oxy).unwrap_or(last);
        let fsw = (self.false_stroke_width(j.c, neg(j.ut_fm)) + self.false_stroke_width(j.c, neg(j.no_to.utanvec))) / 2.0;
        let jlim = calc_join_limit(j.c, fsw);
        let jlen = calc_join_length(fsw, j.ut_fm, j.no_to.utanvec);
        if jlen <= jlim {
            self.line_to(&mut j.cur, ixy);
            self.line_to(&mut j.cur, j.oxy);
            return;
        }
        if j.c.join == Join::Miter {
            self.line_to(&mut j.cur, j.oxy);
            return;
        }
        let refp = add(j.sxy, j.c.pseudo_origin);
        let ut = norm_vec(sub(last, j.oxy));
        let ut = if j.bend_is_ccw { cw90(ut) } else { ccw90(ut) };
        let clip1 = add(refp, scale(ut, jlim / 2.0));
        let clip2 = add(clip1, cw90(ut));
        if !line_same_side(clip1, clip2, j.oxy, refp, false) {
            self.line_to(&mut j.cur, j.oxy);
            return;
        }
        if line_same_side(clip1, clip2, ixy, refp, false) {
            self.line_to(&mut j.cur, ixy);
            self.line_to(&mut j.cur, j.oxy);
            return;
        }
        let i1 = intersect_lines(last, cow, clip1, clip2).unwrap_or(last);
        self.line_to(&mut j.cur, i1);
        let i2 = intersect_lines(j.oxy, coi, clip1, clip2).unwrap_or(j.oxy);
        self.line_to(&mut j.cur, i2);
        self.line_to(&mut j.cur, j.oxy);
    }

    /// SplineEndCurvature.
    fn end_curvature(&mut self, s: Sid, at_end: bool) -> f64 {
        if self.is_linearish(s) {
            return 0.0;
        }
        let (f, t) = (self.p[self.s[s].from].clone(), self.p[self.s[s].to].clone());
        let (v1, v2) = if at_end { (sub(t.me, t.prevcp), sub(f.nextcp, t.prevcp)) } else { (sub(f.nextcp, f.me), sub(t.prevcp, f.nextcp)) };
        let l1_3 = len_sq(v1).powf(1.5);
        let crs = cross(v1, v2);
        if real_within(l1_3, 0.0, 1e-15) {
            return CURVATURE_ERROR;
        }
        let tmp = (2.0 / 3.0) * crs / l1_3;
        if real_within(tmp, 0.0, 1e-5) {
            return 0.0;
        }
        tmp
    }

    fn arcs_join(&mut self, j: &mut Jp) {
        let p_fm = self.p[j.cur.last].me;
        let p_to = j.oxy;
        let mut ut_to = j.no_to.utanvec;
        let mut curved = false;
        let t = self.stroke_next_t(j.c, j.s, 0.0, j.ccw_to != 0, &mut ut_to, &mut curved, j.is_right, None);
        ut_to = j.no_to.utanvec;
        let k_to = if curved {
            if self.offset_on_cusp_at(j.c, Some(j.s), 0.0, Some(&j.no_to), j.is_right, j.ccw_to) {
                self.end_curvature(j.s, false)
            } else {
                let tmp_st = self.new_point(p_to);
                self.trace_and_fit(j.c, j.s, 0.0, t, tmp_st, None, j.is_right, false);
                let n = self.p[tmp_st].next.expect("traced");
                self.end_curvature(n, false)
            }
        } else {
            self.end_curvature(j.s, false)
        };
        let sprev = self.p[self.s[j.s].from].prev;
        let k_fm = if self.offset_on_cusp_at(j.c, sprev, 1.0, None, j.is_right, j.ccw_fm) {
            self.end_curvature(sprev.expect("previous spline"), false)
        } else {
            let lp = self.p[j.cur.last].prev.expect("previous spline");
            self.end_curvature(lp, true)
        };
        let fsw_fm = self.false_stroke_width(j.c, neg(j.ut_fm));
        let fsw_to = self.false_stroke_width(j.c, neg(j.no_to.utanvec));
        let fsw_avg = (fsw_fm + fsw_to) / 2.0;
        let flat_fm = k_fm == 0.0;
        let flat_to = k_to == 0.0;
        if flat_fm && flat_to {
            self.miter_join(j);
            return;
        }
        let neg_fm = k_fm < 0.0;
        let neg_to = k_to < 0.0;
        let (mut r_fm, mut cv_fm, mut center_fm) = (0.0, Bp::default(), Bp::default());
        let (mut r_to, mut cv_to, mut center_to) = (0.0, Bp::default(), Bp::default());
        if !flat_fm {
            r_fm = (1.0 / k_fm).abs();
            cv_fm = rev_if(neg_fm, ccw90(j.ut_fm));
            center_fm = add(p_fm, scale(cv_fm, r_fm));
        }
        if !flat_to {
            r_to = (1.0 / k_to).abs();
            cv_to = rev_if(neg_to, ccw90(ut_to));
            center_to = add(p_to, scale(cv_to, r_to));
        }
        let (mut i, mut i2) = (BPUNINIT, BPUNINIT);
        let cnt;
        if flat_fm {
            let n = line_circle_test(p_fm, j.ut_fm, center_to, r_to);
            if n > 0 {
                (i, i2) = intersect_line_circle(p_fm, j.ut_fm, center_to, r_to);
                cnt = n;
            } else {
                r_to = adjust_line_circle(p_fm, j.ut_fm, p_to, cv_to);
                center_to = add(p_to, scale(cv_to, r_to));
                cnt = 1;
                i = project_point_on_line(center_to, p_fm, j.ut_fm);
            }
        } else if flat_to {
            let n = line_circle_test(p_to, ut_to, center_fm, r_fm);
            if n > 0 {
                (i, i2) = intersect_line_circle(p_to, ut_to, center_fm, r_fm);
                cnt = n;
            } else {
                r_fm = adjust_line_circle(p_to, ut_to, p_fm, cv_fm);
                center_fm = add(p_fm, scale(cv_fm, r_fm));
                cnt = 1;
                i = project_point_on_line(center_fm, p_to, ut_to);
            }
        } else {
            let note = circles_test(center_fm, r_fm, center_to, r_to);
            if note > 0 {
                (i, i2) = intersect_circles(center_fm, r_fm, center_to, r_to);
                cnt = note;
            } else {
                if note == -2 {
                    adjust_circles(p_to, cv_to, &mut r_to, p_fm, cv_fm, &mut r_fm, true);
                } else {
                    adjust_circles(p_fm, cv_fm, &mut r_fm, p_to, cv_to, &mut r_to, note < 0);
                }
                center_fm = add(p_fm, scale(cv_fm, r_fm));
                center_to = add(p_to, scale(cv_to, r_to));
                cnt = 1;
                i = if note == -2 { add(center_to, scale(norm_vec(sub(center_fm, center_to)), r_to)) } else { add(center_fm, scale(norm_vec(sub(center_to, center_fm)), r_fm)) };
            }
        }
        let p_ref = add(p_fm, rev_if(j.bend_is_ccw, cw90(sub(p_to, p_fm))));
        if cnt > 1 {
            i = closer_intersection(p_fm, p_to, i, i2, p_ref);
        }
        if (!flat_fm && r_fm < fsw_fm / 2.0) || (!flat_to && r_to < fsw_to / 2.0) || !line_same_side(p_fm, p_to, i, p_ref, false) {
            self.round_join(j, false);
            return;
        }
        let orig_p = add(j.sxy, j.c.pseudo_origin);
        let ut_avg = norm_vec(scale(sub(j.ut_fm, ut_to), 0.5));
        let mut iut = sub(i, orig_p);
        let mut i_dist = len_sq(iut).sqrt();
        iut = scale(iut, 1.0 / i_dist);
        let jlim = calc_join_limit(j.c, fsw_avg);
        let (s_clip, center_clip, r_clip) = pvp_circle(orig_p, ut_avg, i);
        let mut clipped = false;
        let (mut p_cref, mut ut_cref) = (Bp::default(), Bp::default());
        let mut clip_ratio = 0.0;
        if s_clip == 0 {
            if jlim / 2.0 < i_dist {
                clipped = true;
                if !j.c.ratio_al {
                    p_cref = add(orig_p, scale(iut, jlim / 2.0));
                    ut_cref = ccw90(iut);
                } else {
                    p_cref = project_point_on_line(orig_p, p_fm, norm_vec(sub(p_to, p_fm)));
                    let t = dist(orig_p, p_cref);
                    clip_ratio = if t >= jlim / 2.0 { 0.0 } else { (jlim / 2.0 - t) / (i_dist - t) };
                }
            }
        } else if jlim / 2.0 < i_dist * PI / 2.0 {
            let s_clip = s_clip as f64;
            let max_angle_diff = jlim / (r_clip * 2.0);
            let start_angle = (orig_p.y - center_clip.y).atan2(orig_p.x - center_clip.x);
            let end_angle = (i.y - center_clip.y).atan2(i.x - center_clip.x);
            let mut angle_diff = norm_angle(s_clip * (start_angle - end_angle));
            if angle_diff < 0.0 {
                angle_diff += 2.0 * PI;
            }
            if angle_diff > max_angle_diff {
                clipped = true;
                if !j.c.ratio_al {
                    let end_angle = norm_angle(start_angle - s_clip * max_angle_diff);
                    ut_cref = Bp::new(end_angle.cos(), end_angle.sin());
                    p_cref = add(center_clip, scale(ut_cref, r_clip));
                } else {
                    let (ci, ci2) = intersect_line_circle(p_fm, norm_vec(sub(p_to, p_fm)), center_clip, r_clip);
                    let ci_fm = closer_point(p_fm, ci, ci2);
                    let end_angle = (ci_fm.y - center_clip.y).atan2(ci_fm.x - center_clip.x);
                    let bevel_angle_diff = norm_angle(s_clip * (start_angle - end_angle));
                    clip_ratio = if bevel_angle_diff >= max_angle_diff { 0.0 } else { (max_angle_diff - bevel_angle_diff) / (angle_diff - bevel_angle_diff) };
                }
            }
        }
        if flat_fm {
            let ci_fm = if clipped && !j.c.ratio_al {
                let v = intersect_lines_slopes(p_fm, j.ut_fm, p_cref, ut_cref).unwrap_or(p_fm);
                if !line_same_side(p_fm, p_to, v, p_ref, false) {
                    p_fm
                } else {
                    v
                }
            } else if clipped {
                i_dist = dist(i, p_fm);
                add(p_fm, scale(j.ut_fm, i_dist * clip_ratio))
            } else {
                i
            };
            if ci_fm != p_fm {
                self.line_to(&mut j.cur, ci_fm);
            }
        } else {
            let ci_fm = if clipped && !j.c.ratio_al {
                svg_arc_clip(p_cref, ut_cref, center_fm, r_fm, p_fm, p_to, p_ref)
            } else if clipped {
                arc_clip(center_fm, r_fm, neg_fm, p_fm, i, clip_ratio)
            } else {
                i
            };
            if ci_fm != p_fm {
                let cut_fm = cw90(norm_vec(sub(ci_fm, center_fm)));
                self.append_arc(&mut j.cur, r_fm, r_fm, UTZERO, rev_if(!neg_fm, j.ut_fm), cut_fm, !neg_fm, true);
                let l = j.cur.last;
                self.simple_fixup(l, ci_fm);
            }
        }
        if flat_to {
            let ci_to = if clipped {
                let v = if !j.c.ratio_al {
                    let v = intersect_lines_slopes(p_to, ut_to, p_cref, ut_cref).unwrap_or(p_to);
                    if !line_same_side(p_fm, p_to, v, p_ref, false) {
                        p_to
                    } else {
                        v
                    }
                } else {
                    i_dist = dist(i, p_to);
                    add(p_to, scale(rev(ut_to), i_dist * clip_ratio))
                };
                self.line_to(&mut j.cur, v);
                v
            } else {
                i
            };
            if ci_to != p_to {
                self.line_to(&mut j.cur, p_to);
            }
        } else {
            let ci_to = if clipped {
                let v = if !j.c.ratio_al { svg_arc_clip(p_cref, ut_cref, center_to, r_to, p_to, p_fm, p_ref) } else { arc_clip(center_to, r_to, !neg_to, p_to, i, clip_ratio) };
                self.line_to(&mut j.cur, v);
                v
            } else {
                i
            };
            if ci_to != p_to {
                let cut_to = cw90(norm_vec(sub(ci_to, center_to)));
                self.append_arc(&mut j.cur, r_to, r_to, UTZERO, cut_to, rev_if(!neg_to, ut_to), !neg_to, true);
                let l = j.cur.last;
                self.simple_fixup(l, p_to);
            }
        }
    }

    /// _HandleJoin.
    fn handle_join_inner(&mut self, j: &mut Jp) -> bool {
        let c = j.c;
        let costheta = dot(j.ut_fm, j.no_to.utanvec);
        if bp_within(self.p[j.cur.last].me, j.oxy, c.log_maxdim * INTERSPLINE_MARGIN) {
            self.append_fixup(j.cur.last, j.sxy, &j.no_to, Some(j.ccw_to), c.log_maxdim);
            return true;
        }
        if real_within(costheta, 1.0, COS_MARGIN) {
            self.line_to(&mut j.cur, j.oxy);
            return true;
        }
        if j.bend_is_ccw == j.is_right {
            self.line_to(&mut j.cur, j.oxy);
        } else if c.join == Join::Bevel {
            self.line_to(&mut j.cur, j.oxy);
        } else if c.join == Join::Round {
            self.round_join(j, real_within(costheta, -1.0, COS_MARGIN));
        } else if matches!(c.join, Join::Miter | Join::MiterClip | Join::Arcs) {
            if real_within(costheta, -1.0, COS_MARGIN) {
                if c.join == Join::Miter {
                    self.line_to(&mut j.cur, j.oxy);
                } else {
                    self.double_back_jc(c, &mut j.cur, j.sxy, j.oxy, j.ut_fm, j.is_right, false);
                }
            } else if c.join == Join::Arcs && !real_within(costheta, 1.0, 30.0 * COS_MARGIN) {
                self.arcs_join(j);
            } else {
                self.miter_join(j);
            }
        } else {
            if c.join != Join::Nib && c.join != Join::Inherited {
                log_error("Warning: Unrecognized or unsupported join type, defaulting to 'nib'.");
            }
            self.nib_join(j);
        }
        false
    }

    /// HandleJoin.
    #[allow(clippy::too_many_arguments)]
    fn handle_join(&mut self, c: &Ctx, s: Sid, cur: &mut Option<Cur>, sxy: Bp, no_to: &NibOffset, ccw_to: usize, ut_fm: Bp, ccw_fm: usize, is_right: bool) -> bool {
        let oxy = add(sxy, no_to.off[ccw_to]);
        let Some(cc) = *cur else {
            let p = self.new_point(oxy);
            *cur = Some(Cur { first: Some(p), last: p });
            return false;
        };
        let mut j = Jp { c, s, cur: cc, sxy, oxy, ut_fm, no_to: *no_to, ccw_fm, ccw_to, is_right, bend_is_ccw: !joint_bends_cw(ut_fm, no_to.utanvec) };
        let r = self.handle_join_inner(&mut j);
        *cur = Some(j.cur);
        r
    }

    /// HandleCap.
    fn handle_cap(&mut self, c: &Ctx, cur: &mut Cur, sxy: Bp, ut: Bp, oxy: Bp, is_right: bool) {
        if c.cap == Cap::Bevel {
            self.line_to(cur, oxy);
            return;
        }
        if c.cap == Cap::Butt || c.cap == Cap::Round {
            self.double_back_jc(c, cur, sxy, oxy, rev_if(!is_right, ut), !is_right, true);
            return;
        }
        if c.cap != Cap::Nib && c.cap != Cap::Inherited {
            log_error("Warning: Unrecognized or unsupported cap type, defaulting to 'nib'.");
        }
        let no_fm = self.calc_nib_offset(&c.nibcorners, ut, false, None);
        let corner_fm = find_corner(sxy, self.p[cur.last].me, &no_fm);
        let no_to = self.calc_nib_offset(&c.nibcorners, ut, true, None);
        let corner_to = find_corner(sxy, oxy, &no_to);
        let sp = self.add_nib_portion(&c.nibcorners, cur.last, &no_fm, corner_fm, &no_to, corner_to, !is_right);
        self.append_fixup(sp, sxy, &no_to, Some(corner_to), c.log_maxdim);
        cur.last = sp;
    }

    // ------------------------------------------------------ main loop

    /// SplineSetMakeLoop: an open contour whose ends meet becomes closed.
    fn make_loop(&mut self, ss: &mut Ss, fudge: f64) -> bool {
        let (f, l) = (ss.first, ss.last);
        if f != l && real_within(self.p[f].me.x, self.p[l].me.x, fudge) && real_within(self.p[f].me.y, self.p[l].me.y, fudge) {
            let lp = self.p[l].prev.expect("an open contour of splines");
            self.p[f].prev = Some(lp);
            self.s[lp].to = f;
            self.p[f].prevcp = self.p[l].prevcp;
            self.p[f].noprevcp = self.p[l].noprevcp;
            self.join_cp_fixup(f);
            ss.last = f;
            return true;
        }
        false
    }

    /// SplineSetJoinCpFixup.
    fn join_cp_fixup(&mut self, sp: Pid) {
        let p = self.p[sp].clone();
        if !p.nonextcp || !p.noprevcp {
            self.p[sp].pointtype = Pt::Corner;
        }
        if let Some(pv) = p.prev {
            self.refigure(pv);
        }
        if let Some(nx) = p.next {
            self.refigure(nx);
        }
    }

    /// SplineSetJoin(doall) on some contours.
    fn sets_join(&mut self, mut sets: Vec<Ss>, fudge: f64, doloops: bool) -> (Vec<Ss>, bool) {
        let mut changed = false;
        let mut i = 0;
        while i < sets.len() {
            let mut spl = sets[i];
            if self.p[spl.first].prev.is_none() {
                if doloops && self.make_loop(&mut spl, fudge) {
                    sets[i] = spl;
                    changed = true;
                } else {
                    let mut k = 0;
                    while k < sets.len() {
                        if k == i || self.p[sets[k].first].prev.is_some() {
                            k += 1;
                            continue;
                        }
                        let mut spl2 = sets[k];
                        let near = |s: &Splines, a: Pid, b: Pid| {
                            let (a, b) = (s.p[a].me, s.p[b].me);
                            a.x >= b.x - fudge && a.x <= b.x + fudge && a.y >= b.y - fudge && a.y <= b.y + fudge
                        };
                        if !near(self, spl.first, spl2.last) && (near(self, spl.last, spl2.last) || near(self, spl.last, spl2.first)) {
                            self.reverse_set(&mut spl);
                        }
                        if near(self, spl.first, spl2.first) {
                            self.reverse_set(&mut spl2);
                        }
                        sets[k] = spl2;
                        if near(self, spl.first, spl2.last) {
                            let lp = self.p[spl2.last].prev.expect("an open contour of splines");
                            self.p[spl.first].prev = Some(lp);
                            self.s[lp].to = spl.first;
                            self.p[spl.first].prevcp = self.p[spl2.last].prevcp;
                            self.join_cp_fixup(spl.first);
                            spl.first = spl2.first;
                            sets[i] = spl;
                            sets.remove(k);
                            if k < i {
                                i -= 1;
                            }
                            let mut s2 = sets[i];
                            self.make_loop(&mut s2, fudge);
                            sets[i] = s2;
                            spl = s2;
                            changed = true;
                            break;
                        }
                        k += 1;
                    }
                    sets[i] = spl;
                }
            }
            i += 1;
        }
        if !changed {
            log_error(&format!("Warning: No endpoint pairs found within a tolerance of {}.", crate::ffscript::format_g(fudge)));
        }
        (sets, changed)
    }

    /// SplineContourOuterCCWRemoveOverlap.
    fn outer_ccw_remove_overlap(&mut self, ss: Ss) -> Vec<Ss> {
        let b0 = self.sets_quick_bounds(ss);
        let b = DBounds { minx: b0.minx - 100.0, miny: b0.miny - 100.0, maxx: b0.maxx + 100.0, maxy: b0.maxy + 100.0 };
        let first = self.new_point(Bp::new(b.minx, b.miny));
        let mut cur = Cur { first: Some(first), last: first };
        self.line_to(&mut cur, Bp::new(b.minx, b.maxy));
        self.line_to(&mut cur, Bp::new(b.maxx, b.maxy));
        self.line_to(&mut cur, Bp::new(b.maxx, b.miny));
        self.make3(cur.last, first);
        let rect = Ss { first, last: first };
        let out = self.with_sets(vec![ss, rect], |sp| sp.remove_overlap(super::splineoverlap::Overlap::Remove));
        let mut out = self.sets_correct(out);
        if let Some(k) = out.iter().position(|s| self.p[s.first].me.x == b.minx || self.p[s.first].me.x == b.maxx) {
            out.remove(k);
        }
        out
    }

    /// SplineSetQuickBounds of one contour.
    fn sets_quick_bounds(&self, ss: Ss) -> DBounds {
        let mut b = DBounds { minx: 1e10, miny: 1e10, maxx: -1e10, maxy: -1e10 };
        for sp in self.set_points(ss) {
            let p = &self.p[sp];
            for q in [p.me, p.nextcp, p.prevcp] {
                let skip = (q == p.nextcp && p.nonextcp && q != p.me) || (q == p.prevcp && p.noprevcp && q != p.me);
                if skip {
                    continue;
                }
                b.minx = b.minx.min(q.x);
                b.maxx = b.maxx.max(q.x);
                b.miny = b.miny.min(q.y);
                b.maxy = b.maxy.max(q.y);
            }
        }
        if b.minx > 65536.0 {
            b = DBounds::default();
        }
        b
    }

    /// OffsetSplineSet.
    fn offset_set(&mut self, ss: Ss, c: &Ctx) -> Vec<Ss> {
        let closed = self.p[ss.first].prev.is_some();
        let want_left = (if c.contour_was_ccw { !c.remove_inner } else { !c.remove_outer }) || !closed;
        let want_right = (if c.contour_was_ccw { !c.remove_outer } else { !c.remove_inner }) || !closed;
        let (mut left, mut right): (Option<Cur>, Option<Cur>) = (None, None);
        let mut ut_ini = BPUNINIT;
        let mut ut_endlast = BPUNINIT;
        let (mut is_ccw_ini, mut was_ccw) = (false, false);
        let mut no = NibOffset::default();
        let mut first: Option<Sid> = None;
        let mut s_opt = self.p[ss.first].next;
        while let Some(s) = s_opt {
            if Some(s) == first {
                break;
            }
            if first.is_none() {
                first = Some(s);
            }
            if self.length(s) == 0.0 {
                s_opt = self.p[self.s[s].to].next;
                continue;
            }
            let ut_start = self.utan_at(s, 0.0);
            let linear = self.is_linearish(s);
            let is_ccw_start = if linear { false } else { self.turning_ccw_at(s, 0.0) };
            if is_uninit(ut_ini) {
                ut_ini = ut_start;
                is_ccw_ini = is_ccw_start;
            }
            for is_right in [false, true] {
                if (is_right && !want_right) || (!is_right && !want_left) {
                    continue;
                }
                let mut cur = if is_right { right } else { left };
                let sxy = self.pval(s, 0.0);
                no = self.calc_nib_offset(&c.nibcorners, ut_start, is_right, None);
                self.handle_join(c, s, &mut cur, sxy, &no, is_ccw_start as usize, ut_endlast, was_ccw as usize, is_right);
                let mut cc = cur.expect("a started contour");
                let mut on_cusp = self.offset_on_cusp_at(c, Some(s), 0.0, Some(&no), is_right, is_ccw_start as usize);
                if linear {
                    let sxy = self.pval(s, 1.0);
                    self.line_to(&mut cc, add(sxy, no.off[is_ccw_start as usize]));
                } else {
                    let mut t = 0.0;
                    let mut ut_mid = ut_start;
                    let mut is_ccw_mid = is_ccw_start;
                    while t < 1.0 {
                        let last_t = t;
                        let mut curved = false;
                        let hint = Some(no.nci[is_ccw_mid as usize]);
                        t = self.stroke_next_t(c, s, t, is_ccw_mid, &mut ut_mid, &mut curved, is_right, hint);
                        let sp = if curved { self.trace_and_fit(c, s, last_t, t, cc.last, hint, is_right, on_cusp) } else { self.append_portion(s, last_t, t, cc.last) };
                        cc.last = sp;
                        let sxy = self.pval(s, t);
                        no = self.calc_nib_offset(&c.nibcorners, ut_mid, is_right, hint);
                        is_ccw_mid = self.turning_ccw_at(s, t);
                        self.append_fixup(cc.last, sxy, &no, None, c.log_maxdim);
                        if t < 1.0 {
                            self.handle_flat(&mut cc, sxy, &no, is_ccw_mid as usize);
                        }
                        on_cusp = self.offset_on_cusp_at(c, Some(s), t, Some(&no), is_right, is_ccw_mid as usize);
                    }
                }
                if is_right {
                    right = Some(cc);
                } else {
                    left = Some(cc);
                }
            }
            ut_endlast = self.utan_at(s, 1.0);
            was_ccw = self.turning_ccw_at(s, 1.0);
            s_opt = self.p[self.s[s].to].next;
        }
        if (want_left && left.is_none()) || (want_right && right.is_none()) {
            log_error("Warning: No stroke output for contour");
            return Vec::new();
        }
        let as_ss = |c: Cur| Ss { first: c.first.expect("started"), last: c.last };
        let fudge = FIXUP_MARGIN * c.log_maxdim;
        if !closed {
            let mut l = left.expect("left side");
            let r = right.expect("right side");
            let rlast = self.p[r.last].me;
            let ss_last = self.p[ss.last].me;
            self.handle_cap(c, &mut l, ss_last, ut_endlast, rlast, true);
            let mut rs = as_ss(r);
            self.reverse_set(&mut rs);
            let (sets, joined) = self.sets_join(vec![as_ss(l), rs], fudge, false);
            if !joined {
                log_error("Warning: Contour end did not close");
                return sets;
            }
            let mut joined_set = sets[0];
            let mut lc = Cur { first: Some(joined_set.first), last: joined_set.last };
            let ss_first = self.p[ss.first].me;
            let lfirst = self.p[joined_set.first].me;
            self.handle_cap(c, &mut lc, ss_first, ut_ini, lfirst, false);
            joined_set = as_ss(lc);
            let (mut sets, closed2) = self.sets_join(vec![joined_set], fudge, true);
            if !closed2 {
                log_error("Warning: Contour start did not close");
                return sets;
            }
            if c.rmov == Rmov::Contour {
                sets = self.with_sets(sets, |sp| sp.remove_overlap(super::splineoverlap::Overlap::Remove));
                sets = self.sets_correct(sets);
            } else {
                let mut cw = self.is_clockwise(sets[0]);
                if cw == 0 && sets.len() == 1 {
                    self.reverse_set(&mut sets[0]);
                    cw = 1;
                }
                if cw == -1 && c.rmov != Rmov::None {
                    sets = self.with_sets(sets, |sp| sp.remove_overlap(super::splineoverlap::Overlap::Remove));
                    sets = self.sets_correct(sets);
                    cw = self.is_clockwise(sets[0]);
                }
                if cw == -1 {
                    log_error("Warning: Can't identify contour direction, assuming clockwise\n");
                }
            }
            return sets;
        }
        let mut out: Vec<Ss> = Vec::new();
        let had_left = left.is_some();
        let first_s = self.p[ss.first].next.expect("closed");
        let ss_first = self.p[ss.first].me;
        if left.is_some() {
            no = self.calc_nib_offset(&c.nibcorners, ut_ini, false, None);
            self.handle_join(c, first_s, &mut left, ss_first, &no, is_ccw_ini as usize, ut_endlast, was_ccw as usize, false);
            let (sets, closed2) = self.sets_join(vec![as_ss(left.expect("left"))], fudge, true);
            if !closed2 {
                log_error("Warning: Left contour did not close");
            }
            out.extend(sets);
        }
        if right.is_some() {
            no = self.calc_nib_offset(&c.nibcorners, ut_ini, true, None);
            self.handle_join(c, first_s, &mut right, ss_first, &no, is_ccw_ini as usize, ut_endlast, was_ccw as usize, true);
            let (mut sets, closed2) = self.sets_join(vec![as_ss(right.expect("right"))], fudge, true);
            if !closed2 {
                log_error("Warning: Right contour did not close");
            } else {
                for s in sets.iter_mut() {
                    self.reverse_set(s);
                }
            }
            out.extend(sets);
        }
        if c.rmov == Rmov::Contour {
            if had_left {
                out = self.with_sets(out, |sp| sp.remove_overlap(super::splineoverlap::Overlap::Remove));
                out = self.sets_correct(out);
            } else if let Some(&only) = out.first() {
                out = self.outer_ccw_remove_overlap(only);
            }
        }
        out
    }

    /// SinglePointStroke.
    fn single_point_stroke(&mut self, sp: Pid, c: &Ctx) -> Ss {
        if c.nibtype == NibType::Ellip && c.cap == Cap::Butt {
            let me = self.p[sp].me;
            let p = self.new_point(me);
            self.p[p].pointtype = Pt::Corner;
            return Ss { first: p, last: p };
        }
        let me = self.p[sp].me;
        let ret = self.copy_set(c.nib);
        self.transform_set(ret, &[1.0, 0.0, 0.0, 1.0, me.x, me.y]);
        ret
    }

    /// SSPSApprox: a quadratic contour as cubics.
    fn ps_approx(&mut self, ss: Ss) -> Ss {
        let cp = self.copy_set(ss);
        for s in self.set_splines(cp) {
            if !self.s[s].order2 {
                continue;
            }
            let (f, t) = (self.s[s].from, self.s[s].to);
            let (fm, tm) = (self.p[f].me, self.p[t].me);
            let q = self.p[f].nextcp;
            if !self.p[f].nonextcp {
                self.p[f].nextcp = Bp::new(fm.x + 2.0 * (q.x - fm.x) / 3.0, fm.y + 2.0 * (q.y - fm.y) / 3.0);
                self.p[t].prevcp = Bp::new(tm.x + 2.0 * (q.x - tm.x) / 3.0, tm.y + 2.0 * (q.y - tm.y) / 3.0);
            }
            self.s[s].order2 = false;
            self.refigure(s);
        }
        cp
    }

    /// SplineSet_Stroke.
    fn set_stroke(&mut self, ss: Ss, c: &mut Ctx) -> Vec<Ss> {
        c.contour_was_ccw = self.p[ss.first].prev.is_some() && self.is_clockwise(ss) == 0;
        if self.p[ss.first].next.is_none() {
            return vec![self.single_point_stroke(ss.first, c)];
        }
        let first_next = self.p[ss.first].next.expect("spline");
        let mut base = ss;
        let copied = self.s[first_next].order2;
        if copied {
            base = self.ps_approx(ss);
        }
        if c.contour_was_ccw {
            self.reverse_set(&mut base);
        }
        let ret = self.offset_set(base, c);
        if !copied && c.contour_was_ccw {
            self.reverse_set(&mut base);
        }
        ret
    }
}

struct TraceInfo {
    s: Sid,
    cusp_trans: f64,
    nci_hint: Option<usize>,
    num_points: usize,
    is_right: bool,
    starts_on_cusp: bool,
    first_pass: bool,
    found_trans: bool,
}

struct Jp<'a> {
    c: &'a Ctx,
    s: Sid,
    cur: Cur,
    sxy: Bp,
    oxy: Bp,
    ut_fm: Bp,
    no_to: NibOffset,
    ccw_fm: usize,
    ccw_to: usize,
    is_right: bool,
    bend_is_ccw: bool,
}

fn index_for_utan(nc: &[NibCorner], ut: Bp, hint: Option<usize>) -> usize {
    let n = nc.len();
    if let Some(h) = hint {
        if utan_sequent(nc[h].utv[NC_IN], ut, nc[n_next(n, h)].utv[NC_IN], false) {
            return h;
        }
    }
    (0..n).find(|&i| utan_sequent(nc[i].utv[NC_IN], ut, nc[n_next(n, i)].utv[NC_IN], false)).unwrap_or(n - 1)
}

fn find_corner(sxy: Bp, txy: Bp, no: &NibOffset) -> usize {
    let mg = |k: usize| {
        let d = sub(add(sxy, no.off[k]), txy);
        d.x.abs().max(d.y.abs())
    };
    if mg(0) > mg(1) {
        1
    } else {
        0
    }
}

fn calc_join_length(fsw: f64, ut1: Bp, ut2: Bp) -> f64 {
    let costheta = dot(ut1, rev(ut2));
    fsw / ((1.0 - costheta) / 2.0).sqrt()
}

fn calc_join_limit(c: &Ctx, fsw: f64) -> f64 {
    if c.joinlimit <= 0.0 {
        return f64::MAX;
    }
    if !c.jlrelative {
        return c.joinlimit;
    }
    c.joinlimit * fsw
}

fn calc_cap_extend(c: &Ctx, fsw: f64) -> f64 {
    if c.extendcap <= 0.0 {
        return 0.0;
    }
    if !c.ecrelative {
        return c.extendcap;
    }
    c.extendcap * fsw
}

impl Splines {
    /// SplineSetStroke over every contour; the result replaces them.
    fn stroke_all(&mut self, si: &StrokeInfo, order2: bool) {
        let srcs: Vec<Ss> = self.sets.iter().flatten().copied().collect();
        let out = self.stroke_sets(srcs, si, order2);
        self.sets = out.into_iter().map(Some).collect();
    }

    /// SplineSetStroke: the stroke of `srcs`, which stay as they are.
    fn stroke_sets(&mut self, srcs: Vec<Ss>, si: &StrokeInfo, order2: bool) -> Vec<Ss> {
        let mut smpl = super::Simplify { flags: super::sf::FORCE_LINES | super::sf::MERGE_LINES | super::sf::SMOOTH_CURVES | super::sf::SET_START_TO_EXTREMUM, err: 0.25, tan_bounds: 0.1, linefixup: 0.005, linelenmax: 0.0 };
        let mr = if si.height != 0.0 { si.height / 2.0 } else { si.width / 2.0 };
        let ratio_al = match si.al {
            ArcLimit::Auto => {
                if matches!(si.stroke_type, StrokeType::Round | StrokeType::Calligraphic) {
                    let wh = si.height / si.width;
                    si.joinlimit < 4.0 && si.jlrelative && (wh >= 2.0 || wh <= 0.5)
                } else {
                    si.joinlimit < 4.0 && si.jlrelative
                }
            }
            al => al == ArcLimit::Ratio,
        };
        if !si.extrema {
            smpl.flags |= super::sf::IGNORE_EXTREMA;
        }
        let mut acctarget = si.accuracy_target;
        if acctarget < MIN_ACCURACY {
            log_error(&format!("Warning: Accuracy target {acctarget:.6} less than minimum {MIN_ACCURACY:.6}, using {MIN_ACCURACY:.6} instead\n"));
            acctarget = MIN_ACCURACY;
        }
        smpl.err = acctarget;
        let (sn, co) = if si.penangle != 0.0 { (si.penangle.sin(), si.penangle.cos()) } else { (0.0, 1.0) };
        let mut trans = [co, sn, -sn, co, 0.0, 0.0];
        let mut pseudo_origin = Bp::default();
        let nibtype;
        let maxdim;
        let nibs: Vec<Ss> = if matches!(si.stroke_type, StrokeType::Round | StrokeType::Calligraphic) {
            nibtype = if si.stroke_type == StrokeType::Round { NibType::Ellip } else { NibType::Rect };
            let nib = self.unit_shape(if si.stroke_type == StrokeType::Round { 0 } else { -4 });
            trans[0] *= si.width / 2.0;
            trans[1] *= si.width / 2.0;
            trans[2] *= mr;
            trans[3] *= mr;
            maxdim = (si.width / 2.0).max(mr);
            vec![nib]
        } else {
            nibtype = NibType::Convex;
            let user = Splines::from_contours(si.nib.as_deref().unwrap_or(&[]), false);
            let base = self.absorb(user);
            let nibs: Vec<Ss> = base.into_iter().map(|ss| self.ps_approx(ss)).collect();
            let b = self.sets_find_bounds(&nibs);
            if !si.leave_users_center {
                trans[4] = -(b.minx + b.maxx) / 2.0;
                trans[5] = -(b.miny + b.maxy) / 2.0;
            } else {
                pseudo_origin = Bp::new((b.minx + b.maxx) / 2.0, (b.miny + b.maxy) / 2.0);
            }
            maxdim = ((b.maxx - b.minx).powf(2.0) + (b.maxy - b.miny).powf(2.0)).sqrt() / 2.0;
            nibs
        };
        let log_maxdim = (maxdim.max(mr).ln() - LOG_MAXDIM_ADJ).max(1.0);
        for &n in &nibs {
            self.transform_set(n, &trans);
        }
        let mut out: Vec<Ss> = Vec::new();
        for &nib in &nibs {
            let nibcorners = self.build_nib_corners(nib);
            let mut c = Ctx {
                nibtype,
                join: si.join,
                cap: si.cap,
                rmov: si.rmov,
                joinlimit: si.joinlimit,
                extendcap: si.extendcap,
                acctarget,
                nib,
                nibcorners,
                pseudo_origin,
                log_maxdim,
                jlrelative: si.jlrelative,
                ecrelative: si.ecrelative,
                remove_inner: si.removeinternal,
                remove_outer: si.removeexternal,
                ratio_al,
                contour_was_ccw: false,
            };
            for &ss in &srcs {
                out.extend(self.set_stroke(ss, &mut c));
            }
        }
        self.with_sets(out, |sp| {
            if order2 {
                sp.convert_to_order2();
            }
            if si.rmov == Rmov::Layer {
                sp.remove_overlap(super::splineoverlap::Overlap::Remove);
            }
            if si.extrema {
                for i in 0..sp.sets.len() {
                    if sp.sets[i].is_some() {
                        sp.set_add_extrema(i, super::Extrema::All, 1000.0);
                    }
                }
            }
            if si.simplify {
                sp.char_simplify(&smpl, None);
            } else {
                sp.categorize_all();
            }
        })
    }

    /// Appends another arena's contours, returning them.
    fn absorb(&mut self, other: Splines) -> Vec<Ss> {
        let (po, so) = (self.p.len(), self.s.len());
        for mut p in other.p {
            p.next = p.next.map(|s| s + so);
            p.prev = p.prev.map(|s| s + so);
            self.p.push(p);
        }
        for mut s in other.s {
            s.from += po;
            s.to += po;
            self.s.push(s);
        }
        other.sets.into_iter().flatten().map(|ss| Ss { first: ss.first + po, last: ss.last + po }).collect()
    }

    /// SplineSetsConvertOrder to quadratic, through the model's
    /// conversion.
    fn convert_to_order2(&mut self) {
        let contours: Vec<Contour> = self.sets.iter().flatten().map(|&ss| self.set_contour(ss)).collect();
        let quad = crate::order2::convert(&contours, true);
        let fresh = Splines::from_contours(&quad, true);
        self.sets.clear();
        let sets = self.absorb(fresh);
        self.sets = sets.into_iter().map(Some).collect();
        self.order2 = true;
    }
}

/// Checks each contour as a nib (NibIsValid); the first problem found.
pub fn nib_check(nib: &[Contour]) -> Result<(), ShapeType> {
    let mut sp = Splines::from_contours(nib, false);
    let sets: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
    for ss in sets {
        let ss = sp.ps_approx(ss);
        match sp.nib_is_valid(ss) {
            ShapeType::Convex => {}
            e => return Err(e),
        }
    }
    Ok(())
}

/// SplineSetStroke on a glyph's foreground.
pub fn stroke_glyph(g: &mut crate::font::Glyph, si: &StrokeInfo, order2: bool) {
    if g.contours.is_empty() {
        return;
    }
    super::run(g, order2, |sp| sp.stroke_all(si, order2));
}

static CONVEX: std::sync::Mutex<Option<Vec<Contour>>> = std::sync::Mutex::new(None);

/// StrokeSetConvex for the one slot FontForge keeps without a window
/// ("default").
pub fn set_convex(nib: Vec<Contour>) {
    *CONVEX.lock().unwrap() = Some(nib);
}

/// StrokeGetConvex for the "default" slot.
pub fn get_convex() -> Option<Vec<Contour>> {
    CONVEX.lock().unwrap().clone()
}

/// UnitShape as a contour: a regular n-gon inscribed in the unit circle
/// (circumscribed for negative n), a square for |n| < 3, a circle for 0.
pub fn unit_shape(n: i32) -> Contour {
    let mut sp = Splines { p: Vec::new(), s: Vec::new(), sets: Vec::new(), order2: false };
    let ss = sp.unit_shape(n);
    sp.set_contour(ss)
}

/// FVOutline on one glyph: the outline `width` wide around the contours,
/// added to them.
pub fn outline(g: &mut crate::font::Glyph, width: f64, order2: bool) {
    if g.contours.is_empty() {
        return;
    }
    let si = StrokeInfo { removeexternal: true, width: width * 2.0, ..Default::default() };
    super::run(g, order2, |sp| {
        let base: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
        let temp = sp.stroke_sets(base.clone(), &si, order2);
        let all: Vec<Ss> = base.into_iter().chain(temp).collect();
        let all = sp.sets_correct(all);
        sp.sets = all.into_iter().map(Some).collect();
    });
}

/// FVInline on one glyph: an outline `width` wide set in by `inset`.
pub fn inline(g: &mut crate::font::Glyph, width: f64, inset: f64, order2: bool) {
    if g.contours.is_empty() {
        return;
    }
    let mut si = StrokeInfo { removeexternal: true, ..Default::default() };
    super::run(g, order2, |sp| {
        let base: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
        si.width = width * 2.0;
        let temp = sp.stroke_sets(base.clone(), &si, order2);
        si.width = (width + inset) * 2.0;
        let temp2 = sp.stroke_sets(base.clone(), &si, order2);
        let all: Vec<Ss> = base.into_iter().chain(temp).chain(temp2).collect();
        let all = sp.sets_correct(all);
        sp.sets = all.into_iter().map(Some).collect();
    });
}
