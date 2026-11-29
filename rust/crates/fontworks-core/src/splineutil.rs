//! FontForge's outline clean-up, ported from splineutil2.c, splineutil.c,
//! splinefit.c and splinechar.c: Add Extrema (SplineCharAddExtrema),
//! Simplify (SplineCharSimplify), Round to Int (SCRound2Int), Round to
//! Cluster (SCRoundToCluster), Canonical Start and Contours, Add
//! Inflections, Balance and Harmonize.
//!
//! The algorithms walk FontForge's linked spline lists and depend on its
//! numeric details (doubles, `RealNear` tolerances, `SplineIsLinear`'s
//! cached flags, the order splines are visited in), so contours become a
//! copy of that structure here: points and splines in arenas with index
//! links where the C has pointers. Freed points and splines just become
//! unreachable.
//!
//! The model keeps a smooth flag but not FontForge's point type, so a
//! smooth point is a tangent when one side has no control point and a
//! curve otherwise. Order 2 points that sit midway between their controls
//! count as implied (FontForge's `ttfindex == 0xffff`), the test FontForge
//! itself uses when it numbers points for saving.

use crate::autowidth::{check_extrema_single_bit, cubic_solve_raw, find_extrema, iterate_spline_solve, real_approx, real_near, rint, spline_solve, within_rounding, Spline1, D_RE_FACTOR};
use crate::font::Glyph;
use crate::outline::{Contour, Point, PointType};

/// An f32 coordinate as the double FontForge parsed from the same text.
fn widen(v: f32) -> f64 {
    if v.fract() == 0.0 { v as f64 } else { v.to_string().parse().unwrap_or(v as f64) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Bp {
    x: f64,
    y: f64,
}

impl Bp {
    fn new(x: f64, y: f64) -> Bp {
        Bp { x, y }
    }
    fn get(self, k: usize) -> f64 {
        if k == 0 { self.x } else { self.y }
    }
    fn set(&mut self, k: usize, v: f64) {
        if k == 0 { self.x = v } else { self.y = v }
    }
    fn sub(self, o: Bp) -> Bp {
        Bp::new(self.x - o.x, self.y - o.y)
    }
    fn add(self, o: Bp) -> Bp {
        Bp::new(self.x + o.x, self.y + o.y)
    }
    fn scale(self, f: f64) -> Bp {
        Bp::new(f * self.x, f * self.y)
    }
    fn dot(self, o: Bp) -> f64 {
        self.x * o.x + self.y * o.y
    }
    fn cross(self, o: Bp) -> f64 {
        self.x * o.y - self.y * o.x
    }
    fn norm(self) -> f64 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    /// NormVec (MakeUTanVec): the unit vector, or zero.
    fn unit(self) -> Bp {
        let len = self.x * self.x + self.y * self.y;
        if len == 0.0 {
            return Bp::default();
        }
        let len = len.sqrt();
        Bp::new(self.x / len, self.y / len)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pt {
    #[default]
    Curve,
    Corner,
    Tangent,
    HvCurve,
}

type Pid = usize;
type Sid = usize;

#[derive(Clone, Debug, Default)]
struct Sp {
    me: Bp,
    nextcp: Bp,
    prevcp: Bp,
    nonextcp: bool,
    noprevcp: bool,
    pointtype: Pt,
    next: Option<Sid>,
    prev: Option<Sid>,
    ticked: bool,
    /// `ttfindex == 0xffff`: an order 2 point implied by its controls.
    implied: bool,
}

impl Sp {
    /// SplinePointCreate (its point type is zero, `pt_curve`).
    fn create(me: Bp) -> Sp {
        Sp { me, nextcp: me, prevcp: me, nonextcp: true, noprevcp: true, ..Default::default() }
    }
}

#[derive(Clone, Debug, Default)]
struct Sl {
    from: Pid,
    to: Pid,
    s: [Spline1; 2],
    order2: bool,
    islinear: bool,
    knownlinear: bool,
    knowncurved: bool,
    isquadratic: bool,
}

#[derive(Clone, Copy, Debug)]
struct Ss {
    first: Pid,
    last: Pid,
}

#[derive(Clone, Copy, Debug, Default)]
struct FitPoint {
    p: Bp,
    t: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct DBounds {
    minx: f64,
    maxx: f64,
    miny: f64,
    maxy: f64,
}

/// A layer of contours as FontForge's spline sets.
struct Splines {
    p: Vec<Sp>,
    s: Vec<Sl>,
    sets: Vec<Option<Ss>>,
    order2: bool,
}

impl Splines {
    // ------------------------------------------------------------ links

    fn sl(&self, s: Option<Sid>) -> &Sl {
        &self.s[s.expect("spline")]
    }
    /// `sp->next->to`.
    fn nto(&self, sp: Pid) -> Pid {
        self.sl(self.p[sp].next).to
    }
    /// `sp->prev->from`.
    fn pfrom(&self, sp: Pid) -> Pid {
        self.sl(self.p[sp].prev).from
    }
    fn set(&self, si: usize) -> Ss {
        self.sets[si].expect("live spline set")
    }
    fn set_mut(&mut self, si: usize) -> &mut Ss {
        self.sets[si].as_mut().expect("live spline set")
    }

    // ------------------------------------------------------- conversion

    /// Contours as spline sets, the way FontForge holds a layer: open
    /// contours start at their first point, closed ones at their first
    /// on-curve point.
    fn from_contours(contours: &[Contour], order2: bool) -> Splines {
        let mut sp = Splines { p: Vec::new(), s: Vec::new(), sets: Vec::new(), order2 };
        contours.iter().for_each(|c| sp.add_contour(c));
        sp
    }

    fn add_contour(&mut self, c: &Contour) {
        if c.points.is_empty() {
            return;
        }
        let closed = c.is_closed();
        let mut pts = c.points.clone();
        if closed {
            match pts.iter().position(Point::on_curve) {
                Some(i) => pts.rotate_left(i),
                None => {
                    // A TrueType loop of controls starts on an implied point.
                    let (a, b) = (pts[pts.len() - 1], pts[0]);
                    pts.insert(0, Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0, PointType::QCurve));
                }
            }
        }
        let implied_start = closed && !c.points.iter().any(Point::on_curve);
        let at = |p: &Point| Bp::new(widen(p.x), widen(p.y));
        let first = self.p.len();
        self.p.push(Sp { implied: implied_start, ..Sp::create(at(&pts[0])) });
        let mut smooth = if implied_start { Vec::new() } else { vec![pts[0].smooth] };
        let mut last = first;
        let mut offs: Vec<Bp> = Vec::new();
        let ends: Vec<usize> = (1..pts.len()).chain(closed.then_some(0)).collect();
        for i in ends {
            let p = &pts[i];
            if !p.on_curve() {
                offs.push(at(p));
                continue;
            }
            let to = if i == 0 && closed {
                first
            } else {
                self.p.push(Sp::create(at(p)));
                smooth.push(p.smooth);
                self.p.len() - 1
            };
            last = self.segment(last, to, &std::mem::take(&mut offs), p.typ == PointType::QCurve);
        }
        // Points FontForge never sees as types: implied ones and the
        // smooth flags, read back per on-curve point in order.
        let mut k = 0;
        let mut cur = first;
        loop {
            if !self.p[cur].implied {
                let sm = smooth.get(k).copied().unwrap_or(false);
                k += 1;
                let (n, pv) = (self.p[cur].next.is_some() && !self.p[cur].nonextcp, self.p[cur].prev.is_some() && !self.p[cur].noprevcp);
                self.p[cur].pointtype = match (sm, n, pv) {
                    (false, ..) => Pt::Corner,
                    (true, true, false) | (true, false, true) => Pt::Tangent,
                    _ => Pt::Curve,
                };
            }
            match self.p[cur].next {
                Some(s) if self.s[s].to != first => cur = self.s[s].to,
                _ => break,
            }
        }
        self.sets.push(Some(Ss { first, last: if closed { first } else { last } }));
    }

    /// One segment of a contour, with the control points before its end.
    fn segment(&mut self, from: Pid, to: Pid, offs: &[Bp], quadratic: bool) -> Pid {
        let o2 = self.order2;
        match offs.len() {
            0 => {
                self.make(from, to, o2);
            }
            _ if o2 || quadratic => {
                // Order 2: implied points between consecutive controls.
                let mut cur = from;
                offs.iter().enumerate().for_each(|(j, cp)| {
                    let end = match offs.get(j + 1) {
                        Some(n) => {
                            self.p.push(Sp { implied: true, ..Sp::create(Bp::new((cp.x + n.x) / 2.0, (cp.y + n.y) / 2.0)) });
                            self.p.len() - 1
                        }
                        None => to,
                    };
                    self.p[cur].nextcp = *cp;
                    self.p[end].prevcp = *cp;
                    if o2 {
                        self.make(cur, end, true);
                    } else {
                        // A quadratic piece in a cubic layer, raised a degree.
                        let (a, b) = (self.p[cur].me, self.p[end].me);
                        self.p[cur].nextcp = a.add(cp.sub(a).scale(2.0 / 3.0));
                        self.p[end].prevcp = b.add(cp.sub(b).scale(2.0 / 3.0));
                        self.make(cur, end, false);
                    }
                    cur = end;
                });
            }
            n => {
                self.p[from].nextcp = offs[0];
                self.p[to].prevcp = offs[n - 1];
                self.make(from, to, false);
            }
        }
        to
    }

    /// The spline sets as contours, in FontForge's order of points
    /// (ContourFromSS): a closed contour's first point takes the type of
    /// the segment that closes it.
    fn to_contours(&self) -> Vec<Contour> {
        self.sets.iter().flatten().map(|ss| self.set_contour(*ss)).collect()
    }

    fn set_contour(&self, ss: Ss) -> Contour {
        let mut pts: Vec<Point> = Vec::new();
        let closed = self.p[ss.first].prev.is_some();
        let on = |sp: &Sp, typ| Point { x: sp.me.x as f32, y: sp.me.y as f32, typ, smooth: sp.pointtype != Pt::Corner };
        let off = |b: Bp| Point::new(b.x as f32, b.y as f32, PointType::OffCurve);
        let mut sp = ss.first;
        pts.push(on(&self.p[sp], PointType::Move));
        loop {
            let Some(s) = self.p[sp].next else { break };
            let to = self.s[s].to;
            let typ = if self.s[s].order2 {
                if self.p[sp].nonextcp {
                    PointType::Line
                } else {
                    pts.push(off(self.p[sp].nextcp));
                    PointType::QCurve
                }
            } else if !self.p[sp].nonextcp || !self.p[to].noprevcp {
                pts.push(off(self.p[sp].nextcp));
                pts.push(off(self.p[to].prevcp));
                PointType::Curve
            } else {
                PointType::Line
            };
            if to == ss.first {
                pts[0].typ = typ;
                break;
            }
            pts.push(on(&self.p[to], typ));
            sp = to;
        }
        if !closed && pts.len() == 1 {
            pts[0].typ = PointType::Move;
        }
        Contour { points: pts }
    }

    // --------------------------------------------------------- refigure

    fn new_spline(&mut self, from: Pid, to: Pid, order2: bool) -> Sid {
        self.s.push(Sl { from, to, order2, ..Default::default() });
        self.s.len() - 1
    }

    /// SplineMake: links the spline in and figures its coefficients.
    fn make(&mut self, from: Pid, to: Pid, order2: bool) -> Sid {
        let s = self.new_spline(from, to, order2);
        self.p[from].next = Some(s);
        self.p[to].prev = Some(s);
        self.refigure(s);
        s
    }

    fn make3(&mut self, from: Pid, to: Pid) -> Sid {
        self.make(from, to, false)
    }

    fn refigure(&mut self, s: Sid) {
        if self.s[s].order2 { self.refigure2(s) } else { self.refigure3(s) }
    }

    fn refigure_opt(&mut self, s: Option<Sid>) {
        if let Some(s) = s {
            self.refigure(s);
        }
    }

    /// SplineRefigure3.
    fn refigure3(&mut self, s: Sid) {
        let (f, t) = (self.s[s].from, self.s[s].to);
        self.s[s].isquadratic = false;
        let (from, to) = (self.p[f].clone(), self.p[t].clone());
        let mut nonext = from.nextcp == from.me;
        let mut noprev = to.prevcp == to.me;
        if !nonext || !noprev {
            nonext = false;
            noprev = false;
        }
        self.p[f].nonextcp = nonext;
        self.p[t].noprevcp = noprev;
        if nonext && noprev {
            let sl = &mut self.s[s];
            sl.islinear = true;
            sl.s = [0, 1].map(|k| Spline1 { a: 0.0, b: 0.0, c: to.me.get(k) - from.me.get(k), d: from.me.get(k) });
        } else {
            self.s[s].s = [0, 1].map(|k| {
                let (fm, fn_, tp, tm) = (from.me.get(k), from.nextcp.get(k), to.prevcp.get(k), to.me.get(k));
                let c = 3.0 * (fn_ - fm);
                let b = 3.0f64.mul_add(tp - fn_, -c);
                let a = tm - fm - c - b;
                let z = |v: f64| if real_near(v, 0.0) { 0.0 } else { v };
                let mut sp = Spline1 { a: z(a), b: z(b), c: z(c), d: fm };
                if sp.a != 0.0 && (within_rounding(sp.a + fm, fm, 16.0) || within_rounding(sp.a + tm, tm, 16.0)) {
                    sp.a = 0.0;
                }
                sp
            });
            // FontForge checks with the spline's stale cached flags here.
            self.is_linear(s);
            let sl = &mut self.s[s];
            sl.islinear = false;
            if sl.s[1].a == 0.0 && sl.s[0].a == 0.0 {
                if sl.s[1].b == 0.0 && sl.s[0].b == 0.0 {
                    sl.islinear = true;
                } else {
                    sl.isquadratic = true;
                }
            }
        }
        let sl = &mut self.s[s];
        sl.knowncurved = false;
        sl.knownlinear = sl.islinear;
        self.is_linear(s);
        self.s[s].order2 = false;
    }

    /// SplineRefigure2.
    fn refigure2(&mut self, s: Sid) {
        let (f, t) = (self.s[s].from, self.s[s].to);
        if self.p[f].nextcp == self.p[f].me || self.p[t].prevcp == self.p[t].me {
            self.p[f].nonextcp = true;
            self.p[t].noprevcp = true;
            self.p[f].nextcp = self.p[f].me;
            self.p[t].prevcp = self.p[t].me;
        } else {
            self.p[f].nonextcp = false;
            self.p[t].noprevcp = false;
        }
        if !(self.p[f].nonextcp && self.p[t].noprevcp) && self.p[f].nextcp != self.p[t].prevcp {
            // Unequal controls (an error in FontForge) meet halfway.
            let m = Bp::new((self.p[f].nextcp.x + self.p[t].prevcp.x) / 2.0, (self.p[f].nextcp.y + self.p[t].prevcp.y) / 2.0);
            self.p[f].nextcp = m;
            self.p[t].prevcp = m;
        }
        let (from, to) = (self.p[f].clone(), self.p[t].clone());
        let sl = &mut self.s[s];
        if from.nonextcp && to.noprevcp {
            sl.islinear = true;
            sl.s = [0, 1].map(|k| Spline1 { a: 0.0, b: 0.0, c: to.me.get(k) - from.me.get(k), d: from.me.get(k) });
        } else {
            sl.s = [0, 1].map(|k| {
                let c = 2.0 * (from.nextcp.get(k) - from.me.get(k));
                let b = to.me.get(k) - from.me.get(k) - c;
                let z = |v: f64| if real_near(v, 0.0) { 0.0 } else { v };
                Spline1 { a: 0.0, b: z(b), c: z(c), d: from.me.get(k) }
            });
            sl.islinear = sl.s[1].b == 0.0 && sl.s[0].b == 0.0;
        }
        sl.knowncurved = false;
        sl.knownlinear = sl.islinear;
        self.is_linear(s);
        let sl = &mut self.s[s];
        sl.isquadratic = !sl.knownlinear;
        sl.order2 = true;
    }

    /// SplineRefigureFixup. Order 2 splines are only refigured: the
    /// control-point repair FontForge does there is not ported.
    fn refigure_fixup(&mut self, s: Sid) {
        self.refigure(s);
    }

    /// The spline's ends and controls.
    fn ends(&self, s: Sid) -> (Bp, Bp, Bp, Bp) {
        let (f, t) = (&self.p[self.s[s].from], &self.p[self.s[s].to]);
        (f.me, f.nextcp, t.prevcp, t.me)
    }

    fn eval(&self, s: Sid, t: f64) -> Bp {
        Bp::new(self.s[s].s[0].at(t), self.s[s].s[1].at(t))
    }

    // ------------------------------------------------------- linearity

    /// SplineIsLinear: whether the controls lie on the line between the
    /// ends; a linear spline gets line coefficients.
    fn is_linear(&mut self, s: Sid) -> bool {
        if self.s[s].knownlinear {
            return true;
        }
        if self.s[s].knowncurved {
            return false;
        }
        let [x, y] = self.s[s].s;
        if x.a == 0.0 && x.b == 0.0 && y.a == 0.0 && y.b == 0.0 {
            return true;
        }
        let (fm, fnc, tpc, tm) = self.ends(s);
        let between = |k: usize| {
            let (f, n, p, t) = (fm.get(k), fnc.get(k), tpc.get(k), tm.get(k));
            (n >= f && n <= t && p >= f && p <= t) || (n <= f && n >= t && p <= f && p >= t)
        };
        let ret = if real_near(fm.x, tm.x) {
            let r = real_near(fm.x, fnc.x) && real_near(fm.x, tpc.x);
            if r && !between(1) { self.min_max_within(s) } else { r }
        } else if real_near(fm.y, tm.y) {
            let r = real_near(fm.y, fnc.y) && real_near(fm.y, tpc.y);
            if r && !between(0) { self.min_max_within(s) } else { r }
        } else {
            let t1 = (fnc.y - fm.y) / (tm.y - fm.y);
            let t2 = (fnc.x - fm.x) / (tm.x - fm.x);
            let t3 = (tm.y - tpc.y) / (tm.y - fm.y);
            let t4 = (tm.x - tpc.x) / (tm.x - fm.x);
            let r = (within_rounding(t1, t2, 16.0) || (real_approx(t1, 0.0) && real_approx(t2, 0.0))) && (within_rounding(t3, t4, 16.0) || (real_approx(t3, 0.0) && real_approx(t4, 0.0)));
            if r && [t1, t2, t3, t4].iter().any(|v| *v < 0.0 || *v > 1.0) { self.min_max_within(s) } else { r }
        };
        let sl = &mut self.s[s];
        sl.knowncurved = !ret;
        sl.knownlinear = ret;
        if ret {
            sl.s = [0, 1].map(|k| Spline1 { a: 0.0, b: 0.0, c: tm.get(k) - fm.get(k), d: fm.get(k) });
        }
        ret
    }

    /// MinMaxWithin: a one-dimensional spline whose extrema stay between
    /// its ends. The second extremum may be -1, which the C evaluates too.
    fn min_max_within(&self, s: Sid) -> bool {
        let (fm, _, _, tm) = self.ends(s);
        let which = usize::from((tm.x - fm.x).abs() < (tm.y - fm.y).abs());
        let sp = self.s[s].s[which];
        let (t1, t2) = find_extrema(&sp);
        if t1 == -1.0 {
            return true;
        }
        [t1, t2].into_iter().all(|t| {
            let w = sp.at(t);
            let (to, from) = (tm.get(which), fm.get(which));
            real_near(w, to) || real_near(w, from) || !((w < to && w < from) || (w > to && w > from))
        })
    }

    /// SplineIsLinearMake.
    fn is_linear_make(&mut self, s: Sid) -> bool {
        if self.is_linear(s) {
            self.s[s].islinear = true;
            let (f, t) = (self.s[s].from, self.s[s].to);
            for (pt, next) in [(f, true), (t, false)] {
                let p = &mut self.p[pt];
                if next { p.nextcp = p.me } else { p.prevcp = p.me }
                if p.nonextcp && p.noprevcp {
                    p.pointtype = Pt::Corner;
                } else if p.pointtype == Pt::Curve || p.pointtype == Pt::HvCurve {
                    p.pointtype = Pt::Tangent;
                }
            }
            self.refigure(s);
        }
        self.s[s].islinear
    }

    // ------------------------------------------------------- categories

    /// SplinePointCategory: the type the point's geometry calls for.
    fn category(&self, sp: Pid) -> Pt {
        let p = &self.p[sp];
        if p.next.is_none() && p.prev.is_none() {
            return Pt::Corner;
        }
        if (p.next.is_some() && self.p[self.nto(sp)].me == p.me) || (p.prev.is_some() && self.p[self.pfrom(sp)].me == p.me) {
            return Pt::Corner;
        }
        if p.next.is_none() {
            return if p.noprevcp { Pt::Corner } else { Pt::Curve };
        }
        if p.prev.is_none() {
            return if p.nonextcp { Pt::Corner } else { Pt::Curve };
        }
        if p.nonextcp && p.noprevcp {
            return Pt::Corner;
        }
        let ncdir = p.nextcp.sub(p.me);
        let pcdir = p.prevcp.sub(p.me);
        let ndir = self.p[self.nto(sp)].me.sub(p.me);
        let pdir = self.p[self.pfrom(sp)].me.sub(p.me);
        let (nclen, pclen, nlen, plen) = (ncdir.norm(), pcdir.norm(), ndir.norm(), pdir.norm());
        let unit = |v: Bp, len: f64| if len != 0.0 { Bp::new(v.x / len, v.y / len) } else { v };
        let (ncunit, pcunit, ndir, pdir) = (unit(ncdir, nclen), unit(pcdir, pclen), unit(ndir, nlen), unit(pdir, plen));
        let bounds = if p.pointtype == Pt::Curve { 4.0 } else { 1.0 };
        let within = |c: f64| c < bounds && c > -bounds;
        let mut pt = Pt::Corner;
        if nclen != 0.0 && pclen != 0.0 && ((nclen >= pclen && within(pcdir.cross(ncunit))) || (pclen > nclen && within(ncdir.cross(pcunit)))) && ncdir.dot(pcdir) < 0.0 {
            pt = Pt::Curve;
        } else if (nclen == 0.0 && pclen != 0.0 && within(pcdir.cross(ndir)) && pcdir.dot(ndir) < 0.0) || (pclen == 0.0 && nclen != 0.0 && within(ncdir.cross(pdir)) && ncdir.dot(pdir) < 0.0) {
            pt = Pt::Tangent;
        }
        if pt == Pt::Curve && ((p.nextcp.x == p.me.x && p.prevcp.x == p.me.x && p.nextcp.y != p.me.y) || (p.nextcp.y == p.me.y && p.prevcp.y == p.me.y && p.nextcp.x != p.me.x)) {
            pt = Pt::HvCurve;
        }
        pt
    }

    /// SplinePointCategorize: by geometry, hv curves as curves.
    fn categorize(&mut self, sp: Pid) {
        let geom = self.category(sp);
        self.p[sp].pointtype = if geom == Pt::HvCurve { Pt::Curve } else { geom };
    }

    /// SplinePointReCategorize.
    fn recategorize(&mut self, sp: Pid, old: Pt) {
        self.categorize(sp);
        let p = &mut self.p[sp];
        if p.pointtype != old && p.pointtype == Pt::Curve && old == Pt::HvCurve && ((p.nextcp.x == p.me.x && p.nextcp.y != p.me.y) || (p.nextcp.y == p.me.y && p.nextcp.x != p.me.x)) {
            p.pointtype = Pt::HvCurve;
        }
    }

    /// SPLCategorizePoints for every set.
    fn categorize_all(&mut self) {
        for si in 0..self.sets.len() {
            let Some(ss) = self.sets[si] else { continue };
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
    }

    // ----------------------------------------------------- lengths, fit

    /// SplineLenApprox.
    fn len_approx(&self, s: Sid) -> f64 {
        let (fm, fnc, tpc, tm) = self.ends(s);
        let mut len = (tm.x - fm.x).abs() + (tm.y - fm.y).abs();
        if !self.p[self.s[s].to].noprevcp || !self.p[self.s[s].from].nonextcp {
            let slen = (fnc.x - fm.x).abs() + (fnc.y - fm.y).abs() + (tpc.x - fnc.x).abs() + (tpc.y - fnc.y).abs() + (tm.x - tpc.x).abs() + (tm.y - tpc.y).abs();
            len = (len + slen) / 2.0;
        }
        len
    }

    /// SplineLength: 128 chords.
    fn length(&self, s: Sid) -> f64 {
        let [x, y] = self.s[s].s;
        let (mut len, mut lastx, mut lasty) = (0.0, 0.0, 0.0);
        let mut t = 1.0 / 128.0;
        while t <= 1.0001 {
            let curx = x.a.mul_add(t, x.b).mul_add(t, x.c) * t;
            let cury = y.a.mul_add(t, y.b).mul_add(t, y.c) * t;
            len += ((curx - lastx) * (curx - lastx) + (cury - lasty) * (cury - lasty)).sqrt();
            (lastx, lasty) = (curx, cury);
            t += 1.0 / 128.0;
        }
        len
    }

    /// SplinesFigureFPsBetween: points along the splines from `from` to
    /// `to`, each spline getting a share by its length.
    fn fps_between(&self, from: Pid, to: Pid) -> Vec<FitPoint> {
        let mut lens = Vec::new();
        let mut np = self.nto(from);
        loop {
            lens.push(self.len_approx(self.p[np].prev.unwrap()));
            if np == to {
                break;
            }
            np = self.nto(np);
        }
        let cnt = lens.len();
        let len: f64 = lens.iter().sum();
        let mut cnts = vec![0usize; cnt];
        let pcnt = if len != 0.0 {
            lens.iter().zip(cnts.iter_mut()).map(|(l, c)| {
                *c = (rint((10 * cnt) as f64 * l / len) as i64).max(2) as usize;
                *c
            }).sum()
        } else {
            2 * cnt
        };
        let mut fp = Vec::with_capacity(pcnt + 1);
        if len == 0.0 {
            // Integer division in the C: every t is 0 but the last.
            (0..=pcnt).for_each(|i| fp.push(FitPoint { p: self.p[from].me, t: (i / pcnt) as f64 }));
        } else {
            let mut lbase = 0.0;
            let mut np = self.nto(from);
            let mut k = 0;
            loop {
                let s = self.p[np].prev.unwrap();
                let slen = self.len_approx(s);
                (0..cnts[k]).for_each(|j| {
                    let t = j as f64 / cnts[k] as f64;
                    fp.push(FitPoint { t: t.mul_add(slen, lbase) / len, p: self.eval(s, t) });
                });
                lbase += slen;
                if np == to {
                    break;
                }
                np = self.nto(np);
                k += 1;
            }
        }
        fp
    }

    // -------------------------------------------------- bisect, split

    /// SplineBisect: a new point at `t`, returned.
    fn bisect(&mut self, s: Sid, t: f64) -> Pid {
        let order2 = self.s[s].order2;
        let [xsp, ysp] = self.s[s].s;
        let xstart = figure_spline1(0.0, t, &xsp);
        let xend = figure_spline1(t, 1.0, &xsp);
        let ystart = figure_spline1(0.0, t, &ysp);
        let yend = figure_spline1(t, 1.0, &ysp);
        let mut mid = Sp { me: Bp::new(xsp.at(t), ysp.at(t)), ..Default::default() };
        if order2 {
            mid.nextcp = Bp::new(xend.sp.d + xend.sp.c / 2.0, yend.sp.d + yend.sp.c / 2.0);
            mid.prevcp = Bp::new(xstart.sp.d + xstart.sp.c / 2.0, ystart.sp.d + ystart.sp.c / 2.0);
        } else {
            mid.nextcp = Bp::new(xend.c0, yend.c0);
            mid.prevcp = Bp::new(xstart.c1, ystart.c1);
        }
        let (old0, old1) = (self.s[s].from, self.s[s].to);
        if order2 {
            self.p[old0].nextcp = mid.prevcp;
            self.p[old1].prevcp = mid.nextcp;
        } else {
            self.p[old0].nextcp = Bp::new(xstart.c0, ystart.c0);
            self.p[old1].prevcp = Bp::new(xend.c1, yend.c1);
        }
        self.p.push(mid);
        let mid = self.p.len() - 1;
        // The second spline gets the x coefficients for both, as in the C.
        for (from, to, sx, sy) in [(old0, mid, xstart.sp, ystart.sp), (mid, old1, xend.sp, xend.sp)] {
            let sl = self.new_spline(from, to, order2);
            self.s[sl].s = [sx, sy];
            self.p[from].next = Some(sl);
            self.p[to].prev = Some(sl);
            if self.is_linear(sl) {
                self.s[sl].islinear = true;
                self.p[from].nextcp = self.p[from].me;
                self.p[to].prevcp = self.p[to].me;
            }
            self.refigure(sl);
        }
        mid
    }

    /// SplineSplit: splits at up to three times; returns the first piece.
    fn split(&mut self, s: Sid, ts: [f64; 3]) -> Sid {
        let order2 = self.s[s].order2;
        let [xs, ys] = self.s[s].s;
        let mut pieces: Vec<(Spline1Ext, Spline1Ext)> = Vec::new();
        let mut base = 0.0;
        for &t in ts.iter().take_while(|t| **t != -1.0) {
            if base > 1.0 - 1e-3 {
                break;
            } else if base < t - 1e-3 {
                pieces.push((figure_spline1(base, t, &xs), figure_spline1(base, t, &ys)));
                base = t;
            }
        }
        if base == 0.0 {
            return s;
        }
        pieces.push((figure_spline1(base, 1.0, &xs), figure_spline1(base, 1.0, &ys)));
        let (from, end) = (self.s[s].from, self.s[s].to);
        let mut last = from;
        let cnt = pieces.len() - 1;
        for i in 0..=cnt {
            let (px, py) = pieces[i];
            self.p[last].nextcp = if order2 { Bp::new(px.sp.d + px.sp.c / 2.0, py.sp.d + py.sp.c / 2.0) } else { Bp::new(px.c0, py.c0) };
            let sp = if i == cnt {
                end
            } else {
                self.p.push(Sp::create(Bp::new(pieces[i + 1].0.sp.d, pieces[i + 1].1.sp.d)));
                self.p.len() - 1
            };
            if order2 {
                self.p[sp].prevcp = self.p[last].nextcp;
                self.make(last, sp, true);
            } else {
                self.p[sp].prevcp = Bp::new(px.c1, py.c1);
                self.make3(last, sp);
            }
            last = sp;
        }
        self.p[from].next.unwrap()
    }

    // ------------------------------------------------------ near point

    /// SplineNearPoint: the t where the spline passes within `fudge` of
    /// the point, or -1.
    fn near_point(&self, s: Sid, bp: Bp, fudge: f64) -> f64 {
        let mut fs = FindSel { cx: bp.x, cy: bp.y, xl: bp.x - fudge, xh: bp.x + fudge, yl: bp.y - fudge, yh: bp.y + fudge, t: 0.0 };
        if !self.near_spline(&mut fs, s) {
            return -1.0;
        }
        fs.t
    }

    fn near_spline(&self, fs: &mut FindSel, s: Sid) -> bool {
        let (fm, fnc, tpc, tm) = self.ends(s);
        let [xs, ys] = self.s[s].s;
        let dx = (tm.x - fm.x).abs();
        let dy = (tm.y - fm.y).abs();
        if self.s[s].knownlinear {
            if fs.xl > fm.x && fs.xl > tm.x || fs.xh < fm.x && fs.xh < tm.x || fs.yl > fm.y && fs.yl > tm.y || fs.yh < fm.y && fs.yh < tm.y {
                return false;
            }
            if xs.c == 0.0 && ys.c == 0.0 {
                return true;
            }
            if dy > dx {
                let t = (fs.cy - ys.d) / ys.c;
                fs.t = t;
                let x = xs.c * t + xs.d;
                return fs.xl < x && fs.xh > x && (0.0..=1.0).contains(&t);
            }
            let t = (fs.cx - xs.d) / xs.c;
            fs.t = t;
            let y = ys.c * t + ys.d;
            return fs.yl < y && fs.yh > y && (0.0..=1.0).contains(&t);
        }
        let all = |v: f64, f: fn(f64, f64) -> bool| f(v, fm.x) && f(v, tm.x) && f(v, fnc.x) && f(v, tpc.x);
        let ally = |v: f64, f: fn(f64, f64) -> bool| f(v, fm.y) && f(v, tm.y) && f(v, fnc.y) && f(v, tpc.y);
        if all(fs.xl, |a, b| a > b) || all(fs.xh, |a, b| a < b) || ally(fs.yl, |a, b| a > b) || ally(fs.yh, |a, b| a < b) {
            return false;
        }
        if dx > dy {
            return self.near_x_spline(fs, s);
        }
        if ys.a == 0.0 && ys.b == 0.0 {
            let t = (fs.cy - ys.d) / ys.c;
            fs.t = t;
            let x = xs.at(t);
            return fs.xl < x && fs.xh > x && (0.0..=1.0).contains(&t);
        }
        if ys.a == 0.0 {
            let root = ys.c * ys.c - 4.0 * ys.b * (ys.d - fs.cy);
            if root < 0.0 {
                return false;
            }
            let root = root.sqrt();
            let t = (-ys.c + root) / (2.0 * ys.b);
            fs.t = t;
            let x = xs.at(t);
            if fs.xl < x && fs.xh > x && t > 0.0 && t < 1.0 {
                return true;
            }
            let t = (-ys.c - root) / (2.0 * ys.b);
            fs.t = t;
            let x = xs.at(t);
            return fs.xl < x && fs.xh > x && (0.0..=1.0).contains(&t);
        }
        let (t1, t2) = find_extrema(&ys);
        let mut tbase = 0.0;
        if t1 != -1.0 {
            if self.solve_y(s, 0.0, t1, fs) {
                return true;
            }
            tbase = t1;
        }
        if t2 != -1.0 {
            if self.solve_y(s, tbase, t2, fs) {
                return true;
            }
            tbase = t2;
        }
        self.solve_y(s, tbase, 1.0, fs)
    }

    /// NearXSpline: the y spline is nearly flat.
    fn near_x_spline(&self, fs: &mut FindSel, s: Sid) -> bool {
        let [xs, ys] = self.s[s].s;
        if xs.a != 0.0 {
            let (t1, t2) = find_extrema(&xs);
            let mut tbase = 0.0;
            if t1 != -1.0 {
                if self.solve_x(s, 0.0, t1, fs) {
                    return true;
                }
                tbase = t1;
            }
            if t2 != -1.0 {
                if self.solve_x(s, tbase, t2, fs) {
                    return true;
                }
                tbase = t2;
            }
            return self.solve_x(s, tbase, 1.0, fs);
        }
        if xs.b != 0.0 {
            let root = xs.c * xs.c - 4.0 * xs.b * (xs.d - fs.cx);
            if root < 0.0 {
                return false;
            }
            let root = root.sqrt();
            for t in [(-xs.c + root) / (2.0 * xs.b), (-xs.c - root) / (2.0 * xs.b)] {
                fs.t = t;
                if (0.0..=1.0).contains(&t) {
                    let y = ys.at(t);
                    if fs.yl < y && fs.yh > y {
                        return true;
                    }
                }
            }
            return false;
        }
        let t = (fs.cx - xs.d) / xs.c;
        fs.t = t;
        let y = ys.at(t);
        fs.yl < y && fs.yh > y
    }

    /// XSolve.
    fn solve_x(&self, s: Sid, tmin: f64, tmax: f64, fs: &mut FindSel) -> bool {
        let [xs, ys] = self.s[s].s;
        let t = spline_solve(&xs, tmin, tmax, fs.cx);
        fs.t = t;
        if (0.0..=1.0).contains(&t) {
            let y = ys.at(t);
            if fs.yl < y && fs.yh > y {
                return true;
            }
        }
        let t = spline_solve(&ys, tmin, tmax, fs.cy);
        fs.t = t;
        if (0.0..=1.0).contains(&t) {
            let x = xs.at(t);
            if fs.xl < x && fs.xh > x {
                return true;
            }
        }
        false
    }

    /// YSolve.
    fn solve_y(&self, s: Sid, tmin: f64, tmax: f64, fs: &mut FindSel) -> bool {
        let [xs, ys] = self.s[s].s;
        let t = spline_solve(&ys, tmin, tmax, fs.cy);
        fs.t = t;
        if (0.0..=1.0).contains(&t) {
            let x = xs.at(t);
            if fs.xl < x && fs.xh > x {
                return true;
            }
        }
        let t = spline_solve(&xs, tmin, tmax, fs.cx);
        fs.t = t;
        if (0.0..=1.0).contains(&t) {
            let y = ys.at(t);
            if fs.yl < y && fs.yh > y {
                return true;
            }
        }
        false
    }
}

struct FindSel {
    cx: f64,
    cy: f64,
    xl: f64,
    xh: f64,
    yl: f64,
    yh: f64,
    t: f64,
}

/// FontForge's `Spline1`: a stretch of a one-dimensional spline
/// reparametrised to [0, 1], with its two control coordinates.
#[derive(Clone, Copy, Debug, Default)]
struct Spline1Ext {
    sp: Spline1,
    c0: f64,
    c1: f64,
}

/// FigureSpline1.
fn figure_spline1(t0: f64, t1: f64, sp: &Spline1) -> Spline1Ext {
    let s = t1 - t0;
    let mut out = Spline1Ext::default();
    if sp.a == 0.0 && sp.b == 0.0 {
        out.sp.d = t0.mul_add(sp.c, sp.d);
        out.sp.c = s * sp.c;
    } else {
        out.sp.d = t0.mul_add(t0.mul_add(t0.mul_add(sp.a, sp.b), sp.c), sp.d);
        out.sp.c = s * t0.mul_add((3.0 * sp.a).mul_add(t0, 2.0 * sp.b), sp.c);
        out.sp.b = s * s * (3.0 * sp.a).mul_add(t0, sp.b);
        out.sp.a = s * s * s * sp.a;
    }
    out.c0 = out.sp.c / 3.0 + out.sp.d;
    out.c1 = out.c0 + (out.sp.b + out.sp.c) / 3.0;
    out
}

fn real_within(a: f64, b: f64, fudge: f64) -> bool {
    b >= a - fudge && b <= a + fudge
}

fn real_ratio(a: f64, b: f64, fudge: f64) -> bool {
    if b == 0.0 { real_within(a, b, fudge) } else { real_within(a / b, 1.0, fudge) }
}
