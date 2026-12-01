//! FontForge's conversion between cubic and quadratic outlines, ported from
//! splineorder2.c: `SSttfApprox` approximates each cubic spline with
//! quadratic ones (TrueType output, `font.is_quadratic = True`,
//! `SetFontOrder(2)`), `SSPSApprox` raises each quadratic spline to a cubic.
//!
//! The arithmetic is the C's in doubles as clang builds it for arm64, which
//! fuses `a*b + c` within an expression into one rounding (the left product
//! first), so those steps use `mul_add`. Outlines come in and go out as
//! [`Contour`]s in FontForge's point order: a closed contour starts at its
//! first on-curve point and quadratic contours list every on-curve point,
//! implied ones included.

use crate::autowidth::{cubic_solve, real_near, rint, Spline, Spline1};
use crate::font::{Font, Glyph};
use crate::outline::{Contour, Point, PointType};

type P = [f64; 2];

/// FontForge's `enum pointtype`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pt {
    Curve,
    Corner,
    Tangent,
    HvCurve,
}

/// A `SplinePoint` of a spline set being built. Links are indices into the
/// set's points; the spline ending at a point is described by `prev` and
/// `prev_linear` (its `islinear`), which is all the conversion reads back.
/// `nextcpindex` and `ttfindex` are FontForge's TrueType point numbers
/// (0xfffe none, 0xffff not numbered): a quadratic spline from a point whose
/// control is numbered keeps a control point that sits on an end point, and
/// TrueType output numbers them again. `dont` is `dontinterpolate`.
#[derive(Clone, Copy, Debug)]
struct Sp {
    me: P,
    nextcp: P,
    prevcp: P,
    nonextcp: bool,
    noprevcp: bool,
    pt: Pt,
    next: Option<usize>,
    prev: Option<usize>,
    prev_linear: bool,
    nextcpindex: u32,
    ttfindex: u32,
    dont: bool,
    /// A missing control whose stale number matched when FontForge first
    /// numbered the points, so it kept one ([`KEEPCP`]).
    keepcp: bool,
    /// The coefficients of the spline from this point, and whether it is
    /// a line, when they are not what SplineRefigure2 gives its points:
    /// FontForge builds some splines from fitted coefficients and later
    /// relinks or nudges them without refiguring ([`STALE`]).
    coef: Option<([Spline1; 2], bool)>,
}

impl Sp {
    /// `SplinePointCreate`.
    fn new(me: P) -> Sp {
        Sp { me, nextcp: me, prevcp: me, nonextcp: true, noprevcp: true, pt: Pt::Curve, next: None, prev: None, prev_linear: false, nextcpindex: 0xfffe, ttfindex: 0xfffe, dont: false, keepcp: false, coef: None }
    }
}

/// A spline set: its points (some unlinked once dropped) from `pts[0]`.
#[derive(Clone, Default)]
struct Set {
    pts: Vec<Sp>,
}

impl Set {
    fn create(&mut self, me: P) -> usize {
        self.pts.push(Sp::new(me));
        self.pts.len() - 1
    }

    fn link(&mut self, from: usize, to: usize, linear: bool) {
        self.pts[from].coef = None;
        self.pts[from].next = Some(to);
        self.pts[to].prev = Some(from);
        self.pts[to].prev_linear = linear;
    }

    /// `SplineMake2`: links a quadratic spline, its control point the
    /// one both ends carry (`SplineRefigure2` for points whose control
    /// points carry no TrueType number).
    fn make2(&mut self, from: usize, to: usize) {
        let (f, t) = (self.pts[from], self.pts[to]);
        let none = f.nextcpindex >= 0xfffe && (f.nextcp == f.me || t.prevcp == t.me);
        if none {
            self.pts[from].nextcp = f.me;
            self.pts[to].prevcp = t.me;
        } else if f.nextcp == f.me {
            self.pts[to].prevcp = f.me;
        } else if t.prevcp == t.me {
            self.pts[from].nextcp = t.me;
        }
        let (f, t) = (self.pts[from], self.pts[to]);
        if !none && f.nextcp != t.prevcp {
            let mid = [(f.nextcp[0] + t.prevcp[0]) / 2.0, (f.nextcp[1] + t.prevcp[1]) / 2.0];
            self.pts[from].nextcp = mid;
            self.pts[to].prevcp = mid;
        }
        self.pts[from].nonextcp = none;
        self.pts[to].noprevcp = none;
        let cp = self.pts[from].nextcp;
        let linear = none
            || (0..2).all(|k| {
                let c = 2.0 * (cp[k] - f.me[k]);
                let b = t.me[k] - f.me[k] - c;
                real_near(b, 0.0)
            });
        self.link(from, to, linear);
    }

    /// SplineRefigure2's coefficients for the spline from `from`.
    fn fresh_coef(&self, from: usize) -> ([Spline1; 2], bool) {
        let f = self.pts[from];
        let t = self.pts[f.next.unwrap()];
        if f.nonextcp && t.noprevcp {
            return ([0, 1].map(|k| Spline1 { a: 0.0, b: 0.0, c: t.me[k] - f.me[k], d: f.me[k] }), true);
        }
        let z = |v: f64| if real_near(v, 0.0) { 0.0 } else { v };
        let s = [0, 1].map(|k| {
            let c = 2.0 * (f.nextcp[k] - f.me[k]);
            let b = t.me[k] - f.me[k] - c;
            Spline1 { a: 0.0, b: z(b), c: z(c), d: f.me[k] }
        });
        let linear = s[0].b == 0.0 && s[1].b == 0.0;
        (s, linear)
    }

    /// The coefficients the spline from `from` actually has.
    fn coef_of(&self, from: usize) -> ([Spline1; 2], bool) {
        self.pts[from].coef.unwrap_or_else(|| self.fresh_coef(from))
    }

    /// The points from the first, following the splines.
    fn walk(&self) -> Vec<usize> {
        let mut out = vec![0];
        let mut at = 0;
        while let Some(n) = self.pts[at].next {
            if n == 0 {
                break;
            }
            out.push(n);
            at = n;
        }
        out
    }
}

// ----------------------------------------------------------- numerics

fn real_nearish(a: f64, b: f64) -> bool {
    let d = a - b;
    d < 0.001 && d > -0.001
}

/// `(3a t + 2b) t + c`, fused as clang does.
fn slope(s: &Spline1, t: f64) -> f64 {
    (3.0 * s.a).mul_add(t, 2.0 * s.b).mul_add(t, s.c)
}

/// `((a tmax + b) tmax + c) tmax - ((a tmin + b) tmin + c) tmin`.
fn span(s: &Spline1, tmin: f64, tmax: f64) -> f64 {
    let lo = s.a.mul_add(tmin, s.b).mul_add(tmin, s.c) * tmin;
    s.a.mul_add(tmax, s.b).mul_add(tmax, s.c).mul_add(tmax, -lo)
}

/// A quadratic `(b t + c) t + d`.
fn quad_at(s: &Spline1, t: f64) -> f64 {
    s.b.mul_add(t, s.c).mul_add(t, s.d)
}

fn eval(ps: &Spline, t: f64) -> P {
    [ps.s[0].at(t), ps.s[1].at(t)]
}

/// The bounding box of a spline's points and control points.
fn cp_bounds(ps: &Spline) -> [f64; 4] {
    [ps.from, ps.next, ps.prev, ps.to].iter().fold([ps.from[0], ps.from[1], ps.from[0], ps.from[1]], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
}

/// The control point where the tangents at `a` (slope `sa`) and `b`
/// (slope `sb`) meet, one coordinate: `-(ay - (say/sax) ax - by +
/// (sby/sbx) bx) / (say/sax - sby/sbx)` with `k` picking x or y.
fn meet(a: P, sa: P, b: P, sb: P, k: usize) -> f64 {
    let o = 1 - k;
    let (m1, m2) = (sa[o] / sa[k], sb[o] / sb[k]);
    -(m2.mul_add(b[k], (-m1).mul_add(a[k], a[o]) - b[o])) / (m1 - m2)
}

/// `Spline2DFindPointsOfInflection`.
fn inflections(ps: &Spline) -> Vec<f64> {
    let [x, y] = ps.s;
    let a = 3.0 * y.a.mul_add(x.b, -(x.a * y.b));
    let b = 3.0 * x.c.mul_add(y.a, -(y.c * x.a));
    let c = x.c.mul_add(y.b, -(y.c * x.b));
    let mut poi = Vec::new();
    if !real_near(a, 0.0) {
        let disc = b.mul_add(b, -(4.0 * a * c));
        if disc < 0.0 {
            return poi;
        }
        let disc = disc.sqrt();
        let t = (-b + disc) / (2.0 * a);
        if (0.0..=1.0).contains(&t) {
            poi.push(t);
        }
        let t = (-b - disc) / (2.0 * a);
        if (0.0..=1.0).contains(&t) {
            if poi.len() == 1 && poi[0] > t {
                poi.insert(0, t);
            } else {
                poi.push(t);
            }
        }
    } else if !real_near(b, 0.0) {
        let t = -c / b;
        if (0.0..=1.0).contains(&t) {
            poi.push(t);
        }
    }
    poi
}

// ------------------------------------------------- cubic to quadratic

/// `comparespline`: does the quadratic `ttf` stay within `err` of the
/// cubic `ps` between `tmin` and `tmax`?
fn compare_spline(ps: &Spline, ttf: &[Spline1; 2], tmin: f64, tmax: f64, err: f64) -> bool {
    let bb = cp_bounds(ps);
    let mut t = 0.1;
    while t < 0.99 {
        let (d, o) = (quad_at(&ttf[0], t), quad_at(&ttf[1], t));
        if d < bb[0] || d > bb[2] || o < bb[1] || o > bb[3] {
            return false;
        }
        t += 0.1;
    }

    let (dx, dy) = (span(&ps.s[0], tmin, tmax).abs(), span(&ps.s[1], tmin, tmax).abs());
    let (dim, ddim) = if dx > dy { (0, dx) } else { (1, dy) };
    let other = 1 - dim;
    let (td, to) = (&ttf[dim], &ttf[other]);
    let near = |tt: f64, o: f64| (-0.1..=1.1).contains(&tt) && {
        let val = quad_at(to, tt);
        val > o - err && val < o + err
    };
    let dt = (tmax - tmin) / ddim;
    let mut t = tmin;
    while t <= tmax {
        if t > tmax - dt / 8.0 {
            t = tmax;
        }
        let (d, o) = (ps.s[dim].at(t), ps.s[other].at(t));
        let tt = if td.b == 0.0 {
            (d - td.d) / td.c
        } else {
            let sq = td.c.mul_add(td.c, -(4.0 * td.b * (td.d - d)));
            if sq < 0.0 {
                return false;
            }
            let sq = sq.sqrt();
            if near((-td.c - sq) / (2.0 * td.b), o) {
                t += dt;
                continue;
            }
            (-td.c + sq) / (2.0 * td.b)
        };
        if !near(tt, o) {
            return false;
        }
        t += dt;
    }

    let mut t = 0.125;
    while t < 1.0 {
        let (d, o) = (quad_at(td, t), quad_at(to, t));
        let ts = cubic_solve(&ps.s[dim], d);
        if !ts.iter().any(|&u| u != -1.0 && {
            let val = ps.s[other].at(u);
            val > o - err && val < o + err
        }) {
            return false;
        }
        t += 0.125;
    }
    true
}

/// `MakeQuadSpline`: ends a quadratic spline (or a line, when `ttf` is
/// straight) at `(x, y)`.
fn make_quad_spline(o: &mut Set, start: usize, ttf: &[Spline1; 2], at: P, tmax: f64, ps: &Spline) -> usize {
    let end = o.create(at);
    let at = if tmax == 1.0 { ps.to } else { at };
    // `*new = *ttf`: the spline keeps the fitted coefficients.
    if ttf[0].b == 0.0 && ttf[1].b == 0.0 {
        o.pts[end].noprevcp = true;
        o.pts[end].prevcp = at;
        o.link(start, end, true);
        o.pts[start].coef = Some((*ttf, true));
    } else {
        let cp = [ttf[0].c / 2.0 + ttf[0].d, ttf[1].c / 2.0 + ttf[1].d];
        o.pts[end].prevcp = cp;
        o.pts[start].nextcp = cp;
        o.pts[start].nonextcp = false;
        o.pts[end].noprevcp = false;
        o.link(start, end, false);
        o.pts[start].coef = Some((*ttf, false));
    }
    end
}

/// `buildtestquads`: the quadratic through `(xmin, ymin)`, `c` and `at`,
/// if its control point is sane and it follows the cubic.
fn build_test_quads(ttf: &mut [Spline1; 2], min: P, c: P, at: P, tmin: f64, t: f64, err: f64, ps: &Spline, bb: &[f64; 4]) -> bool {
    let fudge = (bb[2] - bb[0]) + (bb[3] - bb[1]);
    if c[0] < bb[0] - fudge || c[0] > bb[2] + fudge || c[1] < bb[1] - fudge || c[1] > bb[3] + fudge {
        return false;
    }
    let seg = [at[0] - min[0], at[1] - min[1]];
    let backwards = |cp: P| {
        let para = seg[0].mul_add(cp[0], seg[1] * cp[1]);
        let normal = seg[0].mul_add(cp[1], -(seg[1] * cp[0])).abs();
        para < 0.0 && -para > 4.0 * normal
    };
    if backwards([c[0] - min[0], c[1] - min[1]]) || backwards([at[0] - c[0], at[1] - c[1]]) {
        return false;
    }
    *ttf = [0, 1].map(|k| Spline1 { a: 0.0, b: min[k] + at[k] - 2.0 * c[k], c: 2.0 * (c[k] - min[k]), d: min[k] });
    compare_spline(ps, ttf, tmin, t, err)
}

/// `LinearSpline`: a line from `start` to the cubic's point at `tmax`.
fn linear_spline(o: &mut Set, ps: &Spline, start: usize, tmax: f64) -> usize {
    let at = if tmax == 1.0 { ps.to } else { eval(ps, tmax) };
    let end = o.create(at);
    o.pts[start].nextcp = o.pts[start].me;
    o.link(start, end, true);
    let me = o.pts[start].me;
    o.pts[start].coef = Some(([0, 1].map(|k| Spline1 { a: 0.0, b: 0.0, c: at[k] - me[k], d: me[k] }), true));
    end
}

/// `_ttfapprox`: walks back from `tmax` looking for the longest quadratic
/// (or line) from `start` that follows the cubic, then repeats from there.
fn ttfapprox_range(o: &mut Set, ps: &Spline, mut tmin: f64, tmax: f64, mut start: usize) -> usize {
    let [sx, sy] = &ps.s;
    let rend = eval(ps, tmax);
    let end = [rint(rend[0]), rint(rend[1])];
    let dend = [slope(sx, tmax), slope(sy, tmax)];
    let bb = cp_bounds(ps);
    let mut ttf = [Spline1::default(); 2];
    let mut cnt = -1;
    loop {
        cnt += 1;
        let min = o.pts[start].me;
        let dmin = [slope(sx, tmin), slope(sy, tmin)];
        let (dx, dy) = (span(sx, tmin, tmax).abs(), span(sy, tmin, tmax).abs());
        let ddim = if dx > dy { dx } else { dy };
        let err = if ddim / 3000.0 < 1.0 { 1.0 } else { ddim / 3000.0 };

        if ddim < 2.0 || (dend[0] == 0.0 && rint(min[0]) == end[0] && dy <= 10.0 && cnt != 0) || (dend[1] == 0.0 && rint(min[1]) == end[1] && dx <= 10.0 && cnt != 0) {
            if cnt == 0 || o.pts[start].noprevcp {
                return linear_spline(o, ps, start, tmax);
            }
            // Close enough to the end: move the point there; the spline
            // into it only has its b terms moved by the cubic's end.
            if let Some(p) = o.pts[start].prev {
                let (mut c, lin) = o.coef_of(p);
                let me = o.pts[start].me;
                c[0].b += ps.to[0] - me[0];
                c[1].b += ps.to[1] - me[1];
                o.pts[p].coef = Some((c, lin));
            }
            let sp = o.pts[start];
            o.pts[start].prevcp = [sp.prevcp[0] + (rend[0] - sp.me[0]), sp.prevcp[1] + (rend[1] - sp.me[1])];
            if let Some(p) = sp.prev.filter(|&p| !o.pts[p].nonextcp) {
                o.pts[p].nextcp = o.pts[start].prevcp;
            }
            o.pts[start].me = rend;
            return start;
        }

        let dt = (tmax - tmin) / ddim;
        let mut found = None;
        let mut t = tmax;
        while t > tmin + dt / 128.0 {
            let at = eval(ps, t);
            let d = [slope(sx, t), slope(sy, t)];
            // Parallel end slopes: no quadratic, though maybe a line.
            if (dmin[0] == 0.0 && d[0] == 0.0) || (dmin[1] == 0.0 && d[1] == 0.0) || (d[0] != 0.0 && dmin[0] != 0.0 && real_nearish(d[1] / d[0], dmin[1] / dmin[0])) {
                t -= dt;
                continue;
            }
            let c = [0, 1].map(|k| if d[k] == 0.0 { at[k] } else if dmin[k] == 0.0 { min[k] } else { meet(min, dmin, at, d, k) });
            if build_test_quads(&mut ttf, min, c, at, tmin, t, err, ps, &bb) {
                found = Some((make_quad_spline(o, start, &ttf, at, t, ps), t));
                break;
            }
            let line = [0, 1].map(|k| Spline1 { a: 0.0, b: 0.0, c: at[k] - min[k], d: min[k] });
            if compare_spline(ps, &line, tmin, t, err) {
                found = Some((linear_spline(o, ps, start, t), t));
                break;
            }
            t -= dt;
        }
        match found {
            Some((sp, t)) if t == tmax => return sp,
            Some((sp, t)) => {
                tmin = t;
                start = sp;
            }
            None => {
                tmin += dt;
                start = linear_spline(o, ps, start, tmin);
            }
        }
    }
}

/// `__ttfApprox`: the walk above, redone in pieces split at the points of
/// inflection when it had to fall back on lines.
fn ttf_approx_split(o: &mut Set, ps: &Spline, mut tmin: f64, tmax: f64, mut start: usize) -> usize {
    let end = ttfapprox_range(o, ps, tmin, tmax, start);
    if ps.known_linear {
        return end;
    }
    let mut s = o.pts[start].next;
    while let Some(n) = s.filter(|&n| !o.pts[n].prev_linear) {
        s = o.pts[n].next;
    }
    if s.is_none() {
        return end;
    }
    o.pts[start].next = None;
    let mut poi = inflections(ps);
    if poi.len() == 2 {
        if real_nearish(poi[0], poi[1]) {
            poi.pop();
        } else if poi[0] > poi[1] {
            poi.swap(0, 1);
        }
    }
    for t in poi {
        start = ttfapprox_range(o, ps, tmin, t, start);
        tmin = t;
    }
    ttfapprox_range(o, ps, tmin, tmax, start)
}

/// `QPoint`: a point of a candidate quadratic run.
#[derive(Clone, Copy, Default)]
struct Q {
    bp: P,
    cp: P,
    t: f64,
}

/// `comparedata`.
fn compare_data(ps: &Spline, data: &[Q], qfirst: usize, qlast: usize, round_to_int: bool, test_level: i32) -> bool {
    if qfirst == qlast {
        return false;
    }
    let err = if round_to_int { 1.5 } else { 1.0 } * (test_level + 1) as f64;
    let opposed = |cp: P, me: P, own: P| (cp[0] - me[0]).mul_add(own[0] - me[0], (cp[1] - me[1]) * (own[1] - me[1])) < 0.0;
    if opposed(data[qlast - 2].cp, ps.to, ps.prev) || opposed(data[qfirst - 1].cp, ps.from, ps.next) {
        return false;
    }
    (qfirst..qlast).all(|i| {
        let (a, b) = (data[i - 1], data[i]);
        let ttf = [0, 1].map(|k| Spline1 { a: 0.0, b: a.bp[k] + b.bp[k] - 2.0 * a.cp[k], c: 2.0 * (a.cp[k] - a.bp[k]), d: a.bp[k] });
        compare_spline(ps, &ttf, a.t, b.t, err)
    })
}

/// `CvtDataToSplines`.
fn cvt_data_to_splines(o: &mut Set, data: &[Q], qfirst: usize, qlast: usize, mut start: usize) -> usize {
    for i in qfirst..qlast {
        let end = o.create(data[i].bp);
        o.pts[start].nextcp = data[i - 1].cp;
        o.pts[end].prevcp = data[i - 1].cp;
        o.make2(start, end);
        start = end;
    }
    start
}

/// `SplineWithWellBehavedControlPoints`.
fn well_behaved(ps: &Spline) -> bool {
    let mut unit = [ps.to[0] - ps.from[0], ps.to[1] - ps.from[1]];
    let len = unit[0].mul_add(unit[0], unit[1] * unit[1]).sqrt();
    if len != 0.0 {
        unit = [unit[0] / len, unit[1] / len];
    }
    let npos = (ps.next[0] - ps.from[0]).mul_add(unit[0], (ps.next[1] - ps.from[1]) * unit[1]);
    let ppos = (ps.prev[0] - ps.from[0]).mul_add(unit[0], (ps.prev[1] - ps.from[1]) * unit[1]);
    npos >= 0.0 && ppos <= len
}

/// `PrettyApprox`: tries quadratic runs of one to ten splines, their
/// control points from the tangents at both ends, for the stretch from
/// `tmin` to `tmax`; appends the run to `data` and returns its new length,
/// or -1.
fn pretty_approx(ps: &Spline, tmin: f64, tmax: f64, data: &mut [Q], qcnt: isize, round_to_int: bool, test_level: i32) -> isize {
    if qcnt == -1 {
        return -1;
    }
    let qcnt = qcnt as usize;
    let [sx, sy] = &ps.s;
    let slope_at = |t: f64| [slope(sx, t), slope(sy, t)];
    let mut slopemin = slope_at(tmin);
    if slopemin == [0.0, 0.0] {
        // No control point at the start: the slope there says nothing.
        slopemin = slope_at(tmin + (tmax - tmin) / 256.0);
    }
    let mut end = eval(ps, tmax);
    let mut slopeend = slope_at(tmax);
    // The C tests slopemin again here, not slopeend.
    if slopemin == [0.0, 0.0] {
        slopeend = slope_at(tmax - (tmax - tmin) / 256.0);
    }
    let start = data[qcnt - 1].bp;
    let mut unit = [end[0] - start[0], end[1] - start[1]];
    let splinelen = unit[0].mul_add(unit[0], unit[1] * unit[1]).sqrt();
    if splinelen != 0.0 {
        unit = [unit[0] / splinelen, unit[1] / splinelen];
    }
    let good_check = well_behaved(ps);
    if round_to_int && tmax != 1.0 {
        end = [rint(end[0]), rint(end[1])];
    }
    let (dx, dy) = (end[0] - data[qcnt - 1].bp[0], end[1] - data[qcnt - 1].bp[1]);
    let distance = dx.mul_add(dx, dy * dy);
    if distance < 0.3 {
        // Too short to matter in TrueType: a line.
        data[qcnt - 1].cp = data[qcnt - 1].bp;
        data[qcnt].bp = end;
        data[qcnt].t = 1.0;
        return qcnt as isize + 1;
    }
    let pos = |p: P| (p[0] - start[0]).mul_add(unit[0], (p[1] - start[1]) * unit[1]);
    let mut data2 = [Q::default(); 12];
    for ptcnt in 0..10usize {
        if ptcnt > 1 && distance / ((ptcnt * ptcnt) as f64) < 16.0 {
            return -1;
        }
        let mut q = qcnt;
        data2[ptcnt + 1].bp = end;
        let (mut lastpos, mut lastpos2) = (0.0, splinelen);
        let pc = (ptcnt + 1) as f64;
        let mut ok = true;
        for i in 0..=ptcnt {
            let (left, right) = ((ptcnt - i) as f64, (i + 1) as f64);
            let tstart = tmin.mul_add(left, tmax * right) / pc;
            let mid = eval(ps, tstart);
            if i == 0 {
                let sm = slope_at(tstart);
                let from = data[q - 1].bp;
                let mut cp = [0.0; 2];
                for k in 0..2 {
                    let o = 1 - k;
                    cp[k] = if sm[k] == 0.0 {
                        mid[k]
                    } else if slopemin[k] == 0.0 {
                        from[k]
                    } else if real_near(slopemin[o] / slopemin[k], sm[o] / sm[k]) {
                        ok = false;
                        break;
                    } else {
                        meet(from, slopemin, mid, sm, k)
                    };
                }
                if !ok {
                    break;
                }
                data[q - 1].cp = cp;
            } else {
                data[q - 1].cp = [2.0 * data[q - 1].bp[0] - data[q - 2].cp[0], 2.0 * data[q - 1].bp[1] - data[q - 2].cp[1]];
            }
            let (midpos, cppos) = (pos(mid), pos(data[q - 1].cp));
            if ((good_check || i != 0) && cppos < lastpos) || cppos > midpos {
                ok = false;
                break;
            }
            lastpos = midpos;
            data[q].bp = mid;
            data[q].t = tstart;
            q += 1;

            let tstart = tmax.mul_add(left, tmin * right) / pc;
            let mid = eval(ps, tstart);
            let j = ptcnt - i;
            if i == 0 {
                let sm = slope_at(tstart);
                let to = data2[j + 1].bp;
                let mut cp = [0.0; 2];
                for k in 0..2 {
                    let o = 1 - k;
                    cp[k] = if sm[k] == 0.0 {
                        mid[k]
                    } else if slopeend[k] == 0.0 {
                        to[k]
                    } else if real_near(slopeend[o] / slopeend[k], sm[o] / sm[k]) {
                        ok = false;
                        break;
                    } else {
                        meet(to, slopeend, mid, sm, k)
                    };
                }
                if !ok {
                    break;
                }
                data2[j].cp = cp;
            } else {
                data2[j].cp = [2.0 * data2[j + 1].bp[0] - data2[j + 1].cp[0], 2.0 * data2[j + 1].bp[1] - data2[j + 1].cp[1]];
            }
            data2[j].bp = mid;
            let (midpos, cppos) = (pos(mid), pos(data2[j].cp));
            if ((good_check || i != 0) && cppos > lastpos2) || cppos < midpos {
                ok = false;
                break;
            }
            lastpos2 = midpos;
        }
        if !ok {
            continue;
        }
        let bad = |a: Q, b: Q, cp: P| (b.bp[0] - a.bp[0]) * (cp[0] - a.bp[0]) < 0.0 || (b.bp[1] - a.bp[1]) * (cp[1] - a.bp[1]) < 0.0;
        if bad(data2[ptcnt], data2[ptcnt + 1], data2[ptcnt].cp) {
            // The run from the end is bad: keep the one from the start.
        } else if bad(data[qcnt], data[qcnt - 1], data[qcnt - 1].cp) {
            for i in 0..=ptcnt {
                data[qcnt + i - 1].cp = data2[i].cp;
                data[qcnt + i - 1].bp = data2[i].bp;
            }
        } else if ptcnt != 0 {
            for i in 0..=ptcnt {
                let (l, r) = ((ptcnt - i) as f64, i as f64);
                let c = data[qcnt + i - 1].cp;
                data[qcnt + i - 1].cp = [c[0].mul_add(l, data2[i].cp[0] * r) / ptcnt as f64, c[1].mul_add(l, data2[i].cp[1] * r) / ptcnt as f64];
            }
        }
        if round_to_int {
            for i in 0..=ptcnt {
                let c = data[qcnt + i - 1].cp;
                data[qcnt + i - 1].cp = [rint(c[0]), rint(c[1])];
            }
        }
        for i in 0..ptcnt {
            let (a, b) = (data[qcnt + i].cp, data[qcnt + i - 1].cp);
            data[qcnt + i].bp = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        }
        if compare_data(ps, data, qcnt, q, round_to_int, test_level) {
            return q as isize;
        }
    }
    -1
}

/// `AlreadyQuadraticCheck`: a cubic with no cubic term (or a line) needs
/// only its control point found.
fn already_quadratic(o: &mut Set, ps: &Spline, start: usize) -> Option<usize> {
    let [x, y] = &ps.s;
    let quad = (real_nearish(x.a, 0.0) && real_nearish(y.a, 0.0)) || ((x.b != 0.0 && real_nearish(x.a / x.b, 0.0)) && (y.b != 0.0 && real_nearish(y.a / y.b, 0.0)));
    if !quad {
        return None;
    }
    let sp = o.create(ps.to);
    // The spline takes the cubic's own coefficients.
    if ps.known_linear {
        o.pts[start].nonextcp = true;
        o.pts[start].nextcp = o.pts[start].me;
        o.link(start, sp, true);
        o.pts[start].coef = Some((ps.s, true));
    } else {
        let cp = [(x.c + 2.0 * x.d) / 2.0, (y.c + 2.0 * y.d) / 2.0];
        o.pts[start].nonextcp = false;
        o.pts[sp].noprevcp = false;
        o.pts[start].nextcp = cp;
        o.pts[sp].prevcp = cp;
        o.link(start, sp, false);
        o.pts[start].coef = Some((ps.s, false));
    }
    Some(sp)
}

/// `ttfApprox`: one cubic spline from `start` as quadratic splines.
fn ttf_approx(o: &mut Set, ps: &Spline, start: usize) -> usize {
    let int = |v: f64| v == rint(v);
    let half = |v: f64| 2.0 * v == rint(2.0 * v);
    // End points on the grid, or at a half where TrueType would interpolate.
    let gridded = |me: P, cp: P| (int(me[0]) && int(me[1])) || (int(me[0]) && me[0] == cp[0] && me[1] != cp[1] && half(me[1])) || (int(me[1]) && me[1] == cp[1] && me[0] != cp[0] && half(me[0]));
    let round_to_int = gridded(ps.from, ps.next) && gridded(ps.to, ps.prev);

    if let Some(end) = already_quadratic(o, ps, start) {
        return end;
    }
    let mut data = [Q::default(); 80];
    data[0].bp = ps.from;
    let qcnt = pretty_approx(ps, 0.0, 1.0, &mut data, 1, round_to_int, 0);
    if qcnt != -1 {
        return cvt_data_to_splines(o, &data, 1, qcnt as usize, start);
    }
    let mut magic: Vec<f64> = inflections(ps).into_iter().filter(|&t| t > 0.0 && t < 1.0).collect();
    magic.sort_by(f64::total_cmp);
    magic.dedup_by(|b, a| real_near(*a, *b));
    for test_level in 0..3 {
        let mut qcnt = 1;
        let mut last = 0.0;
        for &m in &magic {
            qcnt = pretty_approx(ps, last, m, &mut data, qcnt, round_to_int, test_level);
            last = m;
        }
        let qcnt = pretty_approx(ps, last, 1.0, &mut data, qcnt, round_to_int, test_level);
        if qcnt != -1 {
            return cvt_data_to_splines(o, &data, 1, qcnt as usize, start);
        }
    }
    ttf_approx_split(o, ps, 0.0, 1.0, start)
}

/// `ttfCleanup`: drops points too close to the next to matter in TrueType.
fn ttf_cleanup(o: &mut Set) {
    let same = |a: P, b: P| rint(a[0]) == rint(b[0]) && rint(a[1]) == rint(b[1]);
    let mut test = 0;
    while let Some(mut next) = o.pts[test].next {
        if same(o.pts[test].me, o.pts[next].me) {
            if o.pts[next].next.is_none() || next == 0 {
                if test == 0 {
                    break;
                }
                // The spline into `test` now ends at `next`, unrefigured.
                if let Some(p) = o.pts[test].prev {
                    o.pts[p].coef = Some(o.coef_of(p));
                }
                let t = o.pts[test];
                o.pts[next].prevcp = t.prevcp;
                o.pts[next].noprevcp = t.noprevcp;
                o.pts[next].prev = t.prev;
                o.pts[next].prev_linear = t.prev_linear;
                if let Some(p) = t.prev {
                    o.pts[p].next = Some(next);
                }
            } else {
                // `test` takes over the spline from `next`, unrefigured.
                let def = o.coef_of(next);
                let n = o.pts[next];
                o.pts[test].coef = Some(def);
                o.pts[test].nextcp = n.nextcp;
                o.pts[test].nonextcp = n.nonextcp;
                o.pts[test].next = n.next;
                let nn = n.next.unwrap();
                o.pts[nn].prev = Some(test);
                next = nn;
            }
        }
        if next == 0 {
            break;
        }
        test = next;
    }
}

/// `SplinePointCategory`, for the categorized output's smooth flags.
fn category(o: &Set, i: usize) -> Pt {
    let sp = o.pts[i];
    let (next, prev) = (sp.next.map(|n| o.pts[n].me), sp.prev.map(|p| o.pts[p].me));
    if (next.is_none() && prev.is_none()) || next == Some(sp.me) || prev == Some(sp.me) {
        return Pt::Corner;
    }
    if next.is_none() {
        return if sp.noprevcp { Pt::Corner } else { Pt::Curve };
    }
    if prev.is_none() {
        return if sp.nonextcp { Pt::Corner } else { Pt::Curve };
    }
    if sp.nonextcp && sp.noprevcp {
        return Pt::Corner;
    }
    let len = |v: P| v[0].mul_add(v[0], v[1] * v[1]).sqrt();
    let unit = |v: P, l: f64| if l != 0.0 { [v[0] / l, v[1] / l] } else { v };
    let cross = |a: P, b: P| a[0].mul_add(b[1], -(a[1] * b[0]));
    let dot = |a: P, b: P| a[0].mul_add(b[0], a[1] * b[1]);
    let (next, prev) = (next.unwrap(), prev.unwrap());
    let ncdir = [sp.nextcp[0] - sp.me[0], sp.nextcp[1] - sp.me[1]];
    let pcdir = [sp.prevcp[0] - sp.me[0], sp.prevcp[1] - sp.me[1]];
    let ndir = [next[0] - sp.me[0], next[1] - sp.me[1]];
    let pdir = [prev[0] - sp.me[0], prev[1] - sp.me[1]];
    let (nclen, pclen, nlen, plen) = (len(ncdir), len(pcdir), len(ndir), len(pdir));
    let (ncunit, pcunit, ndir, pdir) = (unit(ncdir, nclen), unit(pcdir, pclen), unit(ndir, nlen), unit(pdir, plen));
    let bounds = if sp.pt == Pt::Curve { 4.0 } else { 1.0 };
    let within = |c: f64| c < bounds && c > -bounds;
    let mut pt = Pt::Corner;
    if nclen != 0.0 && pclen != 0.0 && ((nclen >= pclen && within(cross(pcdir, ncunit))) || (pclen > nclen && within(cross(ncdir, pcunit)))) && dot(ncdir, pcdir) < 0.0 {
        pt = Pt::Curve;
    } else if (nclen == 0.0 && pclen != 0.0 && within(cross(pcdir, ndir)) && dot(pcdir, ndir) < 0.0) || (pclen == 0.0 && nclen != 0.0 && within(cross(ncdir, pdir)) && dot(ncdir, pdir) < 0.0) {
        pt = Pt::Tangent;
    }
    if pt == Pt::Curve && ((sp.nextcp[0] == sp.me[0] && sp.prevcp[0] == sp.me[0] && sp.nextcp[1] != sp.me[1]) || (sp.nextcp[1] == sp.me[1] && sp.prevcp[1] == sp.me[1] && sp.nextcp[0] != sp.me[0])) {
        pt = Pt::HvCurve;
    }
    pt
}

// ------------------------------------------------------- spline sets

/// A contour's points in FontForge's order, each with its index in the
/// contour, or `None` for an implied on-curve point made real. FontForge holds the on-curve point
/// TrueType implies between two quadratic control points as a point of its
/// own (parsettf.c `ttfbuildcontours`), so these are added for every run of
/// controls ending on a `QCurve` point, or every run when `quadratic`. A
/// closed contour starts at the first on-curve point, implied or not; the
/// one implied across the wrap goes last.
pub fn with_implied(c: &Contour, quadratic: bool) -> Vec<(Point, Option<usize>)> {
    let pts = &c.points;
    let n = pts.len();
    let closed = c.is_closed();
    // Whether the run of controls through `i` ends on a quadratic point.
    let mut quad_run = vec![quadratic; n];
    if !quadratic {
        let mut end = pts.iter().rev().find(|p| p.on_curve()).map(|p| p.typ);
        if closed {
            end = pts.iter().find(|p| p.on_curve()).map(|p| p.typ);
        }
        for i in (0..n).rev() {
            if pts[i].on_curve() {
                end = Some(pts[i].typ);
            }
            quad_run[i] = end.is_none_or(|t| t == PointType::QCurve);
        }
    }
    let mid = |a: Point, b: Point| Point { smooth: true, ..Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0, PointType::QCurve) };
    let mut out = Vec::with_capacity(n + n / 2);
    for i in 0..n {
        if i > 0 && !pts[i].on_curve() && !pts[i - 1].on_curve() && quad_run[i] {
            out.push((mid(pts[i - 1], pts[i]), None));
        }
        out.push((pts[i], Some(i)));
    }
    if closed && n > 1 && !pts[0].on_curve() && !pts[n - 1].on_curve() && quad_run[0] {
        out.push((mid(pts[n - 1], pts[0]), None));
    }
    if closed {
        if let Some(i) = out.iter().position(|(p, _)| p.on_curve()) {
            out.rotate_left(i);
        }
    }
    out
}

/// A contour as FontForge holds it: on-curve points (implied quadratic
/// points included) with their control points, and per spline whether
/// it is quadratic.
struct Source {
    pts: Vec<Sp>,
    quad: Vec<bool>,
    closed: bool,
    /// Each point's index in the contour, `None` for an implied point.
    idx: Vec<Option<usize>>,
    /// A TrueType contour that starts on the control point before its
    /// first on-curve point.
    cp_first: bool,
}

/// FontForge's TrueType numbers of a cubic SFD contour as it reads them:
/// the first point's `ttfindex`, then each on-curve point's `nextcpindex`.
type Numbers = (u32, Vec<u32>);

/// The numbers SFD loading gives a cubic glyph's points (sfd.cpp
/// `SFDGetSplineSet`): one counter through the glyph, a number for each
/// point and for the control points of each curve; a closed contour's
/// repeated start point gives its number back. `flat` lists, per contour,
/// the points ending a curve whose controls sit on its ends (read as lines).
fn sfd_numbers(cs: &[Contour], flat: &[Vec<usize>]) -> Vec<Numbers> {
    let mut t: u32 = 0;
    cs.iter()
        .enumerate()
        .map(|(ci, c)| {
            let ons: Vec<usize> = (0..c.points.len()).filter(|&i| c.points[i].on_curve()).collect();
            if ons.is_empty() {
                return (0xfffe, Vec::new());
            }
            let k = ons.len();
            let is_flat = |i: usize| flat.get(ci).is_some_and(|f| f.contains(&i));
            // Whether the segment ending at on-curve point `j` is a curve.
            let curve_into = |j: usize| {
                let end = ons[j];
                let offs = if j == 0 { c.points.len() - 1 - ons[k - 1] } else { end - ons[j - 1] - 1 };
                offs > 0 || is_flat(end)
            };
            let first = t;
            t += 1;
            let mut ncp = vec![0xfffe; k];
            for j in 1..k {
                ncp[j - 1] = if curve_into(j) {
                    t += 1;
                    t - 1
                } else {
                    0xffff
                };
                t += 1;
            }
            if c.is_closed() {
                ncp[k - 1] = if curve_into(0) {
                    t += 1;
                    t - 1
                } else {
                    0xffff
                };
            }
            (first, ncp)
        })
        .collect()
}

impl Source {
    /// `numbers`: the cubic points' numbers as SFD loading gives them,
    /// none for outlines built in Python or renumbered. Points before a
    /// quadratic spline always have a numbered control.
    fn of(c: &Contour, numbers: Option<&Numbers>) -> Option<Source> {
        let closed = c.is_closed();
        let listed = with_implied(c, false);
        let pts: Vec<Point> = listed.iter().map(|(p, _)| *p).collect();
        if pts.is_empty() || !pts[0].on_curve() {
            return None;
        }
        let raw = &c.points;
        let cp_first = closed && raw.len() > 1 && !raw[0].on_curve() && raw[1].on_curve();
        let at = |p: &Point| [p.x, p.y];
        let kind = |i: usize| {
            let p = pts[i];
            if !p.smooth {
                return Pt::Corner;
            }
            let n = pts.len();
            let (a, b) = (pts[(i + n - 1) % n], pts[(i + 1) % n]);
            let hv = |q: &Point| q.x == p.x || q.y == p.y;
            match (a.on_curve(), b.on_curve()) {
                (false, false) if hv(&a) && hv(&b) => Pt::HvCurve,
                (false, false) => Pt::Curve,
                _ => Pt::Tangent,
            }
        };
        let mut s = Source { pts: vec![Sp { pt: kind(0), ..Sp::new(at(&pts[0])) }], quad: Vec::new(), closed, idx: vec![listed[0].1], cp_first };
        let n = pts.len();
        let mut offs: Vec<P> = Vec::new();
        let stop = if closed { n + 1 } else { n };
        for k in 1..stop {
            let i = k % n;
            let p = pts[i];
            if !p.on_curve() {
                offs.push(at(&p));
                continue;
            }
            let last = s.pts.len() - 1;
            let me = at(&p);
            let mut end = Sp { pt: kind(i), ..Sp::new(me) };
            s.pts[last].nextcpindex = if offs.is_empty() {
                0xffff
            } else if p.typ == PointType::QCurve || offs.len() == 1 {
                0
            } else {
                0xfffe
            };
            match offs.len() {
                0 => s.quad.push(false),
                1 => {
                    s.pts[last].nextcp = offs[0];
                    end.prevcp = offs[0];
                    s.quad.push(true);
                }
                k if p.typ == PointType::QCurve => {
                    // Implied on-curve points between consecutive controls.
                    for w in offs.windows(2) {
                        let mid = [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0];
                        let l = s.pts.len() - 1;
                        s.pts[l].nextcp = w[0];
                        s.pts.push(Sp { prevcp: w[0], nextcp: w[1], nextcpindex: 0, ..Sp::new(mid) });
                        s.idx.push(None);
                        s.quad.push(true);
                    }
                    let l = s.pts.len() - 1;
                    s.pts[l].nextcp = offs[k - 1];
                    end.prevcp = offs[k - 1];
                    s.quad.push(true);
                }
                k => {
                    s.pts[last].nextcp = offs[0];
                    end.prevcp = offs[k - 1];
                    s.quad.push(false);
                }
            }
            offs.clear();
            if k == n {
                // The closing spline ends where the contour starts.
                s.pts[0].prevcp = end.prevcp;
            } else {
                s.pts.push(end);
                s.idx.push(listed[i].1);
            }
        }
        // Cubic SFD points carry the numbers the file gave them.
        if let Some((first, ncp)) = numbers.filter(|(_, n)| n.len() == s.pts.len() && !s.quad.iter().any(|q| *q)) {
            s.pts[0].ttfindex = *first;
            s.pts.iter_mut().zip(ncp).for_each(|(p, &n)| p.nextcpindex = n);
        }
        // `SplineRefigure`: the no-control flags agree at both ends; a
        // quadratic control keeps its number, so it stays even on an end.
        for i in 0..s.quad.len() {
            let j = (i + 1) % s.pts.len();
            let (f, t) = (s.pts[i], s.pts[j]);
            let none = !s.quad[i] && f.nextcp == f.me && t.prevcp == t.me;
            s.pts[i].nonextcp = none;
            s.pts[j].noprevcp = none;
        }
        Some(s)
    }

    /// Spline `i` as a cubic (a quadratic one raised exactly).
    fn cubic(&self, i: usize) -> Spline {
        let (f, t) = (self.pts[i], self.pts[(i + 1) % self.pts.len()]);
        if self.quad[i] && !f.nonextcp {
            let cp = f.nextcp;
            let raise = |e: P| [e[0] + 2.0 * (cp[0] - e[0]) / 3.0, e[1] + 2.0 * (cp[1] - e[1]) / 3.0];
            return Spline::cubic(f.me, raise(f.me), raise(t.me), t.me);
        }
        Spline::cubic(f.me, f.nextcp, t.prevcp, t.me)
    }

    /// Spline `i` as a quadratic, for `knownlinear`.
    fn quad_linear(&self, i: usize) -> bool {
        let (f, t) = (self.pts[i], self.pts[(i + 1) % self.pts.len()]);
        if !self.quad[i] {
            return self.cubic(i).known_linear;
        }
        f.nonextcp || Spline::quad(f.me, f.nextcp, t.me).known_linear
    }
}

/// The contour a spline set lists in Python: each point, then its next
/// control point when it has one; cubic splines list both controls.
fn contour_of(o: &Set, order: &[usize], closed: bool, quadratic: bool) -> Contour {
    let mut points = Vec::new();
    let pt = |p: P, typ: PointType| Point::new(p[0] as f64, p[1] as f64, typ);
    let curve = if quadratic { PointType::QCurve } else { PointType::Curve };
    let mut prev_off = false;
    for (k, &i) in order.iter().enumerate() {
        let sp = o.pts[i];
        let typ = if k == 0 && !closed { PointType::Move } else if prev_off { curve } else { PointType::Line };
        points.push(Point { smooth: sp.pt != Pt::Corner, ..pt(sp.me, typ) });
        if quadratic {
            // A quadratic point lists its control before its spline ends the walk.
            prev_off = !sp.nonextcp;
            if prev_off {
                points.push(pt(sp.nextcp, PointType::OffCurve));
            }
            if sp.next.is_none() {
                break;
            }
        } else {
            let Some(n) = sp.next else { break };
            prev_off = !sp.nonextcp || !o.pts[n].noprevcp;
            if prev_off {
                points.push(pt(sp.nextcp, PointType::OffCurve));
                points.push(pt(o.pts[n].prevcp, PointType::OffCurve));
            }
        }
    }
    if closed && prev_off {
        points[0].typ = curve;
    }
    Contour { points }
}

/// `SSttfApprox`: a contour as quadratic splines.
pub(crate) fn ss_ttf_approx(c: &Contour, numbers: Option<&Numbers>) -> Contour {
    let Some((o, closed)) = ss_ttf_approx_set(c, numbers) else { return c.clone() };
    contour_of(&o, &o.walk(), closed, true)
}

/// [`ss_ttf_approx`] as the spline set, and whether it is closed.
fn ss_ttf_approx_set(c: &Contour, numbers: Option<&Numbers>) -> Option<(Set, bool)> {
    let src = Source::of(c, numbers)?;
    let mut o = Set::default();
    o.pts.push(Sp { next: None, prev: None, ..src.pts[0] });
    let mut last = 0;
    for i in 0..src.quad.len() {
        last = ttf_approx(&mut o, &src.cubic(i), last);
        let to = src.pts[(i + 1) % src.pts.len()];
        o.pts[last].nextcpindex = to.nextcpindex;
        o.pts[last].ttfindex = to.ttfindex;
    }
    if src.closed && last != 0 {
        // The last spline now ends at the first point, unrefigured.
        if let Some(p) = o.pts[last].prev {
            o.pts[p].coef = Some(o.coef_of(p));
        }
        let l = o.pts[last];
        o.pts[0].prevcp = l.prevcp;
        o.pts[0].noprevcp = l.noprevcp;
        o.pts[0].prev = l.prev;
        o.pts[0].prev_linear = l.prev_linear;
        if let Some(p) = l.prev {
            o.pts[p].next = Some(0);
        }
    }
    ttf_cleanup(&mut o);
    let order = o.walk();
    // `SPLCategorizePoints`: each spline's start, and an open contour's end.
    let kinds: Vec<Pt> = order.iter().map(|&i| if o.pts[i].next.is_some() || (order.len() > 1 && i == *order.last().unwrap()) { category(&o, i) } else { o.pts[i].pt }).collect();
    order.iter().zip(kinds).for_each(|(&i, k)| o.pts[i].pt = k);
    let closed = src.closed && o.pts[0].prev.is_some();
    Some((o, closed))
}

/// `SPInterpolate`: an on-curve point TrueType can leave out, midway
/// (within .1) between its two control points.
fn interpolates(o: &Set, i: usize) -> bool {
    let sp = o.pts[i];
    !sp.dont && !sp.nonextcp && !sp.noprevcp && (0..2).all(|k| {
        let m = (sp.nextcp[k] + sp.prevcp[k]) / 2.0;
        sp.me[k] >= m - 0.1 && sp.me[k] <= m + 0.1
    })
}

/// `SSTtfNumberPoints` then `SSAddPoints` for one spline set: numbers its
/// points from `pnum` and lists the ones `glyf` holds, unrounded. A control
/// point without a spline gets a number when a stale one from reading the
/// file happens to match, and is written too.
fn tt_add_points(o: &mut Set, cp_first: bool, pnum: &mut u32) -> Vec<(f64, f64, bool)> {
    let order = o.walk();
    let start = *pnum;
    let first_prev = o.pts[0].prev;
    let starts_with_cp = !o.pts[0].noprevcp && (cp_first || interpolates(o, 0));
    if let Some(p) = first_prev.filter(|_| starts_with_cp) {
        o.pts[p].nextcpindex = *pnum;
        *pnum += 1;
    }
    for &i in &order {
        o.pts[i].ttfindex = if interpolates(o, i) {
            0xffff
        } else {
            *pnum += 1;
            *pnum - 1
        };
        let sp = o.pts[i];
        if sp.nonextcp && sp.nextcpindex != *pnum && !sp.keepcp {
            o.pts[i].nextcpindex = 0xffff;
        } else if !starts_with_cp || sp.next.is_some_and(|n| n != 0) {
            o.pts[i].nextcpindex = *pnum;
            *pnum += 1;
        }
    }
    let mut out = Vec::new();
    if first_prev.is_some_and(|p| o.pts[p].nextcpindex == start) {
        out.push((o.pts[0].prevcp[0], o.pts[0].prevcp[1], false));
    }
    for &i in &order {
        let sp = o.pts[i];
        if sp.ttfindex != 0xffff || !interpolates(o, i) {
            out.push((sp.me[0], sp.me[1], true));
        }
        if sp.nextcpindex == start {
            break;
        }
        if (sp.nextcpindex != 0xffff && sp.nextcpindex != 0xfffe) || !sp.nonextcp {
            out.push((sp.nextcp[0], sp.nextcp[1], false));
        }
        if sp.next.is_none() {
            break;
        }
    }
    out
}

/// A source contour linked as a spline set, as FontForge holds it.
fn set_of(src: &Source) -> Set {
    let mut o = Set { pts: src.pts.clone() };
    let n = o.pts.len();
    (0..src.quad.len()).for_each(|i| {
        let j = (i + 1) % n;
        let linear = o.pts[i].nonextcp;
        o.link(i, j, linear);
    });
    o
}

/// `ImproveB3CPForQuadratic`: nudges one coordinate of the raised control
/// points so the cubic term cancels as nearly as doubles allow.
fn improve_b3(from: f64, ncp: &mut f64, pcp: &mut f64, to: f64) {
    let (mut n, mut p) = (*ncp, *pcp);
    let mut noff = (n / 32768.0).abs().max(1.0 / 32768.0);
    let mut poff = (p / 32768.0).abs().max(1.0 / 32768.0);
    let off = |n: f64, p: f64| {
        let c = 3.0 * (n - from);
        let b = 3.0f64.mul_add(p - n, -c);
        to - from - c - b
    };
    // Not its magnitude: a negative start is never beaten.
    let mut best = off(n, p);
    if best == 0.0 {
        return;
    }
    for _ in 0..10 {
        let mut offs = [0.0; 9];
        for (i, o) in offs.iter_mut().enumerate() {
            let dn = [-noff, 0.0, noff][i / 3];
            let dp = [-poff, 0.0, poff][i % 3];
            *o = if i == 4 { best } else { off(n + dn, p + dp) };
        }
        let mut besti = 4;
        for (i, o) in offs.iter_mut().enumerate() {
            *o = o.abs();
            if *o < best {
                besti = i;
                best = *o;
            }
        }
        if besti != 4 {
            n += [-noff, 0.0, noff][besti / 3];
            p += [-poff, 0.0, poff][besti % 3];
            if best == 0.0 {
                break;
            }
        }
        noff /= 2.0;
        poff /= 2.0;
    }
    *ncp = n;
    *pcp = p;
}

/// `SSPSApprox`: a contour as cubic splines.
fn ss_ps_approx(c: &Contour) -> Contour {
    let Some(src) = Source::of(c, None) else { return c.clone() };
    let mut o = Set::default();
    o.pts.push(Sp { next: None, prev: None, ..src.pts[0] });
    let mut last = 0;
    let n = src.pts.len();
    for i in 0..src.quad.len() {
        let j = (i + 1) % n;
        let to = o.pts.len();
        o.pts.push(Sp { next: None, prev: None, ..src.pts[j] });
        if !src.quad_linear(i) {
            let (lm, tm) = (o.pts[last].me, o.pts[to].me);
            let mut nc = o.pts[last].nextcp;
            let mut pc = o.pts[to].prevcp;
            for k in 0..2 {
                nc[k] = lm[k] + 2.0 * (nc[k] - lm[k]) / 3.0;
                pc[k] = tm[k] + 2.0 * (pc[k] - tm[k]) / 3.0;
            }
            for k in 0..2 {
                let (mut a, mut b) = (nc[k], pc[k]);
                improve_b3(lm[k], &mut a, &mut b, tm[k]);
                nc[k] = a;
                pc[k] = b;
            }
            o.pts[last].nextcp = nc;
            o.pts[to].prevcp = pc;
        }
        // `SplineMake3`.
        let none = o.pts[last].nextcp == o.pts[last].me && o.pts[to].prevcp == o.pts[to].me;
        o.pts[last].nonextcp = none;
        o.pts[to].noprevcp = none;
        o.link(last, to, none);
        last = to;
    }
    if src.closed && last != 0 {
        let l = o.pts[last];
        o.pts[0].prevcp = l.prevcp;
        o.pts[0].noprevcp = l.noprevcp;
        o.pts[0].prev = l.prev;
        if let Some(p) = l.prev {
            o.pts[p].next = Some(0);
        }
    }
    let order = o.walk();
    contour_of(&o, &order, src.closed && o.pts[0].prev.is_some(), false)
}

/// `SplineSetsTTFApprox`. `numbered` says the outlines come from a font
/// FontForge would have read from SFD or TrueType, whose points carry
/// TrueType numbers; outlines built in Python do not.
pub fn to_quadratic(cs: &[Contour], numbered: bool) -> Vec<Contour> {
    to_quadratic_numbered(cs, numbered.then(|| sfd_numbers(cs, &[])).as_deref())
}

fn to_quadratic_numbered(cs: &[Contour], numbers: Option<&[Numbers]>) -> Vec<Contour> {
    cs.iter().enumerate().map(|(i, c)| ss_ttf_approx(c, numbers.and_then(|n| n.get(i)))).collect()
}

/// Glyph lib key: per foreground contour, the points of a cubic SFD that
/// end a curve read as a line (controls on its ends), which SFD loading
/// still numbered as a curve.
pub const FLAT: &str = "com.fontworks.attr.flatCurves";

fn index_lists(g: &Glyph, key: &str) -> Vec<Vec<usize>> {
    g.lib
        .get(key)
        .and_then(plist::Value::as_array)
        .map(|cs| cs.iter().map(|c| c.as_array().map_or(Vec::new(), |v| v.iter().filter_map(|i| i.as_unsigned_integer().map(|i| i as usize)).collect())).collect())
        .unwrap_or_default()
}

/// The SFD numbers of a glyph's foreground, when FontForge would still
/// have them.
fn glyph_numbers(g: &Glyph, font_numbered: bool) -> Option<Vec<Numbers>> {
    glyph_numbered(g, font_numbered).then(|| sfd_numbers(&g.contours, &index_lists(g, FLAT)))
}

/// `SplineSetsPSApprox`.
pub fn to_cubic(cs: &[Contour]) -> Vec<Contour> {
    cs.iter().map(ss_ps_approx).collect()
}

/// Either conversion, as `SplineSetsConvertOrder`, for outlines built in
/// Python.
pub fn convert(cs: &[Contour], quadratic: bool) -> Vec<Contour> {
    if quadratic { to_quadratic(cs, false) } else { to_cubic(cs) }
}

/// Whether a font's points carry TrueType numbers, see [`to_quadratic`].
pub fn numbered(font: &Font) -> bool {
    matches!(font.format, crate::Format::Sfd | crate::Format::TrueType)
}

/// Glyph lib key: per foreground contour, the indices of the points an
/// order2 SFD marks as implied (flag 0x80, no TrueType number), which
/// TrueType output leaves out where they can be interpolated.
pub const IMPLIED: &str = "com.fontworks.attr.ttImplied";

/// The points a glyph's foreground writes to `glyf`, per contour, unrounded
/// (tottf.c: `SCttfApprox`, `SSTtfNumberPoints`, `SSAddPoints`). Cubic
/// fonts are approximated first. An on-curve point midway (within .1)
/// between its two control points is left for the rasterizer to
/// interpolate unless FontForge marks it never to be: a point read from
/// `glyf`, or in an order2 SFD glyph with instructions one with a number.
/// A contour whose first point is interpolated starts on the control
/// point before it.
pub fn tt_contours(font: &Font, g: &Glyph) -> Vec<Vec<(f64, f64, bool)>> {
    let quad = is_quadratic_font(font);
    let numbers = if quad { None } else { glyph_numbers(g, numbered(font)) };
    let implied = index_lists(g, IMPLIED);
    let read_from_glyf = font.format == crate::Format::TrueType;
    let has_code = g.instructions.as_ref().is_some_and(|c| !c.is_empty());
    let dont = crate::splineutil::read_dont(g);
    let mut pnum = 0;
    g.contours
        .iter()
        .enumerate()
        .filter_map(|(ci, c)| {
            let (mut o, cp_first) = if quad {
                let src = Source::of(c, None)?;
                let mut o = set_of(&src);
                let keep = index_lists(g, KEEPCP);
                o.pts.iter_mut().zip(&src.idx).for_each(|(p, idx)| {
                    p.keepcp = idx.is_some_and(|i| keep.get(ci).is_some_and(|v| v.contains(&i)));
                    p.dont = idx.is_some_and(|i| {
                        read_from_glyf
                            || match &dont {
                                Some(d) => d.get(ci).is_some_and(|v| v.contains(&i)),
                                None => has_code && !implied.get(ci).is_some_and(|v| v.contains(&i)),
                            }
                    });
                });
                let lead = g.lib.get(LEADCP).and_then(plist::Value::as_array).is_some_and(|a| a.iter().any(|v| v.as_unsigned_integer() == Some(ci as u64)));
                (o, src.cp_first || (lead && c.is_closed()))
            } else {
                (ss_ttf_approx_set(c, numbers.as_ref().and_then(|n| n.get(ci)))?.0, false)
            };
            Some(tt_add_points(&mut o, cp_first, &mut pnum))
        })
        .collect()
}

/// `SCNumberPoints` for a glyph's foreground without references: the
/// points it writes to `glyf`, or every point of a cubic glyph.
pub fn tt_point_count(font: &Font, g: &Glyph) -> usize {
    if !is_quadratic_font(font) {
        return g.point_count();
    }
    tt_contours(font, g).iter().map(Vec::len).sum()
}

/// Glyph lib flag: FontForge renumbered this glyph's points as it read it
/// (sfd.rs), so its control points carry no TrueType numbers.
pub const RENUMBERED: &str = "com.fontworks.attr.psNumbered";

fn glyph_numbered(g: &Glyph, font_numbered: bool) -> bool {
    font_numbered && !g.lib.contains_key(RENUMBERED)
}

/// Which outlines of a glyph a layer conversion touches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer<'a> {
    Fore,
    Back,
    Named(&'a str),
}

/// `SCConvertLayerToOrder2` / `SCConvertLayerToOrder3`: the point types
/// the glyph lib kept for the old points no longer apply.
pub fn convert_glyph_layer(g: &mut Glyph, layer: Layer, quadratic: bool, numbered: bool) {
    let numbered = glyph_numbered(g, numbered);
    let flat = if layer == Layer::Fore { index_lists(g, FLAT) } else { Vec::new() };
    let cs = match layer {
        Layer::Fore => &mut g.contours,
        Layer::Back => &mut g.background,
        Layer::Named(n) => match g.layers.get_mut(n) {
            Some(cs) => cs,
            None => return,
        },
    };
    let numbers = numbered.then(|| sfd_numbers(cs, &flat));
    let mut keep: Vec<Vec<usize>> = Vec::new();
    let mut stale: Vec<Vec<(usize, [f64; 9])>> = Vec::new();
    *cs = if quadratic {
        // The points keep the cubic numbers; where FontForge's first
        // numbering then finds a stale number matching for a missing
        // control, that control keeps a TrueType number.
        let mut pnum = 0;
        cs.iter()
            .enumerate()
            .map(|(i, c)| {
                let Some((o, closed)) = ss_ttf_approx_set(c, numbers.as_ref().and_then(|n| n.get(i))) else {
                    keep.push(Vec::new());
                    stale.push(Vec::new());
                    return c.clone();
                };
                let order = o.walk();
                let out = contour_of(&o, &order, closed, true);
                let mut numbered = o.clone();
                tt_add_points(&mut numbered, false, &mut pnum);
                let ons: Vec<usize> = (0..out.points.len()).filter(|&k| out.points[k].on_curve()).collect();
                keep.push(order.iter().enumerate().filter(|(_, p)| numbered.pts[**p].nonextcp && numbered.pts[**p].nextcpindex < 0xfffe).filter_map(|(k, _)| ons.get(k).copied()).collect());
                // Splines whose coefficients are not their points' own.
                stale.push(
                    order
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| o.pts[**p].next.is_some())
                        .filter_map(|(k, &p)| {
                            let (c, lin) = o.coef_of(p);
                            let (f, flin) = o.fresh_coef(p);
                            let same = lin == flin && (0..2).all(|i| c[i].a == f[i].a && c[i].b == f[i].b && c[i].c == f[i].c && c[i].d == f[i].d);
                            (!same).then(|| (k, [c[0].a, c[0].b, c[0].c, c[0].d, c[1].a, c[1].b, c[1].c, c[1].d, lin as i32 as f64]))
                        })
                        .collect(),
                );
                out
            })
            .collect()
    } else {
        to_cubic(cs)
    };
    let index = match layer {
        Layer::Back => Some(0),
        Layer::Fore => Some(1),
        Layer::Named(_) => None,
    };
    if let Some(i) = index {
        g.lib.remove(&format!("{}points.{i}", crate::ATTR_PREFIX));
    }
    if layer == Layer::Fore {
        g.lib.remove(IMPLIED);
        g.lib.remove(FLAT);
        g.lib.remove(KEEPCP);
        g.lib.remove(STALE);
        g.lib.remove(crate::splineutil::DONT);
        if stale.iter().any(|k| !k.is_empty()) {
            let list = stale.iter().map(|c| plist::Value::Array(c.iter().map(|(k, d)| plist::Value::Array(std::iter::once(plist::Value::Integer((*k as u64).into())).chain(d.iter().map(|v| plist::Value::Real(*v))).collect())).collect())).collect();
            g.lib.insert(STALE.to_string(), plist::Value::Array(list));
        }
        if keep.iter().any(|k| !k.is_empty()) {
            g.lib.insert(KEEPCP.to_string(), plist::Value::Array(keep.iter().map(|m| plist::Value::Array(m.iter().map(|&i| plist::Value::Integer((i as u64).into())).collect())).collect()));
        }
    }
    g.mark_changed();
}

/// Glyph lib key: the contours (by index) whose TrueType numbering starts
/// on the control point before their first point, as the file had it,
/// though rewriting the outline moved that control to the end.
pub const LEADCP: &str = "com.fontworks.attr.ttLeadingControl";

/// Per non-empty foreground contour, whether its TrueType numbering starts
/// on the control before its first on-curve point: the contour starts on
/// that control, or [`LEADCP`] remembers it did.
pub fn cp_first_list(g: &Glyph) -> Vec<bool> {
    let lead: Vec<usize> = g.lib.get(LEADCP).and_then(plist::Value::as_array).map_or(Vec::new(), |a| a.iter().filter_map(|v| v.as_unsigned_integer().map(|i| i as usize)).collect());
    g.contours
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.points.is_empty())
        .map(|(i, c)| c.is_closed() && c.points.len() > 1 && ((!c.points[0].on_curve() && c.points[1].on_curve()) || lead.contains(&i)))
        .collect()
}

/// Glyph lib key: per contour, the on-curve points of a converted glyph
/// whose missing next control still has a TrueType number (a stale number
/// from the cubic outline matched when FontForge first numbered them), so
/// TrueType output and point numbers count it.
pub const KEEPCP: &str = "com.fontworks.attr.ttKeptControl";

/// Glyph lib key: per contour, the splines of a converted glyph whose
/// coefficients are not what their points give (FontForge fits them, then
/// relinks or nudges without refiguring): `[k, ax, bx, cx, dx, ay, by,
/// cy, dy, linear]` for the spline from the `k`th on-curve point. Any
/// refigure replaces them.
pub const STALE: &str = "com.fontworks.attr.ttStaleSplines";

/// Whether the font's outlines are quadratic: as a conversion or
/// `font.is_quadratic` last set it, else as the format and outlines say.
pub fn is_quadratic_font(font: &Font) -> bool {
    match font.extra.lib.get(&format!("{}order2", crate::ATTR_PREFIX)).and_then(plist::Value::as_boolean) {
        Some(q) => q,
        None => font.format == crate::Format::TrueType || font.glyphs.iter().any(crate::edit::is_quadratic),
    }
}

/// The flag [`is_quadratic_font`] reads first.
fn set_order_flag(font: &mut Font, quadratic: bool) {
    font.extra.lib.insert(format!("{}order2", crate::ATTR_PREFIX), plist::Value::Boolean(quadratic));
}

/// `SFConvertLayerToOrder2` / `SFConvertLayerToOrder3` for the foreground
/// or background, which share the font's order here.
pub fn convert_font_layer(font: &mut Font, layer: Layer, quadratic: bool) {
    let numbered = numbered(font);
    font.glyphs.iter_mut().for_each(|g| convert_glyph_layer(g, layer, quadratic, numbered));
    if layer == Layer::Fore {
        set_order_flag(font, quadratic);
    }
    if quadratic {
        not_changed_since_hinted(font);
    }
}

/// SFConvertLayerToOrder2 leaves every glyph not changed since last hinted.
fn not_changed_since_hinted(font: &mut Font) {
    let key = format!("{}changedsincelasthinted", crate::ATTR_PREFIX);
    font.glyphs.iter_mut().for_each(|g| drop(g.lib.remove(&key)));
}

/// `SFConvertToOrder2` / `SFConvertToOrder3`: every layer of every glyph.
pub fn convert_font(font: &mut Font, quadratic: bool) {
    let names: Vec<String> = font.glyphs.iter().flat_map(|g| g.layers.keys().cloned()).collect();
    let numbered = numbered(font);
    font.glyphs.iter_mut().for_each(|g| {
        convert_glyph_layer(g, Layer::Fore, quadratic, numbered);
        convert_glyph_layer(g, Layer::Back, quadratic, numbered);
        names.iter().for_each(|n| convert_glyph_layer(g, Layer::Named(n), quadratic, numbered));
    });
    set_order_flag(font, quadratic);
    if quadratic {
        not_changed_since_hinted(font);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(c: &Contour) -> Vec<(f64, f64, bool)> {
        c.points.iter().map(|p| (p.x, p.y, p.on_curve())).collect()
    }

    #[test]
    fn converts_between_cubic_and_quadratic_as_fontforge() {
        use PointType::*;
        // A quarter circle's cubic, closed by a line: FontForge splits the
        // arc into quadratics and leaves the lines alone.
        let p = |x, y, t| Point::new(x, y, t);
        let c = Contour { points: vec![p(0., 0., Line), p(0., 100., Line), p(55., 100., OffCurve), p(100., 55., OffCurve), p(100., 0., Curve)] };
        let q = to_quadratic(std::slice::from_ref(&c), true).remove(0);
        assert_eq!(q.points[0].typ, Line);
        assert!(q.points.iter().any(|p| p.typ == QCurve));
        assert!(q.points.iter().all(|p| p.typ != Curve));
        // Back to cubic: each quadratic spline becomes one cubic.
        let back = to_cubic(std::slice::from_ref(&q)).remove(0);
        let quads = q.points.iter().filter(|p| p.typ == QCurve).count();
        assert_eq!(back.points.iter().filter(|p| p.typ == Curve).count(), quads);
        // A quadratic loop of control points starts at the implied point
        // between its first two, as ttfbuildcontours creates it.
        let loop_ = Contour { points: vec![p(0., 10., OffCurve), p(10., 10., OffCurve), p(10., 0., OffCurve), p(0., 0., OffCurve)] };
        assert_eq!(pts(&to_cubic(&[loop_]).remove(0))[0], (5., 10., true));
    }
}
