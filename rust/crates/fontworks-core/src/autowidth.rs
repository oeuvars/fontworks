//! FontForge's automatic spacing and kerning, ported from autowidth2.c
//! (`AutoWidth2`, `AutoKern2`, `AutoKern2NewClass`,
//! `AutoKern2BuildClasses`, `GuessOpticalOffset`) and autowidth.c
//! (`AutoKernScript`, the older algorithm behind the scripting `AutoKern`).
//!
//! Python's `font.autoWidth` and the scripting `AutoWidth` run
//! [`auto_width2`]; Python's `font.autoKern` runs [`auto_kern2`];
//! `font.addKerningClass` with a separation runs [`auto_kern2_new_class`]
//! or [`auto_kern2_build_classes`]; the scripting `AutoKern` runs
//! [`auto_kern_script`].
//!
//! The arithmetic follows the C: `real` is a double, glyph widths and edge
//! samples are integers truncated the way C converts them, and `rint` rounds
//! half to even. FontForge's outline helpers the algorithms lean on
//! (spline coefficients, extrema, the cubic solver, monotonic pieces) are
//! ported here too, since edge samples are floored and a different
//! parametrisation would move them.

use std::collections::HashSet;

use crate::font::Font;
use crate::lookups::{Rule, KernClass};
use crate::outline::PathEl;

// ------------------------------------------------------------ numerics

/// C's `rint` in the default rounding mode.
pub(crate) fn rint(v: f64) -> f64 {
    v.round_ties_even()
}

const RE_NEAR_ZERO: f64 = 0.00000001;
const RE_FACTOR: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0 * 2.0;
pub(crate) const D_RE_FACTOR: f64 = RE_FACTOR;
const NOTREACHED: f64 = -9999.0;

pub(crate) fn real_near(a: f64, b: f64) -> bool {
    let d = a - b;
    if a == 0.0 {
        return b > -1e-8 && b < 1e-8;
    }
    if b == 0.0 {
        return a > -1e-8 && a < 1e-8;
    }
    d > -1e-6 && d < 1e-6
}

pub(crate) fn real_approx(a: f64, b: f64) -> bool {
    if a == 0.0 {
        b < 0.0001 && b > -0.0001
    } else if b == 0.0 {
        a < 0.0001 && a > -0.0001
    } else {
        let r = a / b;
        (0.95..=1.05).contains(&r)
    }
}

/// `Within4RoundingErrors` and `Within16RoundingErrors`.
pub(crate) fn within_rounding(v1: f64, v2: f64, errors: f64) -> bool {
    let temp = v1 * v2;
    if temp < 0.0 {
        return false;
    }
    if temp == 0.0 {
        return if v1 == 0.0 { v2 < RE_NEAR_ZERO && v2 > -RE_NEAR_ZERO } else { v1 < RE_NEAR_ZERO && v1 > -RE_NEAR_ZERO };
    }
    let factor = RE_FACTOR / errors;
    if v1 > 0.0 {
        if v1 > v2 { v1 - v2 < v1 / factor } else { v2 - v1 < v2 / factor }
    } else if v1 < v2 {
        v1 - v2 > v1 / factor
    } else {
        v2 - v1 > v2 / factor
    }
}

/// FontForge's `isalpha` and `iscombining`: letters (L*) and marks (M*).
fn category(u: Option<char>, group: icu_properties::props::GeneralCategoryGroup) -> bool {
    u.is_some_and(|c| group.contains(icu_properties::CodePointMapData::<icu_properties::props::GeneralCategory>::new().get(c)))
}

fn is_alpha(u: Option<char>) -> bool {
    category(u, icu_properties::props::GeneralCategoryGroup::Letter)
}

fn is_probably_base(u: Option<char>) -> bool {
    is_alpha(u) && !category(u, icu_properties::props::GeneralCategoryGroup::Mark)
}

// ------------------------------------------------------------ splines

type P = [f64; 2];

/// One coordinate of a spline: `((a t + b) t + c) t + d`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Spline1 {
    pub(crate) a: f64,
    pub(crate) b: f64,
    pub(crate) c: f64,
    pub(crate) d: f64,
}

impl Spline1 {
    /// Horner's rule with each step fused, as clang contracts the C.
    pub(crate) fn at(&self, t: f64) -> f64 {
        self.a.mul_add(t, self.b).mul_add(t, self.c).mul_add(t, self.d)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Spline {
    pub(crate) from: P,
    pub(crate) next: P,
    pub(crate) prev: P,
    pub(crate) to: P,
    pub(crate) s: [Spline1; 2],
    pub(crate) known_linear: bool,
}

impl Spline {
    fn line(from: P, to: P) -> Spline {
        Spline::cubic(from, from, to, to)
    }

    /// `SplineRefigure3`, then `SplineIsLinear`.
    pub(crate) fn cubic(from: P, next: P, prev: P, to: P) -> Spline {
        let no_cps = next == from && prev == to;
        let s = [0, 1].map(|k| {
            if no_cps {
                return Spline1 { a: 0.0, b: 0.0, c: to[k] - from[k], d: from[k] };
            }
            let c = 3.0 * (next[k] - from[k]);
            let b = 3.0f64.mul_add(prev[k] - next[k], -c);
            let a = to[k] - from[k] - c - b;
            let zero = |v: f64| if real_near(v, 0.0) { 0.0 } else { v };
            let mut s = Spline1 { a: zero(a), b: zero(b), c: zero(c), d: from[k] };
            if s.a != 0.0 && (within_rounding(s.a + from[k], from[k], 16.0) || within_rounding(s.a + to[k], to[k], 16.0)) {
                s.a = 0.0;
            }
            s
        });
        let mut sp = Spline { from, next, prev, to, s, known_linear: false };
        sp.known_linear = sp.is_linear();
        sp
    }

    /// `SplineRefigure2`: a quadratic spline, its one control point standing
    /// for both. A control on an end point makes it a line.
    pub(crate) fn quad(from: P, cp: P, to: P) -> Spline {
        if cp == from || cp == to {
            return Spline::line(from, to);
        }
        let s = [0, 1].map(|k| {
            let c = 2.0 * (cp[k] - from[k]);
            let b = to[k] - from[k] - c;
            Spline1 { a: 0.0, b: if real_near(b, 0.0) { 0.0 } else { b }, c: if real_near(c, 0.0) { 0.0 } else { c }, d: from[k] }
        });
        let mut sp = Spline { from, next: cp, prev: cp, to, s, known_linear: false };
        sp.known_linear = (s[0].b == 0.0 && s[1].b == 0.0) || sp.is_linear();
        sp
    }

    /// `SplineIsLinear`: straight splines get line coefficients.
    fn is_linear(&mut self) -> bool {
        let [x, y] = self.s;
        if x.a == 0.0 && x.b == 0.0 && y.a == 0.0 && y.b == 0.0 {
            return true;
        }
        let (f, n, p, t) = (self.from, self.next, self.prev, self.to);
        let between = |k: usize| (n[k] >= f[k] && n[k] <= t[k] && p[k] >= f[k] && p[k] <= t[k]) || (n[k] <= f[k] && n[k] >= t[k] && p[k] <= f[k] && p[k] >= t[k]);
        let ret = if real_near(f[0], t[0]) {
            let r = real_near(f[0], n[0]) && real_near(f[0], p[0]);
            if r && !between(1) { self.min_max_within() } else { r }
        } else if real_near(f[1], t[1]) {
            let r = real_near(f[1], n[1]) && real_near(f[1], p[1]);
            if r && !between(0) { self.min_max_within() } else { r }
        } else {
            let t1 = (n[1] - f[1]) / (t[1] - f[1]);
            let t2 = (n[0] - f[0]) / (t[0] - f[0]);
            let t3 = (t[1] - p[1]) / (t[1] - f[1]);
            let t4 = (t[0] - p[0]) / (t[0] - f[0]);
            let r = (within_rounding(t1, t2, 16.0) || (real_approx(t1, 0.0) && real_approx(t2, 0.0))) && (within_rounding(t3, t4, 16.0) || (real_approx(t3, 0.0) && real_approx(t4, 0.0)));
            if r && [t1, t2, t3, t4].iter().any(|v| *v < 0.0 || *v > 1.0) { self.min_max_within() } else { r }
        };
        if ret {
            self.s = [0, 1].map(|k| Spline1 { a: 0.0, b: 0.0, c: t[k] - f[k], d: f[k] });
        }
        ret
    }

    fn min_max_within(&self) -> bool {
        let (dx, dy) = ((self.to[0] - self.from[0]).abs(), (self.to[1] - self.from[1]).abs());
        let which = (dx < dy) as usize;
        let sp = &self.s[which];
        let (t1, t2) = find_extrema(sp);
        if t1 == -1.0 {
            return true;
        }
        // The second extremum may be -1, which the C evaluates anyway.
        [t1, t2].into_iter().all(|t| {
            let w = sp.at(t);
            let (to, from) = (self.to[which], self.from[which]);
            real_near(w, to) || real_near(w, from) || !((w < to && w < from) || (w > to && w > from))
        })
    }

    fn eval(&self, t: f64) -> P {
        [self.s[0].at(t), self.s[1].at(t)]
    }
}

pub(crate) fn check_extrema_single_bit(sp: &Spline1, t: f64, othert: f64) -> f64 {
    if !(0.0..=1.0).contains(&t) {
        return t;
    }
    let mut t = t;
    let mut factor = t * 262144.0 / D_RE_FACTOR;
    let diff = (t - othert).abs();
    if factor > diff / 4.0 && diff != 0.0 {
        factor = diff / 4.0;
    }
    let slope_at = |u: f64| (3.0 * sp.a).mul_add(u, 2.0 * sp.b).mul_add(u, sp.c).abs();
    let slope = slope_at(t);
    let mut err = 0x40000;
    while err != 0 {
        let (u1, um1) = (t + factor, t - factor);
        let (s1, sm1) = (slope_at(u1), slope_at(um1));
        if s1 < slope && s1 <= sm1 && u1 <= 1.0 {
            t = u1;
        } else if sm1 < slope && sm1 <= s1 && um1 >= 0.0 {
            t = um1;
        }
        factor /= 2.0;
        err >>= 1;
    }
    t
}

/// `SplineFindExtrema`: the extrema in (0, 1), the smaller first, -1 for none.
pub(crate) fn find_extrema(sp: &Spline1) -> (f64, f64) {
    let (mut t1, mut t2) = (-1.0, -1.0);
    if sp.a != 0.0 {
        let disc = (4.0 * sp.b).mul_add(sp.b, -(12.0 * sp.a * sp.c));
        if disc >= 0.0 {
            let r = disc.sqrt();
            t1 = (-2.0 * sp.b - r) / (6.0 * sp.a);
            t2 = (-2.0 * sp.b + r) / (6.0 * sp.a);
            t1 = check_extrema_single_bit(sp, t1, t2);
            t2 = check_extrema_single_bit(sp, t2, t1);
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            } else if t1 == t2 {
                t2 = -1.0;
            }
            if real_near(t1, 0.0) {
                t1 = 0.0;
            } else if real_near(t1, 1.0) {
                t1 = 1.0;
            }
            if real_near(t2, 0.0) {
                t2 = 0.0;
            } else if real_near(t2, 1.0) {
                t2 = 1.0;
            }
            if t2 <= 0.0 || t2 >= 1.0 {
                t2 = -1.0;
            }
            if t1 <= 0.0 || t1 >= 1.0 {
                t1 = t2;
                t2 = -1.0;
            }
        }
    } else if sp.b != 0.0 {
        t1 = -sp.c / (2.0 * sp.b);
        if t1 <= 0.0 || t1 >= 1.0 {
            t1 = -1.0;
        }
    }
    (t1, t2)
}

/// `Spline2DFindExtrema`: x and y extrema in order, close ones dropped.
fn find_extrema_2d(sp: &Spline) -> Vec<f64> {
    let cant = |k: usize| {
        let (f, n, p, t) = (sp.from[k], sp.next[k], sp.prev[k], sp.to[k]);
        (f >= n && n >= p && p >= t) || (f <= n && n <= p && p <= t)
    };
    let mut e = [-1.0f64; 4];
    if !cant(0) {
        (e[0], e[1]) = find_extrema(&sp.s[0]);
    }
    if !cant(1) {
        (e[2], e[3]) = find_extrema(&sp.s[1]);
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
    let same = |last: P, cur: P| {
        let mid = [(last[0] + cur[0]) / 2.0, (last[1] + cur[1]) / 2.0];
        (mid[0] == last[0] || mid[0] == cur[0]) && (mid[1] == last[1] || mid[1] == cur[1])
    };
    let mut last = sp.from;
    let mut cur = [0.0, 0.0];
    let mut i: isize = 0;
    while i < 4 && e[i as usize] != -1.0 {
        cur = sp.eval(e[i as usize]);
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
        // The C tests against the last extremum looked at, here `cur`.
        let mid = [(last[0] + sp.to[0]) / 2.0, (last[1] + sp.to[1]) / 2.0];
        if (mid[0] == last[0] || mid[0] == cur[0]) && (mid[1] == last[1] || mid[1] == cur[1]) {
            e[(i - 1) as usize] = -1.0;
        }
    }
    let mut n = e.iter().take_while(|t| **t != -1.0).count();
    if n != 0 && same(last, sp.to) {
        n -= 1;
        e[n] = -1.0;
    }
    e[..n].to_vec()
}

/// `_CubicSolve`: the real roots of `sp(t) = sought`, -999999 for none.
pub(crate) fn cubic_solve_raw(sp: &Spline1, sought: f64) -> Option<[f64; 3]> {
    let (sa, sb, sc, sd) = (sp.a, sp.b, sp.c, sp.d - sought);
    let mut ts = [-999999.0; 3];
    if sd == 0.0 && sa != 0.0 {
        ts[0] = 0.0;
        if sc == 0.0 {
            ts[1] = -sb / sa;
        } else {
            let temp = sb.mul_add(sb, -(4.0 * sa * sc));
            if real_near(temp, 0.0) {
                ts[1] = -sb / (2.0 * sa);
            } else if temp >= 0.0 {
                let temp = temp.sqrt();
                ts[1] = (-sb + temp) / (2.0 * sa);
                ts[2] = (-sb - temp) / (2.0 * sa);
            }
        }
    } else if sa != 0.0 {
        let xn = -sb / (3.0 * sa);
        let yn = sa.mul_add(xn, sb).mul_add(xn, sc).mul_add(xn, sd);
        let delta2 = sb.mul_add(sb, -(3.0 * sa * sc)) / (9.0 * sa * sa);
        let mut d = yn.mul_add(yn, -(4.0 * sa * sa * delta2 * delta2 * delta2));
        if ((yn > 0.01 || yn < -0.01) && real_near(d / yn, 0.0)) || ((-0.01..=0.01).contains(&yn) && real_near(d, 0.0)) {
            d = 0.0;
        }
        let cbrt = |v: f64| if v == 0.0 { 0.0 } else if v < 0.0 { -(-v).powf(1.0 / 3.0) } else { v.powf(1.0 / 3.0) };
        if d > 0.0 {
            let temp = d.sqrt();
            let t2 = cbrt((-yn - temp) / (2.0 * sa));
            let t3 = cbrt((-yn + temp) / (2.0 * sa));
            ts[0] = xn + t2 + t3;
        } else if d < 0.0 {
            if delta2 >= 0.0 {
                let delta = delta2.sqrt();
                let h = 2.0 * sa * delta2 * delta;
                let mut temp = -yn / h;
                if (-1.0001..=1.0001).contains(&temp) {
                    temp = temp.clamp(-1.0, 1.0);
                    let theta = temp.acos() / 3.0;
                    ts[0] = (2.0 * delta).mul_add(theta.cos(), xn);
                    ts[1] = (2.0 * delta).mul_add((2.0943951 + theta).cos(), xn);
                    ts[2] = (2.0 * delta).mul_add((4.1887902 + theta).cos(), xn);
                }
            }
        } else if delta2 != 0.0 {
            let delta = cbrt(yn / (2.0 * sa));
            ts[0] = xn + delta;
            ts[1] = xn - 2.0 * delta;
        } else if (-0.0001..=1.0001).contains(&xn) {
            ts[0] = xn;
        }
    } else if sb != 0.0 {
        let mut d = sc.mul_add(sc, -(4.0 * sb * sd));
        if d < 0.0 && real_near(d, 0.0) {
            d = 0.0;
        }
        if d < 0.0 {
            return None;
        }
        let d = d.sqrt();
        ts[0] = (-sc - d) / (2.0 * sb);
        ts[1] = (-sc + d) / (2.0 * sb);
    } else if sc != 0.0 {
        ts[0] = -sd / sc;
    }
    (ts[0] != -999999.0).then_some(ts)
}

/// `CubicSolve`: roots in [0, 1], sorted, -1 for none.
pub(crate) fn cubic_solve(sp: &Spline1, sought: f64) -> [f64; 3] {
    let mut ts = [-1.0; 3];
    let Some(raw) = cubic_solve_raw(sp, sought) else { return ts };
    let mut j = 0;
    raw.iter().filter(|t| **t > -0.0001 && **t < 1.0001).for_each(|t| {
        ts[j] = t.clamp(0.0, 1.0);
        j += 1;
    });
    if ts[0] > ts[2] && ts[2] != -1.0 {
        ts.swap(0, 2);
    }
    if ts[0] > ts[1] && ts[1] != -1.0 {
        ts.swap(0, 1);
    }
    if ts[1] > ts[2] && ts[2] != -1.0 {
        ts.swap(1, 2);
    }
    ts
}

/// `SplineSolve`: a root in [tmin, tmax], or -1.
pub(crate) fn spline_solve(sp: &Spline1, tmin: f64, tmax: f64, sought: f64) -> f64 {
    let ts = cubic_solve(sp, sought);
    let (lo, hi) = if tmax < tmin { (tmax, tmin) } else { (tmin, tmax) };
    ts.into_iter().find(|t| *t >= lo && *t <= hi).unwrap_or(-1.0)
}

/// `IterateSplineSolve`: bisection on a monotonic stretch.
pub(crate) fn iterate_spline_solve(sp: &Spline1, tmin: f64, tmax: f64, sought: f64) -> f64 {
    let (mut tmin, mut tmax) = if tmin > tmax { (tmax, tmin) } else { (tmin, tmax) };
    let temp = Spline1 { d: sp.d - sought, ..*sp };
    if temp.a == 0.0 && temp.b == 0.0 && temp.c != 0.0 {
        let t = -temp.d / temp.c;
        return if t < tmin || t > tmax { -1.0 } else { t };
    }
    let low = temp.at(tmin);
    let high = temp.at(tmax);
    if low == 0.0 {
        return tmin;
    }
    if high == 0.0 {
        return tmax;
    }
    if (low < 0.0 && high > 0.0) || (low > 0.0 && high < 0.0) {
        loop {
            let t = (tmax + tmin) / 2.0;
            if t == tmax || t == tmin {
                return t;
            }
            let test = temp.at(t);
            if test == 0.0 {
                return t;
            }
            if (low < 0.0 && test < 0.0) || (low > 0.0 && test > 0.0) {
                tmin = t;
            } else {
                tmax = t;
            }
        }
    } else if low < 0.0001 && low > -0.0001 {
        tmin
    } else if high < 0.0001 && high > -0.0001 {
        tmax
    } else {
        -1.0
    }
}

// ------------------------------------------------------------ glyph shapes

/// A contour as FontForge's spline list.
#[derive(Clone, Debug)]
struct Path {
    closed: bool,
    start: P,
    splines: Vec<Spline>,
}

fn paths(els: impl IntoIterator<Item = PathEl>) -> Vec<Path> {
    let mut out: Vec<Path> = Vec::new();
    let mut cur = [0.0, 0.0];
    let p = |x: f64, y: f64| [x as f64, y as f64];
    els.into_iter().for_each(|el| {
        let seg = match el {
            PathEl::MoveTo(x, y) => {
                cur = p(x, y);
                out.push(Path { closed: false, start: cur, splines: Vec::new() });
                None
            }
            PathEl::LineTo(x, y) => Some(Spline::line(cur, p(x, y))),
            PathEl::QuadTo(a, b, x, y) => Some(Spline::quad(cur, p(a, b), p(x, y))),
            PathEl::CubicTo(a, b, c, d, x, y) => Some(Spline::cubic(cur, p(a, b), p(c, d), p(x, y))),
            PathEl::Close => {
                if let Some(path) = out.last_mut() {
                    if cur != path.start {
                        path.splines.push(Spline::line(cur, path.start));
                    }
                    path.closed = true;
                }
                None
            }
        };
        if let (Some(s), Some(path)) = (seg, out.last_mut()) {
            cur = s.to;
            path.splines.push(s);
        }
    });
    out
}

/// The layer FontForge reads a glyph from.
#[derive(Clone, Copy, PartialEq)]
enum Layer {
    Fore,
    /// `ly_back`, which the scripting `AutoKern` reads (its WidthInfo
    /// leaves the layer at 0).
    Back,
}

/// A glyph's own contours and each reference's, resolved.
struct Shape {
    own: Vec<Path>,
    refs: Vec<Vec<Path>>,
}

impl Shape {
    fn of(font: &Font, index: usize, layer: Layer) -> Shape {
        let g = &font.glyphs[index];
        if layer == Layer::Back {
            return Shape { own: paths(g.background.iter().flat_map(|c| c.path())), refs: Vec::new() };
        }
        let refs = g
            .components
            .iter()
            .filter_map(|c| {
                let base = font.index_of(&c.base)?;
                Some(paths(font.outline(base).into_iter().map(|el| el.transform(&c.transform))))
            })
            .collect();
        Shape { own: paths(g.contours.iter().flat_map(|c| c.path())), refs }
    }

    fn all(&self) -> impl Iterator<Item = &Path> {
        self.own.iter().chain(self.refs.iter().flatten())
    }

    fn is_empty(&self) -> bool {
        self.own.is_empty() && self.refs.is_empty()
    }
}

/// `DBounds`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Bounds {
    fn is_zero(&self) -> bool {
        self.min_x == 0.0 && self.max_x == 0.0 && self.min_y == 0.0 && self.max_y == 0.0
    }

    fn union(&mut self, o: &Bounds) {
        self.min_x = self.min_x.min(o.min_x);
        self.min_y = self.min_y.min(o.min_y);
        self.max_x = self.max_x.max(o.max_x);
        self.max_y = self.max_y.max(o.max_y);
    }

    /// Merges the way FontForge does: an all-zero box is "nothing yet",
    /// and a zero box adds nothing.
    fn merge(&mut self, o: &Bounds) {
        if self.is_zero() {
            *self = *o;
        } else if !o.is_zero() {
            self.union(o);
        }
    }

    fn too_big(&self) -> bool {
        self.min_x < -16000.0 || self.max_x > 16000.0 || self.min_y < -16000.0 || self.max_y > 16000.0
    }
}

/// `SplineFindBounds`: a spline's end point and extrema.
fn spline_bounds(sp: &Spline, b: &mut Bounds) {
    for i in 0..2 {
        let s1 = &sp.s[i];
        let (mut min, mut max) = if i == 0 {
            b.min_x = b.min_x.min(sp.to[0]);
            b.max_x = b.max_x.max(sp.to[0]);
            (b.min_x, b.max_x)
        } else {
            b.min_y = b.min_y.min(sp.to[1]);
            b.max_y = b.max_y.max(sp.to[1]);
            (b.min_y, b.max_y)
        };
        let mut take = |t: f64, v: f64| {
            if t > 0.0 && t < 1.0 {
                min = min.min(v);
                max = max.max(v);
            }
        };
        if s1.a != 0.0 {
            let disc = (4.0 * s1.b).mul_add(s1.b, -(12.0 * s1.a * s1.c));
            if disc >= 0.0 {
                let r = disc.sqrt();
                let t = (-2.0 * s1.b + r) / (6.0 * s1.a);
                take(t, s1.at(t));
                let t = (-2.0 * s1.b - r) / (6.0 * s1.a);
                take(t, s1.at(t));
            }
        } else if s1.b != 0.0 {
            let t = -s1.c / (2.0 * s1.b);
            take(t, s1.b.mul_add(t, s1.c).mul_add(t, s1.d));
        }
        if i == 0 {
            (b.min_x, b.max_x) = (min, max);
        } else {
            (b.min_y, b.max_y) = (min, max);
        }
    }
}

/// `SplineSetFindBounds`. Single-point contours do not count.
fn set_bounds<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Bounds {
    let mut b = Bounds::default();
    paths.into_iter().filter(|p| !p.splines.is_empty() && !(p.closed && p.splines.len() == 1)).for_each(|p| {
        let start = Bounds { min_x: p.start[0], min_y: p.start[1], max_x: p.start[0], max_y: p.start[1] };
        if b.is_zero() { b = start } else { b.union(&start) }
        p.splines.iter().for_each(|s| spline_bounds(s, &mut b));
    });
    b
}

/// `SplineCharLayerFindBounds`: references first, then the glyph's own
/// contours.
fn layer_bounds(shape: &Shape) -> Bounds {
    let mut b = Bounds::default();
    shape.refs.iter().for_each(|r| b.merge(&set_bounds(r)));
    b.merge(&set_bounds(&shape.own));
    b
}

/// `SplineSetQuickBounds` and `SplineSetQuickConservativeBounds`, which
/// agree on this model: every point and control point.
fn quick_set_bounds(paths: &[Path]) -> Bounds {
    let mut b = Bounds { min_x: 1e10, min_y: 1e10, max_x: -1e10, max_y: -1e10 };
    let mut add = |p: P| b.union(&Bounds { min_x: p[0], min_y: p[1], max_x: p[0], max_y: p[1] });
    paths.iter().for_each(|path| {
        add(path.start);
        path.splines.iter().for_each(|s| [s.next, s.prev, s.to].into_iter().for_each(&mut add));
    });
    if b.min_x > 65536.0 {
        b.min_x = 0.0;
    }
    if b.min_y > 65536.0 {
        b.min_y = 0.0;
    }
    if b.max_x < -65536.0 {
        b.max_x = 0.0;
    }
    if b.max_y < -65536.0 {
        b.max_y = 0.0;
    }
    b
}

/// `SplineCharQuickBounds` (foreground).
fn quick_bounds(font: &Font, index: usize) -> Bounds {
    let shape = Shape::of(font, index, Layer::Fore);
    let mut b = Bounds { min_x: 1e10, min_y: 1e10, max_x: -1e10, max_y: -1e10 };
    let own = quick_set_bounds(&shape.own);
    if !own.is_zero() {
        b.union(&own);
    }
    shape.refs.iter().for_each(|r| b.merge(&set_bounds(r)));
    if b.min_x > 1e9 { Bounds::default() } else { b }
}

/// `SplineCharQuickConservativeBounds` (foreground): the box starts at
/// zero, so it always holds the origin once the glyph has contours.
fn quick_conservative_bounds(font: &Font, index: usize) -> Bounds {
    let shape = Shape::of(font, index, Layer::Fore);
    let mut b = Bounds::default();
    let own = quick_set_bounds(&shape.own);
    if !own.is_zero() {
        b.union(&own);
    }
    shape.refs.iter().for_each(|r| b.merge(&set_bounds(r)));
    b
}

// ------------------------------------------------------------ edges (autowidth2.c)

/// A monotonic stretch of a spline (splineoverlap.c's `Monotonic`).
struct Mono {
    y: Spline1,
    x: Spline1,
    tstart: f64,
    tend: f64,
    b: Bounds,
    yup: bool,
    t: f64,
}

/// `SSsToMContours` over closed contours.
fn monotonics<'a>(paths: impl Iterator<Item = &'a Path>) -> Vec<Mono> {
    let mut out: Vec<Mono> = Vec::new();
    let same = |a: P, b: P| {
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        (a[0] == mid[0] || b[0] == mid[0]) && (a[1] == mid[1] || b[1] == mid[1])
    };
    paths.filter(|p| p.closed && !p.splines.is_empty()).for_each(|p| {
        // A lone point, and splines with no length (SSRmNullSplines).
        if p.splines.len() == 1 && p.splines[0].to == p.start && p.splines[0].next == p.start && p.splines[0].prev == p.start {
            return;
        }
        let live: Vec<&Spline> = p
            .splines
            .iter()
            .filter(|s| {
                let [x, y] = s.s;
                let flat = x.a.abs() < 0.01 && x.b.abs() < 0.01 && y.a.abs() < 0.01 && y.b.abs() < 0.01;
                let no_area = real_near((s.next[0] - s.from[0]) * (s.to[1] - s.prev[1]) - (s.next[1] - s.from[1]) * (s.to[0] - s.prev[0]), 0.0);
                !((flat || no_area) && same(s.from, s.to))
            })
            .collect();
        if live.is_empty() {
            return;
        }
        let mut last: Option<(usize, usize)> = None;
        live.iter().enumerate().for_each(|(si, s)| {
            let mut piece = |startt: f64, endt: f64, last: &mut Option<(usize, usize)>| {
                let start = if startt == 0.0 { s.from } else { s.eval(startt) };
                let end = if endt == 1.0 { s.to } else { s.eval(endt) };
                let mx = (start[0] + end[0]) / 2.0;
                let my = (start[1] + end[1]) / 2.0;
                if ((mx == start[0] || mx == end[0]) && (my == start[1] || my == end[1])) || endt <= startt || within_rounding(startt, endt, 4.0) {
                    if let Some((m, owner)) = *last {
                        if endt == 1.0 && owner == si {
                            out[m].tend = endt;
                        }
                    }
                    return;
                }
                out.push(Mono {
                    y: s.s[1],
                    x: s.s[0],
                    tstart: startt,
                    tend: endt,
                    b: Bounds { min_x: start[0].min(end[0]), max_x: start[0].max(end[0]), min_y: start[1].min(end[1]), max_y: start[1].max(end[1]) },
                    yup: end[1] > start[1],
                    t: -1.0,
                });
                *last = Some((out.len() - 1, si));
            };
            let mut lastt = 0.0;
            find_extrema_2d(s).into_iter().for_each(|t| {
                piece(lastt, t, &mut last);
                lastt = t;
            });
            if lastt != 1.0 {
                piece(lastt, 1.0, &mut last);
            }
        });
    });
    out
}

fn monotonic_find_y(m: &Mono, test: f64, old_t: f64) -> f64 {
    let (mut tstart, mut tend) = (m.tstart, m.tend);
    if old_t != -1.0 {
        if m.yup {
            tstart = old_t;
        } else {
            tend = old_t;
        }
    }
    iterate_spline_solve(&m.y, tstart, tend, test)
}

/// A glyph as the autowidth2.c algorithms see it (`AW_Glyph`): its box,
/// and the leftmost and rightmost ink in each band of the chunk height
/// from `imin_y` to `imax_y`, measured from the box's left and right
/// sides. Bands with no ink hold 32767 and -32767.
#[derive(Clone, Debug, Default)]
pub struct AwGlyph {
    /// Glyph index; `None` for the flat dummy edge.
    pub glyph: Option<usize>,
    pub bb: Bounds,
    pub imin_y: i32,
    pub imax_y: i32,
    pub left: Vec<i16>,
    pub right: Vec<i16>,
    lsb: i32,
    rsb: i32,
    nlsb: i32,
    nrsb: i32,
}

/// What a separation hook is told beside the two glyphs (`AW_Data`).
#[derive(Clone, Copy, Debug)]
pub struct AwContext {
    pub em_size: i32,
    pub layer: i32,
    pub region_height: i32,
    pub denom: f64,
    /// Set when spacing a font view's glyphs (AutoWidth2), where the hook's
    /// context has a font; kerning passes none.
    pub has_font: bool,
}

/// A replacement for the built-in visual separation of two glyphs set
/// side by side, as `fontforge.registerGlyphSeparationHook` installs.
pub type SeparationHook<'a> = &'a mut dyn FnMut(&AwGlyph, &AwGlyph, &AwContext) -> i32;

struct Aw<'h> {
    ctx: AwContext,
    hook: Option<SeparationHook<'h>>,
    desired_separation: i32,
}

/// `DENOM_FACTOR_OF_EMSIZE`.
const DENOM_FACTOR: f64 = 50.0;

fn em(font: &Font) -> i32 {
    font.info.units_per_em as i32
}

impl<'h> Aw<'h> {
    fn new(font: &Font, sub_height: i32, desired_separation: i32, has_font: bool, hook: Option<SeparationHook<'h>>) -> Self {
        let ctx = AwContext { em_size: em(font), layer: 1, region_height: sub_height, denom: em(font) as f64 / DENOM_FACTOR, has_font };
        Aw { ctx, hook, desired_separation }
    }

    /// `aw2_bbox_separation`: the weighted visual gap between two glyphs
    /// whose boxes touch, close bands weighing most.
    fn separation(&mut self, g1: &AwGlyph, g2: &AwGlyph) -> i32 {
        if let Some(h) = self.hook.as_mut() {
            return h(g1, g2, &self.ctx);
        }
        let lo = g1.imin_y.max(g2.imin_y);
        let hi = g1.imax_y.min(g2.imax_y);
        if hi < lo {
            return 0;
        }
        let (mut tot, mut cnt) = (0.0f64, 0.0f64);
        for j in lo..hi {
            let l = g2.left[(j - g2.imin_y) as usize];
            let r = g1.right[(j - g1.imin_y) as usize];
            // Beware of gaps such as those in "i".
            if l < 32767 && r > -32767 {
                let sep = (l as i32 - r as i32) as f64;
                let w = 1.0 / (sep + self.ctx.denom);
                let w = w * w;
                tot = w.mul_add(sep, tot);
                cnt += w;
            }
        }
        if cnt != 0.0 {
            tot /= cnt;
        }
        rint(tot) as i32
    }

    /// `aw2_findedges`.
    fn glyph(&self, index: usize, shape: &Shape, bb: Bounds) -> AwGlyph {
        let sh = self.ctx.region_height;
        let mut me = AwGlyph { glyph: Some(index), bb, ..Default::default() };
        me.imin_y = (bb.min_y / sh as f64).floor() as i32;
        me.imax_y = (bb.max_y / sh as f64).ceil() as i32;
        let n = (me.imax_y - me.imin_y + 1).max(0) as usize;
        me.left = vec![0; n];
        me.right = vec![0; n];
        let mut ms = monotonics(shape.all());
        let mut ytop = (me.imin_y * sh) as f64;
        ms.iter_mut().for_each(|m| {
            m.t = -1.0;
            if m.b.min_y <= ytop {
                m.t = monotonic_find_y(m, ytop, -1.0);
            }
        });
        for i in me.imin_y..=me.imax_y {
            let ybottom = ytop;
            ytop += sh as f64;
            let (mut xmin, mut xmax) = (1e10f64, -1e10f64);
            for m in ms.iter_mut() {
                if m.b.max_y < ybottom || m.b.min_y > ytop || m.b.max_y == m.b.min_y {
                    continue;
                }
                let mut t = m.t;
                if t == -1.0 {
                    t = monotonic_find_y(m, m.b.min_y, -1.0);
                }
                if t != -1.0 {
                    let x = m.x.at(t);
                    xmax = xmax.max(x);
                    xmin = xmin.min(x);
                }
                if ytop < m.b.max_y {
                    t = monotonic_find_y(m, ytop, t);
                    m.t = t;
                } else {
                    m.t = -1.0;
                    t = monotonic_find_y(m, m.b.max_y, t);
                }
                if t != -1.0 {
                    let x = m.x.at(t);
                    xmax = xmax.max(x);
                    xmin = xmin.min(x);
                }
            }
            let k = (i - me.imin_y) as usize;
            if xmin > 1e9 {
                // A gap, as in "i" or ":".
                me.left[k] = 32767;
                me.right[k] = -32767;
            } else {
                me.left[k] = (xmin - bb.min_x).floor() as i16;
                me.right[k] = (xmax - bb.max_x).floor() as i16;
            }
        }
        me
    }
}

/// `aw2_dummyedges`: a flat edge spanning the bands of `glyphs`.
fn dummy_edges(font: &Font, glyphs: &[AwGlyph], sub_height: i32) -> AwGlyph {
    let mut imin_y = 32000;
    let mut imax_y = -32000;
    glyphs.iter().for_each(|g| {
        imin_y = imin_y.min(g.imin_y);
        imax_y = imax_y.max(g.imax_y);
    });
    if imin_y == 32000 {
        // Integer division in the C, before floor and ceil.
        imin_y = -(-font.info.typo_descender as i32) / sub_height;
        imax_y = font.info.typo_ascender as i32 / sub_height;
    }
    flat_edge(imin_y, imax_y)
}

fn flat_edge(imin_y: i32, imax_y: i32) -> AwGlyph {
    let n = (imax_y - imin_y + 1).max(0) as usize;
    AwGlyph { glyph: None, imin_y, imax_y, left: vec![0; n], right: vec![0; n], ..Default::default() }
}

fn glyph_too_big(font: &Font, index: usize) {
    eprintln!("Glyph too big: {} has a bounding box which is too big for this algorithm to work. Ignored.", font.glyphs[index].name);
}

// ------------------------------------------------------------ widths

/// `SCSynchronizeWidth`: sets a width (an int16 in FontForge) and carries
/// it to unselected dependents that had the old width, when the glyph is
/// probably a base letter. Fontworks keeps no "use my metrics" flag.
pub(crate) fn synchronize_width(font: &mut Font, index: usize, new: f64, old: f64, selected: &[bool], depth: usize) {
    let g = &mut font.glyphs[index];
    g.lib.remove(&format!("{}widthset", crate::ATTR_PREFIX));
    if new == old {
        return;
    }
    g.advance = (new as i16) as f64;
    g.mark_changed();
    if depth > 16 || !is_probably_base(g.unicode()) {
        return;
    }
    let name = g.name.clone();
    font.used_by(&name).into_iter().for_each(|d| {
        if font.glyphs[d].advance as f64 == old && !selected.get(d).copied().unwrap_or(false) {
            synchronize_width(font, d, new, old, selected, depth + 1);
        }
    });
}

/// `_BpTransform` for a move: FontForge trims moved points to 1/1024.
fn moved(v: f64, off: f64) -> f64 {
    (rint(1024.0 * (v as f64 + off)) / 1024.0) as f64
}

/// Moves a glyph's outlines, the references `keep` accepts and its
/// vertical hints by `off`.
fn shift(g: &mut crate::font::Glyph, off: f64, keep: impl Fn(&str) -> bool) {
    g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| p.x = moved(p.x, off));
    g.components.iter_mut().filter(|c| keep(&c.base)).for_each(|c| c.transform[4] = (c.transform[4] as f64 + off) as f64);
    // SCSynchronizeLBearing on the dependent moves its hints; the shift
    // is not a change FontForge rehints for (no SCCharChangedUpdate).
    crate::splinesave::shift_hints_lbearing(g, off);
    g.edited = true;
}

/// `SCSynchronizeLBearing` past the glyph itself: dependents of a base
/// letter with its width move with it.
pub(crate) fn synchronize_lbearing(font: &mut Font, index: usize, off: f64, depth: usize) {
    let g = &font.glyphs[index];
    if depth > 16 || !is_probably_base(g.unicode()) {
        return;
    }
    let (name, width) = (g.name.clone(), g.advance);
    font.used_by(&name).into_iter().for_each(|d| {
        if font.glyphs[d].advance != width {
            return;
        }
        shift(&mut font.glyphs[d], off, |base| base != name);
        synchronize_lbearing(font, d, off, depth + 1);
    });
}

/// `FVTrans` for a horizontal move: the width moves too, then anchors,
/// outlines, references and hints, and a letter's dependents follow.
fn move_glyph(font: &mut Font, index: usize, tx: f64, selected: &[bool]) {
    let key = format!("{}widthset", crate::ATTR_PREFIX);
    let widthset = font.glyphs[index].lib.get(&key).cloned();
    let w = font.glyphs[index].advance as f64;
    synchronize_width(font, index, w + tx, w, selected, 0);
    if let Some(v) = widthset {
        font.glyphs[index].lib.insert(key, v);
    }
    let g = &mut font.glyphs[index];
    g.anchors.iter_mut().for_each(|a| a.x = moved(a.x, tx));
    shift(g, tx, |_| true);
    if tx != 0.0 && is_alpha(g.unicode()) {
        synchronize_lbearing(font, index, tx, 0);
    }
}

/// `aw2_figure_all_sidebearing`: `glyphs` ends with the flat dummy edge.
fn figure_all_sidebearing(font: &mut Font, aw: &mut Aw, glyphs: &mut [AwGlyph], loop_cnt: i32, min_side: i32, max_side: i32, selected: &[bool]) {
    let gcnt = glyphs.len();
    let mut vs = vec![0i32; gcnt * gcnt];
    for i in 0..gcnt {
        for j in 0..gcnt {
            vs[i * gcnt + j] = aw.separation(&glyphs[i], &glyphs[j]);
        }
    }
    let desired = aw.desired_separation;
    let half = desired / 2;
    glyphs.iter_mut().for_each(|g| {
        g.lsb = half;
        g.rsb = half;
    });
    let clamp = |tot: i32| if tot < min_side { min_side } else if tot > max_side { max_side } else { tot };
    for _ in 0..loop_cnt {
        for r in 0..gcnt {
            let mut lsb = 0;
            for i in 0..gcnt {
                lsb += clamp(desired - vs[i * gcnt + r] - glyphs[i].rsb);
            }
            lsb = (lsb + gcnt as i32 / 2) / gcnt as i32;
            glyphs[r].nlsb = rint((3 * lsb + glyphs[r].lsb) as f64 / 4.0) as i32;
        }
        for l in 0..gcnt {
            let mut rsb = 0;
            for i in 0..gcnt {
                rsb += clamp(desired - vs[l * gcnt + i] - glyphs[i].lsb);
            }
            rsb = (rsb + gcnt as i32 / 2) / gcnt as i32;
            glyphs[l].nrsb = rint((3 * rsb + glyphs[l].rsb) as f64 / 4.0) as i32;
        }
        glyphs.iter_mut().for_each(|g| {
            g.rsb = g.nrsb;
            g.lsb = g.nlsb;
        });
    }
    // Two flat edges should end up `desired` apart: share the difference.
    let flat = &glyphs[gcnt - 1];
    if flat.lsb + flat.rsb != desired && flat.glyph.is_none() {
        let sum = flat.lsb + flat.rsb;
        let ldiff = if sum != 0 { (desired - sum) * flat.lsb / sum } else { desired / 2 };
        let rdiff = (desired - sum) - ldiff;
        glyphs[..gcnt - 1].iter_mut().for_each(|g| {
            g.lsb += ldiff;
            g.rsb += rdiff;
        });
    }
    glyphs[..gcnt - 1].iter().for_each(|me| {
        let index = me.glyph.unwrap();
        if me.lsb as f64 != me.bb.min_x {
            move_glyph(font, index, me.lsb as f64 - me.bb.min_x, selected);
        }
        let width = ((me.lsb + me.rsb) as f64 + rint(me.bb.max_x - me.bb.min_x)) as i32;
        let old = font.glyphs[index].advance as f64;
        if old != width as f64 {
            synchronize_width(font, index, width as f64, old, selected, 0);
            font.glyphs[index].mark_changed();
        }
    });
}

/// FontForge's `AutoWidth2`: sets the sidebearings of the selected glyphs
/// (`selected` by glyph index) so that, script by script, every pair sits
/// `separation` apart to the eye. Each sidebearing is held within
/// [`min_side`, `max_side`] while iterating. A `chunk_height` of 0 or less
/// means 1% of the em; a `loop_cnt` of 0 or less means 4.
pub fn auto_width2(font: &mut Font, selected: &[bool], separation: i32, min_side: i32, max_side: i32, chunk_height: i32, loop_cnt: i32, hook: Option<SeparationHook>) {
    let chunk_height = if chunk_height <= 0 { em(font) / 100 } else { chunk_height };
    let loop_cnt = if loop_cnt <= 0 { 4 } else { loop_cnt };
    if chunk_height <= 0 {
        return;
    }
    let mut aw = Aw::new(font, chunk_height, separation, true, hook);
    // Glyphs by script, in selection order, measured before anything moves.
    let mut scripts: Vec<(&'static str, Vec<AwGlyph>)> = Vec::new();
    (0..font.glyphs.len()).filter(|&i| selected.get(i).copied().unwrap_or(false)).for_each(|i| {
        let g = &font.glyphs[i];
        let script = crate::lookups::glyph_script(&g.name, g.unicode().map(|c| c as u32));
        let shape = Shape::of(font, i, Layer::Fore);
        let bb = layer_bounds(&shape);
        if bb.too_big() {
            glyph_too_big(font, i);
            return;
        }
        let me = aw.glyph(i, &shape, bb);
        match scripts.iter_mut().find(|(s, _)| *s == script) {
            Some((_, list)) => list.push(me),
            None => scripts.push((script, vec![me])),
        }
    });
    scripts.into_iter().for_each(|(_, mut glyphs)| {
        let flat = dummy_edges(font, &glyphs, chunk_height);
        glyphs.push(flat);
        figure_all_sidebearing(font, &mut aw, &mut glyphs, loop_cnt, min_side, max_side, selected);
    });
}

/// FontForge's `GuessOpticalOffset`: where the eye puts a glyph's left and
/// right edges, as offsets from the origin and from the advance:
/// `(left, right)`. A `chunk_height` of 0 or less means 0.5% of the em.
pub fn guess_optical_offset(font: &Font, index: usize, chunk_height: i32, hook: Option<SeparationHook>) -> (f64, f64) {
    let chunk_height = if chunk_height <= 0 { em(font) / 200 } else { chunk_height };
    let mut aw = Aw::new(font, chunk_height.max(1), 0, false, hook);
    let shape = Shape::of(font, index, Layer::Fore);
    let bb = layer_bounds(&shape);
    let width = font.glyphs[index].advance as f64;
    if bb.too_big() {
        glyph_too_big(font, index);
        return (bb.min_x, width - bb.max_x);
    }
    let glyph = aw.glyph(index, &shape, bb);
    let edge = flat_edge(glyph.imin_y, glyph.imax_y);
    let loff = aw.separation(&edge, &glyph) as f64;
    let roff = aw.separation(&glyph, &edge) as f64;
    (glyph.bb.min_x + loff, width - (glyph.bb.max_x - roff))
}

// ------------------------------------------------------------ kerning (autowidth2.c)

/// The glyphs of `left` and `right`, measured once, in glyph order:
/// `(glyphs, position of each glyph index)`. Glyphs too big to measure
/// are left out.
fn measure(font: &Font, aw: &Aw, wanted: &HashSet<usize>) -> (Vec<AwGlyph>, Vec<Option<usize>>) {
    let mut pos = vec![None; font.glyphs.len()];
    let mut glyphs = Vec::new();
    (0..font.glyphs.len()).filter(|i| wanted.contains(i)).for_each(|i| {
        let shape = Shape::of(font, i, Layer::Fore);
        let bb = layer_bounds(&shape);
        if bb.too_big() {
            glyph_too_big(font, i);
        } else {
            pos[i] = Some(glyphs.len());
            glyphs.push(aw.glyph(i, &shape, bb));
        }
    });
    (glyphs, pos)
}

fn width_of(font: &Font, g: &AwGlyph) -> f64 {
    g.glyph.map_or(0.0, |i| font.glyphs[i].advance as f64)
}

/// `g2.bb.minx + g1.width - g1.bb.maxx`: the gap between the boxes.
fn box_gap(font: &Font, g1: &AwGlyph, g2: &AwGlyph) -> f64 {
    g2.bb.min_x + width_of(font, g1) - g1.bb.max_x
}

/// `ak2_figure_kern`.
fn figure_kern(font: &Font, aw: &mut Aw, g1: &AwGlyph, g2: &AwGlyph) -> i32 {
    let sep = aw.separation(g1, g2);
    let sep = (sep as f64 + box_gap(font, g1, g2)) as i32;
    aw.desired_separation - sep
}

/// The closest approach of two glyphs' edges, or None when they share no
/// band with ink on both sides.
fn closest(g1: &AwGlyph, g2: &AwGlyph) -> Option<f64> {
    let lo = g1.imin_y.max(g2.imin_y);
    let hi = g1.imax_y.min(g2.imax_y);
    if hi < lo {
        return None;
    }
    let mut smallest = 0x7fff as f64;
    for j in lo..hi {
        let tot = (g2.left[(j - g2.imin_y) as usize] as i32 - g1.right[(j - g1.imin_y) as usize] as i32) as f64;
        if tot < smallest {
            smallest = tot;
        }
    }
    (smallest != 0x7fff as f64).then_some(smallest)
}

/// `ak2_figure_touch`.
fn figure_touch(font: &Font, aw: &Aw, g1: &AwGlyph, g2: &AwGlyph) -> i32 {
    match closest(g1, g2) {
        None => (-box_gap(font, g1, g2)) as i32,
        Some(s) => (aw.desired_separation as f64 - (s + box_gap(font, g1, g2))) as i32,
    }
}

/// `ak2_figure_kernclass`: the mean over every pair of members.
fn figure_kernclass(font: &Font, aw: &mut Aw, glyphs: &[AwGlyph], c1: &[usize], c2: &[usize]) -> i32 {
    let (mut tot, mut cnt) = (0.0f64, 0.0f64);
    for &h in c1 {
        for &i in c2 {
            let sub = aw.separation(&glyphs[h], &glyphs[i]) as f64;
            tot += box_gap(font, &glyphs[h], &glyphs[i]) + sub;
            cnt += 1.0;
        }
    }
    if cnt == 0.0 {
        return 0;
    }
    tot /= cnt;
    (aw.desired_separation as f64 - tot) as i32
}

/// `ak2_figure_touchclass`: the closest approach over every pair.
fn figure_touchclass(font: &Font, aw: &Aw, glyphs: &[AwGlyph], c1: &[usize], c2: &[usize]) -> i32 {
    let mut smallest = 0x7fff as f64;
    for &h in c1 {
        for &i in c2 {
            let (g1, g2) = (&glyphs[h], &glyphs[i]);
            let gap = box_gap(font, g1, g2);
            match closest(g1, g2) {
                None => {
                    if smallest < -gap {
                        smallest = -gap;
                    }
                }
                Some(s) => {
                    if s + gap < smallest {
                        smallest = s + gap;
                    }
                }
            }
        }
    }
    if smallest == 0x7fff as f64 {
        return 0;
    }
    (aw.desired_separation as f64 - smallest) as i32
}

fn is_r2l(font: &Font, lookup: usize) -> bool {
    font.lookups[lookup].flags.iter().any(|f| f == "right_to_left")
}

/// A pair positioning subtable's own pairs and where they live: the
/// font's kerning for a kerning-backed subtable, its rules otherwise.
struct PairTable {
    lookup: usize,
    sub: usize,
    backed: bool,
    vertical: bool,
}

impl PairTable {
    fn new(font: &Font, lookup: usize, sub: usize) -> Self {
        let lk = &font.lookups[lookup];
        let st = &lk.subtables[sub];
        PairTable { lookup, sub, backed: st.kerning && st.kern_class.is_none(), vertical: st.vertical || lk.features.iter().any(|(t, _)| t == "vkrn") }
    }

    fn rule(&self, glyph: String, other: String, v: i32) -> Rule {
        Rule::Pair { glyph, other, first: if self.vertical { [0, 0, 0, v] } else { [0, 0, v, 0] }, second: [0; 4] }
    }

    fn kerning<'a>(&self, font: &'a mut Font) -> &'a mut crate::kerning::Kerning {
        if self.vertical { &mut font.vkerning } else { &mut font.kerning }
    }

    /// Drops the subtable's kerns `gone` accepts. Pairs that move more than
    /// the first glyph's advance are FontForge PSTs, which kerning leaves.
    fn remove(&self, font: &mut Font, gone: impl Fn(&str, &str) -> bool) {
        let vertical = self.vertical;
        let kern = move |r: &Rule| match r {
            Rule::Pair { glyph, other, first, second } if *second == [0; 4] && (if vertical { first[..3] == [0; 3] } else { first[0] == 0 && first[1] == 0 && first[3] == 0 }) => Some((glyph.clone(), other.clone())),
            _ => None,
        };
        if self.backed {
            let current: Vec<(String, String)> = crate::lookups::kerning_rules(font, self.lookup, self.sub).iter().filter_map(kern).filter(|(l, r)| gone(l, r)).collect();
            let k = self.kerning(font);
            current.iter().for_each(|(l, r)| k.set(l, r, None));
        }
        font.lookups[self.lookup].subtables[self.sub].rules.retain(|r| kern(r).is_none_or(|(l, o)| !gone(&l, &o)));
    }

    /// Adds kerns so each glyph lists them first, `pairs[0]` foremost. A
    /// binary font's own rules are kept in file order and listed newest
    /// first (as parsettfatt.c prepends), so there they go at the end.
    fn prepend(&self, font: &mut Font, mut pairs: Vec<(String, String, i32)>) {
        if self.backed {
            let k = self.kerning(font);
            pairs.iter().for_each(|(l, r, v)| k.set(l, r, Some(*v as f64)));
        }
        let at_end = !self.backed && matches!(font.source, crate::Source::Binary { .. });
        if at_end {
            pairs.reverse();
        }
        let rules: Vec<Rule> = pairs.into_iter().map(|(l, r, v)| self.rule(l, r, v)).collect();
        let list = &mut font.lookups[self.lookup].subtables[self.sub].rules;
        let at = if at_end { list.len() } else { 0 };
        list.splice(at..at, rules);
    }
}

/// Where `left` already kerns against `right` in any subtable: FontForge
/// keeps one kern list per glyph, whatever the subtable.
fn existing_kern(font: &Font, left: &str, right: &str) -> Option<(Option<(usize, usize, usize)>, i32)> {
    if let Some(v) = font.kerning.get(left, right) {
        return Some((None, v.round() as i32));
    }
    font.lookups.iter().enumerate().filter(|(_, l)| l.kind == "gpos_pair").find_map(|(li, l)| {
        l.subtables.iter().enumerate().filter(|(_, s)| !s.kerning && !s.vertical).find_map(|(si, s)| {
            s.rules.iter().position(|r| matches!(r, Rule::Pair { glyph, other, first: [0, 0, _, 0], second: [0, 0, 0, 0] } if glyph == left && other == right)).map(|ri| match &s.rules[ri] {
                Rule::Pair { first, .. } => (Some((li, si, ri)), first[2]),
                _ => unreachable!(),
            })
        })
    })
}

/// FontForge's `AutoKern2`: kerns every glyph of `left` against every
/// glyph of `right` into a pair positioning subtable, replacing the
/// subtable's pairs between them. Kerns smaller than `min_kern` are
/// dropped; `touch` kerns until the closest approach is `separation`;
/// `only_closer` keeps only tightening kerns. A `chunk_height` of 0 or
/// less means 0.5% of the em. A separation of 0 without `touch` takes
/// FontForge's default for a subtable with no settings: 15% of the em.
#[allow(clippy::too_many_arguments)]
pub fn auto_kern2(font: &mut Font, left: &[usize], right: &[usize], lookup: usize, sub: usize, separation: i32, min_kern: i32, touch: bool, only_closer: bool, chunk_height: i32, hook: Option<SeparationHook>) {
    let chunk_height = if chunk_height <= 0 { em(font) / 200 } else { chunk_height }.max(1);
    let separation = if separation == 0 && !touch { 15 * em(font) / 100 } else { separation };
    let mut aw = Aw::new(font, chunk_height, separation, false, hook);
    let lefts: HashSet<usize> = left.iter().copied().collect();
    let rights: HashSet<usize> = right.iter().copied().collect();
    let (glyphs, _) = measure(font, &aw, &lefts.union(&rights).copied().collect());
    let table = PairTable::new(font, lookup, sub);
    let right_names: HashSet<String> = rights.iter().map(|&i| font.glyphs[i].name.clone()).collect();
    let left_names: HashSet<String> = lefts.iter().map(|&i| font.glyphs[i].name.clone()).collect();
    table.remove(font, |l, r| left_names.contains(l) && right_names.contains(r));
    let l2r = !is_r2l(font, lookup);
    let mut made: Vec<(String, String, i32)> = Vec::new();
    for g1 in glyphs.iter().filter(|g| lefts.contains(&g.glyph.unwrap())) {
        for g2 in glyphs.iter().filter(|g| rights.contains(&g.glyph.unwrap())) {
            let mut kern = if touch {
                figure_touch(font, &aw, g1, g2)
            } else {
                let k = figure_kern(font, &mut aw, g1, g2);
                if k < min_kern && k > -min_kern { 0 } else { k }
            };
            if only_closer && kern > 0 {
                kern = 0;
            }
            if kern != 0 {
                let (a, b) = (&font.glyphs[g1.glyph.unwrap()].name, &font.glyphs[g2.glyph.unwrap()].name);
                made.push(if l2r { (a.clone(), b.clone(), kern) } else { (b.clone(), a.clone(), kern) });
            }
        }
    }
    // FontForge pushes each pair onto the front of its glyph's list.
    made.reverse();
    table.prepend(font, made);
    crate::lookups::sync(font);
}

/// FontForge's `AutoKern2NewClass`: the offset for every pair of left and
/// right classes (`[left * right.len() + right]`), from the mean of their
/// members' kerns, or the closest approach with `touch`.
#[allow(clippy::too_many_arguments)]
pub fn auto_kern2_new_class(font: &Font, left: &[Vec<String>], right: &[Vec<String>], separation: i32, min_kern: i32, touch: bool, only_closer: bool, chunk_height: i32, hook: Option<SeparationHook>) -> Vec<i32> {
    let chunk_height = if chunk_height <= 0 { em(font) / 200 } else { chunk_height }.max(1);
    let mut aw = Aw::new(font, chunk_height, separation, false, hook);
    let members = |classes: &[Vec<String>]| -> Vec<Vec<usize>> { classes.iter().map(|c| c.iter().filter_map(|n| font.index_of(n)).collect()).collect() };
    let (lc, rc) = (members(left), members(right));
    let wanted: HashSet<usize> = lc.iter().chain(&rc).flatten().copied().collect();
    let (glyphs, pos) = measure(font, &aw, &wanted);
    // A member too big to measure ends its class's list, as the -1 it
    // gets in the C ends the array.
    let positions = |c: &[Vec<usize>]| -> Vec<Vec<usize>> { c.iter().map(|m| m.iter().map_while(|&i| pos[i]).collect()).collect() };
    let (il, ir) = (positions(&lc), positions(&rc));
    il.iter()
        .flat_map(|a| ir.iter().map(move |b| (a, b)))
        .map(|(a, b)| {
            let mut kern = if touch {
                figure_touchclass(font, &aw, &glyphs, a, b)
            } else {
                let k = figure_kernclass(font, &mut aw, &glyphs, a, b);
                if k < min_kern && k > -min_kern { 0 } else { k }
            };
            if kern > 0 && only_closer {
                kern = 0;
            }
            kern
        })
        .collect()
}

/// FontForge's `AutoKern2BuildClasses`: groups `left` and `right` glyphs
/// into classes of glyphs whose visual separations against the other side
/// differ by less than `good_enough` (-1 for 1% of the em), then kerns the
/// classes when `autokern` is set. Class 0 is empty. A right-to-left
/// lookup gets the right glyphs' classes first. A separation of 0
/// without `touching` takes the default for a subtable with no settings,
/// 15% of the em, and kerns.
#[allow(clippy::too_many_arguments)]
pub fn auto_kern2_build_classes(font: &Font, left: &[usize], right: &[usize], r2l: bool, separation: i32, min_kern: i32, touching: bool, only_closer: bool, autokern: bool, good_enough: f64, hook: Option<SeparationHook>) -> KernClass {
    let good_enough = if good_enough == -1.0 { em(font) as f64 / 100.0 } else { good_enough };
    let (separation, autokern) = if separation == 0 && !touching { (15 * em(font) / 100, true) } else { (separation, autokern) };
    let chunk_height = (em(font) / 200).max(1);
    let mut hook = hook;
    let (vs, lok, rok) = {
        let mut aw = Aw::new(font, chunk_height, separation, false, hook.as_mut().map(|h| &mut **h as SeparationHook));
        let wanted: HashSet<usize> = left.iter().chain(right).copied().collect();
        let (glyphs, pos) = measure(font, &aw, &wanted);
        let rcnt = right.len();
        let mut vs = vec![0i32; left.len() * rcnt];
        left.iter().enumerate().for_each(|(i, &l)| {
            if let Some(me) = pos[l] {
                right.iter().enumerate().for_each(|(j, &r)| {
                    if let Some(other) = pos[r] {
                        vs[i * rcnt + j] = aw.separation(&glyphs[me], &glyphs[other]);
                    }
                })
            }
        });
        let lok: Vec<bool> = left.iter().map(|&i| pos[i].is_some()).collect();
        let rok: Vec<bool> = right.iter().map(|&i| pos[i].is_some()).collect();
        (vs, lok, rok)
    };
    let good_enough = good_enough * good_enough;
    let (lcnt, rcnt) = (left.len(), right.len());
    // Glyphs join the class of the first earlier glyph whose separations
    // are close enough; `stride`/`step` walk one glyph's row or column.
    let group = |glyphs: &[usize], ok: &[bool], n: usize, other: usize, at: &dyn Fn(usize, usize) -> i32| -> Vec<Vec<String>> {
        let mut used = vec![0usize; n];
        let mut classes: Vec<Vec<String>> = vec![Vec::new()];
        for i in 0..n {
            if !ok[i] || used[i] != 0 {
                continue;
            }
            let class = classes.len();
            used[i] = class;
            for j in i + 1..n {
                if ok[j] && used[j] == 0 {
                    let totdiff: i64 = (0..other).map(|k| {
                        let d = (at(i, k) - at(j, k)) as i64;
                        d * d
                    }).sum();
                    if (totdiff as f64 / other as f64) < good_enough {
                        used[j] = class;
                    }
                }
            }
            classes.push((i..n).filter(|&j| used[j] == class).map(|j| font.glyphs[glyphs[j]].name.clone()).collect());
        }
        classes
    };
    let firsts = group(left, &lok, lcnt, rcnt, &|i, k| vs[i * rcnt + k]);
    let seconds = group(right, &rok, rcnt, lcnt, &|i, k| vs[k * rcnt + i]);
    let offsets = if autokern {
        auto_kern2_new_class(font, &firsts, &seconds, separation, min_kern, touching, only_closer, chunk_height, hook)
    } else {
        vec![0; firsts.len() * seconds.len()]
    };
    if !r2l {
        return KernClass { first: firsts, second: seconds, offsets };
    }
    let (fc, sc) = (firsts.len(), seconds.len());
    let mut t = vec![0; fc * sc];
    (0..fc).for_each(|i| (0..sc).for_each(|j| t[j * fc + i] = offsets[i * sc + j]));
    KernClass { first: seconds, second: firsts, offsets: t }
}

// ------------------------------------------------------------ autowidth.c (scripting AutoKern)

/// `SCWorthOutputting`.
pub fn worth_outputting(font: &Font, i: usize) -> bool {
    let g = &font.glyphs[i];
    let width_set = g.lib.get(&format!("{}widthset", crate::ATTR_PREFIX)).and_then(plist::Value::as_boolean) != Some(false);
    !font.outline(i).is_empty() || g.image.is_some() || width_set || !g.anchors.is_empty() || !font.used_by(&g.name).is_empty()
}

/// `SFFindExistingSlot` by code point: the last glyph with it, if worth
/// outputting.
fn find_existing(font: &Font, u: u32) -> Option<usize> {
    let c = char::from_u32(u)?;
    let i = font.glyphs.iter().rposition(|g| g.unicodes.contains(&c))?;
    worth_outputting(font, i).then_some(i)
}

/// `SFGuessItalicAngle`: the slant of the left edge of the first serif
/// capital of IBDEFHKLNPR, in degrees (0 when within a degree of upright).
/// `bounds` is SplineCharFindBounds as (miny, maxy).
pub(crate) fn guess_italic_angle(font: &Font, bounds: impl Fn(usize) -> (f64, f64)) -> f64 {
    let Some(si) = "IBDEFHKLNPR".chars().find_map(|c| find_existing(font, c as u32)) else { return 0.0 };
    let (miny, maxy) = bounds(si);
    let r#as = maxy - miny;
    let shape = Shape::of(font, si, Layer::Fore);
    let topx = min_x_at_y(&shape, 2.0 * r#as / 3.0 + miny).0;
    let bottomx = min_x_at_y(&shape, r#as / 3.0 + miny).0;
    if topx == bottomx {
        return 0.0;
    }
    let angle = (r#as / 3.0).atan2(topx - bottomx) * 180.0 / std::f64::consts::PI - 90.0;
    if angle < 1.0 && angle > -1.0 { 0.0 } else { angle }
}

/// The font parameters `AW_FindFontParameters` derives that kerning uses.
struct WidthInfo {
    spacing: f64,
    decimation: f64,
    serifsize: f64,
    seriflength: f64,
    caph: f64,
    descent: f64,
    xheight: f64,
    serifs: [[i32; 2]; 4],
    threshold: i32,
    layer: Layer,
}

/// `SplineFindMinXAtY`.
fn spline_min_x_at_y(sp: &Spline, y: f64, min: f64) -> f64 {
    let ys = [sp.from[1], sp.next[1], sp.to[1], sp.prev[1]];
    if ys.iter().all(|v| y > *v) || ys.iter().all(|v| y < *v) {
        return min;
    }
    if min != NOTREACHED && [sp.from[0], sp.next[0], sp.to[0], sp.prev[0]].iter().all(|v| min <= *v) {
        return min;
    }
    let mut min = min;
    let (t1, t2) = find_extrema(&sp.s[1]);
    let mut tbase = 0.0;
    let try_t = |t: f64, min: &mut f64| {
        if (0.0..=1.0).contains(&t) {
            let val = sp.s[0].at(t);
            if *min == NOTREACHED || val < *min {
                *min = val;
            }
        }
    };
    if t1 != -1.0 {
        try_t(spline_solve(&sp.s[1], 0.0, t1, y), &mut min);
        tbase = t1;
    }
    if t2 != -1.0 {
        try_t(spline_solve(&sp.s[1], tbase, t2, y), &mut min);
        tbase = t2;
    }
    try_t(spline_solve(&sp.s[1], tbase, 1.0, y), &mut min);
    min
}

/// `SCFindMinXAtY` and `SCIsMinXAtYCurved`: the leftmost x at height `y`,
/// and whether a curve gives it. Only references' splines can report a
/// curve, as in the C.
fn min_x_at_y(shape: &Shape, y: f64) -> (f64, bool) {
    let mut min = shape.own.iter().flat_map(|p| &p.splines).fold(NOTREACHED, |m, s| spline_min_x_at_y(s, y, m));
    let mut curved = false;
    shape.refs.iter().flatten().flat_map(|p| &p.splines).for_each(|s| {
        let m = spline_min_x_at_y(s, y, min);
        if m != min {
            min = m;
            curved = !s.known_linear;
        }
    });
    (min, curved)
}

impl WidthInfo {
    /// `AW_FindFontParameters`, as far as kerning needs it.
    fn find(font: &Font, layer: Layer) -> WidthInfo {
        let em = em(font);
        let caps = [(0x41, 0x5a), (0x391, 0x3a9), (0x40f, 0x418), (0x41a, 0x42f)];
        let found: Vec<usize> = caps.iter().flat_map(|&(a, b)| (a..=b).filter_map(|u| find_existing(font, u))).take(5).collect();
        let caph = if found.is_empty() { font.info.typo_ascender as f64 } else { found.iter().map(|&i| quick_bounds(font, i).max_y).sum::<f64>() / found.len() as f64 };
        let descent = [0x70, 0x71, 0x67, 0x79, 0x6a, 0x3c8, 0x3b7, 0x3b3, 0x3b2, 0x3b6, 0x3bc, 0x3be, 0x3c1, 0x3c6, 0x444, 0x443, 0x458, 0x434];
        let ds = descent.iter().find_map(|&u| find_existing(font, u)).map_or(font.info.typo_descender as f64, |i| quick_bounds(font, i).min_y);
        let xheight = [0x78, 0x75, 0x76, 0x77, 0x79, 0x7a, 0x3b3, 0x3b9, 0x3ba, 0x3bc, 0x3bd, 0x3c0, 0x3c4, 0x3c5, 0x3c7, 0x3c8, 0x432, 0x433, 0x436, 0x438, 0x43a, 0x43d, 0x43f, 0x442, 0x443, 0x445, 0x446, 0x447, 0x448, 0x449];
        let xs: Vec<usize> = xheight.iter().filter_map(|&u| find_existing(font, u)).take(5).collect();
        let xh = if xs.is_empty() { 3.0 * caph / 4.0 } else { xs.iter().map(|&i| quick_bounds(font, i).max_y).sum::<f64>() / xs.len() as f64 };
        let easyserif = [0x49, 0x42, 0x44, 0x45, 0x46, 0x48, 0x4b, 0x4c, 0x4e, 0x50, 0x52, 0x399, 0x406, 0x392, 0x393, 0x395, 0x397, 0x39a, 0x3a0, 0x3a1, 0x40a, 0x412, 0x413, 0x415, 0x41a, 0x41d, 0x41f, 0x420, 0x428];
        let mut seriflength = 0.0;
        let mut serifsize = match easyserif.iter().find_map(|&u| find_existing(font, u)) {
            None => 0.06 * em as f64,
            Some(si) => {
                let shape = Shape::of(font, si, layer);
                let at = |y: f64| min_x_at_y(&shape, y).0;
                let topx = at(2.0 * caph / 3.0);
                let bottomx = at(caph / 3.0);
                let bb = quick_bounds(font, si);
                let (mut ytop, mut ybottom) = (caph / 2.0, bb.min_y);
                let stemx = at(ytop);
                let (ca, yorig, slack) = if topx == bottomx { (0.0, 0.0, 1.0) } else { ((caph / 3.0).atan2(topx - bottomx).cos(), ytop, 4.0) };
                while ytop - ybottom >= 0.5 {
                    let y = (ytop + ybottom) / 2.0;
                    let testx = (yorig - y).mul_add(ca, at(y));
                    if testx + slack >= stemx {
                        ytop = y;
                    } else {
                        ybottom = y;
                    }
                }
                // A curved stem is a script style: no simple serifs.
                let mut size = if ytop <= bb.min_y + 0.5 || min_x_at_y(&shape, caph / 2.0).1 {
                    0.0
                } else if ytop > caph / 4.0 {
                    0.0
                } else {
                    ytop - bb.min_y
                };
                if size != 0.0 {
                    let y = size / 4.0 + bb.min_y;
                    let testx = at(y);
                    if testx == NOTREACHED {
                        size = 0.0;
                    } else {
                        seriflength = stemx - (yorig - y).mul_add(ca, testx);
                        if seriflength < (em / 200) as f64 {
                            size = 0.0;
                        }
                    }
                }
                size
            }
        };
        serifsize = rint(serifsize);
        if seriflength > 0.1 * em as f64 || serifsize < 0.0 {
            seriflength = 0.0;
            serifsize = 0.0;
        }
        let decimation = if caph <= 1.0 { 10.0 } else { caph / 60.0 };
        let serifs = if serifsize == 0.0 {
            [[NOTREACHED as i32; 2]; 4]
        } else {
            let z = |v: f64| rint(v / decimation) as i32;
            [[z(ds), z(ds + serifsize)], [0, z(serifsize)], [z(xh - serifsize), z(xh)], [z(caph - serifsize), z(caph)]]
        };
        WidthInfo { spacing: 0.0, decimation, serifsize, seriflength, caph, descent: ds, xheight: xh, serifs, threshold: 0, layer }
    }

    /// `AW_ScriptSerifChecker`: serifs only for Latin, Greek and Cyrillic.
    fn serif_checker(&mut self, first: Option<char>) {
        let u = first.map_or(-1, |c| c as i64);
        if !((0x41..0x530).contains(&u) || (0x1d00..0x2000).contains(&u)) {
            self.serifsize = 0.0;
            self.seriflength = 0.0;
            self.serifs = [[NOTREACHED as i32; 2]; 4];
        }
    }
}

/// `struct charone`.
struct CharOne {
    index: usize,
    lbearing: f64,
    rmax: f64,
    baseserif: usize,
    lefttops: usize,
    righttops: usize,
    base: i32,
    top: i32,
    ledge: Vec<i16>,
    redge: Vec<i16>,
}

impl CharOne {
    /// `SCFindEdges`.
    fn new(font: &Font, index: usize, wi: &WidthInfo) -> CharOne {
        let bb = quick_conservative_bounds(font, index);
        let base = rint(bb.min_y / wi.decimation) as i32;
        let top = rint(bb.max_y / wi.decimation) as i32;
        let n = (top - base + 1).max(0) as usize;
        let mut ch = CharOne { index, lbearing: NOTREACHED, rmax: NOTREACHED, baseserif: 0, lefttops: 0, righttops: 0, base, top, ledge: vec![NOTREACHED as i16; n], redge: vec![NOTREACHED as i16; n] };
        let shape = Shape::of(font, index, wi.layer);
        shape.all().flat_map(|p| &p.splines).for_each(|s| ch.spline_edges(s, wi));
        ch.ledge.iter().filter(|v| **v as f64 != NOTREACHED).for_each(|&v| {
            if ch.lbearing == NOTREACHED || (v as f64) < ch.lbearing {
                ch.lbearing = v as f64;
            }
        });
        ch.redge.iter().filter(|v| **v as f64 != NOTREACHED).for_each(|&v| {
            if ch.rmax == NOTREACHED || v as f64 > ch.rmax {
                ch.rmax = v as f64;
            }
        });
        // An accented letter takes the serif zones of its base letter.
        let g = &font.glyphs[index];
        let mut sc = index;
        if wi.layer == Layer::Fore {
            for _ in 0..16 {
                if font.glyphs[sc].components.is_empty() {
                    break;
                }
                let Some(r) = g.components.iter().filter_map(|c| font.index_of(&c.base)).find(|&r| is_alpha(font.glyphs[r].unicode())) else { break };
                if r == sc {
                    break;
                }
                sc = r;
            }
        }
        let bb = quick_bounds(font, index);
        if font.glyphs[sc].unicode() == Some('k') {
            (ch.baseserif, ch.lefttops, ch.righttops) = (1, 3, 2);
        } else {
            ch.baseserif = (bb.min_y >= 0.0 || -bb.min_y < -wi.descent / 2.0) as usize;
            ch.lefttops = if bb.max_y <= wi.xheight || bb.max_y - wi.xheight < wi.caph - bb.max_y { 2 } else { 3 };
            ch.righttops = ch.lefttops;
        }
        ch
    }

    /// `PtFindEdges`; the edges are shorts.
    fn point(&mut self, x: f64, y: f64, wi: &WidthInfo) {
        if self.ledge.is_empty() {
            return;
        }
        let mut i = rint(y / wi.decimation) as i32;
        if i > self.top {
            i = self.top;
        }
        i -= self.base;
        let i = i.max(0) as usize;
        if self.ledge[i] as f64 == NOTREACHED || x < self.ledge[i] as f64 {
            self.ledge[i] = x as i16;
        }
        if self.redge[i] as f64 == NOTREACHED || x > self.redge[i] as f64 {
            self.redge[i] = x as i16;
        }
    }

    /// `SplineFindEdges`: end points, x extrema, then samples.
    fn spline_edges(&mut self, s: &Spline, wi: &WidthInfo) {
        self.point(s.to[0], s.to[1], wi);
        self.point(s.from[0], s.from[1], wi);
        let (t1, t2) = find_extrema(&s.s[0]);
        [t1, t2].into_iter().filter(|t| *t != -1.0).for_each(|t| self.point(s.s[0].at(t), s.s[1].at(t), wi));
        let ys = [s.from[1], s.next[1], s.prev[1], s.to[1]];
        let (ymin, ymax) = ys.iter().fold((ys[0], ys[0]), |(a, b), v| (a.min(*v), b.max(*v)));
        if ymin != ymax {
            let toff = wi.decimation / (2.0 * (ymax - ymin));
            let mut t = toff;
            while t < 1.0 {
                self.point(s.s[0].at(t), s.s[1].at(t), wi);
                t += toff;
            }
        }
    }
}

/// `PairFindDistance`: the pair's visual spacing, as a short.
fn pair_visual(l: &CharOne, r: &CharOne, wi: &WidthInfo, em: i32) -> i16 {
    let mut fudgerange = rint(wi.caph / (20.0 * wi.decimation)) as i32;
    if wi.serifsize != 0.0 {
        fudgerange = rint(wi.caph / (30.0 * wi.decimation)) as i32;
    }
    let base = l.base.max(r.base) - fudgerange;
    let top = l.top.min(r.top) + fudgerange;
    let in_serif = |i: i32, zone: usize| i >= wi.serifs[zone][0] && i <= wi.serifs[zone][1];
    let mut distances: Vec<i16> = Vec::new();
    let mut min = NOTREACHED;
    let mut wasserif = false;
    for i in base..=top {
        let mut d = NOTREACHED;
        if i >= l.base && i <= l.top && l.redge[(i - l.base) as usize] as f64 != NOTREACHED {
            let mut wasseriff = false;
            for j in i - fudgerange..=i + fudgerange {
                if j >= r.base && j <= r.top && r.ledge[(j - r.base) as usize] as f64 != NOTREACHED {
                    let temp = r.ledge[(j - r.base) as usize] as f64 - r.lbearing + l.rmax - l.redge[(i - l.base) as usize] as f64;
                    if d == NOTREACHED || temp < d {
                        d = temp;
                        wasseriff = in_serif(i, l.baseserif) || in_serif(i, l.lefttops) || in_serif(j, r.baseserif) || in_serif(j, r.righttops);
                    }
                }
            }
            if d != NOTREACHED && (min == NOTREACHED || min > d) {
                min = d;
                wasserif = wasseriff;
            }
        }
        distances.push(d as i16);
    }
    if min == NOTREACHED {
        return 0;
    }
    let fudge = (em / 100) as f64;
    let near: Vec<f64> = distances.iter().map(|d| *d as f64).filter(|d| *d != NOTREACHED && *d <= min + fudge).collect();
    let mut visual = if near.is_empty() { min as i16 } else { ((min + near.iter().sum::<f64>() / near.len() as f64) / 2.0) as i16 };
    if !wasserif {
        visual = (visual as f64 - wi.seriflength / 2.0) as i16;
    }
    visual
}

/// Reads a kern pair file for `AW_ReadKernPairFile`: lines of two
/// characters (bytes as Latin-1, or UCS-2 after a byte order mark; `U+XXXX`
/// spells any character). Returns the first characters in order, each with
/// its sorted second characters.
fn read_kern_pairs(path: &str) -> Option<Vec<(u32, Vec<u32>)>> {
    let Ok(data) = std::fs::read(path) else {
        eprintln!("Couldn't open file {path}");
        return None;
    };
    let (units, _) = match data.get(..2) {
        Some([0xfe, 0xff]) => (data[2..].chunks(2).map(|c| ((c[0] as u32) << 8) | *c.get(1).unwrap_or(&0) as u32).collect::<Vec<u32>>(), 1),
        Some([0xff, 0xfe]) => (data[2..].chunks(2).map(|c| ((*c.get(1).unwrap_or(&0) as u32) << 8) | c[0] as u32).collect(), 2),
        _ => (data.iter().map(|&b| b as u32).collect(), 0),
    };
    let mut sets: Vec<(u32, Vec<u32>)> = Vec::new();
    let text: Vec<u32> = units.iter().map(|&u| if u == '\r' as u32 { '\n' as u32 } else { u }).collect();
    text.split(|u| *u == '\n' as u32).for_each(|line| {
        let mut line: Vec<u32> = line.iter().take(299).copied().collect();
        let hex = |u: u32| char::from_u32(u).and_then(|c| c.to_digit(16));
        let mut i = 0;
        while i < line.len() {
            if (line[i] == 'U' as u32 || line[i] == 'u' as u32) && line.get(i + 1) == Some(&('+' as u32)) && (2..6).all(|k| line.get(i + k).and_then(|u| hex(*u)).is_some()) {
                let v = (2..6).fold(0, |acc, k| (acc << 4) + hex(line[i + k]).unwrap());
                line.splice(i..i + 6, [v]);
            }
            i += 1;
        }
        if line.len() != 2 {
            return;
        }
        let at = sets.iter().position(|(c, _)| *c >= line[0]).unwrap_or(sets.len());
        if sets.get(at).is_none_or(|(c, _)| *c != line[0]) {
            sets.insert(at, (line[0], Vec::new()));
        }
        let seconds = &mut sets[at].1;
        let j = seconds.iter().position(|c| *c >= line[1]).unwrap_or(seconds.len());
        if seconds.get(j) != Some(&line[1]) {
            seconds.insert(j, line[1]);
        }
    });
    Some(sets)
}

/// FontForge's `AutoKernScript`, the scripting `AutoKern(spacing,
/// threshold, subtable[, kernfile])`: kerns the selected glyphs (at most
/// 300) against each other, or the pairs a kern file lists, so each pair
/// is `spacing` apart, dropping kerns under `threshold`. An existing kern
/// between two glyphs is updated wherever it lives; new ones go into the
/// subtable. Returns false when there is nothing to kern.
///
/// The C leaves the layer of its measurements at 0, the background, so
/// glyphs are measured from their background outlines; with none, a
/// pair's kern is `spacing` less the left glyph's width.
pub fn auto_kern_script(font: &mut Font, selected: &[bool], spacing: i32, threshold: i32, lookup: usize, sub: usize, kernfile: Option<&str>) -> bool {
    let mut wi = WidthInfo::find(font, Layer::Back);
    if spacing > -em(font) {
        wi.spacing = spacing as f64;
    }
    wi.threshold = threshold;
    let drawn = |font: &Font, i: usize| match wi.layer {
        Layer::Back => !font.glyphs[i].background.is_empty(),
        Layer::Fore => !Shape::of(font, i, Layer::Fore).is_empty(),
    };
    // Left and right glyphs, and the pairs as (left, right) positions.
    let (lefts, rights, pairs): (Vec<usize>, Vec<usize>, Vec<(usize, usize)>) = match kernfile {
        None => {
            let list: Vec<usize> = (0..font.glyphs.len()).filter(|&i| selected.get(i).copied().unwrap_or(false) && worth_outputting(font, i)).take(300).collect();
            if list.is_empty() {
                return false;
            }
            let n = list.len();
            (list.clone(), list, (0..n).flat_map(|i| (0..n).map(move |j| (i, j))).collect())
        }
        Some(path) => {
            let Some(sets) = read_kern_pairs(path) else { return false };
            let slot = |u: u32| find_existing(font, u).filter(|&i| drawn(font, i));
            let lefts: Vec<(usize, &Vec<u32>)> = sets.iter().filter_map(|(c, seconds)| Some((slot(*c)?, seconds))).collect();
            let mut rights: Vec<usize> = Vec::new();
            let mut right_chars: Vec<u32> = Vec::new();
            lefts.iter().flat_map(|(_, s)| s.iter()).for_each(|&c| {
                if !right_chars.contains(&c) {
                    right_chars.push(c);
                    if let Some(i) = slot(c) {
                        rights.push(i);
                    }
                }
            });
            if lefts.is_empty() || rights.is_empty() {
                eprintln!("No Kern Pairs: No kerning pairs found in {path}");
                return false;
            }
            let pairs = lefts
                .iter()
                .enumerate()
                .flat_map(|(li, (_, seconds))| seconds.iter().filter_map(|c| rights.iter().position(|&r| font.glyphs[r].unicode().map(|u| u as u32) == Some(*c))).map(move |ri| (li, ri)).collect::<Vec<_>>())
                .collect();
            (lefts.into_iter().map(|(i, _)| i).collect(), rights, pairs)
        }
    };
    wi.serif_checker(font.glyphs[lefts[0]].unicode());
    let lchars: Vec<CharOne> = lefts.iter().map(|&i| CharOne::new(font, i, &wi)).collect();
    let rchars: Vec<CharOne> = rights.iter().map(|&i| CharOne::new(font, i, &wi)).collect();
    let em = em(font);
    let table = PairTable::new(font, lookup, sub);
    // FontForge prepends each new kern to its left glyph's list.
    let mut made: Vec<(String, String, i32)> = Vec::new();
    pairs.iter().for_each(|&(li, ri)| {
        let (l, r) = (&lchars[li], &rchars[ri]);
        let visual = pair_visual(l, r, &wi, em) as f64;
        let mut diff = rint(wi.spacing - (font.glyphs[l.index].advance as f64 - l.rmax + r.lbearing + visual)) as i32;
        if wi.threshold != 0 && diff > -wi.threshold && diff < wi.threshold {
            diff = 0;
        }
        let (ln, rn) = (font.glyphs[l.index].name.clone(), font.glyphs[r.index].name.clone());
        match existing_kern(font, &ln, &rn) {
            Some((at, off)) => {
                if off != diff {
                    match at {
                        None => font.kerning.set(&ln, &rn, Some(diff as f64)),
                        Some((li, si, ri)) => {
                            if let Rule::Pair { first, .. } = &mut font.lookups[li].subtables[si].rules[ri] {
                                first[2] = diff;
                            }
                        }
                    }
                }
            }
            None if diff != 0 => {
                if made.iter().any(|(a, b, _)| *a == ln && *b == rn) {
                    return;
                }
                made.push((ln, rn, diff));
            }
            None => {}
        }
    });
    made.reverse();
    table.prepend(font, made);
    crate::lookups::sync(font);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outline::{Contour, Point, PointType};

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Contour {
        Contour { points: [(x0, y0), (x0, y1), (x1, y1), (x1, y0)].iter().map(|&(x, y)| Point::new(x, y, PointType::Line)).collect() }
    }

    #[test]
    fn spaces_flat_glyphs_evenly_and_kerns_toward_the_separation() {
        let mut font = Font::blank(std::path::PathBuf::from("/tmp/aw.ufo"));
        let (h, l) = (font.index_of("H").unwrap(), font.index_of("L").unwrap());
        font.glyphs[h].contours = vec![rect(30.0, 0.0, 130.0, 700.0), rect(400.0, 0.0, 500.0, 700.0), rect(130.0, 300.0, 400.0, 400.0)];
        font.glyphs[l].contours = vec![rect(20.0, 0.0, 120.0, 700.0), rect(120.0, 0.0, 420.0, 100.0)];
        let mut selected = vec![false; font.glyphs.len()];
        selected[h] = true;
        // Two flat-sided glyphs: both sides settle at half the separation.
        auto_width2(&mut font, &selected, 80, 10, 160, 0, 4, None);
        let b = font.bounds(h).unwrap();
        assert_eq!((b.0, font.glyphs[h].advance - b.2), (40.0, 40.0));
        assert_eq!(font.glyphs[h].advance, 550.0);
        // The bands are 1% of the em; a flat edge sits 0 from its box.
        let aw = Aw::new(&font, 10, 80, false, None);
        let shape = Shape::of(&font, l, Layer::Fore);
        let g = aw.glyph(l, &shape, layer_bounds(&shape));
        assert_eq!((g.imin_y, g.imax_y, g.left[5], g.right[5], g.right[50]), (0, 70, 0, 0, -300));
        let (lo, ro) = guess_optical_offset(&font, h, 0, None);
        assert_eq!((lo, ro), (40.0, 40.0));
        // L's open right side (advance 600) kerns it closer to what follows:
        // a gap of 6 to the eye plus 220 between the boxes, against 80. H
        // then L would loosen, which only_closer drops.
        font.lookups.push(crate::lookups::Lookup { name: "kern".into(), kind: "gpos_pair".into(), subtables: vec![crate::lookups::Subtable { name: "k".into(), ..Default::default() }], ..Default::default() });
        auto_kern2(&mut font, &[h, l], &[h, l], 0, 0, 80, 10, false, true, 0, None);
        let rules = &font.lookups[0].subtables[0].rules;
        let kerns: Vec<(&str, &str, i32)> = rules.iter().filter_map(|r| match r {
            Rule::Pair { glyph, other, first: [0, 0, v, 0], .. } => Some((glyph.as_str(), other.as_str(), *v)),
            _ => None,
        }).collect();
        assert_eq!(kerns, [("L", "L", -126), ("L", "H", -146)]);
    }
}
