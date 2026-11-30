//! FontForge's Remove Overlap, Intersect, Exclude and Find Intersections,
//! ported from splineoverlap.c (`SplineSetRemoveOverlap` and everything it
//! calls) with the splineutil.c helpers it leans on (`SplinesIntersect`,
//! `Spline2DFindExtrema`, `SplineSolveFixup`).
//!
//! The contours are cut into monotonic pieces, every pair is intersected,
//! each piece is marked needed or not by the winding numbers along test
//! lines, and the needed pieces are joined at the intersections into new
//! contours. The algorithm keeps the C's linked lists (monotonics,
//! intersections and the monotonics meeting at each, as arenas with index
//! links), its list orders and its arithmetic: doubles, multiply-adds fused
//! where clang contracts the C, and the platform `qsort` for the sorts
//! whose ties the outcome depends on. Internal errors the C only reports
//! are skipped; where the C would crash on a missing link the port stops
//! that step instead.

use std::ffi::{c_int, c_void};

use super::*;
use crate::autowidth::{cubic_solve, find_extrema, iterate_spline_solve};

/// `enum overlap_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlap {
    /// `over_remove`: the union.
    Remove,
    /// `over_rmselected`: the union of the contours with a selected point.
    RmSelected,
    /// `over_intersect`: the area two or more contours cover.
    Intersect,
    /// `over_intersel`: Intersect on the selected contours.
    InterSel,
    /// `over_exclude`: the selected contours cut out of the rest.
    Exclude,
    /// `over_findinter`: points added where contours cross.
    FindInter,
    /// `over_fisel`: Find Intersections on the selected contours.
    FiSel,
}

pub(super) type Mid = usize;
type Iid = usize;
type Lid = usize;

#[derive(Clone, Debug)]
struct Pre {
    inter: Bp,
    m1: Mid,
    t1: f64,
    m2: Mid,
    t2: f64,
    is_close: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Mono {
    pub(super) s: Sid,
    pub(super) tstart: f64,
    pub(super) tend: f64,
    otstart: f64,
    otend: f64,
    next: Option<Mid>,
    prev: Option<Mid>,
    pub(super) xup: bool,
    pub(super) yup: bool,
    isneeded: bool,
    isunneeded: bool,
    mutual_collapse: bool,
    exclude: bool,
    start: Option<Iid>,
    end: Option<Iid>,
    b: DBounds,
    pub(super) other: f64,
    pub(super) t: f64,
    pub(super) linked: Option<Mid>,
    /// Oldest first; the C's list runs newest first.
    pending: Vec<Pre>,
}

impl Mono {
    pub(super) fn up(&self, which: usize) -> bool {
        if which == 0 { self.xup } else { self.yup }
    }
}

/// `MList`: a monotonic meeting an intersection.
#[derive(Clone, Debug)]
struct Ml {
    s: Sid,
    m: Mid,
    t: f64,
    isend: bool,
    unit: Bp,
    next: Option<Lid>,
}

#[derive(Clone, Debug)]
struct Il {
    monos: Option<Lid>,
    inter: Bp,
    next: Option<Iid>,
}

#[derive(Clone, Copy, Debug, Default)]
struct InterData {
    t: f64,
    inter: Bp,
    is_new: bool,
}

#[derive(Clone, Copy, Debug)]
struct Gap {
    test: f64,
    len: f64,
    which: c_int,
}

fn within4(a: f64, b: f64) -> bool {
    within_rounding(a, b, 4.0)
}
fn within16(a: f64, b: f64) -> bool {
    within_rounding(a, b, 16.0)
}
fn within64(a: f64, b: f64) -> bool {
    within_rounding(a, b, 64.0)
}

/// `BR_RE_Factor`.
const BR_RE_FACTOR: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0 * 2.0;

unsafe extern "C" {
    fn qsort(base: *mut c_void, n: usize, size: usize, cmp: extern "C" fn(*const c_void, *const c_void) -> c_int);
}

/// The C library's `qsort`, which FontForge sorts with: it is not stable,
/// and which of two equal keys comes first decides later choices.
pub(super) fn c_qsort<T: Copy>(v: &mut [T], cmp: extern "C" fn(*const c_void, *const c_void) -> c_int) {
    if v.len() > 1 {
        // SAFETY: the slice is valid for its length, T is plain data, and
        // the comparators only read two elements of type T.
        unsafe { qsort(v.as_mut_ptr().cast(), v.len(), std::mem::size_of::<T>(), cmp) }
    }
}

extern "C" fn dcmp(a: *const c_void, b: *const c_void) -> c_int {
    // SAFETY: called by qsort on elements of a `[f64]`.
    let (a, b) = unsafe { (*a.cast::<f64>(), *b.cast::<f64>()) };
    if a > b { 1 } else if a < b { -1 } else { 0 }
}

extern "C" fn gcmp(a: *const c_void, b: *const c_void) -> c_int {
    // SAFETY: called by qsort on elements of a `[Gap]`.
    let (a, b) = unsafe { (&*a.cast::<Gap>(), &*b.cast::<Gap>()) };
    if a.len > b.len { 1 } else if a.len < b.len { -1 } else { 0 }
}

extern "C" fn mcmp(a: *const c_void, b: *const c_void) -> c_int {
    // SAFETY: called by qsort on `(other, monotonic)` pairs.
    let (a, b) = unsafe { (&*a.cast::<(f64, Mid)>(), &*b.cast::<(f64, Mid)>()) };
    if a.0 > b.0 { 1 } else if a.0 < b.0 { -1 } else { 0 }
}

fn bp_same(a: Bp, b: Bp) -> bool {
    let mid = Bp::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
    (a.x == mid.x || b.x == mid.x) && (a.y == mid.y || b.y == mid.y)
}

fn bp_close(here: Bp, there: Bp, error: f64) -> bool {
    (here.x - there.x).abs() < error && (here.y - there.y).abs() < error
}

fn real_distance(v1: f64, v2: f64) -> f64 {
    if v2 > v1 { v2 - v1 } else if v2 < v1 { v1 - v2 } else { 0.0 }
}

fn real_closer(ref0: f64, ref1: f64, q: f64) -> bool {
    real_distance(ref1, q) < real_distance(ref0, q)
}

/// `CalculateMinimumDiff`.
fn minimum_diff(from: f64, diff: f64) -> f64 {
    let next = from.next_up() - from;
    if next > diff { next } else { diff }
}

/// `(x1-x2)^2 + (y1-y2)^2`, the first square fused.
fn dist2(dx: f64, dy: f64) -> f64 {
    dx.mul_add(dx, dy * dy)
}

// ------------------------------------------------ splineutil.c helpers

/// `SplineSolveFixup`.
fn spline_solve_fixup(sp: &Spline1, tmin: f64, tmax: f64, sought: f64) -> f64 {
    let ts = cubic_solve(sp, sought);
    let (tmin, tmax) = if tmax < tmin { (tmax, tmin) } else { (tmin, tmax) };
    let mut i = (0..3).find(|&i| ts[i] >= tmin && ts[i] <= tmax).unwrap_or(3);
    if i == 3 {
        // A rounding error may have taken a solution just out of bounds.
        let (mut bestd, mut besti) = (0.0001, None);
        for (k, t) in ts.iter().enumerate().take_while(|(_, t)| **t != -1.0) {
            let off = if *t < tmin { tmin - t } else { t - tmax };
            if off < bestd {
                bestd = off;
                besti = Some(k);
            }
        }
        let Some(b) = besti else { return -1.0 };
        i = b;
    }
    let mut t = ts[i];
    let mut val = (sp.at(t) - sought).abs();
    if val != 0.0 {
        let mut factor = 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0;
        while factor > 0.5 {
            let tp = t + (factor * t) / D_RE_FACTOR;
            let tm = t - (factor * t) / D_RE_FACTOR;
            let valp = (sp.at(tp) - sought).abs();
            let valm = (sp.at(tm) - sought).abs();
            if valp < val && valp < valm {
                t = tp;
                val = valp;
            } else if valm < val {
                t = tm;
                val = valm;
            }
            factor /= 2.0;
        }
    }
    if t >= tmin && t <= tmax { t } else { -1.0 }
}

fn isolve_fixup(sp: &Spline1, tmin: f64, tmax: f64, sought: f64) -> f64 {
    Splines::iterate_solve_fixup(sp, tmin, tmax, sought)
}

/// `IterateSolve`: the roots of `sp(t) = 0` in [0, 1], -1 for none.
fn iterate_solve(sp: &Spline1) -> [f64; 3] {
    let mut ts = [-1.0f64; 3];
    if sp.a != 0.0 {
        let mut e = [0.0, 1.0, 1.0, 1.0];
        (e[1], e[2]) = find_extrema(sp);
        if e[1] == -1.0 {
            e[1] = 1.0;
        }
        if e[2] == -1.0 {
            e[2] = 1.0;
        }
        let mut j = 0;
        for i in 0..3 {
            ts[j] = iterate_spline_solve(sp, e[i], e[i + 1], 0.0);
            if ts[j] != -1.0 {
                j += 1;
            }
            if e[i + 1] == 1.0 {
                break;
            }
        }
    } else if sp.b != 0.0 {
        let b2_4ac = sp.c.mul_add(sp.c, -(4.0 * sp.b * sp.d));
        if b2_4ac >= 0.0 {
            let r = b2_4ac.sqrt();
            ts[0] = (-sp.c - r) / (2.0 * sp.b);
            ts[1] = (-sp.c + r) / (2.0 * sp.b);
            if ts[0] > ts[1] {
                ts.swap(0, 1);
            }
        }
    } else if sp.c != 0.0 {
        ts[0] = -sp.d / sp.c;
    }
    let mut j = 0;
    for i in 0..3 {
        if ts[i] >= 0.0 && ts[i] <= 1.0 {
            ts[j] = ts[i];
            j += 1;
        }
    }
    let mut i = 0;
    while j > 0 && i < j - 1 {
        if ts[i] + 0.0000001 > ts[i + 1] {
            ts[i] = (ts[i] + ts[i + 1]) / 2.0;
            j -= 1;
            i += 1;
            while i < j {
                ts[i] = ts[i + 1];
                i += 1;
            }
        }
        i += 1;
    }
    if j != 0 {
        if ts[0] != 0.0 {
            let (d0, dt) = (sp.d.abs(), sp.at(ts[0]).abs());
            if d0 < dt {
                ts[0] = 0.0;
            }
        }
        if ts[j - 1] != 1.0 {
            let d1 = (sp.a + sp.b + sp.c + sp.d).abs();
            let dt = sp.at(ts[j - 1]).abs();
            if d1 < dt {
                ts[j - 1] = 1.0;
            }
        }
    }
    ts[j..].iter_mut().for_each(|t| *t = -1.0);
    ts
}

/// `SplinesIntersect`'s answer: the points and both splines' t values,
/// -1 after the last.
pub(super) struct Crossings {
    pub(super) found: i32,
    pub(super) pts: [Bp; 9],
    pub(super) t1s: [f64; 10],
    pub(super) t2s: [f64; 10],
}

impl Splines {
    fn ev(&self, s: Sid, t: f64, dim: usize) -> f64 {
        self.s[s].s[dim].at(t)
    }
    fn from_me(&self, s: Sid) -> Bp {
        self.p[self.s[s].from].me
    }
    fn to_me(&self, s: Sid) -> Bp {
        self.p[self.s[s].to].me
    }

    /// `Spline1DCantExtremeX` / `Y`.
    fn cant_extreme_1d(&self, s: Sid, k: usize) -> bool {
        let (f, n, p, t) = self.ends(s);
        let (f, n, p, t) = (f.get(k), n.get(k), p.get(k), t.get(k));
        (f >= n && n >= p && p >= t) || (f <= n && n <= p && p <= t)
    }

    /// `Spline2DFindExtrema`.
    fn find_extrema_2d(&self, s: Sid) -> Vec<f64> {
        let mut e = [-1.0f64; 4];
        if !self.cant_extreme_1d(s, 0) {
            (e[0], e[1]) = find_extrema(&self.s[s].s[0]);
        }
        if !self.cant_extreme_1d(s, 1) {
            (e[2], e[3]) = find_extrema(&self.s[s].s[1]);
        }
        for i in 0..3 {
            for j in i + 1..4 {
                if (e[i] == -1.0 && e[j] != -1.0) || (e[i] > e[j] && e[j] != -1.0) {
                    e.swap(i, j);
                }
            }
        }
        let mut i = 0;
        while i < 3 && e[i] != -1.0 {
            if e[i] == e[i + 1] {
                for j in i + 1..3 {
                    e[j] = e[j + 1];
                }
                e[3] = -1.0;
            }
            i += 1;
        }
        let same = |last: Bp, cur: Bp| {
            let mid = Bp::new((last.x + cur.x) / 2.0, (last.y + cur.y) / 2.0);
            (mid.x == last.x || mid.x == cur.x) && (mid.y == last.y || mid.y == cur.y)
        };
        let mut last = self.from_me(s);
        let mut cur = Bp::default();
        let mut i: isize = 0;
        while i < 4 && e[i as usize] != -1.0 {
            cur = Bp::new(self.ev(s, e[i as usize], 0), self.ev(s, e[i as usize], 1));
            if same(last, cur) {
                for j in i as usize..3 {
                    e[j] = e[j + 1];
                }
                e[3] = -1.0;
                i -= 1;
            } else {
                last = cur;
            }
            i += 1;
        }
        if e[0] != -1.0 {
            // The C tests against the last extremum looked at, `cur`.
            let to = self.to_me(s);
            let mid = Bp::new((last.x + to.x) / 2.0, (last.y + to.y) / 2.0);
            if (mid.x == last.x || mid.x == cur.x) && (mid.y == last.y || mid.y == cur.y) {
                e[(i - 1) as usize] = -1.0;
            }
        }
        let mut n = e.iter().take_while(|t| **t != -1.0).count();
        if n != 0 && same(last, self.to_me(s)) {
            n -= 1;
            e[n] = -1.0;
        }
        e[..n].to_vec()
    }

    /// `ISolveWithin`.
    fn isolve_within(&self, s: Sid, major: usize, val: f64, tlow: f64, thigh: f64) -> f64 {
        if tlow == 0.0 && val == self.from_me(s).get(major) {
            return 0.0;
        }
        if thigh == 1.0 && val == self.to_me(s).get(major) {
            return 1.0;
        }
        let mut temp = self.s[s].s[major];
        temp.d -= val;
        let ts = iterate_solve(&temp);
        if tlow < thigh {
            if let Some(t) = ts.iter().find(|t| **t >= tlow && **t <= thigh) {
                return *t;
            }
            for t in ts {
                if t >= tlow - 1. / 1024. && t <= tlow {
                    return tlow;
                }
                if t >= thigh && t <= thigh + 1. / 1024. {
                    return thigh;
                }
            }
        } else {
            if let Some(t) = ts.iter().find(|t| **t >= thigh && **t <= tlow) {
                return *t;
            }
            for t in ts {
                if t >= thigh - 1. / 1024. && t <= thigh {
                    return thigh;
                }
                if t >= tlow && t <= tlow + 1. / 1024. {
                    return tlow;
                }
            }
        }
        -1.0
    }

    /// `ICAddInter`.
    fn ic_add_inter(&self, cnt: usize, out: &mut Crossings, base: usize, s1: Sid, t1: f64, t2: f64, maxcnt: usize) -> usize {
        if cnt >= maxcnt {
            return cnt;
        }
        out.t1s[base + cnt] = t1;
        out.t2s[base + cnt] = t2;
        out.pts[base + cnt] = Bp::new(self.ev(s1, t1, 0), self.ev(s1, t1, 1));
        cnt + 1
    }

    /// `ICBinarySearch`.
    #[allow(clippy::too_many_arguments)]
    fn ic_binary_search(&self, cnt: usize, out: &mut Crossings, base: usize, other: usize, s1: Sid, s2: Sid, mut t1low: f64, mut t1high: f64, mut t2low: f64, mut t2high: f64, maxcnt: usize) -> usize {
        let major = 1 - other;
        let o1o = self.ev(s1, t1low, other);
        let o2o = self.ev(s2, t2low, other);
        loop {
            let t1 = (t1low + t1high) / 2.0;
            let m = self.ev(s1, t1, major);
            let t2 = self.isolve_within(s2, major, m, t2low, t2high);
            if t2 == -1.0 {
                return cnt;
            }
            let o1n = self.ev(s1, t1, other);
            let o2n = self.ev(s2, t2, other);
            if (o1n - o2n < 0.001 && o1n - o2n > -0.001) || (t1 - t1low < 0.0001 && t1 - t1low > -0.0001) {
                return self.ic_add_inter(cnt, out, base, s1, t1, t2, maxcnt);
            }
            if (o1o > o2o && o1n < o2n) || (o1o < o2o && o1n > o2n) {
                t1high = t1;
                t2high = t2;
            } else {
                t1low = t1;
                t2low = t2;
            }
        }
    }

    /// `CubicsIntersect`.
    #[allow(clippy::too_many_arguments)]
    fn cubics_intersect(&self, s1: Sid, lowt1: f64, hight1: f64, min1: Bp, max1: Bp, s2: Sid, lowt2: f64, hight2: f64, min2: Bp, max2: Bp, out: &mut Crossings, base: usize, maxcnt: usize) -> usize {
        let min = Bp::new(if min1.x < min2.x { min2.x } else { min1.x }, if min1.y < min2.y { min2.y } else { min1.y });
        let max = Bp::new(if max1.x > max2.x { max2.x } else { max1.x }, if max1.y > max2.y { max2.y } else { max1.y });
        if max.x < min.x || max.y < min.y {
            return 0;
        }
        let major = if max.x - min.x > max.y - min.y { 0 } else { 1 };
        let other = 1 - major;
        let t1max = self.isolve_within(s1, major, max.get(major), lowt1, hight1);
        let t1min = self.isolve_within(s1, major, min.get(major), lowt1, hight1);
        let t2max = self.isolve_within(s2, major, max.get(major), lowt2, hight2);
        let t2min = self.isolve_within(s2, major, min.get(major), lowt2, hight2);
        if t1max == -1.0 || t1min == -1.0 || t2max == -1.0 || t2min == -1.0 {
            return 0;
        }
        let t1diff = (t1max - t1min) / 64.0;
        if real_near(t1diff, 0.0) {
            return 0;
        }
        let at = |s: Sid, t: f64, k: usize| if t == 0.0 { self.from_me(s).get(k) } else if t == 1.0 { self.to_me(s).get(k) } else { self.ev(s, t, k) };
        let (mut t1, mut t2) = (t1min, t2min);
        let mut o1o = at(s1, t1, other);
        let mut o2o = at(s2, t2, other);
        let mut cnt = 0;
        if o1o == o2o {
            cnt = self.ic_add_inter(cnt, out, base, s1, t1, t2, maxcnt);
        }
        loop {
            if cnt >= maxcnt {
                break;
            }
            t1 += t1diff;
            if (t1max > t1min && t1 > t1max) || (t1max < t1min && t1 < t1max) || cnt > 3 {
                break;
            }
            let m = at(s1, t1, major);
            let oldt2 = t2;
            t2 = self.isolve_within(s2, major, m, lowt2, hight2);
            if t2 == -1.0 {
                continue;
            }
            let o1n = at(s1, t1, other);
            let o2n = at(s2, t2, other);
            if o1n == o2n {
                cnt = self.ic_add_inter(cnt, out, base, s1, t1, t2, maxcnt);
            }
            if (o1o > o2o && o1n < o2n) || (o1o < o2o && o1n > o2n) {
                cnt = self.ic_binary_search(cnt, out, base, other, s1, s2, t1 - t1diff, t1, oldt2, t2, maxcnt);
            }
            o1o = o1n;
            o2o = o2n;
        }
        cnt
    }

    /// `Closer`.
    fn closer(&self, s1: Sid, s2: Sid, t1: f64, t2: f64, t1p: f64, t2p: f64) -> bool {
        let diff = dist2(self.ev(s1, t1, 0) - self.ev(s2, t2, 0), self.ev(s1, t1, 1) - self.ev(s2, t2, 1));
        let diffp = dist2(self.ev(s1, t1p, 0) - self.ev(s2, t2p, 0), self.ev(s1, t1p, 1) - self.ev(s2, t2p, 1));
        diff >= diffp
    }

    /// `SplinesIntersect`.
    fn splines_intersect(&self, s1: Sid, s2: Sid) -> Crossings {
        let mut out = Crossings { found: 0, pts: [Bp::default(); 9], t1s: [-1.0; 10], t2s: [-1.0; 10] };
        let (a, b) = (&self.s[s1], &self.s[s2]);
        if s1 == s2 && !a.knownlinear && !a.isquadratic {
            // It may double back on itself.
        } else if s1 == s2 {
            return out;
        } else if (0..2).all(|k| {
            let (x, y) = (a.s[k], b.s[k]);
            x.a == y.a && x.b == y.b && x.c == y.c && x.d == y.d
        }) {
            out.found = -1;
            return out;
        }
        if a.knownlinear && a.s[0].c == 0.0 && a.s[1].c == 0.0 {
            return out;
        }
        if b.knownlinear && b.s[0].c == 0.0 && b.s[1].c == 0.0 {
            return out;
        }
        let swapped = !a.knownlinear && (b.knownlinear || (!a.isquadratic && b.isquadratic));
        let (s1, s2) = if swapped { (s2, s1) } else { (s1, s2) };
        let found = self.splines_intersect_inner(s1, s2, &mut out);
        out.found = found;
        if swapped {
            std::mem::swap(&mut out.t1s, &mut out.t2s);
        }
        out
    }

    fn splines_intersect_inner(&self, s1: Sid, s2: Sid, out: &mut Crossings) -> i32 {
        let bounds = |s: Sid| {
            let (f, n, p, t) = self.ends(s);
            let (mut min, mut max) = (f, f);
            for v in [n, p, t] {
                if v.x > max.x {
                    max.x = v.x;
                } else if v.x < min.x {
                    min.x = v.x;
                }
                if v.y > max.y {
                    max.y = v.y;
                } else if v.y < min.y {
                    min.y = v.y;
                }
            }
            (min, max)
        };
        let (min1, max1) = bounds(s1);
        let (min2, max2) = bounds(s2);
        if min1.x > max2.x || min2.x > max1.x || min1.y > max2.y || min2.y > max1.y {
            return 0;
        }
        let (a, b) = (self.s[s1].s, self.s[s2].s);
        if self.s[s1].knownlinear {
            let spline = Spline1 {
                d: a[1].c.mul_add(b[0].d - a[0].d, -(a[0].c * (b[1].d - a[1].d))),
                c: a[1].c.mul_add(b[0].c, -(a[0].c * b[1].c)),
                b: a[1].c.mul_add(b[0].b, -(a[0].c * b[1].b)),
                a: a[1].c.mul_add(b[0].a, -(a[0].c * b[1].a)),
            };
            let mut tempts = iterate_solve(&spline);
            if tempts[0] == -1.0 {
                return 0;
            }
            let mut soln = 0usize;
            let (ac0, ac1) = (a[0].c.abs(), a[1].c.abs());
            let (f1, t1p) = (self.from_me(s1), self.to_me(s1));
            for i in 0..3 {
                if tempts[i] == -1.0 {
                    break;
                }
                let mut x = b[0].at(tempts[i]);
                let mut y = b[1].at(tempts[i]);
                if a[0].c == 0.0 {
                    x = a[0].d;
                }
                if a[1].c == 0.0 {
                    y = a[1].d;
                }
                let tt = |x: f64, y: f64| if ac0 > ac1 { (x - a[0].d) / a[0].c } else { (y - a[1].d) / a[1].c };
                let mut t = tt(x, y);
                if tempts[i] > 0.99996 && self.closer(s1, s2, t, tempts[i], t, 1.0) {
                    tempts[i] = 1.0;
                    (x, y) = (self.to_me(s2).x, self.to_me(s2).y);
                } else if tempts[i] < 0.00001 && self.closer(s1, s2, t, tempts[i], t, 0.0) {
                    tempts[i] = 0.0;
                    (x, y) = (self.from_me(s2).x, self.from_me(s2).y);
                }
                t = tt(x, y);
                if t > 0.99996 && t < 1.001 && self.closer(s1, s2, t, tempts[i], 1.0, tempts[i]) {
                    t = 1.0;
                    (x, y) = (t1p.x, t1p.y);
                } else if t < 0.00001 && t > -0.001 && self.closer(s1, s2, t, tempts[i], 0.0, tempts[i]) {
                    t = 0.0;
                    (x, y) = (f1.x, f1.y);
                }
                if t < -0.001 || t > 1.001 || x < min1.x - 0.01 || y < min1.y - 0.01 || x > max1.x + 0.01 || y > max1.y + 0.01 {
                    continue;
                }
                if t <= 0.0 {
                    t = 0.0;
                    (x, y) = (f1.x, f1.y);
                } else if t >= 1.0 {
                    t = 1.0;
                    (x, y) = (t1p.x, t1p.y);
                }
                if f1.x == t1p.x {
                    x = f1.x;
                } else if f1.y == t1p.y {
                    y = f1.y;
                }
                if self.s[s2].knownlinear {
                    let (f2, t2) = (self.from_me(s2), self.to_me(s2));
                    if f2.x == t2.x {
                        x = f2.x;
                    } else if f2.y == t2.y {
                        y = f2.y;
                    }
                }
                // AddPoint
                if !(0..soln).any(|k| x == out.pts[k].x && y == out.pts[k].y) && soln < 9 {
                    out.t1s[soln] = t;
                    out.t2s[soln] = tempts[i];
                    out.pts[soln] = Bp::new(x, y);
                    soln += 1;
                }
            }
            return i32::from(soln != 0);
        }
        // Monotonic pieces of both, intersected numerically.
        let mut e1 = vec![0.0];
        e1.extend(self.find_extrema_2d(s1));
        e1.push(1.0);
        let mut e2 = vec![0.0];
        e2.extend(self.find_extrema_2d(s2));
        e2.push(1.0);
        let piece = |s: Sid, lo: f64, hi: f64| {
            let (mut mn, mut mx) = (Bp::new(self.ev(s, lo, 0), self.ev(s, lo, 1)), Bp::new(self.ev(s, hi, 0), self.ev(s, hi, 1)));
            if mx.x < mn.x {
                std::mem::swap(&mut mx.x, &mut mn.x);
            }
            if mx.y < mn.y {
                std::mem::swap(&mut mx.y, &mut mn.y);
            }
            (mn, mx)
        };
        let mut found = 0usize;
        for i in 0..e1.len() - 1 {
            let (mn1, mx1) = piece(s1, e1[i], e1[i + 1]);
            for j in (if s1 == s2 { i + 1 } else { 0 })..e2.len() - 1 {
                let (mn2, mx2) = piece(s2, e2[j], e2[j + 1]);
                if mn1.x > mx2.x || mn2.x > mx1.x || mn1.y > mx2.y || mn2.y > mx1.y {
                    // No possible intersection.
                } else if s1 != s2 {
                    found += self.cubics_intersect(s1, e1[i], e1[i + 1], mn1, mx1, s2, e2[j], e2[j + 1], mn2, mx2, out, found, 9 - found);
                } else {
                    let mut cnt = self.cubics_intersect(s1, e1[i], e1[i + 1], mn1, mx1, s2, e2[j], e2[j + 1], mn2, mx2, out, found, 9 - found);
                    let mut k = 0;
                    while k < cnt {
                        if real_near(out.t1s[found + k], out.t2s[found + k]) {
                            for l in k + 1..cnt {
                                out.pts[found + l - 1] = out.pts[found + l];
                                out.t1s[found + l - 1] = out.t1s[found + l];
                                out.t2s[found + l - 1] = out.t2s[found + l];
                            }
                            cnt -= 1;
                        } else {
                            k += 1;
                        }
                    }
                    found += cnt;
                }
                if found >= 8 {
                    // Colinear splines may meet without end (the C leaves
                    // only this inner loop).
                    break;
                }
            }
        }
        out.t1s[found] = -1.0;
        out.t2s[found] = -1.0;
        i32::from(found != 0)
    }

    /// SplineSetReverse (without spiros, which the model has none of).
    pub(super) fn reverse_set(&mut self, ss: &mut Ss) {
        let Some(first_spline) = self.p[ss.first].next else { return };
        let swap_cps = |p: &mut Sp| {
            std::mem::swap(&mut p.nextcp, &mut p.prevcp);
            std::mem::swap(&mut p.nonextcp, &mut p.noprevcp);
        };
        let f = self.s[first_spline].from;
        swap_cps(&mut self.p[f]);
        let mut first: Option<Sid> = None;
        let mut spline = Some(first_spline);
        while let Some(s) = spline {
            if Some(s) == first {
                break;
            }
            let to = self.s[s].to;
            let next = self.p[to].next;
            if to != ss.first {
                swap_cps(&mut self.p[to]);
            }
            let from = self.s[s].from;
            self.s[s].to = from;
            self.s[s].from = to;
            self.p[to].next = Some(s);
            self.p[from].prev = Some(s);
            self.refigure(s);
            first.get_or_insert(s);
            spline = next;
        }
        if ss.first != ss.last {
            std::mem::swap(&mut ss.first, &mut ss.last);
            self.p[ss.first].prev = None;
            self.p[ss.last].next = None;
        }
    }

    /// SPLCategorizePoints on one set.
    pub(super) fn categorize_set(&mut self, ss: Ss) {
        let mut first: Option<Sid> = None;
        let mut last: Option<Sid> = None;
        let mut s = self.p[ss.first].next;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            self.categorize(self.s[sid].from);
            last = Some(sid);
            first.get_or_insert(sid);
            s = self.p[self.s[sid].to].next;
        }
        if s.is_none() {
            if let Some(l) = last {
                self.categorize(self.s[l].to);
            }
        }
    }

    /// SplinePointListIsClockwise, by the sign of the area the contour
    /// encloses (1 clockwise, 0 counter-clockwise, -1 open or flat). The C
    /// counts edge crossings on scan lines; for the simple contours Exclude
    /// leaves the two agree.
    pub(super) fn is_clockwise(&self, ss: Ss) -> i32 {
        if self.p[ss.first].prev.is_none() {
            return -1;
        }
        let mut area = 0.0;
        let mut first: Option<Sid> = None;
        let mut s = self.p[ss.first].next;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            first.get_or_insert(sid);
            let mut last = self.from_me(sid);
            for k in 1..=16 {
                let t = k as f64 / 16.0;
                let cur = Bp::new(self.ev(sid, t, 0), self.ev(sid, t, 1));
                area += last.x * cur.y - cur.x * last.y;
                last = cur;
            }
            s = self.p[self.s[sid].to].next;
        }
        if area < 0.0 { 1 } else if area > 0.0 { 0 } else { -1 }
    }

    fn set_is_selected(&self, ss: Ss) -> bool {
        let mut sp = ss.first;
        loop {
            if self.p[sp].selected {
                return true;
            }
            let Some(n) = self.p[sp].next else { return false };
            sp = self.s[n].to;
            if sp == ss.first {
                return false;
            }
        }
    }
}

// ------------------------------------------------------- the algorithm

pub(super) struct Ov<'a> {
    sp: &'a mut Splines,
    m: Vec<Mono>,
    ml: Vec<Ml>,
    il: Vec<Il>,
}

impl<'a> Ov<'a> {
    /// The monotonics of a glyph's arena, for stemdb.
    pub(super) fn new(sp: &'a mut Splines, m: Vec<Mono>) -> Ov<'a> {
        Ov { sp, m, ml: Vec::new(), il: Vec::new() }
    }
    pub(super) fn take_monos(self) -> Vec<Mono> {
        self.m
    }
    /// `SSsToMContours` for stemdb (it ignores the overlap type).
    pub(super) fn sss_to_mcontours_pub(&mut self) -> Option<Mid> {
        self.sss_to_mcontours(Overlap::Remove)
    }
    /// `SplinesIntersect` for stemdb.
    pub(super) fn splines_intersect_pub(&self, s1: Sid, s2: Sid) -> Crossings {
        self.sp.splines_intersect(s1, s2)
    }
}

impl Ov<'_> {
    fn sl(&self, m: Mid) -> &Sl {
        &self.sp.s[self.m[m].s]
    }
    fn ev(&self, m: Mid, t: f64, dim: usize) -> f64 {
        self.sp.s[self.m[m].s].s[dim].at(t)
    }
    fn evp(&self, m: Mid, t: f64) -> Bp {
        Bp::new(self.ev(m, t, 0), self.ev(m, t, 1))
    }
    fn spl(&self, m: Mid, dim: usize) -> Spline1 {
        self.sp.s[self.m[m].s].s[dim]
    }
    fn from_me(&self, m: Mid) -> Bp {
        self.sp.from_me(self.m[m].s)
    }
    fn to_me(&self, m: Mid) -> Bp {
        self.sp.to_me(self.m[m].s)
    }
    fn knownlinear(&self, m: Mid) -> bool {
        self.sl(m).knownlinear
    }
    fn inter(&self, il: Iid) -> Bp {
        self.il[il].inter
    }
    fn monos_of(&self, il: Iid) -> Vec<Lid> {
        let mut v = Vec::new();
        let mut l = self.il[il].monos;
        while let Some(x) = l {
            v.push(x);
            l = self.ml[x].next;
        }
        v
    }
    fn ilist(&self, head: Option<Iid>) -> Vec<Iid> {
        let mut v = Vec::new();
        let mut i = head;
        while let Some(x) = i {
            v.push(x);
            i = self.il[x].next;
        }
        v
    }
    fn linked(&self, head: Option<Mid>) -> Vec<Mid> {
        let mut v = Vec::new();
        let mut m = head;
        while let Some(x) = m {
            v.push(x);
            m = self.m[x].linked;
        }
        v
    }

    /// `SplineToMonotonic`.
    fn to_monotonic(&mut self, s: Sid, startt: f64, endt: f64, last: Option<Mid>, exclude: bool) -> Option<Mid> {
        let start = if startt == 0.0 { self.sp.from_me(s) } else { Bp::new(self.sp.ev(s, startt, 0), self.sp.ev(s, startt, 1)) };
        let end = if endt == 1.0 { self.sp.to_me(s) } else { Bp::new(self.sp.ev(s, endt, 0), self.sp.ev(s, endt, 1)) };
        let mx = (start.x + end.x) / 2.0;
        let my = (start.y + end.y) / 2.0;
        if ((mx == start.x || mx == end.x) && (my == start.y || my == end.y)) || endt <= startt || within4(startt, endt) {
            // Too short to see: it would be a zero length spline.
            if let Some(l) = last {
                if endt == 1.0 && self.m[l].s == s {
                    self.m[l].tend = endt;
                }
            }
            return last;
        }
        let mut m = Mono { s, tstart: startt, tend: endt, otstart: startt, otend: endt, exclude, ..Default::default() };
        if end.x > start.x {
            m.xup = true;
            m.b.minx = start.x;
            m.b.maxx = end.x;
        } else {
            m.b.minx = end.x;
            m.b.maxx = start.x;
        }
        if end.y > start.y {
            m.yup = true;
            m.b.miny = start.y;
            m.b.maxy = end.y;
        } else {
            m.b.miny = end.y;
            m.b.maxy = start.y;
        }
        let id = self.m.len();
        if let Some(l) = last {
            self.m[l].next = Some(id);
            self.m[l].linked = Some(id);
            m.prev = Some(l);
        }
        self.m.push(m);
        Some(id)
    }

    /// `SSRmNullSplines`: true when the whole contour is one.
    fn rm_null_splines(&mut self, si: usize) -> bool {
        let mut first: Option<Sid> = None;
        let mut s = self.sp.p[self.sp.set(si).first].next;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            let (f, t) = (self.sp.s[sid].from, self.sp.s[sid].to);
            let next = self.sp.p[t].next;
            let [x, y] = self.sp.s[sid].s;
            let small = |v: f64| v > -0.01 && v < 0.01;
            let (fp, tp) = (&self.sp.p[f], &self.sp.p[t]);
            let cross = (fp.nextcp.x - fp.me.x).mul_add(tp.me.y - tp.prevcp.y, -((fp.nextcp.y - fp.me.y) * (tp.me.x - tp.prevcp.x)));
            if ((small(x.a) && small(x.b) && small(y.a) && small(y.b)) || real_near(cross, 0.0)) && bp_same(fp.me, tp.me) {
                let Some(nx) = next else { return true };
                if nx == sid {
                    return true;
                }
                let nf = self.sp.s[nx].from;
                if self.sp.p[nf].selected {
                    self.sp.p[f].selected = true;
                }
                self.sp.p[f].next = Some(nx);
                self.sp.p[f].nextcp = self.sp.p[nf].nextcp;
                self.sp.p[f].nonextcp = self.sp.p[nf].nonextcp;
                if self.sp.set(si).first == nf {
                    *self.sp.set_mut(si) = Ss { first: f, last: f };
                }
                self.sp.s[nx].from = f;
            } else if first.is_none() {
                first = Some(sid);
            }
            s = next;
        }
        false
    }

    /// `SSToMContour`.
    fn ss_to_mcontour(&mut self, si: usize, start: Option<Mid>, end: &mut Option<Mid>, ot: Overlap) -> Option<Mid> {
        let ss = self.sp.set(si);
        let f = ss.first;
        let Some(prev) = self.sp.p[f].prev else { return start };
        if self.sp.s[prev].from == f && self.sp.p[f].noprevcp && self.sp.p[f].nonextcp {
            return start;
        }
        let mut selected = false;
        if matches!(ot, Overlap::RmSelected | Overlap::InterSel | Overlap::FiSel | Overlap::Exclude) {
            selected = self.sp.set_is_selected(ss);
            if ot != Overlap::Exclude {
                if !selected {
                    return start;
                }
                selected = false;
            }
        }
        if self.rm_null_splines(si) {
            return start;
        }
        let mut head: Option<Mid> = None;
        let mut last: Option<Mid> = None;
        let mut first: Option<Sid> = None;
        let mut s = self.sp.p[self.sp.set(si).first].next;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            first.get_or_insert(sid);
            let ts = self.sp.find_extrema_2d(sid);
            let mut lastt = 0.0;
            for &t in &ts {
                last = self.to_monotonic(sid, lastt, t, last, selected);
                head = head.or(last);
                lastt = t;
            }
            if lastt != 1.0 {
                last = self.to_monotonic(sid, lastt, 1.0, last, selected);
                head = head.or(last);
            }
            s = self.sp.p[self.sp.s[sid].to].next;
        }
        let Some(h) = head else { return start };
        if let Some(l) = last {
            self.m[h].prev = Some(l);
            self.m[l].next = Some(h);
        }
        let start = match start {
            None => Some(h),
            Some(st) => {
                if let Some(e) = *end {
                    self.m[e].linked = Some(h);
                }
                Some(st)
            }
        };
        *end = last;
        start
    }

    /// `SSsToMContours`.
    fn sss_to_mcontours(&mut self, ot: Overlap) -> Option<Mid> {
        let mut head = None;
        let mut last = None;
        for si in 0..self.sp.sets.len() {
            let Some(ss) = self.sp.sets[si] else { continue };
            if self.sp.p[ss.first].prev.is_some() {
                head = self.ss_to_mcontour(si, head, &mut last, ot);
            }
        }
        head
    }

    /// `_AddSpline`.
    fn add_spline_raw(&mut self, il: Iid, m: Mid, t: f64, isend: bool) {
        let s = self.m[m].s;
        if self.monos_of(il).into_iter().any(|l| self.ml[l].s == s && real_near(self.ml[l].t, t) && self.ml[l].isend == isend) {
            return;
        }
        let id = self.ml.len();
        self.ml.push(Ml { s, m, t, isend, unit: Bp::default(), next: self.il[il].monos });
        self.il[il].monos = Some(id);
        if isend {
            self.m[m].end = Some(il);
        } else {
            self.m[m].start = Some(il);
        }
    }

    /// `MListReplaceMonotonic`.
    fn ml_replace(&mut self, il: Iid, findm: Mid, replacem: Mid, isend: bool) {
        for l in self.monos_of(il) {
            if self.ml[l].m == findm && self.ml[l].isend == isend {
                self.ml[l].m = replacem;
            }
        }
    }

    /// `MListReplaceMonotonicT`.
    fn ml_replace_t(&mut self, il: Iid, findm: Mid, isend: bool, t: f64) {
        for l in self.monos_of(il) {
            if self.ml[l].m == findm && self.ml[l].isend == isend {
                self.ml[l].t = t;
            }
        }
    }

    /// `MListRemoveMonotonic`. After a removal the C steps past the entry
    /// that took the removed one's place without testing it.
    fn ml_remove(&mut self, il: Iid, findm: Mid, isend: bool) {
        let mut slot: Option<Lid> = None;
        loop {
            let here = match slot {
                None => self.il[il].monos,
                Some(l) => self.ml[l].next,
            };
            let Some(h) = here else { break };
            let mut cur = Some(h);
            if self.ml[h].m == findm && self.ml[h].isend == isend {
                let nx = self.ml[h].next;
                match slot {
                    None => self.il[il].monos = nx,
                    Some(l) => self.ml[l].next = nx,
                }
                cur = nx;
            }
            match cur {
                Some(c) => slot = Some(c),
                None => break,
            }
        }
    }

    /// `FixMonotonicT`.
    fn fix_monotonic_t(&self, m: Mid, startt: f64, x: f64, y: f64) -> f64 {
        let (f, t) = (self.from_me(m), self.to_me(m));
        let b = self.m[m].b;
        if f.x == x && f.y == y {
            0.0
        } else if t.x == x && t.y == y {
            1.0
        } else if b.maxx - b.minx > b.maxy - b.miny {
            spline_solve_fixup(&self.spl(m, 0), startt - 0.0001, startt + 0.0001, x)
        } else {
            spline_solve_fixup(&self.spl(m, 1), startt - 0.0001, startt + 0.0001, y)
        }
    }

    /// `MonotonicCheckZeroLength`.
    fn zero_length(&self, m: Mid) -> bool {
        let mo = &self.m[m];
        if mo.start == mo.end || mo.tstart == mo.tend {
            return true;
        }
        if let (Some(s), Some(e)) = (mo.start, mo.end) {
            return self.il[s].inter.x == self.il[e].inter.x && self.il[s].inter.y == self.il[e].inter.y;
        }
        false
    }

    /// `MonotonicElide`.
    fn elide(&mut self, base: Iid, m: Mid) {
        let (next, prev) = (self.m[m].next, self.m[m].prev);
        if let Some(n) = next {
            self.m[n].prev = prev;
        }
        if let Some(p) = prev {
            self.m[p].next = next;
        }
        if self.m[m].start.is_some() {
            self.ml_remove(base, m, false);
        }
        if self.m[m].end.is_some() {
            self.ml_remove(base, m, true);
        }
        self.m[m].next = None;
        self.m[m].prev = None;
    }

    /// `CleanMonotonics`: drops the monotonics cut out of their contours.
    fn clean_monotonics(&mut self, head: &mut Option<Mid>) {
        let mut cur = *head;
        let mut last: Option<Mid> = None;
        while let Some(c) = cur {
            if (self.m[c].next.is_none() || self.m[c].prev.is_none()) && self.m[c].next.is_none() && self.m[c].prev.is_none() {
                cur = self.m[c].linked;
                match last {
                    Some(l) => self.m[l].linked = cur,
                    None => *head = cur,
                }
            } else {
                // A partly stranded monotonic is an error the C would loop
                // on forever; it is kept.
                last = Some(c);
                cur = self.m[c].linked;
            }
        }
    }

    /// The pending pre-intersections of `owner` that name `target` at `old`
    /// move to `new`, as each fix-up loop in the C does.
    fn fix_pending(&mut self, owner: Mid, target: Mid, old: f64, new: f64) {
        for p in self.m[owner].pending.iter_mut() {
            if p.m1 == target && p.t1 == old {
                p.t1 = new;
            } else if p.m2 == target && p.t2 == old {
                p.t2 = new;
            }
        }
    }

    /// `MoveIntersection`.
    fn move_intersection(&mut self, il: Iid, newx: f64, newy: f64) {
        for l in self.monos_of(il) {
            let m = self.ml[l].m;
            if self.ml[l].isend {
                let tmpt = self.fix_monotonic_t(m, self.m[m].tend, newx, newy);
                if tmpt != -1.0 {
                    self.fix_pending(m, m, self.m[m].tend, tmpt);
                    self.m[m].tend = tmpt;
                    self.ml[l].t = tmpt;
                }
                if let Some(n) = self.m[m].next {
                    let tmpt = self.fix_monotonic_t(n, self.m[n].tstart, newx, newy);
                    if tmpt != -1.0 {
                        self.fix_pending(m, n, self.m[n].tstart, tmpt);
                        self.m[n].tstart = tmpt;
                    }
                }
            } else {
                let tmpt = self.fix_monotonic_t(m, self.m[m].tstart, newx, newy);
                if tmpt != -1.0 {
                    self.fix_pending(m, m, self.m[m].tstart, tmpt);
                    self.m[m].tstart = tmpt;
                    self.ml[l].t = tmpt;
                }
                if let Some(p) = self.m[m].prev {
                    let tmpt = self.fix_monotonic_t(p, self.m[p].tend, newx, newy);
                    if tmpt != -1.0 {
                        self.fix_pending(m, p, self.m[p].tend, tmpt);
                        self.m[p].tend = tmpt;
                    }
                }
            }
        }
        self.il[il].inter = Bp::new(newx, newy);
    }

    /// `MergeIntersections`: `i2`'s monotonics move to `i1`.
    fn merge_intersections(&mut self, i1: Iid, i2: Iid) {
        let mut prevml: Option<Lid> = None;
        let mut sm = self.il[i2].monos;
        while let Some(smi) = sm {
            let m = self.ml[smi].m;
            let to = self.il[i1].inter;
            if self.ml[smi].isend {
                if self.m[m].end == Some(i2) {
                    self.m[m].end = Some(i1);
                    let tmpt = self.fix_monotonic_t(m, self.m[m].tend, to.x, to.y);
                    if tmpt != -1.0 {
                        // The C matches the pending entries against m->next.
                        if let Some(n) = self.m[m].next {
                            self.fix_pending(m, n, self.m[n].tstart, tmpt);
                        }
                        self.m[m].tend = tmpt;
                        self.ml[smi].t = tmpt;
                    }
                    if let Some(n) = self.m[m].next.filter(|&n| self.m[n].start == Some(i2)) {
                        self.m[n].start = Some(i1);
                        let tmpt = self.fix_monotonic_t(n, self.m[n].tstart, to.x, to.y);
                        if tmpt != -1.0 {
                            self.fix_pending(m, n, self.m[n].tstart, tmpt);
                            self.m[n].tstart = tmpt;
                            self.ml_replace_t(i2, n, false, tmpt);
                        }
                        let (z1, z2) = (self.zero_length(m), self.zero_length(n));
                        if z2 {
                            self.elide(i2, n);
                        }
                        if z1 {
                            self.elide(i2, m);
                            sm = if prevml.is_some() { prevml } else { self.il[i2].monos };
                        }
                    }
                }
            } else if self.m[m].start == Some(i2) {
                self.m[m].start = Some(i1);
                let tmpt = self.fix_monotonic_t(m, self.m[m].tstart, to.x, to.y);
                if tmpt != -1.0 {
                    self.fix_pending(m, m, self.m[m].tstart, tmpt);
                    self.m[m].tstart = tmpt;
                    self.ml[smi].t = tmpt;
                }
                if let Some(p) = self.m[m].prev.filter(|&p| self.m[p].end == Some(i2)) {
                    self.m[p].end = Some(i1);
                    let tmpt = self.fix_monotonic_t(p, self.m[p].tend, to.x, to.y);
                    if tmpt != -1.0 {
                        self.fix_pending(m, p, self.m[p].tend, tmpt);
                        self.m[p].tend = tmpt;
                        self.ml_replace_t(i2, p, true, tmpt);
                    }
                    let (z1, z2) = (self.zero_length(m), self.zero_length(p));
                    if z2 {
                        self.elide(i2, p);
                    }
                    if z1 {
                        self.elide(i2, m);
                        sm = if prevml.is_some() { prevml } else { self.il[i2].monos };
                    }
                }
            }
            prevml = sm;
            sm = sm.and_then(|x| self.ml[x].next);
        }
        match self.il[i1].monos {
            None => self.il[i1].monos = self.il[i2].monos,
            Some(h) => {
                let mut tail = h;
                while let Some(n) = self.ml[tail].next {
                    tail = n;
                }
                self.ml[tail].next = self.il[i2].monos;
            }
        }
        self.il[i2].monos = None;
    }

    /// `AddSpline`.
    fn add_spline(&mut self, il: Iid, m: Mid, t: f64) {
        let mut il = il;
        if self.m[m].start == Some(il) || self.m[m].end == Some(il) {
            return;
        }
        let s = self.m[m].s;
        if self.monos_of(il).into_iter().any(|l| self.ml[l].s == s && real_within(self.ml[l].t, t, 0.0001)) {
            return;
        }
        let mo = self.m[m].clone();
        let inter = self.il[il].inter;
        let near_start = |o: &Self| mo.start.is_none_or(|st| within16(o.il[st].inter.x, inter.x) && within16(o.il[st].inter.y, inter.y));
        let near_end = |o: &Self| mo.end.is_none_or(|e| within16(o.il[e].inter.x, inter.x) && within16(o.il[e].inter.y, inter.y));
        if t - mo.tstart < mo.tend - t && (mo.tstart == t || (within4(mo.tstart, t) && near_start(self))) {
            if let Some(st) = mo.start.filter(|&st| st != il) {
                self.merge_intersections(st, il);
                il = st;
            }
            self.m[m].start = Some(il);
            self.add_spline_raw(il, m, self.m[m].tstart, false);
            if let Some(p) = self.m[m].prev {
                self.add_spline_raw(il, p, self.m[p].tend, true);
            }
        } else if t - mo.tstart > mo.tend - t && (mo.tend == t || (within4(mo.tend, t) && near_end(self))) {
            if let Some(e) = mo.end.filter(|&e| e != il) {
                self.merge_intersections(e, il);
                il = e;
            }
            self.m[m].end = Some(il);
            self.add_spline_raw(il, m, self.m[m].tend, true);
            if let Some(n) = self.m[m].next {
                self.add_spline_raw(il, n, self.m[n].tstart, false);
            }
        } else if within4(t, 0.0) && within4(inter.x, self.from_me(m).x) && within4(inter.y, self.from_me(m).y) {
            let f = self.from_me(m);
            self.move_intersection(il, f.x, f.y);
            self.m[m].start = Some(il);
            self.add_spline_raw(il, m, 0.0, false);
            if let Some(p) = self.m[m].prev {
                self.add_spline_raw(il, p, self.m[p].tend, true);
            }
        } else if within4(t, 1.0) && within4(inter.x, self.to_me(m).x) && within4(inter.y, self.to_me(m).y) {
            let to = self.to_me(m);
            self.move_intersection(il, to.x, to.y);
            self.m[m].end = Some(il);
            self.add_spline_raw(il, m, 1.0, true);
            if let Some(n) = self.m[m].next {
                self.add_spline_raw(il, n, self.m[n].tstart, false);
            }
        } else if let Some(st) = mo.start.filter(|&st| self.il[st].inter.x == inter.x && self.il[st].inter.y == inter.y) {
            if st != il {
                self.merge_intersections(st, il);
                il = st;
                self.add_spline_raw(il, m, self.m[m].tstart, false);
                if let Some(p) = self.m[m].prev {
                    self.add_spline_raw(il, p, self.m[p].tend, true);
                }
            }
        } else if let Some(e) = mo.end.filter(|&e| self.il[e].inter.x == inter.x && self.il[e].inter.y == inter.y) {
            if e != il {
                self.merge_intersections(e, il);
                il = e;
                self.add_spline_raw(il, m, self.m[m].tend, true);
                if let Some(n) = self.m[m].next {
                    self.add_spline_raw(il, n, self.m[n].tstart, false);
                }
            }
        } else {
            // A new intersection inside the monotonic splits it in two.
            let (fp, tp) = (&self.sp.p[self.sp.s[s].from], &self.sp.p[self.sp.s[s].to]);
            let straight_short = fp.nonextcp && tp.noprevcp && within4(fp.me.x, tp.me.x) && within4(fp.me.y, tp.me.y);
            if t <= mo.tstart || t >= mo.tend || mo.tstart == mo.tend || within16(mo.tstart, mo.tend) || straight_short {
                return;
            }
            if within4(self.ev(m, mo.tstart, 0), self.ev(m, mo.tend, 0)) && within4(self.ev(m, mo.tstart, 1), self.ev(m, mo.tend, 1)) {
                return;
            }
            let Some(oldnext) = mo.next else { return };
            let m2 = self.m.len();
            let mut two = Mono { pending: Vec::new(), ..mo.clone() };
            two.prev = Some(m);
            two.end = mo.end;
            two.tend = mo.tend;
            two.start = Some(il);
            two.tstart = t;
            two.otend = mo.otend;
            two.otstart = t;
            self.m.push(two);
            self.m[m].next = Some(m2);
            self.m[oldnext].prev = Some(m2);
            self.m[m].linked = Some(m2);
            self.m[m].tend = t;
            self.m[m].end = Some(il);
            self.m[m].otend = t;
            let pt = match mo.start {
                Some(st) => self.il[st].inter,
                None => self.evp(m, mo.tstart),
            };
            let set_b = |b: &mut DBounds, pt: Bp| {
                (b.minx, b.maxx) = if pt.x > inter.x { (inter.x, pt.x) } else { (pt.x, inter.x) };
                (b.miny, b.maxy) = if pt.y > inter.y { (inter.y, pt.y) } else { (pt.y, inter.y) };
            };
            set_b(&mut self.m[m].b, pt);
            let pt = match self.m[m2].end {
                Some(e) => self.il[e].inter,
                None => self.evp(m2, self.m[m2].tend),
            };
            set_b(&mut self.m[m2].b, pt);
            self.add_spline_raw(il, m, t, true);
            self.add_spline_raw(il, m2, t, false);
            if let Some(e) = self.m[m2].end {
                self.ml_replace(e, m, m2, true);
            }
        }
    }

    fn start_point(&self, m: Mid) -> Bp {
        let mo = &self.m[m];
        match mo.start {
            Some(s) => self.il[s].inter,
            None if mo.tstart == 0.0 => self.from_me(m),
            None => self.evp(m, mo.tstart),
        }
    }

    fn end_point(&self, m: Mid) -> Bp {
        let mo = &self.m[m];
        match mo.end {
            Some(e) => self.il[e].inter,
            None if mo.tend == 1.0 => self.to_me(m),
            None => self.evp(m, mo.tend),
        }
    }

    /// `CloserT`.
    fn closer_t(&self, m1: Mid, test: f64, current: f64, m2: Mid, t2: f64) -> bool {
        let base = self.evp(m2, t2);
        let tp = self.evp(m1, test);
        let cp = self.evp(m1, current);
        dist2(tp.x - base.x, tp.y - base.y) <= dist2(cp.x - base.x, cp.y - base.y)
    }

    /// `SplitMonotonicAtFlex` without splitting (`SplitMonotonicAtFake`).
    fn split_at_fake(&self, m: Mid, which: usize, coord: f64) -> InterData {
        let mut id = InterData::default();
        let mo = &self.m[m];
        let start = if mo.tstart == 0.0 {
            self.from_me(m)
        } else {
            mo.start.map_or_else(|| self.evp(m, mo.tstart), |s| self.il[s].inter)
        };
        let end = if mo.tend == 1.0 { self.to_me(m) } else { mo.end.map_or_else(|| self.evp(m, mo.tend), |e| self.il[e].inter) };
        let (bmin, bmax) = if which == 0 { (mo.b.minx, mo.b.maxx) } else { (mo.b.miny, mo.b.maxy) };
        let (mut low, mut high) = (false, false);
        if coord <= bmin {
            low = true;
        } else if coord == bmax {
            high = true;
        }
        let mut t = 0.0;
        let up = mo.up(which);
        if low || high {
            if (low && up) || (high && !up) {
                t = mo.tstart;
            } else if (low && !up) || (high && up) {
                t = mo.tend;
            }
        } else {
            t = isolve_fixup(&self.spl(m, which), mo.tstart, mo.tend, coord);
            let (sv, ev) = (start.get(which), end.get(which));
            if t == -1.0 {
                if real_closer(sv, ev, coord) {
                    if within16(coord, ev) {
                        t = mo.tend;
                    }
                } else if within16(coord, sv) {
                    t = mo.tstart;
                }
            }
            if t == -1.0 {
                if real_closer(sv, ev, coord) {
                    if real_near(coord, ev) {
                        t = mo.tend;
                    }
                } else if real_near(coord, sv) {
                    t = mo.tstart;
                }
            }
        }
        if t == mo.tend || (t > mo.tend && t <= mo.otend) {
            // Not split at the end; the C leaves t at zero.
            id.inter = if t == 1.0 {
                self.to_me(m)
            } else if let Some(e) = mo.end {
                self.il[e].inter
            } else {
                Bp::new(self.ev(m, t, 0), self.ev(m, t, 0))
            };
        } else if t == mo.tstart || (t < mo.tstart && t >= mo.otstart) {
            id.inter = if t == 0.0 {
                self.from_me(m)
            } else if let Some(s) = mo.start {
                self.il[s].inter
            } else {
                Bp::new(self.ev(m, t, 0), self.ev(m, t, 0))
            };
        } else if t != -1.0 {
            id.is_new = true;
            id.t = t;
            id.inter = self.evp(m, t);
        } else {
            id.t = t;
        }
        id
    }

    /// `ImproveInter`.
    fn improve_inter(&self, m1: Mid, m2: Mid, t1o: &mut f64, t2o: &mut f64, inter: &mut Bp) -> bool {
        let (mut t1, mut t2) = (*t1o, *t2o);
        let (a, b) = (self.m[m1].clone(), self.m[m2].clone());
        let mut x1 = self.ev(m1, t1, 0);
        let mut x2 = self.ev(m2, t2, 0);
        let mut y1 = self.ev(m1, t1, 1);
        let mut y2 = self.ev(m2, t2, 1);
        let mut error = dist2(x1 - x2, y1 - y2);
        if error == 0.0 {
            return true;
        }
        for clamp in [true, false] {
            let mut factor = error.sqrt();
            for _ in 0..51 {
                let mut off1 = factor * t1;
                let mut off2 = factor * t2;
                if t1 < 0.0001 {
                    off1 = factor;
                }
                if t2 < 0.0001 {
                    off2 = factor;
                }
                let (mut t1p, mut t1m, mut t2p, mut t2m) = (t1 + off1, t1 - off1, t2 + off2, t2 - off2);
                if clamp {
                    if t1p > a.tend {
                        t1p = a.tend;
                    }
                    if t1m < a.tstart {
                        t1m = a.tstart;
                    }
                    if t2p > b.tend {
                        t2p = b.tend;
                    }
                    if t2m < b.tstart {
                        t2m = b.tstart;
                    }
                }
                if t1p == t1 && t2p == t2 {
                    break;
                }
                let (x1p, x2p, y1p, y2p) = (self.ev(m1, t1p, 0), self.ev(m2, t2p, 0), self.ev(m1, t1p, 1), self.ev(m2, t2p, 1));
                let (x1m, x2m, y1m, y2m) = (self.ev(m1, t1m, 0), self.ev(m2, t2m, 0), self.ev(m1, t1m, 1), self.ev(m2, t2m, 1));
                let errors = [
                    dist2(x1m - x2m, y1m - y2m),
                    dist2(x1m - x2, y1m - y2),
                    dist2(x1m - x2p, y1m - y2p),
                    dist2(x1 - x2m, y1 - y2m),
                    error,
                    dist2(x1 - x2p, y1 - y2p),
                    dist2(x1p - x2m, y1p - y2m),
                    dist2(x1p - x2, y1p - y2),
                    dist2(x1p - x2p, y1p - y2p),
                ];
                let (mut besti, mut beste) = (None, error);
                for (i, e) in errors.iter().enumerate() {
                    if *e < beste {
                        besti = Some(i);
                        beste = *e;
                    }
                }
                if let Some(bi) = besti {
                    if bi < 3 {
                        (t1, x1, y1) = (t1m, x1m, y1m);
                    } else if bi > 5 {
                        (t1, x1, y1) = (t1p, x1p, y1p);
                    }
                    if bi % 3 == 0 {
                        (t2, x2, y2) = (t2m, x2m, y2m);
                    } else if bi % 3 == 2 {
                        (t2, x2, y2) = (t2p, x2p, y2p);
                    }
                    if t1 < a.tstart || t1 > a.tend || t2 < b.tstart || t2 > b.tend {
                        return false;
                    }
                    error = beste;
                    if beste == 0.0 {
                        break;
                    }
                }
                factor /= 2.0;
                if factor < 1.0 / BR_RE_FACTOR {
                    break;
                }
            }
            if within4(x1, x2) && within4(y1, y2) {
                break;
            }
        }
        if !real_within(x1, x2, 0.005) || !real_within(y1, y2, 0.005) {
            return false;
        }
        *inter = Bp::new((x1 + x2) / 2.0, (y1 + y2) / 2.0);
        *t1o = t1;
        *t2o = t2;
        true
    }

    /// `_AddIntersection`.
    fn add_intersection_raw(&mut self, ilist: Option<Iid>, m1: Mid, m2: Mid, mut t1: f64, mut t2: f64, inter: Bp) -> Option<Iid> {
        let mut ilist = ilist;
        let mut inter = inter;
        let mut closest: Option<Iid> = None;
        let mut bestd = 9e10;
        for il in self.ilist(ilist) {
            let ii = self.il[il].inter;
            if within16(ii.x, inter.x) && within16(ii.y, inter.y) {
                let dist = (ii.x - inter.x).abs() + (ii.y - inter.y).abs();
                if dist < bestd {
                    bestd = dist;
                    closest = Some(il);
                    if dist == 0.0 {
                        break;
                    }
                }
            }
        }
        let (a, b) = (self.m[m1].clone(), self.m[m2].clone());
        let (f1, e1, f2, e2) = (self.from_me(m1), self.to_me(m1), self.from_me(m2), self.to_me(m2));
        let near = |p: Bp, q: Bp| within16(p.x, q.x) && within16(p.y, q.y);
        // A nudge only when both coordinates differ, as in the C.
        let nudge = |inter: &mut Bp, p: Bp| {
            if p.x != inter.x && p.y != inter.y {
                *inter = p;
            }
        };
        if a.tstart == 0.0 && a.start.is_none() && near(f1, inter) {
            t1 = 0.0;
            nudge(&mut inter, f1);
        } else if a.tend == 1.0 && a.end.is_none() && near(e1, inter) {
            t1 = 1.0;
            nudge(&mut inter, e1);
        } else if b.tstart == 0.0 && b.start.is_none() && near(f2, inter) {
            t2 = 0.0;
            nudge(&mut inter, f2);
        } else if b.tend == 1.0 && b.end.is_none() && near(e2, inter) {
            t2 = 1.0;
            nudge(&mut inter, e2);
        }
        let same = |p: Bp| p.x == inter.x && p.y == inter.y;
        if let Some(c) = closest {
            let ci = self.il[c].inter;
            if (ci.x != inter.x || ci.y != inter.y) && ((t1 == 0.0 && same(f1)) || (t1 == 1.0 && same(e1)) || (t2 == 0.0 && same(f2)) || (t2 == 1.0 && same(e2))) {
                closest = None;
            }
        }
        match closest {
            None => {
                let c = self.il.len();
                self.il.push(Il { monos: None, inter, next: ilist });
                ilist = Some(c);
                self.add_spline(c, m1, t1);
                self.add_spline(c, m2, t2);
                if self.il[c].monos.is_none() {
                    ilist = self.il[c].next;
                }
            }
            Some(c) => {
                self.add_spline(c, m1, t1);
                self.add_spline(c, m2, t2);
            }
        }
        ilist
    }

    /// `AddIntersection`.
    fn add_intersection(&mut self, ilist: Option<Iid>, m1: Mid, m2: Mid, t1: f64, t2: f64, inter: Bp) -> Option<Iid> {
        let (ot1, ot2) = (t1, t2);
        let (mut t1, mut t2, mut inter) = (t1, t2, inter);
        let adjacent = |o: &Self, t1: f64, t2: f64| (o.m[m1].next == Some(m2) && (t1 == t2 || (t1 == 1.0 && t2 == 0.0))) || (o.m[m2].next == Some(m1) && (t2 == t1 || (t2 == 1.0 && t1 == 0.0)));
        if adjacent(self, t1, t2) {
            return ilist;
        }
        if !self.improve_inter(m1, m2, &mut t1, &mut t2, &mut inter) {
            return ilist;
        }
        if adjacent(self, t1, t2) {
            return ilist;
        }
        for (m, t) in [(m1, &mut t1), (m2, &mut t2)] {
            let mo = &self.m[m];
            if (inter.x <= mo.b.minx || inter.x >= mo.b.maxx) && (inter.y <= mo.b.miny || inter.y >= mo.b.maxy) && *t != mo.tstart && *t != mo.tend {
                // Floats in the C.
                let xs = self.ev(m, mo.tstart, 0) as f32 as f64;
                let ys = self.ev(m, mo.tstart, 1) as f32 as f64;
                if xs == inter.x && ys == inter.y {
                    *t = mo.tstart;
                } else {
                    let xe = self.ev(m, mo.tend, 0) as f32 as f64;
                    let ye = self.ev(m, mo.tend, 1) as f32 as f64;
                    if xe == inter.x && ye == inter.y {
                        *t = mo.tend;
                    }
                }
            }
        }
        if adjacent(self, t1, t2) {
            return ilist;
        }
        let (s1, s2) = (self.m[m1].s, self.m[m2].s);
        if (self.sp.s[s1].to == self.sp.s[s2].from && real_within(t1, 1.0, 0.01) && real_within(t2, 0.0, 0.01)) || (self.sp.s[s1].from == self.sp.s[s2].to && real_within(t1, 0.0, 0.01) && real_within(t2, 1.0, 0.01)) {
            return ilist;
        }
        let differs = |o: &Self, il: Option<Iid>| il.is_some_and(|i| inter.x != o.il[i].inter.x || inter.y != o.il[i].inter.y);
        let (a, b) = (self.m[m1].clone(), self.m[m2].clone());
        if (t1 == a.tstart && differs(self, a.start)) || (t1 == a.tend && differs(self, a.end)) {
            t1 = ot1;
        }
        if (t2 == b.tstart && differs(self, b.start)) || (t2 == b.tend && differs(self, b.end)) {
            t2 = ot2;
        }
        if (a.next == Some(m2) && real_near(t1, a.tend) && real_near(t2, b.tstart)) || (b.next == Some(m1) && real_near(t1, a.tstart) && real_near(t2, b.tend)) {
            return ilist;
        }
        let il = if real_within(a.tstart, t1, 0.01) {
            a.start
        } else if real_within(a.tend, t1, 0.01) {
            a.end
        } else {
            None
        };
        if il.is_some() && ((real_within(b.tstart, t2, 0.01) && b.start == il) || (real_within(b.tend, t2, 0.01) && b.end == il)) {
            return ilist;
        }
        self.add_intersection_raw(ilist, m1, m2, t1, t2, inter)
    }

    /// `SplitMonotonicsAt`.
    fn split_monotonics_at(&mut self, m1: Mid, m2: Mid, which: usize, coord: f64, ilist: Option<Iid>) -> Option<Iid> {
        let (a, b) = (&self.m[m1], &self.m[m2]);
        if within64(coord, self.ev(m1, a.tstart, which)) || within64(coord, self.ev(m1, a.tend, which)) || within64(coord, self.ev(m2, b.tstart, which)) || within64(coord, self.ev(m2, b.tend, which)) {
            return ilist;
        }
        let id1 = self.split_at_fake(m1, which, coord);
        let mut id2 = self.split_at_fake(m2, which, coord);
        if !id1.is_new && !id2.is_new {
            return ilist;
        }
        if !id1.is_new {
            id2.inter = id1.inter;
        }
        self.add_intersection_raw(ilist, m1, m2, id1.t, id2.t, id2.inter)
    }

    /// `AddCloseIntersection`.
    fn add_close_intersection(&mut self, ilist: Option<Iid>, m1: Mid, m2: Mid, t1: f64, t2: f64, inter: Bp) -> Option<Iid> {
        let (mut t1, mut t2) = (t1, t2);
        let (a, b) = (self.m[m1].clone(), self.m[m2].clone());
        if t1 < a.tstart + 0.01 && self.closer_t(m1, a.tstart, t1, m2, t2) {
            if a.start.is_some() {
                return ilist;
            }
            t1 = a.tstart;
        } else if t1 > a.tend - 0.01 && self.closer_t(m1, a.tend, t1, m2, t2) {
            if a.end.is_some() {
                return ilist;
            }
            t1 = a.tend;
        }
        if t2 < b.tstart + 0.01 && self.closer_t(m2, b.tstart, t2, m1, t1) {
            if b.start.is_some() {
                return ilist;
            }
            t2 = b.tstart;
        } else if t2 > b.tend - 0.01 && self.closer_t(m2, b.tend, t2, m1, t1) {
            if b.end.is_some() {
                return ilist;
            }
            t2 = b.tend;
        }
        self.add_intersection_raw(ilist, m1, m2, t1, t2, inter)
    }

    /// `AddPreIntersection`.
    fn add_pre(&mut self, m1: Mid, m2: Mid, t1: f64, t2: f64, inter: Bp, is_close: bool) {
        if (self.m[m1].next == Some(m2) && (t1 == t2 || (t1 == 1.0 && t2 == 0.0))) || (self.m[m2].next == Some(m1) && (t2 == t1 || (t2 == 1.0 && t1 == 0.0))) {
            return;
        }
        self.m[m1].pending.push(Pre { inter, m1, t1, m2, t2, is_close });
    }

    /// `FindMonotonicIntersection`.
    fn find_monotonic_intersection(&mut self, m1: Mid, m2: Mid) {
        let error = 0.00001;
        let (a, c) = (self.m[m1].clone(), self.m[m2].clone());
        let b = DBounds {
            minx: if a.b.minx > c.b.minx { a.b.minx } else { c.b.minx },
            maxx: if a.b.maxx < c.b.maxx { a.b.maxx } else { c.b.maxx },
            miny: if a.b.miny > c.b.miny { a.b.miny } else { c.b.miny },
            maxy: if a.b.maxy < c.b.maxy { a.b.maxy } else { c.b.maxy },
        };
        let (s1x, s1y, s2x, s2y) = (self.spl(m1, 0), self.spl(m1, 1), self.spl(m2, 0), self.spl(m2, 1));
        let adjacent = a.next == Some(m2) || c.next == Some(m1);
        if b.maxy == b.miny && b.minx == b.maxx {
            if adjacent {
                return;
            }
            if ((a.start == c.start || a.end == c.start) && c.start.is_some()) || ((a.start == c.end || a.end == c.end) && c.end.is_some()) {
                return;
            }
            let mut pt = Bp::new(b.minx, b.miny);
            let mut t1 = if a.b.maxx - a.b.minx > a.b.maxy - a.b.miny { isolve_fixup(&s1x, a.tstart, a.tend, b.minx) } else { isolve_fixup(&s1y, a.tstart, a.tend, b.miny) };
            let mut t2 = if c.b.maxx - c.b.minx > c.b.maxy - c.b.miny { isolve_fixup(&s2x, c.tstart, c.tend, b.minx) } else { isolve_fixup(&s2y, c.tstart, c.tend, b.miny) };
            if t1 != -1.0 && t2 != -1.0 {
                self.improve_inter(m1, m2, &mut t1, &mut t2, &mut pt);
                let (x1, y1, x2, y2) = (s1x.at(t1), s1y.at(t1), s2x.at(t2), s2y.at(t2));
                if within16(x1, x2) && within16(y1, y2) {
                    self.add_pre(m1, m2, t1, t2, pt, false);
                }
            }
        } else if b.maxy == b.miny {
            if adjacent {
                return;
            }
            let tfor = |m: &Mono, sy: &Spline1| {
                if (b.maxy == m.b.maxy && m.yup) || (b.maxy == m.b.miny && !m.yup) {
                    m.tend
                } else if (b.maxy == m.b.miny && m.yup) || (b.maxy == m.b.maxy && !m.yup) {
                    m.tstart
                } else {
                    isolve_fixup(sy, m.tstart, m.tend, b.miny)
                }
            };
            let (t1, t2) = (tfor(&a, &s1y), tfor(&c, &s2y));
            if t1 != -1.0 && t2 != -1.0 {
                let (x1, x2) = (s1x.at(t1), s2x.at(t2));
                if x1 - x2 > -0.01 && x1 - x2 < 0.01 {
                    self.add_pre(m1, m2, t1, t2, Bp::new((x1 + x2) / 2.0, b.miny), false);
                }
            }
        } else if b.maxx == b.minx {
            if adjacent {
                return;
            }
            let tfor = |m: &Mono, sx: &Spline1| {
                if (b.maxx == m.b.maxx && m.xup) || (b.maxx == m.b.minx && !m.xup) {
                    m.tend
                } else if (b.maxx == m.b.minx && m.xup) || (b.maxx == m.b.maxx && !m.xup) {
                    m.tstart
                } else {
                    isolve_fixup(sx, m.tstart, m.tend, b.minx)
                }
            };
            let (t1, t2) = (tfor(&a, &s1x), tfor(&c, &s2x));
            if t1 != -1.0 && t2 != -1.0 {
                let (y1, y2) = (s1y.at(t1), s2y.at(t2));
                if y1 - y2 > -0.01 && y1 - y2 < 0.01 {
                    self.add_pre(m1, m2, t1, t2, Bp::new(b.minx, (y1 + y2) / 2.0), false);
                }
            }
        } else {
            for pick in 0..2 {
                let doy = ((b.maxy - b.miny > b.maxx - b.minx) && pick == 1) || ((b.maxy - b.miny <= b.maxx - b.minx) && pick == 0);
                // Slice along the major axis and watch the other cross over.
                let (lo, hi) = if doy { (b.miny, b.maxy) } else { (b.minx, b.maxx) };
                let (s1m, s1o, s2m, s2o) = if doy { (s1y, s1x, s2y, s2x) } else { (s1x, s1y, s2x, s2y) };
                let solve = |sp: &Spline1, m: &Mono, v: f64| {
                    let t = isolve_fixup(sp, m.tstart, m.tend, v);
                    if t == -1.0 { isolve_fixup(sp, m.tstart - m.tstart / 32.0, m.tend + m.tend / 32.0, v) } else { t }
                };
                let pt_at = |v: f64, o: f64| if doy { Bp::new(o, v) } else { Bp::new(v, o) };
                let mut any = false;
                let mut diff = minimum_diff(lo, (hi - lo) / 32.0);
                let mut v = lo;
                let (mut t1o, mut t2o) = (-1.0, -1.0);
                while v < hi {
                    t1o = solve(&s1m, &a, v);
                    t2o = solve(&s2m, &c, v);
                    if t1o != -1.0 && t2o != -1.0 {
                        break;
                    }
                    v += diff;
                }
                let mut o1o = s1o.at(t1o);
                let mut o2o = s2o.at(t2o);
                if o1o == o2o {
                    self.add_pre(m1, m2, t1o, t2o, pt_at(v, o1o), false);
                    any = true;
                }
                let mut oncebefore = false;
                let (mut o1, mut o2): (f64, f64);
                v += diff;
                loop {
                    if v > hi {
                        if oncebefore {
                            break;
                        }
                        if v < hi + diff {
                            v = hi;
                        } else {
                            break;
                        }
                        oncebefore = true;
                    }
                    diff = minimum_diff(v, diff);
                    let t1 = solve(&s1m, &a, v);
                    let t2 = solve(&s2m, &c, v);
                    if t1 == -1.0 || t2 == -1.0 {
                        v += diff;
                        continue;
                    }
                    o1 = s1o.at(t1);
                    o2 = s2o.at(t2);
                    if o1 == o2 && o1o != o2o {
                        self.add_pre(m1, m2, t1, t2, pt_at(v, o1), false);
                        any = true;
                    } else if o1o != o2o && (o1o > o2o) != (o1 > o2) {
                        // A cross over: a binary search finds it.
                        let (oldo1, oldo2) = (o1, o2);
                        let oldv = v;
                        let mut vtop = v;
                        let mut vbot = v - diff;
                        if vbot < lo {
                            vbot = lo;
                        }
                        o1o = o1;
                        o2o = o2;
                        while vtop != vbot {
                            let vtest = (vtop + vbot) / 2.0;
                            let t1t = isolve_fixup(&s1m, a.tstart, a.tend, vtest);
                            let t2t = isolve_fixup(&s2m, c.tstart, c.tend, vtest);
                            o1 = s1o.at(t1t);
                            o2 = s2o.at(t2t);
                            if t1t == -1.0 || t2t == -1.0 {
                                break;
                            } else if (o1 - o2 < error && o1 - o2 > -error) || vtop == vtest || vbot == vtest {
                                self.add_pre(m1, m2, t1t, t2t, pt_at(vtest, (o1 + o2) / 2.0), false);
                                any = true;
                                break;
                            } else if (o1o > o2o) != (o1 > o2) {
                                vbot = vtest;
                            } else {
                                vtop = vtest;
                            }
                        }
                        v = oldv;
                        o1 = oldo1;
                        o2 = oldo2;
                    }
                    o1o = o1;
                    o2o = o2;
                    if v == hi {
                        break;
                    }
                    v += diff;
                }
                if any {
                    break;
                }
            }
        }
    }

    /// `SplineContainsPoint`.
    fn contains_point(&self, m: Mid, pt: Bp) -> f64 {
        let b = self.m[m].b;
        let mut which = if b.maxx - b.minx > b.maxy - b.miny { 0 } else { 1 };
        for _ in 0..2 {
            let nw = 1 - which;
            let t = isolve_fixup(&self.spl(m, which), self.m[m].tstart, self.m[m].tend, pt.get(which));
            if t != -1.0 && within16(pt.get(nw), self.ev(m, t, nw)) {
                return t;
            }
            which = nw;
        }
        -1.0
    }

    /// `CoincidentIntersect`.
    fn coincident_intersect(&self, m1: Mid, m2: Mid, pts: &mut [Bp; 9], t1s: &mut [f64; 10], t2s: &mut [f64; 10]) -> bool {
        if m1 == m2 {
            return false;
        }
        let (a, b) = (&self.m[m1], &self.m[m2]);
        if (a.next == Some(m2) || a.prev == Some(m2))
            && (if a.b.minx > b.b.minx { a.b.minx } else { b.b.minx }) == (if a.b.maxx < b.b.maxx { a.b.maxx } else { b.b.maxx })
            && (if a.b.miny > b.b.miny { a.b.miny } else { b.b.miny }) == (if a.b.maxy < b.b.maxy { a.b.maxy } else { b.b.maxy })
        {
            return false;
        }
        let mut cnt = 0;
        pts[cnt] = self.start_point(m1);
        t1s[cnt] = a.tstart;
        t2s[cnt] = self.contains_point(m2, pts[cnt]);
        if t2s[cnt] != -1.0 {
            cnt += 1;
        }
        pts[cnt] = self.end_point(m1);
        t1s[cnt] = a.tend;
        t2s[cnt] = self.contains_point(m2, pts[cnt]);
        if t2s[cnt] != -1.0 {
            cnt += 1;
        }
        if cnt != 2 {
            pts[cnt] = self.start_point(m2);
            t2s[cnt] = b.tstart;
            if cnt == 1 && pts[0].x == pts[1].x && pts[0].y == pts[1].y {
                // Two splines with a common start point: not a match.
            } else {
                t1s[cnt] = self.contains_point(m1, pts[cnt]);
                if t1s[cnt] != -1.0 {
                    cnt += 1;
                }
            }
        }
        if cnt != 2 {
            pts[cnt] = self.end_point(m2);
            t2s[cnt] = b.tend;
            t1s[cnt] = self.contains_point(m1, pts[cnt]);
            if t1s[cnt] != -1.0 {
                cnt += 1;
            }
        }
        if cnt != 2 {
            return false;
        }
        if (within16(t1s[0], a.tstart) && within16(t1s[1], a.tend)) || (within16(t2s[0], b.tstart) && within16(t2s[1], b.tend)) {
            // It covers one of the monotonics entirely.
        } else if real_within(t1s[0], t1s[1], 0.01) {
            return false;
        }
        t1s[2] = -1.0;
        t2s[2] = -1.0;
        if !self.knownlinear(m1) || !self.knownlinear(m2) {
            if t1s[1] < t1s[0] {
                t1s.swap(0, 1);
                t2s.swap(0, 1);
            }
            let diff = (t1s[1] - t1s[0]) / 16.0;
            let (s1x, s1y, s2x, s2y) = (self.spl(m1, 0), self.spl(m1, 1), self.spl(m2, 0), self.spl(m2, 1));
            for i in 1..=16 {
                let t = diff.mul_add(i as f64, t1s[0]);
                if t >= t1s[1] - diff / 4.0 {
                    break;
                }
                let here = Bp::new(s1x.at(t), s1y.at(t));
                let slope = Bp::new((3.0 * s1x.a).mul_add(t, 2.0 * s1x.b).mul_add(t, s1x.c).abs(), (3.0 * s1y.a).mul_add(t, 2.0 * s1y.b).mul_add(t, s1y.c).abs());
                if slope.y > slope.x {
                    let t2 = isolve_fixup(&s2y, t2s[0], t2s[1], here.y);
                    if t2 == -1.0 || !real_within(here.x, s2x.at(t2), 0.1) {
                        return false;
                    }
                } else {
                    let t2 = isolve_fixup(&s2x, t2s[0], t2s[1], here.x);
                    if t2 == -1.0 || !real_within(here.y, s2y.at(t2), 0.1) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// `FindMonoContaining`.
    fn find_mono_containing(&self, base: Mid, t: f64) -> Option<Mid> {
        let s = self.m[base].s;
        for rel in [false, true] {
            let mut m = Some(base);
            while let Some(x) = m.filter(|&x| self.m[x].s == s) {
                let (lo, hi) = if rel { (self.m[x].otstart, self.m[x].otend) } else { (self.m[x].tstart, self.m[x].tend) };
                if t >= lo && t <= hi {
                    return Some(x);
                }
                if self.m[x].next == Some(base) {
                    break;
                }
                m = self.m[x].next;
            }
        }
        for rel in [false, true] {
            let mut m = Some(base);
            while let Some(x) = m.filter(|&x| self.m[x].s == s) {
                let (lo, hi) = if rel { (self.m[x].otstart, self.m[x].otend) } else { (self.m[x].tstart, self.m[x].tend) };
                if t >= lo && t <= hi {
                    return Some(x);
                }
                if self.m[x].prev == Some(base) {
                    break;
                }
                m = self.m[x].prev;
            }
        }
        None
    }

    /// `TurnPreInter2Inter`.
    fn turn_pre_inter2_inter(&mut self, ms: Option<Mid>) -> Option<Iid> {
        let mut ilist: Option<Iid> = None;
        let mut cur = ms;
        while let Some(m) = cur {
            // Newest first; entries change in place while we go.
            let mut k = self.m[m].pending.len();
            while k > 0 {
                k -= 1;
                let mut p = self.m[m].pending[k].clone();
                let mut m1 = self.find_mono_containing(p.m1, p.t1);
                if m1.is_none() {
                    m1 = self.find_mono_containing(p.m1, p.t1 - 1e-06);
                    if let Some(x) = m1 {
                        p.t1 = self.m[x].tend;
                    }
                }
                if m1.is_none() {
                    m1 = self.find_mono_containing(p.m1, p.t1 + 1e-06);
                    if let Some(x) = m1 {
                        p.t1 = self.m[x].tstart;
                    }
                }
                let mut m2 = self.find_mono_containing(p.m2, p.t2);
                if m2.is_none() {
                    m2 = self.find_mono_containing(p.m2, p.t2 - 1e-06);
                    if let Some(x) = m2 {
                        p.t2 = self.m[x].tend;
                    }
                }
                if m2.is_none() {
                    m2 = self.find_mono_containing(p.m2, p.t2 + 1e-06);
                    if let Some(x) = m2 {
                        p.t2 = self.m[x].tstart;
                    }
                }
                let (Some(m1), Some(m2)) = (m1, m2) else { continue };
                ilist = if p.is_close { self.add_close_intersection(ilist, m1, m2, p.t1, p.t2, p.inter) } else { self.add_intersection(ilist, m1, m2, p.t1, p.t2, p.inter) };
            }
            self.m[m].pending.clear();
            cur = self.m[m].linked;
        }
        ilist
    }

    /// `FigureProperMonotonicsAtIntersections`.
    fn figure_proper_monotonics(&mut self, ilist: Option<Iid>) {
        for il in self.ilist(ilist) {
            for l in self.monos_of(il) {
                let (t, isend, s) = (self.ml[l].t, self.ml[l].isend, self.ml[l].s);
                let m = self.ml[l].m;
                if (t == self.m[m].tstart && !isend) || (t == self.m[m].tend && isend) {
                    // Right already.
                } else if t > self.m[m].tstart {
                    while self.ml[l].t > self.m[self.ml[l].m].tend {
                        let mm = self.ml[l].m;
                        let next = self.m[mm].next;
                        let off = next.is_none_or(|n| self.m[n].s != s) || self.m[mm].prev.is_some_and(|p| self.ml[l].t < self.m[p].tstart);
                        if off && self.ml[l].t <= self.m[mm].otend {
                            self.ml[l].t = self.m[mm].tend;
                            break;
                        }
                        let Some(n) = next else { break };
                        self.ml[l].m = n;
                        if self.m[n].s != s {
                            break;
                        }
                    }
                } else {
                    while self.ml[l].t < self.m[self.ml[l].m].tstart {
                        let mm = self.ml[l].m;
                        let prev = self.m[mm].prev;
                        let off = prev.is_none_or(|p| self.m[p].s != s || self.ml[l].t > self.m[p].tend);
                        if off && self.ml[l].t >= self.m[mm].otstart {
                            self.ml[l].t = self.m[mm].tstart;
                            break;
                        }
                        let Some(p) = prev else { break };
                        self.ml[l].m = p;
                        if self.m[p].s != s {
                            break;
                        }
                    }
                }
                let m = self.ml[l].m;
                let t = self.ml[l].t;
                if t <= self.m[m].tstart && isend && self.m[m].prev.is_some_and(|p| t <= self.m[p].tend) {
                    let p = self.m[m].prev.unwrap();
                    self.ml[l].m = p;
                    if self.m[p].s == s {
                        self.ml[l].t = self.m[p].tend;
                    }
                } else if t >= self.m[m].tend && !isend && self.m[m].next.is_some_and(|n| t >= self.m[n].tstart) {
                    let n = self.m[m].next.unwrap();
                    self.ml[l].m = n;
                    if self.m[n].s == s {
                        self.ml[l].t = self.m[n].tstart;
                    }
                }
            }
            // Monotonics starting and ending here go; `prev` is never set
            // in the C, so a removal drops every entry before it too.
            let mut ml = self.il[il].monos;
            while let Some(l) = ml {
                let mut mlnext = self.ml[l].next;
                let m = self.ml[l].m;
                if self.m[m].start == self.m[m].end {
                    let mut p2 = l;
                    let mut ml2 = self.ml[l].next;
                    while let Some(x) = ml2 {
                        if self.ml[x].m == m {
                            break;
                        }
                        p2 = x;
                        ml2 = self.ml[x].next;
                    }
                    if let Some(x) = ml2 {
                        if Some(x) == mlnext {
                            mlnext = self.ml[x].next;
                        }
                        self.ml[p2].next = self.ml[x].next;
                    }
                    self.il[il].monos = mlnext;
                }
                ml = mlnext;
            }
        }
    }

    /// `FindIntersections`.
    fn find_intersections(&mut self, ms: &mut Option<Mid>, ot: Overlap) -> Option<Iid> {
        let mut m1 = *ms;
        while let Some(a) = m1 {
            let mut m2 = self.m[a].linked;
            while let Some(b) = m2 {
                m2 = self.m[b].linked;
                let (ba, bb) = (self.m[a].b, self.m[b].b);
                if bb.minx > ba.maxx || bb.maxx < ba.minx || bb.miny > ba.maxy || bb.maxy < ba.miny {
                    continue;
                }
                let mut pts = [Bp::default(); 9];
                let mut t1s = [-1.0; 10];
                let mut t2s = [-1.0; 10];
                if self.coincident_intersect(a, b, &mut pts, &mut t1s, &mut t2s) {
                    for i in 0..4 {
                        if t1s[i] == -1.0 {
                            break;
                        }
                        if t1s[i] >= self.m[a].tstart && t1s[i] <= self.m[a].tend && t2s[i] >= self.m[b].tstart && t2s[i] <= self.m[b].tend {
                            self.add_pre(a, b, t1s[i], t2s[i], pts[i], true);
                        }
                    }
                } else if self.knownlinear(a) || self.knownlinear(b) {
                    let x = self.sp.splines_intersect(self.m[a].s, self.m[b].s);
                    if x.found > 0 {
                        for i in 0..4 {
                            if x.t1s[i] == -1.0 {
                                break;
                            }
                            if x.t1s[i] >= self.m[a].tstart && x.t1s[i] <= self.m[a].tend && x.t2s[i] >= self.m[b].tstart && x.t2s[i] <= self.m[b].tend {
                                self.add_pre(a, b, x.t1s[i], x.t2s[i], x.pts[i], false);
                            }
                        }
                    }
                } else {
                    self.find_monotonic_intersection(a, b);
                }
            }
            m1 = self.m[a].linked;
        }
        let mut ilist = self.turn_pre_inter2_inter(*ms);
        self.figure_proper_monotonics(ilist);
        self.clean_monotonics(ms);
        // A contour that meets nothing still needs an intersection, or it
        // would vanish.
        if ot != Overlap::FindInter && ot != Overlap::FiSel {
            let mut m1 = *ms;
            while let Some(a) = m1 {
                if self.m[a].start.is_none() && self.m[a].end.is_none() {
                    let il = self.il.len();
                    let inter = self.from_me(a);
                    self.il.push(Il { monos: None, inter, next: ilist });
                    self.add_spline(il, a, 0.0);
                    if let Some(p) = self.m[a].prev {
                        self.add_spline(il, p, 1.0);
                    }
                    ilist = Some(il);
                }
                let mut m2 = a;
                while self.m[m2].linked == self.m[m2].next {
                    match self.m[m2].linked {
                        Some(n) => m2 = n,
                        None => break,
                    }
                }
                m1 = self.m[m2].linked;
            }
        }
        ilist
    }

    /// `FindOrderedEndpoints`: the distinct end coordinates, sorted, with
    /// 1e10 after the last.
    fn ordered_endpoints(&self, ms: Option<Mid>, which: usize) -> Vec<f64> {
        let mut ends: Vec<f64> = self
            .linked(ms)
            .into_iter()
            .flat_map(|m| {
                let mo = &self.m[m];
                let s = match mo.start {
                    Some(i) => self.il[i].inter.get(which),
                    None if mo.tstart == 0.0 => self.from_me(m).get(which),
                    None => self.ev(m, mo.tstart, which),
                };
                let e = match mo.end {
                    Some(i) => self.il[i].inter.get(which),
                    None if mo.tend == 1.0 => self.to_me(m).get(which),
                    None => self.ev(m, mo.tend, which),
                };
                [s, e]
            })
            .collect();
        c_qsort(&mut ends, dcmp);
        ends.dedup_by(|a, b| a == b);
        ends.push(1e10);
        ends
    }

    /// `CheckMonotonicClosed`.
    fn monotonic_closed(&self, m: Mid) -> bool {
        let mut cur = self.m[m].next;
        while let Some(c) = cur {
            if c == m {
                return true;
            }
            cur = self.m[c].next;
        }
        false
    }

    /// `MonotonicFindAt`: the monotonics crossing the line `which == test`,
    /// ordered along it, with two `None`s after them.
    pub(super) fn find_at(&mut self, ms: Option<Mid>, which: usize, test: f64) -> Vec<Option<Mid>> {
        let nw = 1 - which;
        let mut space: Vec<Mid> = Vec::new();
        for m in self.linked(ms) {
            if !self.monotonic_closed(m) {
                continue;
            }
            let mo = &self.m[m];
            let (lo, hi) = if which == 0 { (mo.b.minx, mo.b.maxx) } else { (mo.b.miny, mo.b.maxy) };
            if test < lo || test > hi {
                continue;
            }
            // Lines along the test line add nothing.
            let (f, to) = (self.from_me(m), self.to_me(m));
            if self.knownlinear(m) && f.get(which) == to.get(which) {
                continue;
            }
            let mut t = isolve_fixup(&self.spl(m, which), mo.tstart, mo.tend, test);
            if t == -1.0 {
                let up = mo.up(which);
                t = if (test - lo > hi - test && up) || (test - lo < hi - test && !up) { mo.tstart } else { mo.tend };
            }
            let (tstart, tend) = (mo.tstart, mo.tend);
            self.m[m].t = t;
            if t == tend {
                t -= (tend - tstart) / 100.0;
            } else if t == tstart {
                t += (tend - tstart) / 100.0;
            }
            self.m[m].other = self.ev(m, t, nw);
            space.push(m);
        }
        // At end points, a monotonic continued in the same direction by the
        // next one found on the line counts once.
        let mut i = 0;
        while i < space.len() {
            let m = space[i];
            let mut mm: Option<Mid>;
            let mo = &self.m[m];
            let tom = self.to_me(m).get(which);
            if mo.t == mo.tend {
                mm = mo.next;
                while let Some(x) = mm.filter(|&x| x != m) {
                    if !self.knownlinear(x) || self.from_me(x).get(which) != tom {
                        break;
                    }
                    mm = self.m[x].next;
                }
            } else if mo.t == mo.tstart {
                mm = mo.prev;
                while let Some(x) = mm.filter(|&x| x != m) {
                    if !self.knownlinear(x) || self.from_me(x).get(which) != tom {
                        break;
                    }
                    mm = self.m[x].prev;
                }
            } else {
                break;
            }
            if let Some(x) = mm.filter(|&x| x != m) {
                if self.m[x].up(which) == self.m[m].up(which) {
                    if let Some(j) = space.iter().rposition(|&y| y == x) {
                        space.remove(j);
                        if i > j {
                            i -= 1;
                        }
                    }
                }
            }
            i += 1;
        }
        let mut keyed: Vec<(f64, Mid)> = space.iter().map(|&m| (self.m[m].other, m)).collect();
        c_qsort(&mut keyed, mcmp);
        let mut out: Vec<Option<Mid>> = keyed.into_iter().map(|(_, m)| Some(m)).collect();
        out.push(None);
        out.push(None);
        out
    }

    /// `TryHarderWhenClose`.
    fn try_harder_when_close(&mut self, which: usize, space: &mut [Option<Mid>], ilist: Option<Iid>) -> Option<Iid> {
        let mut ilist = ilist;
        let cnt = space.iter().take_while(|m| m.is_some()).count();
        let other = 1 - which;
        if cnt < 2 {
            return ilist;
        }
        for i in (0..cnt - 1).rev() {
            let (mut m1, mut m2) = (space[i].unwrap(), space[i + 1].unwrap());
            if !within4(self.m[m1].other, self.m[m2].other) {
                continue;
            }
            let (b1, b2) = (self.m[m1].b, self.m[m2].b);
            let (low, high) = if which == 0 {
                (if b1.minx > b2.minx { b1.minx } else { b2.minx }, if b1.maxx < b2.maxx { b1.maxx } else { b2.maxx })
            } else {
                (if b1.miny > b2.miny { b1.miny } else { b2.miny }, if b1.maxy < b2.maxy { b1.maxy } else { b2.maxy })
            };
            if low == high || real_near(low, high) {
                continue;
            }
            let incr = (high - low) / 32.0;
            let (mut neg_cnt, mut pos_cnt, mut pc, mut nc) = (0, 0, 0, 0);
            let mut test = low + incr;
            for _ in 0..=32 {
                if test > high {
                    test = high;
                }
                let t1 = isolve_fixup(&self.spl(m1, which), self.m[m1].tstart, self.m[m1].tend, test);
                let t2 = isolve_fixup(&self.spl(m2, which), self.m[m2].tstart, self.m[m2].tend, test);
                if t1 != -1.0 && t2 != -1.0 {
                    let c1 = self.ev(m1, t1, other);
                    let c2 = self.ev(m2, t2, other);
                    if !within16(c1, c2) {
                        (pos_cnt, neg_cnt) = if c1 > c2 { (1, 0) } else { (0, 1) };
                        break;
                    } else if !within4(c1, c2) {
                        if c1 > c2 {
                            pos_cnt += 1;
                        } else {
                            neg_cnt += 1;
                        }
                    } else if c1 > c2 {
                        pc += 1;
                    } else if c1 != c2 {
                        nc += 1;
                    }
                }
                test += incr;
            }
            if pos_cnt > neg_cnt {
                space[i + 1] = Some(m1);
                space[i] = Some(m2);
            } else if pos_cnt == 0 && neg_cnt == 0 {
                // Never far apart here: intersections at the ends of the
                // range keep them apart.
                if ilist.is_some() {
                    let rh = high;
                    let (b1, b2) = (self.m[m1].b, self.m[m2].b);
                    if (which == 0 && (b1.minx != b2.minx || b1.maxx != b2.maxx)) || (which == 1 && (b1.miny != b2.miny || b1.maxy != b2.maxy)) {
                        ilist = self.split_monotonics_at(m1, m2, which, low, ilist);
                        let past = |o: &Self, m: Mid| {
                            let n = o.m[m].next;
                            n.is_some_and(|n| if which == 0 { rh > o.m[m].b.maxx && rh <= o.m[n].b.maxx } else { rh > o.m[m].b.maxy && rh <= o.m[n].b.maxy })
                        };
                        if past(self, m1) {
                            m1 = self.m[m1].next.unwrap();
                        }
                        if past(self, m2) {
                            m2 = self.m[m2].next.unwrap();
                        }
                        ilist = self.split_monotonics_at(m1, m2, which, high, ilist);
                    }
                    if self.m[m1].up(which) != self.m[m2].up(which) && !self.m[m1].mutual_collapse && !self.m[m2].mutual_collapse {
                        // Close and opposite: they cancel out.
                        self.m[m1].mutual_collapse = true;
                        self.m[m1].isunneeded = true;
                        self.m[m2].mutual_collapse = true;
                        self.m[m2].isunneeded = true;
                    }
                }
                if pc > nc {
                    space[i + 1] = Some(m1);
                    space[i] = Some(m2);
                }
            }
        }
        ilist
    }

    /// `MonosMarkConnected`.
    fn mark_connected(&mut self, startm: Mid, needed: bool) {
        let mut m = startm;
        loop {
            if !(self.m[m].isneeded || self.m[m].isunneeded) {
                self.m[m].isneeded = needed;
                self.m[m].isunneeded = !needed;
            }
            if self.m[m].end.is_some() {
                break;
            }
            let Some(n) = self.m[m].next else { break };
            m = n;
            if m == startm {
                break;
            }
        }
        let mut m = startm;
        loop {
            if self.m[m].start.is_some() {
                break;
            }
            let Some(p) = self.m[m].prev else { break };
            m = p;
            if m == startm {
                break;
            }
            if !(self.m[m].isneeded || self.m[m].isunneeded) {
                self.m[m].isneeded = needed;
                self.m[m].isunneeded = !needed;
            }
        }
    }

    /// `FigureNeeds`.
    fn figure_needs(&mut self, ms: Option<Mid>, which: usize, test: f64, ot: Overlap, close_level: f64) {
        let mut space = self.find_at(ms, which, test);
        self.try_harder_when_close(which, &mut space, None);
        let (mut winding, mut ew) = (0, 0);
        let step = |o: &Self, m: Mid| if o.m[m].up(which) { 1 } else { -1 };
        let mut i = 0;
        while let Some(m0) = space[i] {
            let mut m = m0;
            let mut nwinding = winding;
            let mut ew_new = ew;
            if self.m[m].mutual_collapse {
                i += 1;
                continue;
            }
            let mut n = 0;
            let nm = loop {
                n += 1;
                let nm = space[i + n];
                if nm.is_none_or(|x| !self.m[x].mutual_collapse) {
                    break nm;
                }
            };
            if self.m[m].exclude {
                ew_new += step(self, m);
            } else {
                nwinding += step(self, m);
            }
            let (mut niwinding, mut niew) = (winding, ew);
            let (mut nnwinding, mut nnew) = (nwinding, ew_new);
            if let Some(x) = nm {
                if self.m[x].exclude {
                    nnew += step(self, x);
                    niew += step(self, x);
                } else {
                    nnwinding += step(self, x);
                    niwinding += step(self, x);
                }
            }
            let (mut inwinding, mut inew) = (niwinding, niew);
            if self.m[m].exclude {
                inew += step(self, m);
            } else {
                inwinding += step(self, m);
            }
            let mut needed = is_needed(ot, winding, nwinding, ew, ew_new);
            let nneeded = is_needed(ot, nwinding, nnwinding, ew_new, nnew);
            let nineeded = is_needed(ot, winding, niwinding, ew, niew);
            let inneeded = is_needed(ot, niwinding, inwinding, niew, inew);
            let mut close = nm.is_some_and(|x| self.m[x].other - self.m[m].other < close_level && self.m[x].other - self.m[m].other > -close_level);
            if i > 0 {
                let d = self.m[m].other - self.m[space[i - 1].unwrap()].other;
                if d < close_level && d > -close_level {
                    close = true;
                }
            }
            // Close monotonics get no say on the first pass: rounding
            // errors confuse their order.
            if !close {
                if let Some(x) = nm.filter(|&x| self.m[x].other - self.m[m].other < 0.01) {
                    let (mo, xo) = (&self.m[m], &self.m[x]);
                    if ((mo.isneeded || mo.isunneeded) && mo.isneeded != needed && (xo.isneeded == nineeded || (!xo.isneeded && !xo.isunneeded))) || ((xo.isneeded || xo.isunneeded) && xo.isneeded != nneeded && (mo.isneeded == inneeded || (!mo.isneeded && !mo.isunneeded))) {
                        space[i] = Some(x);
                        space[i + 1] = Some(m);
                        needed = nineeded;
                        m = x;
                    }
                }
                if !self.m[m].isneeded && !self.m[m].isunneeded {
                    self.mark_connected(m, needed);
                }
            }
            winding = nwinding;
            ew = ew_new;
            i += 1;
        }
    }

    /// `FindNeeded`.
    fn find_needed(&mut self, ms: Option<Mid>, ot: Overlap, ilist: Option<Iid>) -> Option<Iid> {
        let mut ilist = ilist;
        if ms.is_none() {
            return ilist;
        }
        let major = |b: DBounds| if b.maxx - b.minx > b.maxy - b.miny { (b.maxx, b.minx, 0) } else { (b.maxy, b.miny, 1) };
        // Coincident segments, once more.
        let mut m = ms;
        while let Some(x) = m {
            let (top, bottom, which) = major(self.m[x].b);
            let test = (top + bottom) / 2.0;
            let mut space = self.find_at(ms, which, test);
            ilist = self.try_harder_when_close(which, &mut space, ilist);
            m = self.m[x].linked;
        }
        let ends = [self.ordered_endpoints(ms, 0), self.ordered_endpoints(ms, 1)];
        // The C sorts the gaps shortest first and stops at the first one
        // shorter than the shortest monotonic.
        let mut gaps: Vec<Gap> = Vec::new();
        for (j, e) in ends.iter().enumerate() {
            let mut i = 0;
            while e[i + 1] != 1e10 {
                gaps.push(Gap { which: j as c_int, len: e[i + 1] - e[i], test: (e[i + 1] + e[i]) / 2.0 });
                i += 1;
            }
        }
        c_qsort(&mut gaps, gcmp);
        let mut min_gap = 1e10;
        for x in self.linked(ms) {
            let b = self.m[x].b;
            let len = if b.maxx - b.minx > b.maxy - b.miny { b.maxx - b.minx } else { b.maxy - b.miny };
            if min_gap > len {
                min_gap = len;
            }
        }
        if min_gap < 0.5 {
            min_gap = 0.5;
        }
        for g in gaps.iter().take_while(|g| g.len >= min_gap) {
            self.figure_needs(ms, g.which as usize, g.test, ot, 1.0);
        }
        for level in [0.1, 0.01, 0.0] {
            for x in self.linked(ms) {
                if self.m[x].isneeded || self.m[x].isunneeded {
                    continue;
                }
                let (top, bottom, which) = major(self.m[x].b);
                // Test in the middle of the biggest gap between end points
                // along this monotonic.
                let (mut last, mut gap_len, mut test) = (bottom, 0.0, -1.0);
                let e = &ends[which];
                let mut i = 0;
                while e[i] < top {
                    if e[i] > bottom {
                        if e[i] - last > gap_len {
                            gap_len = e[i] - last;
                            test = last + gap_len / 2.0;
                        }
                        last = e[i];
                    }
                    i += 1;
                }
                if top - last > gap_len {
                    gap_len = top - last;
                    test = last + gap_len / 2.0;
                }
                if test != last && test != top {
                    self.figure_needs(ms, which, test, ot, level);
                }
            }
        }
        ilist
    }

    /// `FindUnitVectors`.
    fn find_unit_vectors(&mut self, ilist: Option<Iid>) {
        for il in self.ilist(ilist) {
            for l in self.monos_of(il) {
                let m = self.ml[l].m;
                if !self.m[m].isneeded {
                    continue;
                }
                let t1 = self.ml[l].t;
                let t2 = if self.ml[l].isend { t1 - (t1 - self.m[m].tstart) / 20.0 } else { t1 + (self.m[m].tend - t1) / 20.0 };
                let d = |sp: Spline1| sp.a.mul_add(t1, sp.b).mul_add(t1, sp.c).mul_add(t1, -(sp.a.mul_add(t2, sp.b).mul_add(t2, sp.c) * t2));
                let mut u = Bp::new(d(self.spl(m, 0)), d(self.spl(m, 1)));
                let len = u.x.mul_add(u.x, u.y * u.y);
                if len != 0.0 {
                    let len = len.sqrt();
                    u.x /= len;
                    u.y /= len;
                }
                self.ml[l].unit = u;
            }
        }
    }

    /// `TestForBadDirections`: two lines tracing the same path both ways
    /// cancel out.
    fn test_for_bad_directions(&mut self, ilist: Option<Iid>) {
        for il in self.ilist(ilist) {
            let list = self.monos_of(il);
            for (k, &l) in list.iter().enumerate() {
                let m = self.ml[l].m;
                if !(self.m[m].isneeded && self.knownlinear(m) && self.m[m].start.is_some() && self.m[m].end.is_some()) {
                    continue;
                }
                for &l2 in &list[k + 1..] {
                    let m2 = self.ml[l2].m;
                    if self.m[m2].isneeded && self.knownlinear(m2) && self.m[m2].start == self.m[m].end && self.m[m2].end == self.m[m].start {
                        self.m[m2].isneeded = false;
                        self.m[m].isneeded = false;
                        self.m[m2].isunneeded = true;
                        self.m[m].isunneeded = true;
                        break;
                    }
                }
            }
        }
    }

    /// `MonoFigure`: the stretch of `s` between the two t values as a new
    /// spline between `first` and `end`.
    fn mono_figure(&mut self, s: Sid, firstt: f64, endt: f64, first: Pid, end: Pid) {
        let f = endt - firstt;
        let [sx, sy] = self.sp.s[s].s;
        if self.sp.s[s].order2 {
            for (k, sp) in [(0, sx), (1, sy)] {
                let c = (2.0 * sp.b).mul_add(firstt, sp.c) * f;
                let me = self.sp.p[first].me.get(k);
                let mut v = me + c / 2.0;
                if c > -0.003 && c < 0.003 {
                    v = me;
                }
                self.sp.p[end].prevcp.set(k, v);
                self.sp.p[first].nextcp.set(k, v);
            }
            self.sp.make(first, end, true);
        } else {
            for (k, sp) in [(0, sx), (1, sy)] {
                let b = (3.0 * sp.a).mul_add(firstt, sp.b) * f * f;
                let c = (3.0 * sp.a * firstt).mul_add(firstt, (2.0 * sp.b).mul_add(firstt, sp.c)) * f;
                let me = self.sp.p[first].me.get(k);
                let nx = me + c / 3.0;
                let pv = nx + (b + c) / 3.0;
                self.sp.p[first].nextcp.set(k, if c > -0.01 && c < 0.01 { me } else { nx });
                let eme = self.sp.p[end].me.get(k);
                self.sp.p[end].prevcp.set(k, if (b + c) > -0.01 && (b + c) < 0.01 { eme } else { pv });
            }
            self.sp.make3(first, end);
        }
        let n = self.sp.p[first].next.unwrap();
        if self.sp.is_linear(n) {
            self.sp.p[first].nextcp = self.sp.p[first].me;
            self.sp.p[end].prevcp = self.sp.p[end].me;
            self.sp.refigure(n);
        }
    }

    /// `MonoFollow`: where the monotonic leads from `curil`.
    fn mono_follow(&self, curil: Iid, m: Mid) -> Option<Iid> {
        let mstart = m;
        let mut m = m;
        if self.m[m].start == Some(curil) {
            while self.m[m].end.is_none() {
                m = self.m[m].next?;
                if m == mstart {
                    break;
                }
            }
            self.m[m].end
        } else {
            while self.m[m].start.is_none() {
                m = self.m[m].prev?;
                if m == mstart {
                    break;
                }
            }
            self.m[m].start
        }
    }

    /// `MonoGoesSomewhereUseful`.
    fn goes_somewhere_useful(&self, curil: Iid, m: Mid) -> bool {
        self.mono_follow(curil, m).is_some_and(|n| self.monos_of(n).into_iter().filter(|&l| self.m[self.ml[l].m].isneeded).count() >= 2)
    }

    fn create_point(&mut self, at: Bp) -> Pid {
        self.sp.p.push(Sp::create(at));
        self.sp.p.len() - 1
    }

    /// `MonoFollowForward`.
    fn follow_forward(&mut self, curil: &mut Iid, ml: Lid, last: Pid, finalm: &mut Option<Mid>) -> Option<Pid> {
        let mut m = self.ml[ml].m;
        let mut last = last;
        loop {
            let mstart = m;
            let s = self.m[mstart].s;
            loop {
                self.m[m].isneeded = false;
                if self.m[m].end.is_some() {
                    break;
                }
                m = self.m[m].next?;
                if self.m[m].s != s {
                    break;
                }
            }
            let mid = if self.m[m].s == s {
                let e = self.m[m].end?;
                self.create_point(self.il[e].inter)
            } else {
                m = self.m[m].prev?;
                let to = self.to_me(m);
                self.create_point(to)
            };
            let sid = self.m[m].s;
            if self.m[mstart].tstart == 0.0 && self.m[m].tend == 1.0 {
                // The whole spline, without rounding errors.
                self.sp.p[last].nextcp = self.sp.p[self.sp.s[sid].from].nextcp;
                self.sp.p[mid].prevcp = self.sp.p[self.sp.s[sid].to].prevcp;
                let o2 = self.sp.s[sid].order2;
                self.sp.make(last, mid, o2);
            } else {
                self.mono_figure(sid, self.m[mstart].tstart, self.m[m].tend, last, mid);
            }
            last = mid;
            if let Some(e) = self.m[m].end {
                *curil = e;
                *finalm = Some(m);
                return Some(last);
            }
            m = self.m[m].next?;
        }
    }

    /// `MonoFollowBackward`.
    fn follow_backward(&mut self, curil: &mut Iid, ml: Lid, last: Pid, finalm: &mut Option<Mid>) -> Option<Pid> {
        let mut m = self.ml[ml].m;
        let mut last = last;
        loop {
            let mstart = m;
            let s = self.m[mstart].s;
            loop {
                self.m[m].isneeded = false;
                if self.m[m].start.is_some() {
                    break;
                }
                m = self.m[m].prev?;
                if self.m[m].s != s {
                    break;
                }
            }
            let mid = if self.m[m].s == s {
                let st = self.m[m].start?;
                self.create_point(self.il[st].inter)
            } else {
                m = self.m[m].next?;
                let f = self.from_me(m);
                self.create_point(f)
            };
            if self.knownlinear(m) {
                self.sp.p[mid].pointtype = Pt::Corner;
            }
            let sid = self.m[m].s;
            if self.m[mstart].tend == 1.0 && self.m[m].tstart == 0.0 {
                self.sp.p[last].nextcp = self.sp.p[self.sp.s[sid].to].prevcp;
                self.sp.p[mid].prevcp = self.sp.p[self.sp.s[sid].from].nextcp;
                let o2 = self.sp.s[sid].order2;
                self.sp.make(last, mid, o2);
            } else {
                self.mono_figure(sid, self.m[mstart].tend, self.m[m].tstart, last, mid);
            }
            last = mid;
            if let Some(st) = self.m[m].start {
                *curil = st;
                *finalm = Some(m);
                return Some(last);
            }
            m = self.m[m].prev?;
        }
    }

    /// `JoinAContour`.
    fn join_a_contour(&mut self, startil: Iid, ml: Lid) -> Ss {
        let first = self.create_point(self.il[startil].inter);
        let mut ss = Ss { first, last: first };
        let mut last = first;
        let mut curil = startil;
        let mut ml = ml;
        let mut allexclude = self.m[self.ml[ml].m].exclude;
        loop {
            let m = self.ml[ml].m;
            if allexclude && !self.m[m].exclude {
                allexclude = false;
            }
            let mut finalm = None;
            let next = if self.m[m].start == Some(curil) {
                self.follow_forward(&mut curil, ml, last, &mut finalm)
            } else if self.m[m].end == Some(curil) {
                self.follow_backward(&mut curil, ml, last, &mut finalm)
            } else {
                self.m[m].isneeded = false;
                ss.last = last;
                break;
            };
            let Some(next) = next else {
                ss.last = last;
                break;
            };
            last = next;
            if curil == startil {
                // Closed: the first point replaces the last.
                let lp = self.sp.p[last].prev.unwrap();
                self.sp.p[first].prev = Some(lp);
                self.sp.p[first].prevcp = self.sp.p[last].prevcp;
                self.sp.p[first].noprevcp = self.sp.p[last].noprevcp;
                self.sp.s[lp].to = first;
                ss.last = first;
                break;
            }
            let lastml = finalm.and_then(|fm| self.monos_of(curil).into_iter().find(|&l| self.ml[l].m == fm));
            let mut pick = match lastml {
                None => {
                    let list = self.monos_of(curil);
                    list.iter().copied().find(|&l| self.m[self.ml[l].m].isneeded && self.m[self.ml[l].m].end != Some(curil)).or_else(|| list.iter().copied().find(|&l| self.m[self.ml[l].m].isneeded))
                }
                Some(lm) => {
                    let u = self.ml[lm].unit;
                    let mut best = None;
                    for k in 0..2 {
                        let mut bestdot = -2.0;
                        best = None;
                        for l in self.monos_of(curil) {
                            let mo = &self.m[self.ml[l].m];
                            if mo.isneeded && (mo.start == Some(curil) || k == 1) {
                                let dot = u.x.mul_add(self.ml[l].unit.x, u.y * self.ml[l].unit.y);
                                if dot > bestdot {
                                    best = Some(l);
                                    bestdot = dot;
                                }
                            }
                        }
                        if best.is_some() {
                            break;
                        }
                    }
                    best
                }
            };
            if pick.is_none() {
                let list = self.monos_of(curil);
                let closes = |o: &Self, l: Lid, at_start: bool| {
                    let mo = &o.m[o.ml[l].m];
                    mo.isunneeded && (if at_start { mo.start } else { mo.end }) == Some(curil) && o.mono_follow(curil, o.ml[l].m) == Some(startil)
                };
                pick = list.iter().copied().find(|&l| closes(self, l, true)).or_else(|| list.iter().copied().find(|&l| closes(self, l, false)));
                if let Some(l) = pick {
                    let m = self.ml[l].m;
                    self.m[m].isneeded = true;
                }
            }
            match pick {
                Some(l) => ml = l,
                None => {
                    ss.last = last;
                    break;
                }
            }
        }
        self.sp.categorize_set(ss);
        if allexclude && self.sp.is_clockwise(ss) == 1 {
            self.sp.reverse_set(&mut ss);
        }
        ss
    }

    /// `FindMatchingContour`: an earlier open contour this open one joins.
    fn find_matching_contour(&mut self, list: &[Ss], cur: &mut Ss) -> Option<usize> {
        let me = |o: &Self, p: Pid| o.sp.p[p].me;
        let open = |o: &Self, t: &Ss| o.sp.p[t.first].prev.is_none();
        let eq = |a: Bp, b: Bp| a.x == b.x && a.y == b.y;
        if let Some(i) = list.iter().position(|t| open(self, t) && eq(me(self, t.first), me(self, cur.last)) && eq(me(self, t.last), me(self, cur.first))) {
            return Some(i);
        }
        if let Some(i) = list.iter().position(|t| open(self, t) && eq(me(self, t.last), me(self, cur.last)) && eq(me(self, t.first), me(self, cur.first))) {
            self.sp.reverse_set(cur);
            return Some(i);
        }
        if let Some(i) = list.iter().position(|t| open(self, t) && (eq(me(self, t.first), me(self, cur.last)) || eq(me(self, t.last), me(self, cur.first)))) {
            return Some(i);
        }
        if let Some(i) = list.iter().position(|t| open(self, t) && (eq(me(self, t.last), me(self, cur.last)) || eq(me(self, t.first), me(self, cur.first)))) {
            self.sp.reverse_set(cur);
            return Some(i);
        }
        None
    }

    /// `JoinAllNeeded`.
    fn join_all_needed(&mut self, ilist: Option<Iid>) -> Vec<Ss> {
        let mut out: Vec<Ss> = Vec::new();
        for il in self.ilist(ilist) {
            loop {
                let list = self.monos_of(il);
                let mut reverse = false;
                let mut ml = list.iter().copied().find(|&l| {
                    let mo = &self.m[self.ml[l].m];
                    mo.isneeded && mo.end != Some(il)
                });
                if ml.is_none() {
                    ml = list.iter().copied().find(|&l| self.m[self.ml[l].m].isneeded);
                    reverse = ml.is_some();
                }
                let Some(ml) = ml else { break };
                let mut cur = self.join_a_contour(il, ml);
                if reverse {
                    self.sp.reverse_set(&mut cur);
                }
                if !out.is_empty() && self.sp.p[cur.first].prev.is_none() {
                    // Open contours are errors; one may finish an earlier one.
                    if let Some(ti) = self.find_matching_contour(&out, &mut cur) {
                        let mut test = out[ti];
                        let eq = |a: Bp, b: Bp| a.x == b.x && a.y == b.y;
                        let (tf, tl, cf, cl) = (self.sp.p[test.first].me, self.sp.p[test.last].me, self.sp.p[cur.first].me, self.sp.p[cur.last].me);
                        if eq(tf, cl) {
                            if let Some(lp) = self.sp.p[cur.last].prev {
                                self.sp.p[test.first].prev = Some(lp);
                                self.sp.s[lp].to = test.first;
                            }
                            if eq(tl, cf) {
                                if let Some(fn_) = self.sp.p[cur.first].next {
                                    self.sp.p[test.last].next = Some(fn_);
                                    self.sp.s[fn_].from = test.last;
                                }
                                test.last = test.first;
                            } else {
                                test.first = cur.first;
                            }
                        } else if eq(tl, cf) {
                            if let Some(fn_) = self.sp.p[cur.first].next {
                                self.sp.p[test.last].next = Some(fn_);
                                self.sp.s[fn_].from = test.last;
                            }
                            test.last = test.first;
                        }
                        out[ti] = test;
                        continue;
                    }
                }
                out.push(cur);
            }
        }
        out
    }

    /// `MonoSplit`: the spline cut at its monotonics' intersections.
    fn mono_split(&mut self, m: Mid) {
        let s = self.m[m].s;
        let last0 = self.sp.s[s].from;
        let fin = self.sp.s[s].to;
        let mut last = last0;
        let mut lastt = 0.0;
        self.sp.p[last].next = None;
        self.sp.p[fin].prev = None;
        let mut cur = Some(m);
        while let Some(x) = cur.filter(|&x| self.m[x].s == s && self.m[x].tend < 1.0) {
            if let Some(e) = self.m[x].end {
                let mid = self.create_point(self.il[e].inter);
                if self.sp.s[s].knownlinear {
                    self.sp.p[mid].pointtype = Pt::Corner;
                }
                self.mono_figure(s, lastt, self.m[x].tend, last, mid);
                lastt = self.m[x].tend;
                last = mid;
            }
            cur = self.m[x].linked;
        }
        self.mono_figure(s, lastt, 1.0, last, fin);
    }

    /// `FixupIntersectedSplines`.
    fn fixup_intersected_splines(&mut self, ms: Option<Mid>) {
        let mut ms = ms;
        while let Some(h) = ms {
            let s = self.m[h].s;
            let mut needs_split = false;
            let mut m = Some(h);
            while let Some(x) = m.filter(|&x| self.m[x].s == s) {
                if (self.m[x].tstart != 0.0 && self.m[x].start.is_some()) || (self.m[x].tend != 1.0 && self.m[x].end.is_some()) {
                    needs_split = true;
                }
                m = self.m[x].linked;
            }
            if needs_split {
                self.mono_split(h);
            }
            ms = m;
        }
    }
}

/// `IsNeeded`.
fn is_needed(ot: Overlap, winding: i32, nwinding: i32, ew: i32, ew_new: i32) -> bool {
    match ot {
        Overlap::Remove | Overlap::RmSelected => winding == 0 || nwinding == 0,
        Overlap::Intersect | Overlap::InterSel => !((winding > -2 && winding < 2 && nwinding > -2 && nwinding < 2) || ((winding <= -2 || winding >= 2) && (nwinding <= -2 || nwinding >= 2))),
        Overlap::Exclude => !(((winding == 0 || nwinding == 0) && ew == 0 && ew_new == 0) || (winding != 0 && ((ew != 0 && ew_new == 0) || (ew == 0 && ew_new != 0)))),
        _ => false,
    }
}

impl Splines {
    /// `SSRemoveTiny`: splines whose ends almost meet go, or their ends
    /// meet; controls hard by their points move onto them.
    fn remove_tiny(&mut self) {
        let b = self.quick_bounds_from(0);
        let mut error = b.maxy - b.miny;
        for test in [b.maxx - b.minx, b.maxy.abs(), b.maxx.abs()] {
            if test > error {
                error = test;
            }
        }
        error /= 30000.0;
        for si in 0..self.sets.len() {
            let Some(mut base) = self.sets[si] else { continue };
            let mut sp = Some(base.first);
            let mut gone = false;
            while let Some(p) = sp {
                let Some(ns) = self.p[p].next else { break };
                let mut nsp = Some(self.s[ns].to);
                let n = self.s[ns].to;
                if bp_close(self.p[p].me, self.p[n].me, error) {
                    if bp_close(self.p[p].me, self.p[p].nextcp, 2.0 * error) && bp_close(self.p[n].me, self.p[n].prevcp, 2.0 * error) {
                        if n == p {
                            // The contour's only spline: the contour goes.
                            self.sets[si] = None;
                            gone = true;
                            sp = None;
                            break;
                        }
                        self.p[p].nextcp = if self.p[n].nonextcp { self.p[p].me } else { self.p[n].nextcp };
                        self.p[p].next = self.p[n].next;
                        if let Some(nn) = self.p[n].next {
                            self.s[nn].from = p;
                            self.refigure(nn);
                        }
                        if n == base.last {
                            base.last = p;
                        }
                        if n == base.first {
                            base.first = p;
                        }
                        self.sets[si] = Some(base);
                        match self.p[p].next {
                            None => break,
                            Some(nn) => nsp = Some(self.s[nn].to),
                        }
                    } else {
                        // It goes places: keep it, with its ends together.
                        let newpt = Bp::new((self.p[p].me.x + self.p[n].me.x) / 2.0, (self.p[p].me.y + self.p[n].me.y) / 2.0);
                        for q in [p, n] {
                            let d = newpt.sub(self.p[q].me);
                            let pt = &mut self.p[q];
                            pt.me = newpt;
                            pt.nextcp = pt.nextcp.add(d);
                            pt.prevcp = pt.prevcp.add(d);
                        }
                        if self.s[ns].order2 {
                            let m = Bp::new((self.p[p].nextcp.x + self.p[n].prevcp.x) / 2.0, (self.p[p].nextcp.y + self.p[n].prevcp.y) / 2.0);
                            self.p[p].nextcp = m;
                            self.p[n].prevcp = m;
                        }
                        self.refigure(ns);
                        if let Some(ps) = self.p[p].prev {
                            if self.s[ps].order2 {
                                let pf = self.s[ps].from;
                                let m = Bp::new((self.p[pf].nextcp.x + self.p[p].prevcp.x) / 2.0, (self.p[pf].nextcp.y + self.p[p].prevcp.y) / 2.0);
                                self.p[pf].nextcp = m;
                                self.p[p].prevcp = m;
                            }
                            self.refigure(ps);
                        }
                        if let Some(nn) = self.p[n].next {
                            if self.s[nn].order2 {
                                let nt = self.s[nn].to;
                                let m = Bp::new((self.p[n].nextcp.x + self.p[nt].prevcp.x) / 2.0, (self.p[n].nextcp.y + self.p[nt].prevcp.y) / 2.0);
                                self.p[n].nextcp = m;
                                self.p[nt].prevcp = m;
                            }
                            self.refigure(nn);
                        }
                    }
                }
                sp = nsp;
                if sp == Some(base.first) {
                    break;
                }
            }
            if gone {
                continue;
            }
            let Some(p) = sp else { continue };
            let pt = &self.p[p];
            if let Some(ps) = pt.prev.filter(|_| !pt.noprevcp) {
                let mut refigure = false;
                let o2 = self.s[ps].order2;
                let pf = self.s[ps].from;
                if self.p[p].me.x - self.p[p].prevcp.x > -error && self.p[p].me.x - self.p[p].prevcp.x < error {
                    self.p[p].prevcp.x = self.p[p].me.x;
                    if o2 {
                        self.p[pf].nextcp.x = self.p[p].me.x;
                    }
                    refigure = true;
                }
                if self.p[p].me.y - self.p[p].prevcp.y > -error && self.p[p].me.y - self.p[p].prevcp.y < error {
                    self.p[p].prevcp.y = self.p[p].me.y;
                    if o2 {
                        self.p[pf].nextcp.y = self.p[p].me.y;
                    }
                    refigure = true;
                }
                if self.p[p].me == self.p[p].prevcp && o2 {
                    self.p[pf].nextcp = self.p[pf].me;
                }
                if refigure {
                    self.refigure(ps);
                }
            }
            let pt = &self.p[p];
            if let Some(ns) = pt.next.filter(|_| !pt.nonextcp) {
                let mut refigure = false;
                let o2 = self.s[ns].order2;
                let nt = self.s[ns].to;
                if self.p[p].me.x - self.p[p].nextcp.x > -error && self.p[p].me.x - self.p[p].nextcp.x < error {
                    self.p[p].nextcp.x = self.p[p].me.x;
                    if o2 {
                        self.p[nt].prevcp.x = self.p[p].me.x;
                    }
                    refigure = true;
                }
                if self.p[p].me.y - self.p[p].nextcp.y > -error && self.p[p].me.y - self.p[p].nextcp.y < error {
                    self.p[p].nextcp.y = self.p[p].me.y;
                    if o2 {
                        self.p[nt].prevcp.y = self.p[p].me.y;
                    }
                    refigure = true;
                }
                if self.p[p].me == self.p[p].nextcp && o2 {
                    self.p[nt].prevcp = self.p[nt].me;
                }
                if refigure {
                    self.refigure(ns);
                }
            }
        }
    }

    /// `SplineSetRemoveOverlap` on every set.
    pub(super) fn remove_overlap(&mut self, ot: Overlap) {
        self.remove_tiny();
        for si in 0..self.sets.len() {
            if self.sets[si].is_some() {
                self.remove_stupid_cps(si);
            }
        }
        self.remove_annoying_extrema(0.3);
        let mut ov = Ov { sp: self, m: Vec::new(), ml: Vec::new(), il: Vec::new() };
        let mut ms = ov.sss_to_mcontours(ot);
        let ilist = ov.find_intersections(&mut ms, ot);
        if ot == Overlap::FindInter || ot == Overlap::FiSel {
            ov.fixup_intersected_splines(ms);
            return;
        }
        let ilist = ov.find_needed(ms, ot, ilist);
        ov.find_unit_vectors(ilist);
        if ot == Overlap::Remove || ot == Overlap::RmSelected {
            ov.test_for_bad_directions(ilist);
        }
        let joined = ov.join_all_needed(ilist);
        // MergeOpenAndFreeClosed: open contours (and unselected ones) stay,
        // each put before what came so far.
        let selection = matches!(ot, Overlap::RmSelected | Overlap::InterSel | Overlap::FiSel);
        let mut out: Vec<Ss> = joined;
        let base: Vec<Ss> = ov.sp.sets.iter().flatten().copied().collect();
        for ss in base {
            let sel = ov.sp.set_is_selected(ss);
            if ov.sp.p[ss.first].prev.is_none() || (selection && !sel) {
                out.insert(0, ss);
            }
        }
        self.sets = out.into_iter().map(Some).collect();
    }
}

// ------------------------------------------------------------ the API

/// SplineSetRemoveOverlap on a glyph's foreground. Remove Overlap and
/// Intersect look at every contour; Exclude cuts the contours with a
/// selected point (see [`exclude`]) out of the rest.
pub fn overlap(g: &mut Glyph, ot: Overlap, order2: bool) {
    run(g, order2, |sp| sp.remove_overlap(ot));
}

/// What SSsToMContours leaves in a glyph it reads (GlyphDataInit, when
/// FontForge guesses an old file's hint zones): each closed contour loses
/// its zero-length splines (SSRmNullSplines).
pub fn remove_null_splines(g: &mut Glyph, order2: bool) {
    if g.contours.is_empty() {
        return;
    }
    let mut sp = glyph_splines(g, order2);
    // The points each contour reaches, to see whether anything went.
    let reach = |sp: &Splines| -> usize {
        sp.sets
            .iter()
            .flatten()
            .map(|ss| {
                let mut n = 1;
                let mut p = ss.first;
                while let Some(s) = sp.p[p].next {
                    p = sp.s[s].to;
                    if p == ss.first || n > sp.p.len() {
                        break;
                    }
                    n += 1;
                }
                n
            })
            .sum()
    };
    let before = reach(&sp);
    let mut ov = Ov { sp: &mut sp, m: Vec::new(), ml: Vec::new(), il: Vec::new() };
    for si in 0..ov.sp.sets.len() {
        let Some(ss) = ov.sp.sets[si] else { continue };
        let f = ss.first;
        let Some(prev) = ov.sp.p[f].prev else { continue };
        if ov.sp.s[prev].from == f && ov.sp.p[f].noprevcp && ov.sp.p[f].nonextcp {
            continue;
        }
        ov.rm_null_splines(si);
    }
    if reach(&sp) != before {
        set_glyph(g, &sp);
    }
}

/// `glyph.exclude(layer)` / `layer.exclude(other)`: `other` is appended
/// with the first point of each of its contours selected, then
/// [`Overlap::Exclude`] runs.
pub fn exclude(g: &mut Glyph, other: &[Contour], order2: bool) {
    if g.contours.is_empty() {
        return;
    }
    let mut sp = glyph_splines(g, order2);
    other.iter().for_each(|c| {
        let before = sp.sets.len();
        sp.add_contour(c, &[], false, None, &[], None, &[]);
        if let Some(ss) = sp.sets.get(before).copied().flatten() {
            sp.p[ss.first].selected = true;
        }
    });
    sp.remove_overlap(Overlap::Exclude);
    set_glyph(g, &sp);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Contour {
        Contour { points: [(x0, y0), (x0, y1), (x1, y1), (x1, y0)].iter().map(|&(x, y)| Point::new(x, y, PointType::Line)).collect() }
    }

    #[test]
    fn overlapping_squares_merge_intersect_and_exclude_as_fontforge() {
        let on = |g: &Glyph| g.contours.iter().map(|c| c.points.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>()).collect::<Vec<_>>();
        let mut g = Glyph { contours: vec![rect(0., 0., 100., 100.), rect(50., 50., 150., 150.)], ..Default::default() };
        overlap(&mut g, Overlap::Remove, false);
        assert_eq!(g.contours.len(), 1);
        assert_eq!(g.contours[0].points.len(), 8);
        let mut g = Glyph { contours: vec![rect(0., 0., 100., 100.), rect(50., 50., 150., 150.)], ..Default::default() };
        overlap(&mut g, Overlap::Intersect, false);
        assert_eq!(on(&g).len(), 1);
        assert_eq!(g.contours[0].points.len(), 4);
        let mut g = Glyph { contours: vec![rect(0., 0., 100., 100.)], ..Default::default() };
        exclude(&mut g, &[rect(50., 50., 150., 150.)], false);
        assert_eq!(g.contours.len(), 1);
        assert_eq!(g.contours[0].points.len(), 6);
        let mut g = Glyph { contours: vec![rect(0., 0., 100., 100.), rect(50., 50., 150., 150.)], ..Default::default() };
        overlap(&mut g, Overlap::FindInter, false);
        assert_eq!(g.contours.iter().map(|c| c.points.len()).collect::<Vec<_>>(), vec![6, 6]);
    }
}
