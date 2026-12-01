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

#[path = "splineoverlap.rs"]
pub mod splineoverlap;
#[path = "stemdb.rs"]
pub(crate) mod stemdb;
#[path = "nonlineartrans.rs"]
pub mod nonlineartrans;
#[path = "splinestroke.rs"]
pub mod splinestroke;
#[path = "scstyles.rs"]
pub mod scstyles;
#[path = "effects.rs"]
pub mod effects;
#[path = "edgelist.rs"]
mod edgelist;
#[path = "fvcomposite.rs"]
pub mod fvcomposite;

/// Glyph lib key: per foreground contour, FontForge's type for each point
/// (0 curve, 1 corner, 2 tangent, 3 hv curve, -1 for control points), as
/// an SFD gives it. The model's smooth flag cannot tell a tangent from a
/// curve, and Add Extrema, Simplify and Harmonize treat them differently.
pub const POINT_TYPES: &str = "com.fontworks.attr.ffPointTypes";
/// Per foreground contour, the indices of the points an SFD saved as
/// selected (SaveEditorState).
pub const POINT_SELECTED: &str = "com.fontworks.attr.ffSelectedPoints";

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
    /// BPDot, with the first product fused as clang contracts it.
    fn dot(self, o: Bp) -> f64 {
        self.x.mul_add(o.x, self.y * o.y)
    }
    /// BPCross, likewise fused.
    fn cross(self, o: Bp) -> f64 {
        self.x.mul_add(o.y, -(self.y * o.x))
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
    dontinterpolate: bool,
    /// Remove Overlap's selection: Exclude marks the contours it cuts away.
    selected: bool,
    /// `nextcpindex < 0xfffe`: the order 2 control after this point has a
    /// TrueType number, so it stays even where it sits on the point.
    cpnumbered: bool,
    /// The missing control after this point keeps a TrueType number
    /// ([`crate::order2::KEEPCP`]).
    keepcp: bool,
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
    /// Coefficients FontForge gave the spline other than its points'
    /// own (fitted in conversion, kept through relinks without
    /// SplineRefigure): ax bx cx dx ay by cy dy, and 1 for a line.
    stale: Option<[f64; 9]>,
}

#[derive(Clone, Copy, Debug)]
struct Ss {
    first: Pid,
    last: Pid,
}

#[derive(Clone, Copy, Debug, Default)]
struct FitPoint {
    p: Bp,
    /// The unit tangent there, where the generator knows it.
    ut: Bp,
    t: f64,
}

/// SigmaDeltas' bounds along the chord.
#[derive(Clone, Copy, Debug, Default)]
struct DotBounds {
    unit: Bp,
    base: Bp,
    len: f64,
    min: f64,
    max: f64,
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
        Splines::from_marked(contours, order2, &[], false, None, &[], &[])
    }

    /// [`from_contours`], with per contour the indices of the points an
    /// order 2 SFD marks as implied, and whether the glyph has TrueType
    /// instructions: then SCDefaultInterpolation marks the other points
    /// TrueType could imply never to be.
    ///
    /// `dont`, when the glyph keeps them, lists per contour the points
    /// FontForge marked never to be interpolated (`dontinterpolate`); then
    /// `has_code` is not looked at.
    fn from_marked(contours: &[Contour], order2: bool, implied: &[Vec<usize>], has_code: bool, dont: Option<&[Vec<usize>]>, types: &[Vec<i64>], selected: &[Vec<usize>]) -> Splines {
        Splines::from_marked_kept(contours, order2, implied, has_code, dont, &[], types, selected)
    }

    /// [`from_marked`], with per contour the points whose missing control
    /// keeps a TrueType number.
    fn from_marked_kept(contours: &[Contour], order2: bool, implied: &[Vec<usize>], has_code: bool, dont: Option<&[Vec<usize>]>, keep: &[Vec<usize>], types: &[Vec<i64>], selected: &[Vec<usize>]) -> Splines {
        let mut sp = Splines { p: Vec::new(), s: Vec::new(), sets: Vec::new(), order2 };
        contours.iter().enumerate().for_each(|(ci, c)| {
            // Types that no longer fit the points (edited since) are ignored.
            let t = types.get(ci).filter(|t| t.len() == c.points.len() && c.points.iter().zip(t.iter()).all(|(p, t)| if p.on_curve() { *t >= 0 && (*t != 1) == p.smooth } else { *t < 0 }));
            let d = dont.map(|d| d.get(ci).map_or(&[][..], Vec::as_slice));
            sp.add_contour(c, implied.get(ci).map_or(&[][..], Vec::as_slice), has_code, d, keep.get(ci).map_or(&[][..], Vec::as_slice), t.map(Vec::as_slice), selected.get(ci).filter(|v| v.first() == Some(&c.points.len())).map_or(&[][..], |v| &v[1..]));
        });
        sp
    }

    fn add_contour(&mut self, c: &Contour, marks: &[usize], has_code: bool, dont: Option<&[usize]>, keep: &[usize], types: Option<&[i64]>, selected: &[usize]) {
        if c.points.is_empty() {
            return;
        }
        let n = c.points.len();
        let closed = c.is_closed();
        let mut pts: Vec<(Point, Option<usize>)> = c.points.iter().copied().zip((0..n).map(Some)).collect();
        if closed {
            match pts.iter().position(|p| p.0.on_curve()) {
                Some(i) => pts.rotate_left(i),
                None => {
                    // A TrueType loop of controls starts on an implied point.
                    let (a, b) = (pts[n - 1].0, pts[0].0);
                    pts.insert(0, (Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0, PointType::QCurve), None));
                }
            }
        }
        let at = |p: &Point| Bp::new(p.x, p.y);
        let order2 = self.order2;
        let marked = |i: Option<usize>| i.is_none_or(|i| order2 && marks.contains(&i));
        let first = self.p.len();
        self.p.push(Sp { implied: marked(pts[0].1), ..Sp::create(at(&pts[0].0)) });
        let mut smooth: Vec<(Pid, bool, Option<usize>)> = vec![(first, pts[0].0.smooth, pts[0].1)];
        let mut last = first;
        let mut offs: Vec<Bp> = Vec::new();
        let ends: Vec<usize> = (1..pts.len()).chain(closed.then_some(0)).collect();
        for i in ends {
            let (p, orig) = pts[i];
            if !p.on_curve() {
                offs.push(at(&p));
                continue;
            }
            let to = if i == 0 && closed {
                first
            } else {
                let implied = marked(orig);
                self.p.push(Sp { implied, ..Sp::create(at(&p)) });
                smooth.push((self.p.len() - 1, p.smooth, orig));
                self.p.len() - 1
            };
            last = self.segment(last, to, &std::mem::take(&mut offs), p.typ == PointType::QCurve);
        }
        // The model keeps a smooth flag, not FontForge's point type.
        smooth.into_iter().for_each(|(sp, sm, orig)| {
            if orig.is_some_and(|i| selected.contains(&i)) {
                self.p[sp].selected = true;
            }
            if orig.is_some_and(|i| dont.is_some_and(|d| d.contains(&i))) {
                self.p[sp].dontinterpolate = true;
            }
            if self.order2 && orig.is_some_and(|i| keep.contains(&i)) {
                self.p[sp].keepcp = true;
            }
            if let (Some(t), Some(i)) = (types, orig) {
                self.p[sp].pointtype = [Pt::Curve, Pt::Corner, Pt::Tangent, Pt::HvCurve][t[i] as usize & 3];
                return;
            }
            let p = &self.p[sp];
            // A control on its point counts as none, whatever the flags say.
            let (nx, pv) = (p.next.is_some() && p.nextcp != p.me, p.prev.is_some() && p.prevcp != p.me);
            self.p[sp].pointtype = match (sm, nx, pv) {
                (false, ..) => Pt::Corner,
                (true, true, false) | (true, false, true) => Pt::Tangent,
                _ => Pt::Curve,
            };
        });
        self.sets.push(Some(Ss { first, last: if closed { first } else { last } }));
        if self.order2 && has_code && dont.is_none() {
            self.each_point(self.sets.len() - 1, |sp, me| {
                if !me.p[sp].implied && me.sp_interpolate(sp) {
                    me.p[sp].dontinterpolate = true;
                }
            });
        }
    }

    /// FontForge's type for each point [`set_contour`] lists, -1 for
    /// control points.
    fn point_types(&self, ss: Ss) -> Vec<i64> {
        let c = self.set_contour(ss);
        let mut types = Vec::new();
        let mut sp = ss.first;
        loop {
            types.push(match self.p[sp].pointtype {
                Pt::Curve => 0,
                Pt::Corner => 1,
                Pt::Tangent => 2,
                Pt::HvCurve => 3,
            });
            if self.p[sp].next.is_none() {
                break;
            }
            sp = self.nto(sp);
            if sp == ss.first {
                break;
            }
        }
        let mut on = types.into_iter();
        c.points.iter().map(|p| if p.on_curve() { on.next().unwrap_or(1) } else { -1 }).collect()
    }

    /// Per contour, the output indices of the implied points.
    fn implied_marks(&self) -> Vec<Vec<usize>> {
        self.point_marks(|p| p.implied)
    }

    /// The points FontForge never interpolates, as [`DONT`] keeps them.
    fn dont_marks(&self) -> Vec<Vec<usize>> {
        self.point_marks(|p| p.dontinterpolate)
    }

    /// Per contour of [`set_contour`], the on-curve points `f` picks.
    fn point_marks(&self, f: impl Fn(&Sp) -> bool) -> Vec<Vec<usize>> {
        self.sets
            .iter()
            .flatten()
            .map(|ss| {
                let c = self.set_contour(*ss);
                let mut on = Vec::new();
                let mut sp = ss.first;
                loop {
                    on.push(f(&self.p[sp]));
                    if self.p[sp].next.is_none() {
                        break;
                    }
                    sp = self.nto(sp);
                    if sp == ss.first {
                        break;
                    }
                }
                c.points.iter().enumerate().filter(|(_, p)| p.on_curve()).zip(on).filter(|(_, imp)| *imp).map(|((i, _), _)| i).collect()
            })
            .collect()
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
                        self.p[cur].cpnumbered = true;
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
        let on = |sp: &Sp, typ| Point { x: sp.me.x as f64, y: sp.me.y as f64, typ, smooth: sp.pointtype != Pt::Corner };
        let off = |b: Bp| Point::new(b.x as f64, b.y as f64, PointType::OffCurve);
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
        self.s[s].stale = None;
        if self.s[s].order2 { self.refigure2(s) } else { self.refigure3(s) }
    }

    /// Gives a spline the coefficients FontForge left it with (see
    /// [`Sl::stale`]).
    fn apply_stale(&mut self, s: Sid, def: [f64; 9]) {
        let sl = &mut self.s[s];
        sl.s = [Spline1 { a: def[0], b: def[1], c: def[2], d: def[3] }, Spline1 { a: def[4], b: def[5], c: def[6], d: def[7] }];
        let linear = def[8] != 0.0;
        sl.islinear = linear;
        sl.knownlinear = linear;
        sl.isquadratic = !linear;
        sl.stale = Some(def);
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
        let numbered = self.p[f].cpnumbered;
        if (self.p[f].nextcp == self.p[f].me && !numbered) || (self.p[t].prevcp == self.p[t].me && !numbered) {
            self.p[f].nonextcp = true;
            self.p[t].noprevcp = true;
            self.p[f].nextcp = self.p[f].me;
            self.p[t].prevcp = self.p[t].me;
        } else {
            self.p[f].nonextcp = false;
            self.p[t].noprevcp = false;
            if self.p[f].nextcp == self.p[f].me {
                self.p[t].prevcp = self.p[f].me;
            } else if self.p[t].prevcp == self.p[t].me {
                self.p[f].nextcp = self.p[t].me;
            }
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
            (0..=pcnt).for_each(|i| fp.push(FitPoint { p: self.p[from].me, t: (i / pcnt) as f64, ..Default::default() }));
        } else {
            let mut lbase = 0.0;
            let mut np = self.nto(from);
            let mut k = 0;
            loop {
                let s = self.p[np].prev.unwrap();
                let slen = self.len_approx(s);
                (0..cnts[k]).for_each(|j| {
                    let t = j as f64 / cnts[k] as f64;
                    fp.push(FitPoint { t: t.mul_add(slen, lbase) / len, p: self.eval(s, t), ..Default::default() });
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

// ------------------------------------------------------------ add extrema

/// FontForge's `ae_type`: which extrema Add Extrema adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extrema {
    /// Every extremum (`ae_all`).
    All,
    /// Only on long splines or extrema of the whole contour, removing a
    /// nearby point instead where that is better (`ae_only_good`).
    OnlyGood,
    /// `ae_only_good_rm_later`: like `All` but removes the points
    /// marked for removal, which nothing marks unless `OnlyGood` ran.
    OnlyGoodRmLater,
}

impl Extrema {
    /// The Python flag names (`addextremaflags` in python.cpp).
    pub fn from_name(name: &str) -> Option<Extrema> {
        match name {
            "all" => Some(Extrema::All),
            "only_good" => Some(Extrema::OnlyGood),
            "only_good_rm" => Some(Extrema::OnlyGoodRmLater),
            _ => None,
        }
    }
}

impl Splines {
    /// GoodCurve: a curve point whose control is long enough to matter.
    fn good_curve(&self, sp: Pid, check_prev: bool) -> bool {
        let p = &self.p[sp];
        if p.pointtype != Pt::Curve && p.pointtype != Pt::HvCurve {
            return false;
        }
        let cp = if check_prev { p.prevcp } else { p.nextcp };
        let (dx, dy) = ((p.me.x - cp.x).abs(), (p.me.y - cp.y).abs());
        if dx + dy < 1.0 {
            return false;
        }
        let other = if check_prev {
            if p.prev.is_none() {
                return true;
            }
            self.p[self.pfrom(sp)].me
        } else {
            if p.next.is_none() {
                return true;
            }
            self.p[self.nto(sp)].me
        };
        let (lenx, leny) = ((p.me.x - other.x).abs(), (p.me.y - other.y).abs());
        50.0 * (dx + dy) >= lenx + leny
    }

    /// SpIsExtremum (splineutil2.c, the one Add Extrema uses).
    fn sp_is_extremum_ae(&self, sp: Pid) -> bool {
        let p = &self.p[sp];
        if p.next.is_none() || p.prev.is_none() {
            return true;
        }
        let (n, pr) = (&self.p[self.nto(sp)], &self.p[self.pfrom(sp)]);
        let mut nncp = n.me;
        let ncp = if !p.nonextcp {
            if !n.noprevcp {
                nncp = n.prevcp;
            }
            p.nextcp
        } else if !n.noprevcp {
            n.prevcp
        } else {
            nncp
        };
        let mut ppcp = pr.me;
        let pcp = if !p.noprevcp {
            if !pr.nonextcp {
                ppcp = pr.nextcp;
            }
            p.prevcp
        } else if !pr.nonextcp {
            pr.nextcp
        } else {
            ppcp
        };
        let me = p.me;
        let side = |k: usize, less: bool| {
            let f = |a: f64, b: f64| if less { a < b } else { a > b };
            (f(ncp.get(k), me.get(k)) || (ncp.get(k) == me.get(k) && f(nncp.get(k), me.get(k)))) && (f(pcp.get(k), me.get(k)) || (pcp.get(k) == me.get(k) && f(ppcp.get(k), me.get(k))))
        };
        if side(0, true) || side(0, false) || side(1, true) || side(1, false) {
            return true;
        }
        !p.nonextcp && !p.noprevcp && ((me.x == p.nextcp.x && me.x == p.prevcp.x) || (me.y == p.nextcp.y && me.y == p.prevcp.y))
    }

    /// SPAdjustControl for a corner point, the only kind Add Extrema
    /// passes it.
    fn adjust_control_corner(&mut self, sp: Pid, next: bool, to: Bp, order2: bool) {
        let mut refig = false;
        if self.p[sp].implied && order2 {
            let other = if next { self.p[sp].prevcp } else { self.p[sp].nextcp };
            self.p[sp].me = Bp::new((to.x + other.x) / 2.0, (to.y + other.y) / 2.0);
            refig = true;
        }
        if next { self.p[sp].nextcp = to } else { self.p[sp].prevcp = to }
        if order2 {
            if next && self.p[sp].next.is_some() {
                let osp = self.nto(sp);
                if self.p[osp].implied {
                    self.p[osp].prevcp = self.p[sp].nextcp;
                    let (a, b) = (self.p[osp].prevcp, self.p[osp].nextcp);
                    self.p[osp].me = Bp::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                    self.refigure_opt(self.p[osp].next);
                }
            }
            if !next && self.p[sp].prev.is_some() {
                let osp = self.pfrom(sp);
                if self.p[osp].implied {
                    self.p[osp].nextcp = self.p[sp].prevcp;
                    let (a, b) = (self.p[osp].prevcp, self.p[osp].nextcp);
                    self.p[osp].me = Bp::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                    self.refigure_opt(self.p[osp].prev);
                }
            }
        }
        if next {
            if let Some(s) = self.p[sp].next {
                if order2 && !self.p[sp].nonextcp {
                    let t = self.s[s].to;
                    self.p[t].prevcp = to;
                    self.p[t].noprevcp = false;
                }
                self.refigure_fixup(s);
            }
        } else if let Some(s) = self.p[sp].prev {
            if order2 && !self.p[sp].noprevcp {
                let f = self.s[s].from;
                self.p[f].nextcp = to;
            }
            self.refigure_fixup(s);
        }
        if refig {
            self.refigure_opt(self.p[sp].prev);
            self.refigure_opt(self.p[sp].next);
        }
    }

    /// ForceEndPointExtrema: an extremum so close to an end that the end's
    /// control moves instead. 1 changed the slope, -1 did nothing.
    fn force_end_point_extrema(&mut self, s: Sid, isto: bool) -> i32 {
        let (f, t) = (self.s[s].from, self.s[s].to);
        let order2 = self.s[s].order2;
        let (end, othercpunit) = if isto { (t, self.p[f].nextcp.sub(self.p[f].me)) } else { (f, self.p[t].prevcp.sub(self.p[t].me)) };
        let cp = if isto { self.p[t].prevcp } else { self.p[f].nextcp };
        let cplen = othercpunit.norm();
        let myslope = cp.sub(self.p[end].me);
        let mylen = myslope.norm();
        let mut unitslope = self.p[t].me.sub(self.p[f].me);
        let len = unitslope.x * unitslope.x + unitslope.y * unitslope.y;
        if len == 0.0 {
            return -1;
        }
        let len = len.sqrt();
        if mylen < 30.0 * len && mylen < cplen && mylen < 1.0 {
            if mylen == 0.0 {
                return -1;
            }
            if isto {
                self.p[t].prevcp = self.p[t].me;
            } else {
                self.p[f].nextcp = self.p[f].me;
            }
            self.p[end].pointtype = Pt::Corner;
            self.refigure(s);
            return 1;
        }
        unitslope = Bp::new(unitslope.x / len, unitslope.y / len);
        let mydot = myslope.x * unitslope.y - myslope.y * unitslope.x;
        // The C takes unitslope.y twice here.
        let cpdot = othercpunit.x * unitslope.y - othercpunit.y * unitslope.y;
        if mydot * cpdot < 0.0 && mylen < cplen {
            self.p[end].pointtype = Pt::Corner;
            if isto {
                let me = self.p[t].me;
                self.p[t].prevcp = Bp::new(me.x - mydot * unitslope.x, me.y - mydot * unitslope.y);
            } else {
                let me = self.p[f].me;
                self.p[f].nextcp = Bp::new(me.x + mydot * unitslope.x, me.y + mydot * unitslope.y);
            }
            self.refigure(s);
            return 1;
        }
        let me = self.p[end].me;
        let (xdiff, ydiff) = ((cp.x - me.x).abs(), (cp.y - me.y).abs());
        let mut to = cp;
        if xdiff < ydiff / 10.0 && xdiff > 0.0 {
            to.x = me.x;
        } else if ydiff < xdiff / 10.0 && ydiff > 0.0 {
            to.y = me.y;
        } else {
            return -1;
        }
        self.p[end].pointtype = Pt::Corner;
        self.adjust_control_corner(end, !isto, to, order2);
        let now = if isto { self.p[t].prevcp } else { self.p[f].nextcp };
        if now != cp { 1 } else { -1 }
    }

    /// Spline1DCantExtremeX / Y: the coordinate is monotonic in its controls.
    fn cant_extreme(&self, s: Sid, k: usize) -> bool {
        let (fm, fnc, tpc, tm) = self.ends(s);
        let (a, b, c, d) = (fm.get(k), fnc.get(k), tpc.get(k), tm.get(k));
        (a >= b && b >= c && c >= d) || (a <= b && b <= c && c <= d)
    }

    /// SplineAddExtrema: splits the spline at its extrema; returns the last
    /// piece.
    fn spline_add_extrema(&mut self, mut s: Sid, always: bool, lenbound: f64, offsetbound: f64, b: &DBounds) -> Sid {
        let mut len = 0.0;
        let mut lenbound = lenbound;
        if !always {
            let (fm, _, _, tm) = self.ends(s);
            let (xlen, ylen) = (fm.x - tm.x, fm.y - tm.y);
            len = xlen * xlen + ylen * ylen;
            lenbound *= lenbound;
            if len < lenbound {
                len = self.length(s);
                len *= len;
            }
        }
        let mut rmfrom = [false; 4];
        let mut rmto = [false; 4];
        let mut t = [0.0f64; 4];
        loop {
            if self.s[s].knownlinear {
                return s;
            }
            let (f, to) = (self.s[s].from, self.s[s].to);
            let mut p = 0usize;
            for k in 0..2 {
                let p_s = p;
                let sp = self.s[s].s[k];
                if self.cant_extreme(s, k) {
                } else if sp.a != 0.0 {
                    let d = (4.0 * sp.b).mul_add(sp.b, -(4.0 * 3.0 * sp.a * sp.c));
                    if d > 0.0 {
                        let d = d.sqrt();
                        let t1 = (-2.0 * sp.b + d) / (2.0 * 3.0 * sp.a);
                        let t2 = (-2.0 * sp.b - d) / (2.0 * 3.0 * sp.a);
                        t[p] = check_extrema_single_bit(&sp, t1, t2);
                        t[p + 1] = check_extrema_single_bit(&sp, t2, t1);
                        p += 2;
                    }
                } else if sp.b != 0.0 {
                    t[p] = -sp.c / (2.0 * sp.b);
                    p += 1;
                }
                if !always {
                    let mut i = p_s;
                    while i < p {
                        let at = self.eval(s, t[i]);
                        let (fme, tme) = (self.p[f].me, self.p[to].me);
                        // In x the other coordinate gets ten times the room.
                        let room = if k == 0 { 10.0 * offsetbound } else { offsetbound };
                        let near = |m: Bp| {
                            let (dk, dj) = (at.get(k) - m.get(k), at.get(1 - k) - m.get(1 - k));
                            dk < offsetbound && dk > -offsetbound && dj < room && dj > -room
                        };
                        let close_from = near(fme);
                        let close_to = near(tme);
                        let remove_from = close_from && self.good_curve(f, true) && !self.sp_is_extremum_ae(f);
                        let remove_to = close_to && self.good_curve(to, false) && !self.sp_is_extremum_ae(to);
                        let inside = if k == 0 { at.x > b.minx && at.x < b.maxx } else { at.y > b.miny && at.y < b.maxy };
                        if (inside && len < lenbound) || (close_from && !remove_from) || (close_to && !remove_to) {
                            p -= 1;
                            t.copy_within(i + 1..p + 1, i);
                        } else {
                            rmfrom[i] = remove_from;
                            rmto[i] = remove_to;
                            i += 1;
                        }
                    }
                }
            }
            let mut restart = false;
            let mut i = 0usize;
            while i < p {
                if t[i] > 0.0 && t[i] < 0.05 {
                    let test = self.eval(s, t[i]).sub(self.p[f].me);
                    let d = test.x * test.x + test.y * test.y;
                    if d < 1e-7 && d > 0.0 {
                        let forced = self.force_end_point_extrema(s, false);
                        if forced >= 0 {
                            if forced != 0 {
                                if let Some(pv) = self.p[f].prev {
                                    self.spline_add_extrema(pv, always, lenbound, offsetbound, b);
                                }
                            }
                            restart = true;
                            break;
                        }
                    }
                }
                if t[i] < 1.0 && t[i] > 0.95 {
                    let test = self.eval(s, t[i]).sub(self.p[to].me);
                    let d = test.x * test.x + test.y * test.y;
                    if d < 1e-7 && d > 0.0 && self.force_end_point_extrema(s, true) >= 0 {
                        restart = true;
                        break;
                    }
                }
                if t[i] <= 0.0 || t[i] >= 1.0 {
                    p -= 1;
                    t.copy_within(i + 1..p + 1, i);
                    rmfrom.copy_within(i + 1..p + 1, i);
                    rmto.copy_within(i + 1..p + 1, i);
                } else {
                    i += 1;
                }
            }
            if restart {
                continue;
            }
            if p == 0 {
                return s;
            }
            let mut mini = 0;
            (1..p).for_each(|i| {
                if t[i] < t[mini] {
                    mini = i;
                }
            });
            let sp = self.bisect(s, t[mini]);
            // FontForge's guard against rounding errors in the bisection:
            // the shorter side of each control snaps to horizontal or vertical.
            let me = self.p[sp].me;
            for next in [false, true] {
                let cp = if next { self.p[sp].nextcp } else { self.p[sp].prevcp };
                let (dx, dy) = ((me.x - cp.x).abs(), (me.y - cp.y).abs());
                if dx != 0.0 && dy != 0.0 {
                    let fixed = if dx < dy { Bp::new(me.x, cp.y) } else { Bp::new(cp.x, me.y) };
                    if next { self.p[sp].nextcp = fixed } else { self.p[sp].prevcp = fixed }
                }
            }
            if rmfrom[mini] {
                let pf = self.pfrom(sp);
                self.p[pf].ticked = true;
            }
            if rmto[mini] {
                let nt = self.nto(sp);
                self.p[nt].ticked = true;
            }
            s = self.p[sp].next.unwrap();
            if p == 1 {
                return s;
            }
        }
    }

    /// SplineSetQuickBounds over this set and every set after it, as the C
    /// walks the rest of the list.
    fn quick_bounds_from(&self, si: usize) -> DBounds {
        let mut b = DBounds { minx: 1e10, miny: 1e10, maxx: -1e10, maxy: -1e10 };
        let mut add = |v: Bp| {
            b.minx = b.minx.min(v.x);
            b.miny = b.miny.min(v.y);
            b.maxx = b.maxx.max(v.x);
            b.maxy = b.maxy.max(v.y);
        };
        self.sets[si..].iter().flatten().for_each(|ss| {
            let mut sp = ss.first;
            loop {
                let p = &self.p[sp];
                add(p.me);
                if !p.noprevcp {
                    add(p.prevcp);
                }
                if !p.nonextcp {
                    add(p.nextcp);
                }
                if p.next.is_none() {
                    break;
                }
                sp = self.nto(sp);
                if sp == ss.first {
                    break;
                }
            }
        });
        b
    }

    /// SplineSetAddExtrema.
    fn set_add_extrema(&mut self, si: usize, mode: Extrema, emsize: f64) {
        let (mut always, mut lenbound, mut offsetbound) = (true, 0.0, 0.0);
        let mut b = DBounds::default();
        let mut mode = mode;
        if mode == Extrema::OnlyGood {
            b = self.quick_bounds_from(si);
            lenbound = emsize / 32.0;
            always = false;
            offsetbound = 0.5;
            mode = Extrema::OnlyGoodRmLater;
            self.each_point(si, |sp, me| me.p[sp].ticked = false);
        }
        let mut first: Option<Sid> = None;
        let mut s = self.p[self.set(si).first].next;
        while let Some(mut sid) = s {
            if Some(sid) == first {
                break;
            }
            sid = self.spline_add_extrema(sid, always, lenbound, offsetbound, &b);
            first.get_or_insert(sid);
            s = self.p[self.s[sid].to].next;
        }
        if mode == Extrema::OnlyGoodRmLater {
            let mut sp = self.set(si).first;
            loop {
                if self.p[sp].next.is_none() {
                    break;
                }
                let nextp = self.nto(sp);
                if self.p[sp].ticked {
                    if sp == self.set(si).first {
                        *self.set_mut(si) = Ss { first: nextp, last: nextp };
                    }
                    let pf = self.pfrom(sp);
                    self.remove_between(pf, nextp, 1);
                }
                sp = nextp;
                if sp == self.set(si).first {
                    break;
                }
            }
        }
    }

    /// Calls `f` on every point of a set, from its first.
    fn each_point(&mut self, si: usize, mut f: impl FnMut(Pid, &mut Splines)) {
        let first = self.set(si).first;
        let mut sp = first;
        loop {
            f(sp, self);
            if self.p[sp].next.is_none() {
                break;
            }
            sp = self.nto(sp);
            if sp == first {
                break;
            }
        }
    }

    /// SplinesRemoveBetween: one spline from `from` to `to` replaces the
    /// ones between, fitted to them (`kind` 1 keeps the end slopes).
    fn remove_between(&mut self, from: Pid, to: Pid, kind: i32) {
        let (oldfpt, oldtpt) = (self.p[from].pointtype, self.p[to].pointtype);
        let order2 = self.sl(self.p[from].next).order2;
        let fp = self.fps_between(from, to);
        let mid = &fp[..fp.len() - 1];
        if kind == 1 {
            self.approx_slopes(from, to, mid, order2);
        } else {
            self.approx_points(from, to, mid, order2);
        }
        self.recategorize(from, oldfpt);
        self.recategorize(to, oldtpt);
    }
}

// ------------------------------------------------------------ fitting

/// _QuarticSolve: real roots by bisection between the extrema, -999999
/// for none.
fn quartic_solve(q: [f64; 5], ts: &mut [f64; 4]) {
    let [qa, qb, qc, qd, qe] = q;
    let cubic = |a, b, c, d| Spline1 { a, b, c, d };
    if qa == 0.0 {
        ts[3] = -999999.0;
        if let Some(r) = cubic_solve_raw(&cubic(qb, qc, qd, qe), 0.0) {
            ts[..3].copy_from_slice(&r);
        } else {
            ts[..3].fill(-999999.0);
        }
        return;
    }
    if qe == 0.0 {
        ts[0] = 0.0;
        if let Some(r) = cubic_solve_raw(&cubic(qa, qb, qc, qd), 0.0) {
            ts[1..].copy_from_slice(&r);
        } else {
            ts[1..].fill(-999999.0);
        }
        return;
    }
    let mut extrema = [0.0f64; 5];
    let mut ecnt = 0;
    if let Some(e) = cubic_solve_raw(&cubic(4.0 * qa, 3.0 * qb, 2.0 * qc, qd), 0.0) {
        extrema[..3].copy_from_slice(&e);
        ecnt = 1;
        if extrema[1] != -999999.0 {
            ecnt = 2;
            if extrema[1] < extrema[0] {
                extrema.swap(0, 1);
            }
            if extrema[2] != -999999.0 {
                ecnt = 3;
                if extrema[2] < extrema[0] {
                    extrema.swap(0, 2);
                }
                if extrema[2] < extrema[1] {
                    extrema.swap(1, 2);
                }
            }
        }
    }
    for i in (0..ecnt).rev() {
        extrema[i + 1] = extrema[i];
    }
    extrema[0] = -999.0;
    extrema[ecnt + 1] = 999.0;
    ecnt += 2;
    let f = |t: f64| qa.mul_add(t, qb).mul_add(t, qc).mul_add(t, qd).mul_add(t, qe);
    let mut zcnt = 0;
    for i in 0..ecnt - 1 {
        let (mut topt, mut bottomt) = (extrema[i + 1], extrema[i]);
        let (mut top, mut bottom) = (f(topt), f(bottomt));
        if top < bottom {
            std::mem::swap(&mut top, &mut bottom);
            std::mem::swap(&mut topt, &mut bottomt);
        }
        if bottom > 0.001 || top < -0.001 {
            continue;
        }
        if bottom > 0.0 {
            ts[zcnt] = bottomt;
            zcnt += 1;
            continue;
        }
        if top < 0.0 {
            ts[zcnt] = topt;
            zcnt += 1;
            continue;
        }
        loop {
            let t = (topt + bottomt) / 2.0;
            if t.is_nan() {
                break;
            } else if t == topt || t == bottomt {
                ts[zcnt] = t;
                zcnt += 1;
                break;
            }
            let val = f(t);
            if val > -0.0001 && val < 0.0001 {
                ts[zcnt] = t;
                zcnt += 1;
                break;
            } else if val > 0.0 {
                topt = t;
            } else {
                bottomt = t;
            }
        }
    }
    ts[zcnt..].fill(-999999.0);
}

/// IntersectLines: where the line through l1a, l1b meets the one through
/// l2a, l2b.
fn intersect_lines(l1a: Bp, l1b: Bp, l2a: Bp, l2b: Bp) -> Option<Bp> {
    if l1a.x == l1b.x {
        let x = l1a.x;
        let y = if l2a.x == l2b.x {
            if l2a.x != l1a.x {
                return None;
            }
            (l1a.y + l2a.y) / 2.0
        } else {
            l2a.y + (x - l2a.x) * (l2b.y - l2a.y) / (l2b.x - l2a.x)
        };
        return Some(Bp::new(x, y));
    }
    if l2a.x == l2b.x {
        let x = l2a.x;
        return Some(Bp::new(x, l1a.y + (x - l1a.x) * (l1b.y - l1a.y) / (l1b.x - l1a.x)));
    }
    let s1 = (l1b.y - l1a.y) / (l1b.x - l1a.x);
    let s2 = (l2b.y - l2a.y) / (l2b.x - l2a.x);
    if real_near(s1, s2) {
        if !real_near(l1a.y + (l2a.x - l1a.x) * s1, l2a.y) {
            return None;
        }
        return Some(Bp::new((l1b.x + l2b.x) / 2.0, (l1b.y + l2b.y) / 2.0));
    }
    let x = (s1 * l1a.x - s2 * l2a.x - l1a.y + l2a.y) / (s1 - s2);
    Some(Bp::new(x, l1a.y + (x - l1a.x) * s1))
}

impl Splines {
    /// IsLinearApprox: a line when every point lies within .7 of it.
    fn is_linear_approx(&mut self, from: Pid, to: Pid, mid: &[FitPoint], order2: bool) -> Option<Sid> {
        let (fm, tm) = (self.p[from].me, self.p[to].me);
        let (vx, vy) = (tm.x - fm.x, tm.y - fm.y);
        if vx == 0.0 && vy == 0.0 {
            if mid.iter().any(|m| m.p != fm) {
                return None;
            }
        } else if vx.abs() > vy.abs() {
            let slope = vy / vx;
            if mid.iter().any(|m| !real_within(m.p.y, fm.y + slope * (m.p.x - fm.x), 0.7)) {
                return None;
            }
        } else {
            let slope = vx / vy;
            if mid.iter().any(|m| !real_within(m.p.x, fm.x + slope * (m.p.y - fm.y), 0.7)) {
                return None;
            }
        }
        self.p[from].nextcp = fm;
        self.p[to].prevcp = tm;
        Some(self.make(from, to, order2))
    }

    /// _ApproximateSplineFromPoints: the old least-squares fit, used when
    /// the better one is singular.
    fn approx_points_old(&self, from: Pid, to: Pid, mid: &[FitPoint], order2: bool) -> (i32, Bp, Bp) {
        let (fm, tm) = (self.p[from].me, self.p[to].me);
        let mut ts = [2.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        let mut xts = [fm.x + tm.x, tm.x, tm.x, tm.x];
        let mut yts = [fm.y + tm.y, tm.y, tm.y, tm.y];
        let (mut nmin, mut pmin) = (0.0, 0.0);
        let mut nmax = (tm.x - fm.x) * (tm.x - fm.x) + (tm.y - fm.y) * (tm.y - fm.y);
        let mut pmax = nmax;
        for m in mid {
            xts[0] += m.p.x;
            yts[0] += m.p.y;
            ts[0] += 1.0;
            let tt = m.t;
            xts[1] += tt * m.p.x;
            yts[1] += tt * m.p.y;
            ts[1] += tt;
            let mut ttn = tt * tt;
            ts[2] += ttn;
            xts[2] += ttn * m.p.x;
            yts[2] += ttn * m.p.y;
            ttn *= tt;
            ts[3] += ttn;
            xts[3] += ttn * m.p.x;
            yts[3] += ttn * m.p.y;
            ttn *= tt;
            ts[4] += ttn;
            ttn *= tt;
            ts[5] += ttn;
            ttn *= tt;
            ts[6] += ttn;
            let test = (m.p.x - fm.x) * (tm.x - fm.x) + (m.p.y - fm.y) * (tm.y - fm.y);
            nmin = f64::min(nmin, test);
            nmax = f64::max(nmax, test);
            let test = (m.p.x - tm.x) * (fm.x - tm.x) + (m.p.y - tm.y) * (fm.y - tm.y);
            pmin = f64::min(pmin, test);
            pmax = f64::max(pmax, test);
        }
        (pmin, pmax, nmin, nmax) = (pmin * 1.2, pmax * 1.2, nmin * 1.2, nmax * 1.2);
        let (mut nres, mut pres) = (Bp::default(), Bp::default());
        let (mut nrescnt, mut prescnt) = (0, 0);
        for j in 0..3 {
            let (nextcp, prevcp);
            if order2 {
                if real_near(ts[j + 2], ts[j + 1]) {
                    continue;
                }
                let bx = (xts[j] - ts[j + 1] * (tm.x - fm.x) - ts[j] * fm.x) / (ts[j + 2] - ts[j + 1]);
                let by = (yts[j] - ts[j + 1] * (tm.y - fm.y) - ts[j] * fm.y) / (ts[j + 2] - ts[j + 1]);
                let (cx, cy) = (tm.x - fm.x - bx, tm.y - fm.y - by);
                nextcp = Bp::new(fm.x + cx / 2.0, fm.y + cy / 2.0);
                prevcp = nextcp;
            } else {
                let mut vx = [xts[j + 1] - ts[j + 1] * fm.x, xts[j] - ts[j] * fm.x, tm.x - fm.x];
                let mut vy = [yts[j + 1] - ts[j + 1] * fm.y, yts[j] - ts[j] * fm.y, tm.y - fm.y];
                let mut m = [[ts[j + 4], ts[j + 3], ts[j + 2]], [ts[j + 3], ts[j + 2], ts[j + 1]], [1.0, 1.0, 1.0]];
                vx[0] -= ts[j + 4] * vx[2];
                vy[0] -= ts[j + 4] * vy[2];
                m[0] = [0.0, m[0][1] - ts[j + 4], m[0][2] - ts[j + 4]];
                vx[1] -= ts[j + 3] * vx[2];
                vy[1] -= ts[j + 3] * vy[2];
                m[1] = [0.0, m[1][1] - ts[j + 3], m[1][2] - ts[j + 3]];
                if m[1][1].abs() < m[0][1].abs() {
                    vx.swap(0, 1);
                    vy.swap(0, 1);
                    let (a, b) = (m[0][1], m[0][2]);
                    m[0][1] = m[1][1];
                    m[0][2] = m[1][2];
                    m[1][1] = a;
                    m[1][2] = b;
                }
                vx[1] /= m[1][1];
                vy[1] /= m[1][1];
                m[1][2] /= m[1][1];
                m[1][1] = 1.0;
                vx[0] -= m[0][1] * vx[1];
                vy[0] -= m[0][1] * vy[1];
                m[0][2] -= m[0][1] * m[1][2];
                vx[2] -= m[2][1] * vx[1];
                vy[2] -= m[2][1] * vy[1];
                m[2][2] -= m[2][1] * m[1][2];
                vx[0] /= m[0][2];
                vy[0] /= m[0][2];
                vx[1] -= m[1][2] * vx[0];
                vy[1] -= m[1][2] * vy[0];
                nextcp = Bp::new(fm.x + vx[0] / 3.0, fm.y + vy[0] / 3.0);
                prevcp = Bp::new(nextcp.x + (vx[0] + vx[1]) / 3.0, nextcp.y + (vy[0] + vy[1]) / 3.0);
            }
            let test = (nextcp.x - fm.x) * (tm.x - fm.x) + (nextcp.y - fm.y) * (tm.y - fm.y);
            let ptest = (prevcp.x - tm.x) * (fm.x - tm.x) + (prevcp.y - tm.y) * (fm.y - tm.y);
            if order2 && (test < nmin || test > nmax || ptest < pmin || ptest > pmax) {
                continue;
            }
            if test >= nmin && test <= nmax {
                nres = nres.add(nextcp);
                nrescnt += 1;
            }
            // The C tests `test`, not `ptest`, against the prev bounds.
            if test >= pmin && test <= pmax {
                pres = pres.add(prevcp);
                prescnt += 1;
            }
            if nrescnt == 1 && prescnt == 1 {
                break;
            }
        }
        let mut ret = 0;
        let mut nextcp = if nrescnt > 0 {
            ret |= 1;
            Bp::new(nres.x / nrescnt as f64, nres.y / nrescnt as f64)
        } else {
            self.p[from].nextcp
        };
        let mut prevcp = if prescnt > 0 {
            ret |= 2;
            Bp::new(pres.x / prescnt as f64, pres.y / prescnt as f64)
        } else {
            self.p[to].prevcp
        };
        if order2 && ret != 3 {
            nextcp = Bp::new((nextcp.x + prevcp.x) / 2.0, (nextcp.y + prevcp.y) / 2.0);
        }
        if order2 {
            prevcp = nextcp;
        }
        (ret, nextcp, prevcp)
    }

    /// TestForLinear: flattens the new spline's controls when it came out
    /// straight.
    fn test_for_linear(&mut self, from: Pid, to: Pid) {
        let (fm, tm) = (self.p[from].me, self.p[to].me);
        let off = tm.sub(fm);
        let len = off.norm();
        if len == 0.0 {
            return;
        }
        let off = Bp::new(off.x / len, off.y / len);
        let unit = |v: Bp| {
            let l = v.norm();
            if l != 0.0 { Bp::new(v.x / l, v.y / l) } else { v }
        };
        let cpoff = unit(self.p[from].nextcp.sub(fm));
        let cpoff2 = unit(self.p[to].prevcp.sub(fm));
        let (co, co2) = (cpoff.cross(off), cpoff2.cross(off));
        if co < 0.05 && co > -0.05 && co2 < 0.05 && co2 > -0.05 {
            self.p[from].nextcp = fm;
            self.p[to].prevcp = tm;
        } else {
            // A scratch spline: refiguring it still sets the ends' flags.
            let temp = self.new_spline(from, to, false);
            self.refigure(temp);
            if self.is_linear(temp) {
                self.p[from].nextcp = fm;
                self.p[to].prevcp = tm;
            }
        }
    }

    /// ApproximateSplineFromPoints: least squares for the two controls.
    fn approx_points(&mut self, from: Pid, to: Pid, mid: &[FitPoint], order2: bool) -> Sid {
        let (fm, tm) = (self.p[from].me, self.p[to].me);
        if order2 {
            let (mut xconst, mut yconst, mut term) = (0.0, 0.0, 0.0);
            for m in mid {
                let (t, t2) = (m.t, m.t * m.t);
                let tf = t - 2.0 * t2;
                term += 2.0 * tf * tf;
                xconst += tf * (fm.x * (1.0 - 2.0 * t + t2) + tm.x * t2 - m.p.x);
                yconst += tf * (fm.y * (1.0 - 2.0 * t + t2) + tm.y * t2 - m.p.y);
            }
            if term != 0.0 {
                let cp = Bp::new(xconst / term, yconst / term);
                self.p[from].nextcp = cp;
                self.p[to].prevcp = cp;
                return self.make(from, to, true);
            }
        } else {
            let (mut xconst, mut yconst, mut f_term, mut t_term) = ([0.0; 2], [0.0; 2], [0.0; 2], [0.0; 2]);
            for m in mid {
                let (t, t2) = (m.t, m.t * m.t);
                let t3 = t * t2;
                let xc = fm.x * (1.0 - 3.0 * t + 3.0 * t2 - t3) + tm.x * t3 - m.p.x;
                let yc = fm.y * (1.0 - 3.0 * t + 3.0 * t2 - t3) + tm.y * t3 - m.p.y;
                let tf = [t - 2.0 * t2 + t3, t2 - t3];
                xconst[0] += tf[0] * xc;
                xconst[1] += tf[1] * xc;
                yconst[0] += tf[0] * yc;
                yconst[1] += tf[1] * yc;
                f_term[0] += 3.0 * tf[0] * tf[0];
                f_term[1] += 3.0 * tf[0] * tf[1];
                t_term[1] += 3.0 * tf[1] * tf[1];
            }
            t_term[0] = f_term[1];
            let determinant = f_term[1] * t_term[0] - f_term[0] * t_term[1];
            if determinant != 0.0 {
                let prev = Bp::new(-(xconst[0] * f_term[1] - xconst[1] * f_term[0]) / determinant, -(yconst[0] * f_term[1] - yconst[1] * f_term[0]) / determinant);
                self.p[to].prevcp = prev;
                self.p[from].nextcp = if f_term[0] != 0.0 {
                    Bp::new((-xconst[0] - t_term[0] * prev.x) / f_term[0], (-yconst[0] - t_term[0] * prev.y) / f_term[0])
                } else {
                    Bp::new((-xconst[1] - t_term[1] * prev.x) / f_term[1], (-yconst[1] - t_term[1] * prev.y) / f_term[1])
                };
                return self.make3(from, to);
            }
        }
        if let Some(s) = self.is_linear_approx(from, to, mid, order2) {
            return s;
        }
        let (ret, nextcp, prevcp) = self.approx_points_old(from, to, mid, order2);
        self.p[from].nextcp = if ret & 1 != 0 { nextcp } else { fm };
        self.p[to].prevcp = if ret & 2 != 0 { prevcp } else { tm };
        self.test_for_linear(from, to);
        self.make(from, to, order2)
    }

    /// ApproximateSplineFromPointsSlopes with `mt_levien`: keeps the end
    /// slopes and picks handle lengths that match the area and moment of
    /// the splines being replaced (Raph Levien's fit).
    fn approx_slopes(&mut self, from: Pid, to: Pid, mid: &[FitPoint], order2: bool) -> Sid {
        self.approx_slopes_mt(from, to, mid, order2, false)
    }

    /// ApproximateSplineFromPointsSlopes; `matrix` picks `mt_matrix`
    /// over `mt_levien`.
    fn approx_slopes_mt(&mut self, from: Pid, to: Pid, mid: &[FitPoint], order2: bool, matrix: bool) -> Sid {
        let (fp, tp) = (self.p[from].clone(), self.p[to].clone());
        let hv_from = !fp.nonextcp && (fp.nextcp.x == fp.me.x || fp.nextcp.y == fp.me.y);
        let hv_to = !tp.noprevcp && (tp.prevcp.x == tp.me.x || tp.prevcp.y == tp.me.y);
        if hv_from || hv_to {
            // Horizontal or vertical slopes stay.
        } else if ((fp.pointtype == Pt::Corner && fp.nonextcp) || (fp.pointtype == Pt::Tangent && ((fp.nonextcp && fp.noprevcp) || !fp.noprevcp)))
            && ((tp.pointtype == Pt::Corner && tp.noprevcp) || (tp.pointtype == Pt::Tangent && ((tp.nonextcp && tp.noprevcp) || !tp.nonextcp)))
        {
            self.p[from].pointtype = Pt::Corner;
            self.p[to].pointtype = Pt::Corner;
            return self.approx_points(from, to, mid, order2);
        }
        if order2 {
            if self.p[from].nonextcp {
                self.p[from].nextcp = self.p[self.nto(from)].me;
            }
            if self.p[to].noprevcp {
                self.p[to].prevcp = self.p[self.pfrom(to)].me;
            }
            let (f, t) = (&self.p[from], &self.p[to]);
            let fromunit = f.nextcp.sub(f.me);
            let tounit = t.prevcp.sub(t.me);
            let hit = intersect_lines(f.nextcp, f.me, t.prevcp, t.me).filter(|n| n.sub(f.me).dot(fromunit) >= 0.0 && n.sub(t.me).dot(tounit) >= 0.0);
            match hit {
                None => {
                    self.p[from].nextcp = self.p[from].me;
                    self.p[to].prevcp = self.p[to].me;
                    self.test_for_linear(from, to);
                }
                Some(n) => {
                    self.p[from].nextcp = n;
                    self.p[to].prevcp = n;
                }
            }
            return self.make(from, to, true);
        }
        if mid.is_empty() {
            let (fm, tm) = (self.p[from].me, self.p[to].me);
            let len = ((tm.x - fm.x) * (tm.x - fm.x) + (tm.y - fm.y) * (tm.y - fm.y)).sqrt();
            if len == 0.0 {
                self.p[from].nextcp = fm;
                self.p[to].prevcp = tm;
            } else {
                let mut noff = self.p[from].nextcp.sub(fm);
                let mut poff = tm.sub(self.p[to].prevcp);
                // The C adds y to itself where it means to square it.
                let nlen = (noff.x * noff.x + noff.y + noff.y).sqrt();
                let plen = (poff.x * poff.x + poff.y + poff.y).sqrt();
                if nlen > len / 3.0 {
                    noff = noff.scale(len / 3.0 / nlen);
                    self.p[from].nextcp = fm.add(noff);
                }
                if plen > len / 3.0 {
                    poff = poff.scale(len / 3.0 / plen);
                    self.p[to].prevcp = tm.add(poff);
                }
            }
            return self.make3(from, to);
        }
        let (fp, tp) = (self.p[from].clone(), self.p[to].clone());
        let mut tounit = if tp.prev.is_some() && ((tp.noprevcp && tp.nonextcp) || self.sl(tp.prev).knownlinear) {
            self.p[self.pfrom(to)].me.sub(tp.me)
        } else if !tp.noprevcp || tp.pointtype == Pt::Corner {
            tp.prevcp.sub(tp.me)
        } else {
            tp.me.sub(tp.nextcp)
        };
        let mut tlen = tounit.norm();
        let mut fromunit = if fp.next.is_some() && ((fp.noprevcp && fp.nonextcp) || self.sl(fp.next).knownlinear) {
            self.p[self.nto(from)].me.sub(fp.me)
        } else if !fp.nonextcp || fp.pointtype == Pt::Corner {
            fp.nextcp.sub(fp.me)
        } else {
            fp.me.sub(fp.prevcp)
        };
        let mut flen = fromunit.norm();
        let mut temp = Sl::default();
        if (tlen == 0.0 || flen == 0.0) && (fp.next.is_none() || tp.prev.is_none()) {
            let ts = self.new_spline(from, to, false);
            self.refigure(ts);
            temp = self.s[ts].clone();
            self.p[from].next = None;
            self.p[to].prev = None;
        }
        if tlen == 0.0 {
            if let Some(pv) = self.p[to].prev {
                temp = self.s[pv].clone();
            }
            let t = &self.p[to];
            if (t.pointtype == Pt::Curve || t.pointtype == Pt::HvCurve) && t.next.is_some() && !t.nonextcp {
                tounit = t.me.sub(t.nextcp);
            } else {
                let at = 0.9999;
                tounit = Bp::new(-(3.0 * temp.s[0].a * at + 2.0 * temp.s[0].b) * at - temp.s[0].c, -(3.0 * temp.s[1].a * at + 2.0 * temp.s[1].b) * at - temp.s[1].c);
            }
            tlen = tounit.norm();
        }
        tounit = Bp::new(tounit.x / tlen, tounit.y / tlen);
        if flen == 0.0 {
            if let Some(nx) = self.p[from].next {
                temp = self.s[nx].clone();
            }
            let f = &self.p[from];
            if (f.pointtype == Pt::Curve || f.pointtype == Pt::HvCurve) && f.prev.is_some() && !f.noprevcp {
                fromunit = f.me.sub(f.prevcp);
            } else {
                let at = 0.0001;
                fromunit = Bp::new((3.0 * temp.s[0].a * at + 2.0 * temp.s[0].b) * at + temp.s[0].c, (3.0 * temp.s[1].a * at + 2.0 * temp.s[1].b) * at + temp.s[1].c);
            }
            flen = fromunit.norm();
        }
        fromunit = Bp::new(fromunit.x / flen, fromunit.y / flen);
        let (fm, tm) = (self.p[from].me, self.p[to].me);
        let mut ftunit = tm.sub(fm);
        let ftlen = ftunit.norm();
        if ftlen != 0.0 {
            ftunit = Bp::new(ftunit.x / ftlen, ftunit.y / ftlen);
        }
        let dot = fromunit.cross(tounit);
        let dot2 = ftunit.cross(tounit);
        if dot < 0.0001 && dot > -0.0001 && dot2 < 0.0001 && dot2 > -0.0001 {
            self.p[from].nextcp = fm;
            self.p[to].prevcp = tm;
            return self.make3(from, to);
        }
        if matrix || ftlen == 0.0 {
            return self.approx_matrix(from, to, mid, [fromunit, tounit, ftunit], ftlen, flen, tlen);
        }
        self.levien(from, to, mid, fromunit, tounit, ftunit, ftlen)
    }

    /// SigmaDeltas: how far the spline strays from the points it replaces,
    /// with penalties for leaving their bounds.
    fn sigma_deltas(&self, s: Sid, mid: &[FitPoint], b: &DBounds, db: &DotBounds) -> f64 {
        let (fm, tm) = (self.p[self.s[s].from].me, self.p[self.s[s].to].me);
        let xdiff = (tm.x - fm.x).abs();
        let ydiff = (tm.y - fm.y).abs();
        let near_vert = ydiff > 2.0 * xdiff;
        let near_horiz = xdiff > 2.0 * ydiff;
        let sp = &self.s[s].s;
        let closest = |k: usize, sought: f64, close_to: f64| {
            let ts = cubic_solve_raw(&sp[k], sought).unwrap_or([-999999.0; 3]);
            let (mut best, mut t) = (9e20, close_to);
            for &v in &ts {
                if v > -0.0001 && v < 1.0001 {
                    let test = (v - close_to).abs();
                    if test < best {
                        best = test;
                        t = v;
                    }
                }
            }
            t
        };
        let mut sum = 0.0;
        for m in mid {
            let t = if near_vert {
                closest(1, m.p.y, m.t)
            } else if near_horiz {
                closest(0, m.p.x, m.t)
            } else {
                (closest(1, m.p.y, m.t) + closest(0, m.p.x, m.t)) / 2.0
            };
            let temp = m.p.x - (((sp[0].a * t + sp[0].b) * t + sp[0].c) * t + sp[0].d);
            sum += temp * temp;
            let temp = m.p.y - (((sp[1].a * t + sp[1].b) * t + sp[1].c) * t + sp[1].d);
            sum += temp * temp;
        }
        let (mut min2, mut max2) = (0.0, db.len);
        for k in 0..2 {
            let (t1, t2) = find_extrema(&sp[k]);
            for t in [t1, t2] {
                if t == -1.0 {
                    continue;
                }
                let x = ((sp[0].a * t + sp[0].b) * t + sp[0].c) * t + sp[0].d;
                let y = ((sp[1].a * t + sp[1].b) * t + sp[1].c) * t + sp[1].d;
                let (v, lo, hi) = if k == 0 { (x, b.minx, b.maxx) } else { (y, b.miny, b.maxy) };
                if v < lo {
                    sum += (v - lo) * (v - lo);
                } else if v > hi {
                    sum += (v - hi) * (v - hi);
                }
                let dot = (x - db.base.x) * db.unit.x + (y - db.base.y) * db.unit.y;
                if dot < min2 {
                    min2 = dot;
                }
                if dot > max2 {
                    max2 = dot;
                }
            }
        }
        if db.min == 0.0 && min2 < 0.0 {
            sum += 10000.0 + min2 * min2;
        } else if min2 < db.min {
            sum += 100.0 + (min2 - db.min) * (min2 - db.min);
        }
        if db.max == db.len && max2 > db.len {
            sum += 10000.0 + (max2 - db.max) * (max2 - db.max);
        } else if max2 > db.max {
            sum += 100.0 + (max2 - db.max) * (max2 - db.max);
        }
        sum
    }

    /// The `mt_matrix` half of ApproximateSplineFromPointsSlopes: solve
    /// for the handle lengths by least squares, and when that points a
    /// handle backwards, search lengths on a grid and refine.
    #[allow(clippy::too_many_arguments)]
    fn approx_matrix(&mut self, from: Pid, to: Pid, mid: &[FitPoint], units: [Bp; 3], ftlen: f64, mut flen: f64, mut tlen: f64) -> Sid {
        const TRY_CNT: usize = 2;
        const DECIMATION: i32 = 5;
        let [fromunit, tounit, ftunit] = units;
        let (fm, tm) = (self.p[from].me, self.p[to].me);
        let (pt_pf_x, pt_pf_y) = (tm.x - fm.x, tm.y - fm.y);
        let (mut consts, mut rt_terms, mut rf_terms) = ([0.0f64; 2], [0.0f64; 2], [0.0f64; 2]);
        for m in mid {
            let (t, t2) = (m.t, m.t * m.t);
            let t3 = t2 * t;
            let factor_from = t - 2.0 * t2 + t3;
            let factor_to = t2 - t3;
            let const_x = fm.x - m.p.x + 3.0 * pt_pf_x * t2 - 2.0 * pt_pf_x * t3;
            let const_y = fm.y - m.p.y + 3.0 * pt_pf_y * t2 - 2.0 * pt_pf_y * t3;
            let temp1 = 3.0 * (t - 2.0 * t2 + t3);
            let (rf_term_x, rf_term_y) = (temp1 * fromunit.x, temp1 * fromunit.y);
            let temp2 = 3.0 * (t2 - t3);
            let (rt_term_x, rt_term_y) = (-temp2 * tounit.x, -temp2 * tounit.y);
            consts[0] += factor_from * (fromunit.x * const_x + fromunit.y * const_y);
            consts[1] += factor_to * (-tounit.x * const_x + -tounit.y * const_y);
            rf_terms[0] += factor_from * (fromunit.x * rf_term_x + fromunit.y * rf_term_y);
            rf_terms[1] += factor_to * (-tounit.x * rf_term_x + -tounit.y * rf_term_y);
            rt_terms[0] += factor_from * (fromunit.x * rt_term_x + fromunit.y * rt_term_y);
            rt_terms[1] += factor_to * (-tounit.x * rt_term_x + -tounit.y * rt_term_y);
        }
        let determinant = rt_terms[0] * rf_terms[1] - rt_terms[1] * rf_terms[0];
        if determinant != 0.0 {
            let mut rt = (consts[1] * rf_terms[0] - consts[0] * rf_terms[1]) / determinant;
            let mut rf = if rf_terms[0] != 0.0 { -(consts[0] + rt * rt_terms[0]) / rf_terms[0] } else { -(consts[1] + rt * rt_terms[1]) / rf_terms[1] };
            // The C assigns inside its conditions, so a failed first test
            // still leaves rf changed for the second.
            let mut first = false;
            if rf >= 0.0 && rt > 0.0 && rf_terms[0] != 0.0 {
                rf = -consts[0] / rf_terms[0];
                first = rf > 0.0;
            }
            if first {
                rt = 0.0;
            } else if rf < 0.0 && rt <= 0.0 && rt_terms[1] != 0.0 {
                rt = -consts[1] / rt_terms[1];
                if rt < 0.0 {
                    rf = 0.0;
                }
            }
            if rt <= 0.0 && rf >= 0.0 {
                self.p[from].nextcp = Bp::new(fm.x + rf * fromunit.x, fm.y + rf * fromunit.y);
                self.p[to].prevcp = Bp::new(tm.x - rt * tounit.x, tm.y - rt * tounit.y);
                return self.make3(from, to);
            }
        }
        let trylen = (tm.x - fm.x) * fromunit.x + (tm.y - fm.y) * fromunit.y;
        if trylen > flen {
            flen = trylen;
        }
        let trylen = (fm.x - tm.x) * tounit.x + (fm.y - tm.y) * tounit.y;
        if trylen > tlen {
            tlen = trylen;
        }
        for m in mid {
            let trylen = (m.p.x - fm.x) * fromunit.x + (m.p.y - fm.y) * fromunit.y;
            if trylen > flen {
                flen = trylen;
            }
            let trylen = (m.p.x - tm.x) * tounit.x + (m.p.y - tm.y) * tounit.y;
            if trylen > tlen {
                tlen = trylen;
            }
        }
        let fdotft = fromunit.x * ftunit.x + fromunit.y * ftunit.y;
        let fmax = if fdotft > 0.0 { ftlen / fdotft } else { 1e10 };
        let tdotft = -tounit.x * ftunit.x - tounit.y * ftunit.y;
        let tmax = if tdotft > 0.0 { ftlen / tdotft } else { 1e10 };
        // ApproxBounds.
        let mut db = DotBounds { unit: ftunit, base: fm, len: ftlen, min: 0.0, max: ftlen };
        let mut b = DBounds { minx: mid[0].p.x, maxx: mid[0].p.x, miny: mid[0].p.y, maxy: mid[0].p.y };
        for m in &mid[1..] {
            if m.p.x > b.maxx {
                b.maxx = m.p.x;
            }
            if m.p.x < b.minx {
                b.minx = m.p.x;
            }
            if m.p.y > b.maxy {
                b.maxy = m.p.y;
            }
            if m.p.y < b.miny {
                b.miny = m.p.y;
            }
            let dot = (m.p.x - db.base.x) * db.unit.x + (m.p.y - db.base.y) * db.unit.y;
            if dot < db.min {
                db.min = dot;
            }
            if dot > db.max {
                db.max = dot;
            }
        }
        let mut bestdiff = [1e20f64; TRY_CNT];
        let (mut besti, mut bestj) = ([-1i32; TRY_CNT], [-1i32; TRY_CNT]);
        let fdiff = flen / DECIMATION as f64;
        let tdiff = tlen / DECIMATION as f64;
        self.p[from].nextcp = fm;
        let temp = self.new_spline(from, to, false);
        for i in 1..DECIMATION {
            self.p[from].nextcp.x += fdiff * fromunit.x;
            self.p[from].nextcp.y += fdiff * fromunit.y;
            self.p[to].prevcp = tm;
            for j in 1..DECIMATION {
                self.p[to].prevcp.x += tdiff * tounit.x;
                self.p[to].prevcp.y += tdiff * tounit.y;
                self.refigure(temp);
                let curdiff = self.sigma_deltas(temp, mid, &b, &db);
                for k in 0..TRY_CNT {
                    if curdiff < bestdiff[k] {
                        for l in (k + 1..TRY_CNT).rev() {
                            bestdiff[l] = bestdiff[l - 1];
                            besti[l] = besti[l - 1];
                            bestj[l] = bestj[l - 1];
                        }
                        bestdiff[k] = curdiff;
                        besti[k] = i;
                        bestj[k] = j;
                        break;
                    }
                }
            }
        }
        let mut finaldiff = 1e20;
        let (mut offn_, mut offp_) = (-1.0f64, -1.0f64);
        let spline = self.make(from, to, false);
        let set_n = |sp: &mut Splines, off: f64| sp.p[from].nextcp = Bp::new(fm.x + off * fromunit.x, fm.y + off * fromunit.y);
        let set_p = |sp: &mut Splines, off: f64| sp.p[to].prevcp = Bp::new(tm.x + off * tounit.x, tm.y + off * tounit.y);
        for k in -1..TRY_CNT as i32 {
            if k < 0 {
                let (ret, nextcp, prevcp) = self.approx_points_old(from, to, mid, false);
                if ret & 1 == 0 || ret & 2 == 0 {
                    continue;
                }
                let temp1 = (prevcp.x - tm.x) * tounit.x + (prevcp.y - tm.y) * tounit.y;
                let temp2 = (nextcp.x - fm.x) * fromunit.x + (nextcp.y - fm.y) * fromunit.y;
                if temp1 <= 0.0 || temp2 <= 0.0 {
                    continue;
                }
                tlen = temp1;
                flen = temp2;
            } else {
                let k = k as usize;
                if bestj[k] < 0 || besti[k] < 0 {
                    continue;
                }
                tlen = bestj[k] as f64 * tdiff;
                flen = besti[k] as f64 * fdiff;
            }
            set_p(self, tlen);
            set_n(self, flen);
            self.refigure(spline);
            let (mut bettern, mut betterp) = (0i32, 0i32);
            let (mut incrn, mut incrp) = (tdiff / 2.0, fdiff / 2.0);
            let (mut offn, mut offp) = (flen, tlen);
            let mut nocnt = 0;
            let mut curdiff = self.sigma_deltas(spline, mid, &b, &db);
            let mut totcnt = 0;
            loop {
                set_n(self, offn + incrn);
                set_p(self, offp);
                self.refigure(spline);
                let fadiff = self.sigma_deltas(spline, mid, &b, &db);
                set_n(self, offn - incrn);
                self.refigure(spline);
                let mut fsdiff = self.sigma_deltas(spline, mid, &b, &db);
                set_n(self, offn);
                if offn - incrn <= 0.0 {
                    fsdiff += 1e10;
                }
                set_p(self, offp + incrp);
                self.refigure(spline);
                let tadiff = self.sigma_deltas(spline, mid, &b, &db);
                set_p(self, offp - incrp);
                self.refigure(spline);
                let mut tsdiff = self.sigma_deltas(spline, mid, &b, &db);
                set_p(self, offp);
                if offp - incrp <= 0.0 {
                    tsdiff += 1e10;
                }
                if offn >= incrn && fsdiff < curdiff && (fsdiff < fadiff && fsdiff < tsdiff && fsdiff < tadiff) {
                    offn -= incrn;
                    if bettern > 0 {
                        incrn /= 2.0;
                    }
                    bettern = -1;
                    nocnt = 0;
                    curdiff = fsdiff;
                } else if offn + incrn < fmax && fadiff < curdiff && (fadiff <= fsdiff && fadiff < tsdiff && fadiff < tadiff) {
                    offn += incrn;
                    if bettern < 0 {
                        incrn /= 2.0;
                    }
                    bettern = 1;
                    nocnt = 0;
                    curdiff = fadiff;
                } else if offp >= incrp && tsdiff < curdiff && (tsdiff <= fsdiff && tsdiff <= fadiff && tsdiff < tadiff) {
                    offp -= incrp;
                    if betterp > 0 {
                        incrp /= 2.0;
                    }
                    betterp = -1;
                    nocnt = 0;
                    curdiff = tsdiff;
                } else if offp + incrp < tmax && tadiff < curdiff && (tadiff <= fsdiff && tadiff <= fadiff && tadiff <= tsdiff) {
                    offp += incrp;
                    if betterp < 0 {
                        incrp /= 2.0;
                    }
                    betterp = 1;
                    nocnt = 0;
                    curdiff = tadiff;
                } else {
                    nocnt += 1;
                    if nocnt > 6 {
                        break;
                    }
                    incrn /= 2.0;
                    incrp /= 2.0;
                }
                if curdiff < 1.0 {
                    break;
                }
                if incrp < tdiff / 1024.0 || incrn < fdiff / 1024.0 {
                    break;
                }
                totcnt += 1;
                if totcnt > 200 {
                    break;
                }
                if offn < 0.0 || offp < 0.0 {
                    break;
                }
            }
            if curdiff < finaldiff {
                finaldiff = curdiff;
                offn_ = offn;
                offp_ = offp;
            }
        }
        self.p[to].noprevcp = offp_ == 0.0;
        self.p[from].nonextcp = offn_ == 0.0;
        set_p(self, offp_);
        set_n(self, offn_);
        self.refigure(spline);
        spline
    }

    #[allow(clippy::too_many_arguments)]
    fn levien(&mut self, from: Pid, to: Pid, mid: &[FitPoint], fromunit: Bp, tounit: Bp, ftunit: Bp, ftlen: f64) -> Sid {
        let fm = self.p[from].me;
        let (mut f, mut m) = (0.0f64, 0.0f64);
        let mut frompoint = from;
        let mut topoint = match self.p[from].next {
            None => to,
            Some(s) => self.s[s].to,
        };
        let norm = |p: Bp| (((p.x - fm.x) * ftunit.x + (p.y - fm.y) * ftunit.y) / ftlen, (-(p.x - fm.x) * ftunit.y + (p.y - fm.y) * ftunit.x) / ftlen);
        loop {
            let (xa, ya) = norm(self.p[frompoint].me);
            let (xb, yb) = norm(self.p[frompoint].nextcp);
            let (xc, yc) = norm(self.p[topoint].prevcp);
            let (xd, yd) = norm(self.p[topoint].me);
            f += ((xb - xa) * (10.0 * ya + 6.0 * yb + 3.0 * yc + yd) + (xc - xb) * (4.0 * ya + 6.0 * yb + 6.0 * yc + 4.0 * yd) + (xd - xc) * (ya + 3.0 * yb + 6.0 * yc + 10.0 * yd)) / 20.0;
            m += (280.0 * xd * xd * yd - 105.0 * xc * xd * yd - 30.0 * xb * xd * yd - 5.0 * xa * xd * yd - 45.0 * xc * xc * yd - 45.0 * xb * xc * yd - 12.0 * xa * xc * yd - 18.0 * xb * xb * yd - 15.0 * xa * xb * yd - 5.0 * xa * xa * yd + 105.0 * xd * xd * yc + 45.0 * xc * xd * yc - 3.0 * xa * xd * yc - 27.0 * xb * xc * yc - 18.0 * xa * xc * yc - 27.0 * xb * xb * yc - 45.0 * xa * xb * yc - 30.0 * xa * xa * yc + 30.0 * xd * xd * yb + 45.0 * xc * xd * yb + 18.0 * xb * xd * yb + 3.0 * xa * xd * yb + 27.0 * xc * xc * yb + 27.0 * xb * xc * yb - 45.0 * xa * xb * yb - 105.0 * xa * xa * yb + 5.0 * xd * xd * ya + 15.0 * xc * xd * ya + 12.0 * xb * xd * ya + 5.0 * xa * xd * ya + 18.0 * xc * xc * ya + 45.0 * xb * xc * ya + 30.0 * xa * xc * ya + 45.0 * xb * xb * ya + 105.0 * xa * xb * ya - 280.0 * xa * xa * ya) / 840.0;
            if topoint == to {
                break;
            }
            let ns = self.p[topoint].next.unwrap();
            frompoint = self.s[ns].from;
            topoint = self.s[ns].to;
        }
        let mut aunit = Bp::new(ftunit.dot(fromunit), ftunit.cross(fromunit));
        let mut bunit = Bp::new(ftunit.scale(-1.0).dot(tounit), ftunit.cross(tounit));
        if aunit.y < 0.0 {
            aunit.y = -aunit.y;
            bunit.y = -bunit.y;
            m = -m;
            f = -f;
        }
        let (mut a_max, mut b_max) = (100.0, 100.0);
        let sab = aunit.y.mul_add(bunit.x, aunit.x * bunit.y);
        if sab != 0.0 {
            a_max = bunit.y / sab;
            b_max = aunit.y / sab;
            if a_max < 0.0 {
                a_max = 100.0;
            }
            if b_max < 0.0 {
                b_max = 100.0;
            }
        }
        let sasa = aunit.y * aunit.y;
        let parallel = (aunit.x == -bunit.x && aunit.y == bunit.y) || (aunit.x == bunit.x && aunit.y == -bunit.y);
        let (ax, ay, bx, by) = (aunit.x, aunit.y, bunit.x, bunit.y);
        let quad = if parallel {
            [0.0, 0.0, -9.0 * ax * sasa, 6.0 * ay * (4.0 * ay + 5.0 * ax * f), 10.0 * ((42.0 * m - 25.0 * f) * ay - 25.0 * ax * f * f)]
        } else {
            [
                -9.0 * ax * (((2.0 * by * bx * ax + ay * (2.0 * bx * bx - 1.0)) * ax - 2.0 * by * bx) * ax - bx * bx * ay),
                12.0 * ((((bx * (30.0 * f * bx - by) - 15.0 * f) * ax + 2.0 * ay - bx * ay * (bx + 30.0 * f * by)) * ax + bx * (by - 15.0 * f * bx)) * ax - ay * bx * bx),
                12.0 * ((((70.0 * m + 15.0 * f) * by * by + bx * (9.0 * by - 70.0 * bx * m - 5.0 * bx * f)) * ax - 5.0 * ay * by * (3.0 * by - 4.0 * bx * (7.0 * m + f))) * ax - bx * (9.0 * by - 70.0 * bx * m - 5.0 * bx * f)),
                16.0 * (((12.0 * ay - 5.0 * ax * (42.0 * m - 17.0 * f)) * by - 70.0 * bx * (3.0 * m - f) * ay - 75.0 * ax * bx * f * f) * by - 75.0 * bx * bx * f * f * ay),
                80.0 * by * (42.0 * by * m - 25.0 * f * (by - bx * f)),
            ]
        };
        let mut solutions = [-999999.0f64; 4];
        quartic_solve(quad, &mut solutions);
        let mut ab: Vec<(f64, f64)> = Vec::new();
        let take = |solutions: &[f64; 4], ab: &mut Vec<(f64, f64)>| {
            for &a in solutions {
                if a >= 0.0 && a < a_max {
                    let b = (20.0 * f - 6.0 * a * ay) / (3.0 * (2.0 * by - a * sab));
                    if b >= 0.0 && b < b_max {
                        ab.push((a, b));
                    }
                }
            }
        };
        take(&solutions, &mut ab);
        let quad = if parallel {
            [0.0, 0.0, 0.0, -3.0 * ax * ay, 4.0 * ay + 5.0 * ax * f]
        } else {
            let sbsb = by * by;
            let sabsab = sab * sab;
            [
                -9.0 * ax * ay * sabsab * sab,
                -3.0 * sabsab * (9.0 * ax * ay * by - (17.0 * ay + 30.0 * ax * f) * sab + 15.0 * bx * sasa),
                18.0 * sab * by * (21.0 * ax * ay * by - (17.0 * ay + 30.0 * ax * f) * sab + 15.0 * bx * sasa),
                -4.0 * (144.0 * ax * ay * sbsb * by + ((-78.0 * ay - 135.0 * ax * f) * sab + 108.0 * bx * sasa) * sbsb + (-125.0 * f * sabsab - 45.0 * bx * f * ay * sab) * by + 150.0 * bx * f * f * sabsab),
                8.0 * by * ((24.0 * ay + 45.0 * ax * f) * sbsb + (15.0 * bx * f * ay - 125.0 * f * sab) * by + 100.0 * bx * f * f * sab),
            ]
        };
        solutions = [-999999.0; 4];
        quartic_solve(quad, &mut solutions);
        take(&solutions, &mut ab);
        let a = (2000.0 * f - 6.0 * by) / (600.0 * ay - 3.0 * sab);
        if a >= 0.0 && a < a_max {
            ab.push((a, 0.01));
        }
        let b = (2000.0 * f - 6.0 * ay) / (600.0 * by - 3.0 * sab);
        if b >= 0.0 && b < b_max {
            ab.push((0.01, b));
        }
        if ab.is_empty() {
            let b = (20.0 * f - 6.0 * a_max * ay) / (3.0 * (2.0 * by - a_max * sab));
            if b >= 0.0 && b < b_max {
                ab.push((a_max, b));
            }
            let a = (20.0 * f - 6.0 * b_max * by) / (3.0 * (2.0 * ay - b_max * sab));
            if a >= 0.0 && a < a_max {
                ab.push((a, b_max));
            }
        }
        if ab.is_empty() {
            ab.push((a_max, b_max));
        }
        let tm = self.p[to].me;
        let cps = |(a, b): (f64, f64)| (Bp::new(fm.x + ftlen * fromunit.x * a, fm.y + ftlen * fromunit.y * a), Bp::new(tm.x + ftlen * tounit.x * b, tm.y + ftlen * tounit.y * b));
        if ab.len() == 1 {
            (self.p[from].nextcp, self.p[to].prevcp) = cps(ab[0]);
        } else {
            let mut best = 1e30;
            for &sol in &ab {
                let (nextcp, prevcp) = cps(sol);
                let c3 = Bp::new(-fm.x + 3.0 * nextcp.x - 3.0 * prevcp.x + tm.x, -fm.y + 3.0 * nextcp.y - 3.0 * prevcp.y + tm.y);
                let c2 = Bp::new(3.0 * fm.x - 6.0 * nextcp.x + 3.0 * prevcp.x, 3.0 * fm.y - 6.0 * nextcp.y + 3.0 * prevcp.y);
                let c1 = Bp::new(-3.0 * fm.x + 3.0 * nextcp.x, -3.0 * fm.y + 3.0 * nextcp.y);
                let approx: Vec<Bp> = (0..99)
                    .map(|i| {
                        let t = (i + 1) as f64 / 100.0;
                        Bp::new(fm.x + t * (c1.x + t * (c2.x + t * c3.x)), fm.y + t * (c1.y + t * (c2.y + t * c3.y)))
                    })
                    .collect();
                let mut errorsum = 0.0;
                let mut last_best_j = 0;
                for mp in mid {
                    let mut error = 1e30;
                    for (j, ap) in approx.iter().enumerate().skip(last_best_j) {
                        let dist = (mp.p.x - ap.x) * (mp.p.x - ap.x) + (mp.p.y - ap.y) * (mp.p.y - ap.y);
                        if dist < error {
                            error = dist;
                            last_best_j = j;
                        }
                    }
                    errorsum += error;
                    if errorsum > best {
                        break;
                    }
                }
                if errorsum < best {
                    best = errorsum;
                    self.p[from].nextcp = nextcp;
                    self.p[to].prevcp = prevcp;
                }
            }
        }
        self.make3(from, to)
    }
}

// ------------------------------------------------------------ simplify

/// FontForge's `simplify_flags`.
pub mod sf {
    pub const CLEANUP: i32 = -1;
    pub const IGNORE_SLOPES: i32 = 1;
    pub const IGNORE_EXTREMA: i32 = 2;
    pub const SMOOTH_CURVES: i32 = 4;
    pub const CHOOSE_HV: i32 = 8;
    pub const FORCE_LINES: i32 = 0x10;
    pub const NEARLY_HV_LINES: i32 = 0x20;
    pub const MERGE_LINES: i32 = 0x40;
    pub const SET_START_TO_EXTREMUM: i32 = 0x80;
    pub const REMOVE_SINGLETON_POINTS: i32 = 0x100;

    /// The Python flag names (`simplifyflags` in python.cpp).
    pub fn from_name(name: &str) -> Option<i32> {
        Some(match name {
            "cleanup" => CLEANUP,
            "ignoreslopes" => IGNORE_SLOPES,
            "ignoreextrema" => IGNORE_EXTREMA,
            "smoothcurves" => SMOOTH_CURVES,
            "choosehv" => CHOOSE_HV,
            "forcelines" => FORCE_LINES,
            "nearlyhvlines" => NEARLY_HV_LINES,
            "mergelines" => MERGE_LINES,
            "setstarttoextremum" | "setstarttoextrema" => SET_START_TO_EXTREMUM,
            "removesingletonpoints" => REMOVE_SINGLETON_POINTS,
            _ => return None,
        })
    }
}

/// FontForge's `struct simplifyinfo`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Simplify {
    pub flags: i32,
    pub err: f64,
    pub tan_bounds: f64,
    pub linefixup: f64,
    pub linelenmax: f64,
}

impl Simplify {
    /// The values the scripting interfaces start from for a font of `em`
    /// units (`{ sf_normal, 0.75, 0.2, 10, 0 }`, then em-based errors).
    pub fn for_em(em: f64) -> Simplify {
        Simplify { flags: 0, err: em / 1000.0, tan_bounds: 0.2, linefixup: em / 500.0, linelenmax: em / 100.0 }
    }
}

impl Splines {
    /// RemoveZeroLengthSplines.
    fn remove_zero_length(&mut self, si: usize, bound: f64) {
        let bound = bound * bound;
        let mut curp = Some(self.set(si).first);
        let mut prev: Option<Pid> = None;
        while let Some(c) = curp {
            let next = self.p[c].next.map(|s| self.s[s].to);
            if Some(c) == next {
                return;
            }
            let (mut plen, mut nlen) = (1e10, 1e10);
            let me = self.p[c].me;
            let d2 = |a: Bp, b: Bp| (a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y);
            let d = |a: Bp, b: Bp| d2(a, b).sqrt();
            if self.p[c].prev.is_some() {
                let pf = &self.p[self.pfrom(c)];
                plen = d2(me, pf.me);
                if plen <= bound {
                    plen = d(me, self.p[c].prevcp) + d(self.p[c].prevcp, pf.nextcp) + d(pf.nextcp, pf.me);
                    plen *= plen;
                }
            }
            if let Some(n) = next {
                nlen = d2(me, self.p[n].me);
                if nlen <= bound {
                    nlen = d(me, self.p[c].nextcp) + d(self.p[c].nextcp, self.p[n].prevcp) + d(self.p[n].prevcp, self.p[n].me);
                    nlen *= nlen;
                }
            }
            let has_prev = self.p[c].prev.is_some();
            if (has_prev && plen <= bound && plen < nlen) || (next.is_some() && nlen <= bound && nlen <= plen) {
                if has_prev && plen <= bound && plen < nlen {
                    let other = self.pfrom(c);
                    self.p[other].nextcp = self.p[c].nextcp;
                    self.p[other].next = self.p[c].next;
                    if let Some(ns) = self.p[c].next {
                        self.s[ns].from = other;
                        self.refigure(ns);
                    }
                } else {
                    let other = next.unwrap();
                    self.p[other].prevcp = self.p[c].prevcp;
                    self.p[other].prev = self.p[c].prev;
                    if let Some(ps) = self.p[c].prev {
                        self.s[ps].to = other;
                        self.refigure(ps);
                    }
                }
                let ss = self.set(si);
                if ss.first == c {
                    let n = next.unwrap();
                    *self.set_mut(si) = Ss { first: n, last: if ss.last == c { n } else { ss.last } };
                } else if ss.last == c {
                    self.set_mut(si).last = prev.unwrap();
                }
            } else {
                prev = Some(c);
            }
            if next == Some(self.set(si).first) {
                break;
            }
            curp = next;
        }
    }

    /// RemoveStupidControlPoints: tiny controls pointing the wrong way,
    /// or past the other end.
    fn remove_stupid_cps(&mut self, si: usize) {
        let mut first: Option<Sid> = None;
        let mut s = self.p[self.set(si).first].next;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            let (f, t) = (self.s[sid].from, self.s[sid].to);
            let unit = self.p[t].me.sub(self.p[f].me);
            let len = unit.x.mul_add(unit.x, unit.y * unit.y).sqrt();
            if len != 0.0 {
                let mut refigure = false;
                let unit = Bp::new(unit.x / len, unit.y / len);
                if !self.p[f].nonextcp {
                    let off = self.p[f].nextcp.sub(self.p[f].me);
                    let normal = off.cross(unit).abs();
                    let dir = off.dot(unit);
                    if (normal < dir && normal < 1.0 && dir < 0.0) || (normal < 0.5 && dir < -0.5) || (normal < 0.1 && dir > len) {
                        self.p[f].nextcp = self.p[f].me;
                        refigure = true;
                    }
                }
                if !self.p[t].noprevcp {
                    let off = self.p[t].me.sub(self.p[t].prevcp);
                    let normal = off.cross(unit).abs();
                    let dir = off.dot(unit);
                    if (normal < -dir && normal < 1.0 && dir < 0.0) || (normal < 0.5 && dir > -0.5 && dir < 0.0) || (normal < 0.1 && dir > len) {
                        self.p[t].prevcp = self.p[t].me;
                        refigure = true;
                    }
                }
                if refigure {
                    self.refigure(sid);
                }
            }
            first.get_or_insert(sid);
            s = self.p[self.s[sid].to].next;
        }
    }

    /// IterateSplineSolveFixup.
    fn iterate_solve_fixup(sp: &Spline1, tmin: f64, tmax: f64, sought: f64) -> f64 {
        let (tmin, tmax) = if tmin > tmax { (tmax, tmin) } else { (tmin, tmax) };
        let mut t = iterate_spline_solve(sp, tmin, tmax, sought);
        if t == -1.0 {
            return -1.0;
        }
        let mut val = (sp.at(t) - sought).abs();
        if val != 0.0 {
            let mut factor = 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0;
            while factor > 0.5 {
                let tp = (t + (factor * t) / D_RE_FACTOR).min(tmax);
                let tm = (t - (factor * t) / D_RE_FACTOR).max(tmin);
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
        if t == 0.0 && !within_rounding(sought, sought + val, 16.0) {
            return -1.0;
        }
        if t == tmax || t == tmin {
            let w = |a: f64| within_rounding(a, a + val, 16.0);
            return if w(sought) || w(sp.a) || w(sp.b) || w(sp.c) || w(sp.d) { t } else { -1.0 };
        }
        if t >= tmin && t <= tmax { t } else { -1.0 }
    }

    /// AdjacentSplinesMatch: is every point of s2 close to s1?
    fn adjacent_splines_match(&self, s1: Sid, s2: Sid, s2forward: bool) -> f64 {
        let (f2, _, _, t2) = self.ends(s2);
        let (xoff, yoff) = ((t2.x - f2.x).abs(), (t2.y - f2.y).abs());
        let k = if xoff > yoff { 0 } else { 1 };
        let (e0, e1) = find_extrema(&self.s[s1].s[k]);
        let ts = [e0, e1];
        let (mut t, tdiff, t1start, t1end) = if s2forward {
            let last = if ts[1] != -1.0 { ts[1] } else if ts[0] != -1.0 { ts[0] } else { 0.0 };
            (0.0, 1.0 / 16.0, last, 1.0)
        } else {
            (1.0, -1.0 / 16.0, 0.0, if ts[0] == -1.0 { 1.0 } else { ts[0] })
        };
        let mut t1 = -1.0;
        while (s2forward && t <= 1.0) || (!s2forward && t >= 0.0) {
            let at = self.eval(s2, t);
            t1 = Self::iterate_solve_fixup(&self.s[s1].s[k], t1start, t1end, at.get(k));
            if !(0.0..=1.0).contains(&t1) {
                return -1.0;
            }
            let p1 = self.eval(s1, t1);
            if (at.x - p1.x).abs() + (at.y - p1.y).abs() > 0.5 {
                return -1.0;
            }
            t += tdiff;
        }
        t1
    }

    /// SSRemoveBacktracks: a spline that doubles back over its neighbour.
    fn remove_backtracks(&mut self, si: usize) {
        let mut sp = self.set(si).first;
        loop {
            if self.p[sp].next.is_some() && self.p[sp].prev.is_some() {
                let (nsp, psp) = (self.nto(sp), self.pfrom(sp));
                let me = self.p[sp].me;
                let ndir = self.p[nsp].me.sub(me);
                let pdir = self.p[psp].me.sub(me);
                let (nlen, plen) = (ndir.dot(ndir), pdir.dot(pdir));
                let dot = ndir.dot(pdir);
                let pdot = ndir.cross(pdir).abs();
                if dot > 0.0 && dot > pdot {
                    let (sn, spv) = (self.p[sp].next.unwrap(), self.p[sp].prev.unwrap());
                    let mut t = -1.0;
                    if nlen > plen && { t = self.adjacent_splines_match(sn, spv, false); t != -1.0 } {
                        let isp = self.bisect(sn, t);
                        let off = self.p[isp].nextcp.sub(self.p[isp].me);
                        self.p[psp].nextcp = self.p[psp].me.add(off);
                        self.p[psp].nonextcp = self.p[isp].nonextcp;
                        let isn = self.p[isp].next.unwrap();
                        self.p[psp].next = Some(isn);
                        self.s[isn].from = psp;
                        if self.s[isn].order2 {
                            self.merge_order2_cps(psp, nsp);
                        }
                        self.refigure(isn);
                        self.fix_ends(si, sp, psp);
                        sp = psp;
                    } else if nlen < plen && { t = self.adjacent_splines_match(spv, sn, true); t != -1.0 } {
                        let isp = self.bisect(spv, t);
                        let off = self.p[isp].prevcp.sub(self.p[isp].me);
                        self.p[nsp].prevcp = self.p[nsp].me.add(off);
                        self.p[nsp].noprevcp = self.p[isp].noprevcp;
                        let isv = self.p[isp].prev.unwrap();
                        self.p[nsp].prev = Some(isv);
                        self.s[isv].to = nsp;
                        if self.s[self.p[psp].next.unwrap()].order2 {
                            self.merge_order2_cps(psp, nsp);
                        }
                        self.refigure(isv);
                        self.fix_ends(si, sp, psp);
                        sp = psp;
                    }
                    let _ = t;
                }
            }
            if self.p[sp].next.is_none() {
                break;
            }
            sp = self.nto(sp);
            if sp == self.set(si).first {
                break;
            }
        }
    }

    fn merge_order2_cps(&mut self, psp: Pid, nsp: Pid) {
        if self.p[psp].nonextcp || self.p[nsp].noprevcp {
            self.p[psp].nextcp = self.p[psp].me;
            self.p[nsp].prevcp = self.p[nsp].me;
        } else {
            let (a, b) = (self.p[psp].nextcp, self.p[nsp].prevcp);
            let m = Bp::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
            self.p[psp].nextcp = m;
            self.p[nsp].prevcp = m;
        }
    }

    fn fix_ends(&mut self, si: usize, gone: Pid, by: Pid) {
        let ss = self.set_mut(si);
        if ss.first == gone {
            ss.first = by;
        }
        if ss.last == gone {
            ss.last = by;
        }
    }

    /// SPisExtremum (the one Simplify uses).
    fn sp_is_extremum(&self, sp: Pid) -> bool {
        let p = &self.p[sp];
        if p.prev.is_none() || p.next.is_none() {
            return true;
        }
        let (nsp, psp) = (self.nto(sp), self.pfrom(sp));
        let (nl, pl) = (self.sl(p.next).knownlinear, self.sl(p.prev).knownlinear);
        let (n, pr) = (&self.p[nsp], &self.p[psp]);
        if (!nl && pl && (real_within(p.me.x, pr.me.x, 0.02) || real_within(p.me.y, pr.me.y, 0.02))) || (!pl && nl && (real_within(p.me.x, n.me.x, 0.02) || real_within(p.me.y, n.me.y, 0.02))) {
            return true;
        }
        let prev = if pl { pr.me } else if !p.noprevcp { p.prevcp } else { pr.nextcp };
        let next = if nl { n.me } else if !p.nonextcp { p.nextcp } else { n.prevcp };
        let me = p.me;
        if nl && pl && ((me.x == n.me.x && me.x == pr.me.x && ((me.y <= n.me.y && pr.me.y <= me.y) || (me.y >= n.me.y && pr.me.y >= me.y))) || (me.y == n.me.y && me.y == pr.me.y && ((me.x <= n.me.x && pr.me.x <= me.x) || (me.x >= n.me.x && pr.me.x >= me.x)))) {
            return false;
        }
        if prev.x == me.x && next.x == me.x {
            return !(prev.y == me.y && next.y == me.y);
        }
        if prev.y == me.y && next.y == me.y {
            return true;
        }
        (prev.x <= me.x && next.x <= me.x) || (prev.x >= me.x && next.x >= me.x) || (prev.y <= me.y && next.y <= me.y) || (prev.y >= me.y && next.y >= me.y)
    }

    /// SecondDerivative: d²y/dx².
    fn second_derivative(&self, s: Sid, t: f64) -> f64 {
        let [x, y] = self.s[s].s;
        let dydt = (3.0 * y.a * t + 2.0 * y.b) * t + y.c;
        let dxdt = (3.0 * x.a * t + 2.0 * x.b) * t + x.c;
        let d2ydt2 = 6.0 * y.a * t + 2.0 * y.b;
        let d2xdt2 = 6.0 * x.a * t + 2.0 * x.b;
        let top = d2ydt2 * dxdt - dydt * d2xdt2;
        if dxdt == 0.0 {
            return if top == 0.0 { 0.0 } else if top > 0.0 { 1e10 } else { -1e10 };
        }
        top / (dxdt * dxdt)
    }

    fn is_d2_change(&self, sp: Pid) -> bool {
        let n = self.second_derivative(self.p[sp].next.unwrap(), 0.0);
        let p = self.second_derivative(self.p[sp].prev.unwrap(), 1.0);
        !((n >= 0.0 && p >= 0.0) || (n <= 0.0 && p <= 0.0))
    }

    /// SplinesRemoveBetweenMaybe: replaces the splines from `from` to
    /// `to` with one, if it stays within `err` of them.
    fn remove_between_maybe(&mut self, from: Pid, to: Pid, flags: i32, err: f64) -> bool {
        let afterfrom = self.nto(from);
        let (fncp, tpcp) = (self.p[from].nextcp, self.p[to].prevcp);
        let (fnoncp, tnopcp) = (self.p[from].nonextcp, self.p[to].noprevcp);
        let (fpt, tpt) = (self.p[from].pointtype, self.p[to].pointtype);
        let order2 = self.sl(self.p[from].next).order2;
        if afterfrom == to || from == to {
            return false;
        }
        let fp = self.fps_between(from, to);
        let mid = &fp[..fp.len() - 1];
        if flags & sf::IGNORE_SLOPES == 0 {
            self.approx_slopes(from, to, mid, order2);
        } else {
            self.approx_points(from, to, mid, order2);
        }
        let new = self.p[from].next.unwrap();
        let good = (1..fp.len()).rev().all(|i| self.near_point(new, fp[i].p, err) != -1.0);
        if good {
            if !self.is_linear_make(new) {
                self.categorize(from);
                self.categorize(to);
            }
        } else {
            let old = self.p[afterfrom].prev;
            self.p[from].next = old;
            self.p[from].nextcp = fncp;
            self.p[from].nonextcp = fnoncp;
            self.p[from].pointtype = fpt;
            let mut sp = afterfrom;
            while self.nto(sp) != to {
                sp = self.nto(sp);
            }
            self.p[to].prev = self.p[sp].next;
            self.p[to].prevcp = tpcp;
            self.p[to].noprevcp = tnopcp;
            self.p[to].pointtype = tpt;
        }
        good
    }

    /// Spline2Interpolate: can an order 2 point become implied?
    fn spline2_interpolate(&mut self, mid: Pid, err: f64) -> bool {
        let midme = self.p[mid].me;
        let (from, to) = (self.pfrom(mid), self.nto(mid));
        let fp = self.fps_between(from, to);
        let (a, b) = (self.p[mid].prevcp, self.p[mid].nextcp);
        self.p[mid].me = Bp::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
        let (ns, ps) = (self.p[mid].next.unwrap(), self.p[mid].prev.unwrap());
        self.refigure(ns);
        self.refigure(ps);
        let tot = fp.len();
        let good = (1..tot).rev().all(|i| {
            let test = fp[i].p;
            if i > tot / 2 {
                self.near_point(ns, test, err) != -1.0 || self.near_point(ps, test, err) != -1.0
            } else {
                self.near_point(ps, test, err) != -1.0 || self.near_point(ns, test, err) != -1.0
            }
        });
        if !good {
            self.p[mid].me = midme;
            self.refigure(ns);
            self.refigure(ps);
        }
        good
    }

    /// SPInterpolate: could TrueType imply this point?
    fn sp_interpolate(&self, sp: Pid) -> bool {
        let p = &self.p[sp];
        !p.dontinterpolate && !p.nonextcp && !p.noprevcp && real_within(p.me.x, (p.nextcp.x + p.prevcp.x) / 2.0, 0.1) && real_within(p.me.y, (p.nextcp.y + p.prevcp.y) / 2.0, 0.1)
    }

    /// _SplinesRemoveMidMaybe.
    fn remove_mid_maybe_inner(&mut self, mid: Pid, flags: i32, err: f64, lenmax2: f64) -> bool {
        if self.p[mid].prev.is_none() || self.p[mid].next.is_none() {
            return false;
        }
        let (from, to) = (self.pfrom(mid), self.nto(mid));
        if flags & sf::IGNORE_EXTREMA == 0 && self.sp_is_extremum(mid) {
            return false;
        }
        let prev_order2 = self.sl(self.p[mid].prev).order2;
        if flags & sf::IGNORE_EXTREMA == 0 && prev_order2 && self.is_d2_change(mid) {
            return false;
        }
        let (nl, pl) = (self.sl(self.p[mid].next).knownlinear, self.sl(self.p[mid].prev).knownlinear);
        let (m, fm, tm) = (self.p[mid].clone(), self.p[from].me, self.p[to].me);
        if flags & sf::MERGE_LINES == 0 && (m.pointtype == Pt::Corner || pl || nl) {
            let nextu = if nl || m.nonextcp { tm.sub(m.me) } else { m.nextcp.sub(m.me) };
            let prevu = if pl || m.noprevcp { fm.sub(m.me) } else { m.prevcp.sub(m.me) };
            let (nlen, plen) = (nextu.norm(), prevu.norm());
            if nlen == 0.0 || plen == 0.0 {
                // Not a real corner.
            } else if nextu.dot(prevu) / (nlen * plen) > if nlen + plen > 20.0 { -0.98 } else { -0.95 } {
                let flen = (fm.x - m.me.x) * (fm.x - m.me.x) + (fm.y - m.me.y) * (fm.y - m.me.y);
                let tlen = (tm.x - m.me.x) * (tm.x - m.me.x) + (tm.y - m.me.y) * (tm.y - m.me.y);
                if !((flen < 0.7 && tlen < 0.7) || flen < 0.25 || tlen < 0.25) {
                    return false;
                }
            }
            if pl && nl {
                if fm.x == tm.x {
                    if m.me.x != tm.x {
                        return false;
                    }
                } else if fm.y == tm.y {
                    if m.me.y != tm.y {
                        return false;
                    }
                } else if !real_ratio((fm.y - tm.y) / (fm.x - tm.x), (m.me.y - tm.y) / (m.me.x - tm.x), 0.05) {
                    return false;
                }
            } else if pl {
                if (m.me.x - fm.x) * (m.me.x - fm.x) + (m.me.y - fm.y) * (m.me.y - fm.y) > lenmax2 {
                    return false;
                }
            } else if (m.me.x - tm.x) * (m.me.x - tm.x) + (m.me.y - tm.y) * (m.me.y - tm.y) > lenmax2 {
                return false;
            }
        }
        if self.sl(self.p[mid].next).order2 && self.sp_interpolate(from) && self.sp_interpolate(to) && self.sp_interpolate(mid) {
            return false;
        }
        self.remove_between_maybe(from, to, flags, err)
    }

    /// SplinesRemoveMidMaybe.
    fn remove_mid_maybe(&mut self, mid: Pid, flags: i32, err: f64, lenmax2: f64) -> bool {
        let mut changed1 = false;
        if self.sl(self.p[mid].next).order2 {
            let p = &self.p[mid];
            if !p.dontinterpolate && !p.nonextcp && !p.noprevcp && !(real_within(p.me.x, (p.nextcp.x + p.prevcp.x) / 2.0, 0.1) && real_within(p.me.y, (p.nextcp.y + p.prevcp.y) / 2.0, 0.1)) {
                changed1 = self.spline2_interpolate(mid, err);
            }
        }
        self.remove_mid_maybe_inner(mid, flags, err, lenmax2) || changed1
    }

    /// Calls `f` on each spline of a set, from its first point's.
    fn splines_of(&self, si: usize) -> Vec<Sid> {
        let mut out = Vec::new();
        let mut first: Option<Sid> = None;
        let mut s = self.p[self.set(si).first].next;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            first.get_or_insert(sid);
            out.push(sid);
            s = self.p[self.s[sid].to].next;
        }
        out
    }

    /// SPLNearlyHvCps.
    fn nearly_hv_cps(&mut self, si: usize, err: f64) {
        let mut first: Option<Sid> = None;
        let mut s = self.p[self.set(si).first].next;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            first.get_or_insert(sid);
            let (f, t, o2) = (self.s[sid].from, self.s[sid].to, self.s[sid].order2);
            let mut refresh = false;
            let near = |v: f64| v < err && v > -err;
            if !self.p[f].nonextcp && near(self.p[f].nextcp.x - self.p[f].me.x) {
                self.p[f].nextcp.x = self.p[f].me.x;
                if o2 {
                    self.p[t].prevcp = self.p[f].nextcp;
                }
                refresh = true;
            } else if !self.p[f].nonextcp && near(self.p[f].nextcp.y - self.p[f].me.y) {
                self.p[f].nextcp.y = self.p[f].me.y;
                if o2 {
                    self.p[t].prevcp = self.p[f].nextcp;
                }
                refresh = true;
            }
            if !self.p[t].noprevcp && near(self.p[t].prevcp.x - self.p[t].me.x) {
                self.p[t].prevcp.x = self.p[t].me.x;
                if o2 {
                    self.p[f].nextcp = self.p[t].prevcp;
                }
                refresh = true;
            } else if !self.p[t].noprevcp && near(self.p[t].prevcp.y - self.p[t].me.y) {
                self.p[t].prevcp.y = self.p[t].me.y;
                if o2 {
                    self.p[f].nextcp = self.p[t].prevcp;
                }
                refresh = true;
            }
            if refresh {
                self.refigure(sid);
            }
            s = self.p[self.s[sid].to].next;
        }
    }

    /// SPLNearlyHvLines.
    fn nearly_hv_lines(&mut self, si: usize, err: f64) {
        let mut first: Option<Sid> = None;
        let mut s = self.p[self.set(si).first].next;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            first.get_or_insert(sid);
            if self.s[sid].knownlinear {
                let (f, t, o2) = (self.s[sid].from, self.s[sid].to, self.s[sid].order2);
                let (fm, tm) = (self.p[f].me, self.p[t].me);
                for k in 0..2 {
                    let d = tm.get(k) - fm.get(k);
                    if d < err && d > -err {
                        let nv = self.p[t].nextcp.get(k) + (fm.get(k) - tm.get(k));
                        self.p[t].nextcp.set(k, nv);
                        if o2 {
                            if let Some(ns) = self.p[t].next {
                                let nt = self.s[ns].to;
                                self.p[nt].prevcp.set(k, nv);
                            }
                        }
                        self.p[t].me.set(k, fm.get(k));
                        self.p[t].prevcp = self.p[t].me;
                        self.p[f].nextcp = self.p[f].me;
                        self.refigure(sid);
                        self.refigure_opt(self.p[t].next);
                        break;
                    }
                }
            }
            s = self.p[self.s[sid].to].next;
        }
    }

    /// SplineCloseToLinear: does the spline stray less than `err` from
    /// its chord?
    fn close_to_linear(&mut self, s: Sid, err: f64) -> bool {
        let (fm, fnc, tpc, tm) = self.ends(s);
        let to_me = tm.sub(fm);
        let angle = to_me.y.atan2(to_me.x);
        let (si, co) = (angle.sin(), angle.cos());
        let rot = |v: Bp| Bp::new(v.x * co + v.y * si, -v.x * si + v.y * co);
        let from = Sp { me: Bp::default(), nextcp: rot(fnc.sub(fm)), ..self.p[self.s[s].from].clone() };
        let to = Sp { me: rot(to_me), prevcp: rot(tpc.sub(fm)), ..self.p[self.s[s].to].clone() };
        self.p.push(from);
        self.p.push(to);
        let (f, t) = (self.p.len() - 2, self.p.len() - 1);
        let tmp = self.new_spline(f, t, self.s[s].order2);
        self.refigure(tmp);
        let y = self.s[tmp].s[1];
        let (t1, t2) = find_extrema(&y);
        if t1 == -1.0 {
            return true;
        }
        let v = y.at(t1);
        if v > err || v < -err {
            return false;
        }
        if t2 == -1.0 {
            return true;
        }
        let v = y.at(t2);
        v <= err && v >= -err
    }

    /// SPLNearlyLines.
    fn nearly_lines(&mut self, si: usize, err: f64) -> bool {
        let mut changed = false;
        for sid in self.splines_of(si) {
            if self.s[sid].islinear {
                continue;
            }
            if self.s[sid].knownlinear || self.close_to_linear(sid, err) {
                let (f, t) = (self.s[sid].from, self.s[sid].to);
                self.p[f].nextcp = self.p[f].me;
                self.p[t].prevcp = self.p[t].me;
                self.refigure(sid);
                changed = true;
            }
        }
        changed
    }

    /// SPLForceLines: bumps no taller than `bump_size` beside a long line
    /// are pulled into it.
    fn force_lines(&mut self, si: usize, bump_size: f64, em: Option<f64>) {
        let minlen = em.map_or(50.0, |e| e / 20.0);
        let order2 = self.p[self.set(si).first].next.is_some_and(|s| self.s[s].order2);
        let mut first: Option<Sid> = None;
        let mut s = self.p[self.set(si).first].next;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            first.get_or_insert(sid);
            if self.s[sid].knownlinear {
                let chord = |me: &Splines| me.p[me.s[sid].to].me.sub(me.p[me.s[sid].from].me);
                let mut unit = chord(self);
                let mut len = unit.norm();
                if len >= minlen {
                    unit = Bp::new(unit.x / len, unit.y / len);
                    'outer: loop {
                        let mut any = false;
                        let sf_ = self.s[sid].from;
                        if let Some(pv) = self.p[sf_].prev.filter(|pv| *pv != sid) {
                            let sp = self.s[pv].from;
                            let d = self.p[sp].me.sub(self.p[sf_].me);
                            let len2 = d.norm();
                            let diff = d.x * unit.y - d.y * unit.x;
                            if len2 < len && diff.abs() <= bump_size {
                                let off = Bp::new(diff * unit.y, -diff * unit.x);
                                let p = &mut self.p[sp];
                                p.me = p.me.sub(off);
                                p.prevcp = p.prevcp.sub(off);
                                if order2 && p.prev.is_some() && !p.noprevcp {
                                    let pf = self.pfrom(sp);
                                    self.p[pf].nextcp = self.p[sp].prevcp;
                                }
                                self.p[sp].nextcp = self.p[sp].me;
                                if self.p[sp].next == first {
                                    first = None;
                                }
                                let ss = self.set(si);
                                if sf_ == ss.first {
                                    *self.set_mut(si) = Ss { first: sp, last: if ss.first == ss.last { sp } else { ss.last } };
                                }
                                self.p[sp].next = Some(sid);
                                self.s[sid].from = sp;
                                self.refigure(sid);
                                self.refigure_opt(self.p[sp].prev);
                                self.p[sp].pointtype = Pt::Corner;
                                any = true;
                                unit = chord(self);
                                len = unit.norm();
                                if len < minlen {
                                    break 'outer;
                                }
                                unit = Bp::new(unit.x / len, unit.y / len);
                            }
                        }
                        let st = self.s[sid].to;
                        if let Some(nx) = self.p[st].next.filter(|nx| *nx != sid) {
                            let sp = self.s[nx].to;
                            let d = self.p[sp].me.sub(self.p[st].me);
                            let len2 = d.norm();
                            let diff = d.x * unit.y - d.y * unit.x;
                            if len2 < len && diff.abs() <= bump_size {
                                let off = Bp::new(diff * unit.y, -diff * unit.x);
                                let p = &mut self.p[sp];
                                p.me = p.me.sub(off);
                                p.nextcp = p.nextcp.sub(off);
                                if order2 && p.next.is_some() && !p.nonextcp {
                                    let nt = self.nto(sp);
                                    self.p[nt].prevcp = self.p[sp].nextcp;
                                }
                                self.p[sp].prevcp = self.p[sp].me;
                                if self.p[sp].prev == first {
                                    first = None;
                                }
                                let ss = self.set(si);
                                if st == ss.last {
                                    *self.set_mut(si) = Ss { first: if ss.first == ss.last { sp } else { ss.first }, last: sp };
                                }
                                self.p[sp].prev = Some(sid);
                                self.s[sid].to = sp;
                                self.refigure(sid);
                                self.refigure_opt(self.p[sp].next);
                                self.p[sp].pointtype = Pt::Corner;
                                any = true;
                                unit = chord(self);
                                len = unit.norm();
                                if len < minlen {
                                    break 'outer;
                                }
                                unit = Bp::new(unit.x / len, unit.y / len);
                            }
                        }
                        if !any {
                            break;
                        }
                    }
                }
            }
            s = self.p[self.s[sid].to].next;
        }
    }

    /// SPLSmoothControlPoints: nearly-aligned controls made collinear.
    fn smooth_cps(&mut self, si: usize, tan_bounds: f64, vert_check: bool) {
        let first_p = self.set(si).first;
        if self.p[first_p].next.is_some_and(|s| self.s[s].order2) {
            return;
        }
        let mut sp = first_p;
        loop {
            let p = self.p[sp].clone();
            let pl = p.prev.is_some_and(|s| self.s[s].knownlinear);
            let nl = p.next.is_some_and(|s| self.s[s].knownlinear);
            if (!p.nonextcp && !p.noprevcp && p.pointtype == Pt::Corner) || ((p.pointtype == Pt::Corner || p.pointtype == Pt::Curve || p.pointtype == Pt::HvCurve) && ((!p.nonextcp && p.noprevcp && pl) || (!p.noprevcp && p.nonextcp && nl))) {
                let next = if p.nonextcp { self.p[self.nto(sp)].me } else { p.nextcp };
                // The C takes `prev->to`, the point itself, for a missing control.
                let prev = if p.noprevcp { p.me } else { p.prevcp };
                let mut unit = next.sub(p.me);
                let len = unit.norm();
                unit = Bp::new(unit.x / len, unit.y / len);
                let para = (p.me.x - prev.x) * unit.x + (p.me.y - prev.y) * unit.y;
                let norm = (p.me.x - prev.x) * unit.y - (p.me.y - prev.y) * unit.x;
                let tn = if para == 0.0 { 1000.0 } else { (norm / para).abs() };
                'apply: {
                    if !(tn < tan_bounds && para > 0.0) {
                        break 'apply;
                    }
                    let mut found = false;
                    let mut unit2 = p.me.sub(p.prevcp);
                    let len2 = unit2.norm();
                    unit2 = Bp::new(unit2.x / len2, unit2.y / len2);
                    if vert_check {
                        if unit.x.abs() > unit.y.abs() {
                            if (unit.y <= 0.0 && unit2.y >= 0.0) || (unit.y >= 0.0 && unit2.y <= 0.0) {
                                unit2 = Bp::new(if unit2.x < 0.0 { -1.0 } else { 1.0 }, 0.0);
                                found = true;
                            }
                        } else if (unit.x <= 0.0 && unit2.x >= 0.0) || (unit.x >= 0.0 && unit2.x <= 0.0) {
                            unit2 = Bp::new(0.0, if unit2.y < 0.0 { -1.0 } else { 1.0 });
                            found = true;
                        }
                    }
                    if p.nonextcp {
                        if len < len2 {
                            break 'apply;
                        }
                        unit2 = unit;
                    } else if p.noprevcp {
                        if len2 < len {
                            break 'apply;
                        }
                    } else if !found {
                        unit2 = Bp::new((unit.x * len + unit2.x * len2) / (len + len2), (unit.y * len + unit2.y * len2) / (len + len2));
                    }
                    let q = &mut self.p[sp];
                    q.nextcp = Bp::new(q.me.x + len * unit2.x, q.me.y + len * unit2.y);
                    q.prevcp = Bp::new(q.me.x - len2 * unit2.x, q.me.y - len2 * unit2.y);
                    q.pointtype = Pt::Curve;
                    self.refigure_opt(self.p[sp].prev);
                    self.refigure_opt(self.p[sp].next);
                }
            }
            if self.p[sp].next.is_none() {
                break;
            }
            sp = self.nto(sp);
            if sp == self.set(si).first {
                break;
            }
        }
    }

    /// GetNextUnitVector.
    fn next_unit_vector(&self, sp: Pid) -> Bp {
        let p = &self.p[sp];
        let uv = match p.next {
            None => Bp::default(),
            Some(s) if self.s[s].knownlinear => self.p[self.s[s].to].me.sub(p.me),
            Some(s) if p.nonextcp => self.p[self.s[s].to].prevcp.sub(p.me),
            Some(_) => p.nextcp.sub(p.me),
        };
        let len = uv.norm();
        if len != 0.0 { Bp::new(uv.x / len, uv.y / len) } else { uv }
    }

    /// isExtreme: a point where both sides run horizontally or vertically.
    fn is_extreme(&self, sp: Pid) -> bool {
        let p = &self.p[sp];
        if p.next.is_none() || p.prev.is_none() {
            return true;
        }
        if p.nonextcp {
            if !self.sl(p.next).knownlinear {
                return false;
            }
            let n = self.p[self.nto(sp)].me;
            if !(n.x == p.me.x || n.y == p.me.y) {
                return false;
            }
        } else if p.nextcp.x != p.me.x && p.nextcp.y != p.me.y {
            return false;
        }
        if p.noprevcp {
            if !self.sl(p.prev).knownlinear {
                return false;
            }
            let pv = self.p[self.pfrom(sp)].me;
            if !(pv.x == p.me.x || pv.y == p.me.y) {
                return false;
            }
        } else if p.prevcp.x != p.me.x && p.prevcp.y != p.me.y {
            return false;
        }
        true
    }

    /// SPLStartToExtremum for this set and every set after it, as the C
    /// walks the rest of the list.
    fn start_to_extremum_from(&mut self, si: usize) {
        for sj in si..self.sets.len() {
            let Some(ss) = self.sets[sj] else { continue };
            if ss.first != ss.last {
                continue;
            }
            let mut sp = ss.first;
            while !self.is_extreme(sp) {
                sp = self.nto(sp);
                if sp == ss.first {
                    break;
                }
            }
            if sp != ss.first {
                *self.set_mut(sj) = Ss { first: sp, last: sp };
            }
        }
    }

    /// SplinePointListSimplify.
    fn point_list_simplify(&mut self, si: usize, smpl: &Simplify, em: Option<f64>) {
        let flags = smpl.flags;
        let on = |f: i32| flags != sf::CLEANUP && flags & f != 0;
        let lenmax2 = smpl.linelenmax * smpl.linelenmax;
        self.remove_zero_length(si, 0.1);
        self.remove_stupid_cps(si);
        self.remove_backtracks(si);
        if on(sf::SET_START_TO_EXTREMUM) {
            self.start_to_extremum_from(si);
        }
        let f0 = self.set(si).first;
        if self.p[f0].next.is_some_and(|s| self.s[s].to == f0) && self.p[f0].nonextcp && self.p[f0].noprevcp {
            return;
        }
        if on(sf::FORCE_LINES) {
            self.nearly_hv_lines(si, smpl.linefixup);
            self.force_lines(si, smpl.linefixup, em);
        }
        let f0 = self.set(si).first;
        if flags != sf::CLEANUP && self.p[f0].prev.is_some() && self.p[f0].prev != self.p[f0].next {
            // Everything between two extrema first.
            let mut sp = f0;
            loop {
                if self.p[sp].next.is_none() {
                    break;
                }
                if self.sp_is_extremum(sp) {
                    let suv = self.next_unit_vector(sp);
                    let mut nsp = self.nto(sp);
                    let mut nogood = false;
                    while nsp != sp {
                        if self.p[nsp].next.is_none() {
                            break;
                        }
                        let pf = self.pfrom(nsp);
                        let d = self.p[nsp].me.sub(self.p[pf].me);
                        if self.sl(self.p[nsp].prev).knownlinear && d.x * d.x + d.y * d.y >= lenmax2 {
                            nogood = true;
                            break;
                        }
                        let nuv = self.next_unit_vector(nsp);
                        let dt = suv.x * nuv.x + suv.y * nuv.y;
                        if dt < 0.0 {
                            if dt <= -0.1 {
                                nogood = true;
                            }
                            break;
                        }
                        if self.sp_is_extremum(nsp) || nsp == self.set(si).first {
                            break;
                        }
                        nsp = self.nto(nsp);
                    }
                    if !nogood {
                        if nsp == sp {
                            break;
                        }
                        if self.nto(sp) != nsp && self.remove_between_maybe(sp, nsp, flags, smpl.err) {
                            let ss = self.set(si);
                            if ss.last == ss.first {
                                *self.set_mut(si) = Ss { first: sp, last: sp };
                            }
                        }
                    }
                    sp = nsp;
                } else {
                    sp = self.nto(sp);
                }
                if sp == self.set(si).first {
                    break;
                }
            }
            loop {
                let first = self.pfrom(self.set(si).first);
                if self.p[first].prev == self.p[first].next {
                    return;
                }
                if !self.remove_mid_maybe(self.set(si).first, flags, smpl.err, lenmax2) {
                    break;
                }
                let ss = self.set(si);
                *self.set_mut(si) = Ss { first, last: if ss.first == ss.last { first } else { ss.last } };
            }
        }
        let f0 = self.set(si).first;
        if self.p[f0].next.is_none() {
            return;
        }
        let mut sp = self.nto(f0);
        while self.p[sp].next.is_some() {
            self.is_linear_make(self.p[sp].prev.unwrap());
            let mut next = self.nto(sp);
            if self.p[sp].prev == self.p[sp].next || (self.p[next].next.is_some() && self.nto(next) == sp) {
                return;
            }
            if flags != sf::CLEANUP {
                if self.remove_mid_maybe(sp, flags, smpl.err, lenmax2) {
                    let ss = self.set(si);
                    if ss.first == sp {
                        self.set_mut(si).first = next;
                    }
                    if ss.last == sp {
                        self.set_mut(si).last = next;
                    }
                    sp = next;
                    continue;
                }
            } else {
                let mut gone = false;
                loop {
                    let (p, n) = (&self.p[sp], &self.p[next]);
                    let near = |a: f64, b: f64| a > b - 1.0 && a < b + 1.0;
                    if !(p.me == n.me && near(p.nextcp.x, p.me.x) && near(p.nextcp.y, p.me.y) && near(n.prevcp.x, n.me.x) && near(n.prevcp.y, n.me.y)) {
                        break;
                    }
                    let nn = self.p[next].next;
                    self.p[sp].next = nn;
                    if let Some(ns) = nn {
                        self.s[ns].from = sp;
                    }
                    self.p[sp].nextcp = self.p[next].nextcp;
                    match nn {
                        Some(ns) => {
                            self.refigure(ns);
                            next = self.s[ns].to;
                        }
                        None => {
                            gone = true;
                            break;
                        }
                    }
                }
                if gone {
                    break;
                }
            }
            if self.p[next].prev.is_some() && self.pfrom(next) == self.set(si).last {
                break;
            }
            sp = next;
        }
        if on(sf::SMOOTH_CURVES) {
            self.smooth_cps(si, smpl.tan_bounds, flags & sf::CHOOSE_HV != 0);
        }
    }

    /// The point is alone: no splines, or one that loops to itself with
    /// no controls.
    fn is_singleton(&self, si: usize) -> bool {
        let f = &self.p[self.set(si).first];
        f.prev == f.next && (f.prev.is_none() || (f.noprevcp && f.nonextcp))
    }

    /// _SplineFindExtrema: the raw extrema, not limited to (0, 1).
    fn find_extrema_raw(sp: &Spline1) -> (f64, f64) {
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
            }
        } else if sp.b != 0.0 {
            t1 = -sp.c / (2.0 * sp.b);
        }
        (t1, t2)
    }

    /// SplineRemoveAnnoyingExtrema1: an extremum hard by an end, on the
    /// wrong side of it, moves onto the end.
    fn remove_annoying_extrema1(&mut self, s: Sid, which: usize, err_sq: f64) -> bool {
        let mut changed = false;
        let (e0, e1) = find_extrema(&self.s[s].s[which]);
        for ti in [e0, e1] {
            if ti == -1.0 || ti == 0.0 || ti == 1.0 {
                continue;
            }
            let pos = self.eval(s, ti);
            let (f, t) = (self.s[s].from, self.s[s].to);
            let (fm, tm) = (self.p[f].me, self.p[t].me);
            let df = (pos.x - fm.x) * (pos.x - fm.x) + (pos.y - fm.y) * (pos.y - fm.y);
            let dt = (pos.x - tm.x) * (pos.x - tm.x) + (pos.y - tm.y) * (pos.y - tm.y);
            let (close, ccp, other) = if df < dt && df < err_sq {
                (f, self.p[f].nextcp, t)
            } else if dt < df && dt < err_sq {
                (t, self.p[t].prevcp, f)
            } else {
                continue;
            };
            let cme = self.p[close].me;
            if ccp == cme {
                continue;
            }
            let norm = Bp::new(ccp.y - cme.y, -(ccp.x - cme.x));
            let dp = (pos.x - cme.x) * norm.x + (pos.y - cme.y) * norm.y;
            let d_o = (self.p[other].me.x - cme.x) * norm.x + (self.p[other].me.y - cme.y) * norm.y;
            if dp != 0.0 && dp * d_o >= 0.0 {
                continue;
            }
            let sp1 = self.s[s].s[which];
            let (mut t1, mut t2) = Self::find_extrema_raw(&sp1);
            if t1 == ti {
                t1 = if close == f { 0.0 } else { 1.0 };
            } else if t2 == ti {
                t2 = if close == f { 0.0 } else { 1.0 };
            } else {
                continue;
            }
            if t2 == -1.0 {
                continue;
            }
            let b_ = -(t1 + t2) * 3.0 * sp1.a / 2.0;
            let c_ = (t1 * t2) * 3.0 * sp1.a;
            let nextcp = self.p[f].me.get(which) + c_ / 3.0;
            let prevcp = nextcp + (b_ + c_) / 3.0;
            let (fme, fnc) = (self.p[f].me, self.p[f].nextcp);
            if fnc.get(which) != fme.get(which) {
                let prop = (c_ / 3.0) / (fnc.get(which) - fme.get(which));
                if prop < 0.0 && (c_ / 3.0 < 0.1 && c_ / 3.0 > -0.1) {
                    self.p[t].prevcp.set(which, nextcp);
                } else if (0.0..=10.0).contains(&prop) {
                    self.p[f].nextcp = Bp::new(fme.x + prop * (fnc.x - fme.x), fme.y + prop * (fnc.y - fme.y));
                    self.p[f].nonextcp = prop == 0.0;
                }
            }
            let (tme, tpc) = (self.p[t].me, self.p[t].prevcp);
            if tpc.get(which) != tme.get(which) {
                let prop = (prevcp - tme.get(which)) / (tpc.get(which) - tme.get(which));
                if prop < 0.0 && (prevcp - tme.get(which) < 0.1 && prevcp - tme.get(which) > -0.1) {
                    self.p[t].prevcp.set(which, prevcp);
                } else if (0.0..=10.0).contains(&prop) {
                    self.p[t].prevcp = Bp::new(tme.x + prop * (tpc.x - tme.x), tme.y + prop * (tpc.y - tme.y));
                    self.p[t].noprevcp = prop == 0.0;
                }
            }
            self.refigure(s);
            changed = true;
        }
        changed
    }

    /// SplineSetsRemoveAnnoyingExtrema over every set.
    fn remove_annoying_extrema(&mut self, err: f64) {
        for si in 0..self.sets.len() {
            if self.sets[si].is_none() {
                continue;
            }
            let mut first: Option<Sid> = None;
            let mut s = self.p[self.set(si).first].next;
            while let Some(sid) = s {
                if Some(sid) == first {
                    break;
                }
                first.get_or_insert(sid);
                self.remove_annoying_extrema1(sid, 0, err * err);
                self.remove_annoying_extrema1(sid, 1, err * err);
                s = self.p[self.s[sid].to].next;
            }
        }
    }

    /// SplineCharSimplify.
    fn char_simplify(&mut self, smpl: &Simplify, em: Option<f64>) {
        for si in 0..self.sets.len() {
            let was_singleton = self.is_singleton(si);
            self.point_list_simplify(si, smpl, em);
            if (!was_singleton || (smpl.flags != sf::CLEANUP && smpl.flags & sf::REMOVE_SINGLETON_POINTS != 0)) && self.is_singleton(si) {
                self.sets[si] = None;
            }
        }
        self.remove_annoying_extrema(0.3);
        self.categorize_all();
    }
}

// ------------------------------------- inflections, balance, harmonize

impl Splines {
    /// Spline2DFindPointsOfInflection.
    fn points_of_inflection(&self, s: Sid) -> (usize, [f64; 2]) {
        let [x, y] = self.s[s].s;
        let a = 3.0 * (y.a * x.b - x.a * y.b);
        let b = 3.0 * (x.c * y.a - y.c * x.a);
        let c = x.c * y.b - y.c * x.b;
        let mut poi = [-1.0, -1.0];
        let mut cnt = 0;
        if !real_near(a, 0.0) {
            let disc = b * b - 4.0 * a * c;
            if disc < 0.0 {
                return (0, poi);
            }
            let disc = disc.sqrt();
            let t = (-b + disc) / (2.0 * a);
            if (0.0..=1.0).contains(&t) {
                poi[cnt] = t;
                cnt += 1;
            }
            let t = (-b - disc) / (2.0 * a);
            if (0.0..=1.0).contains(&t) {
                if cnt == 1 && poi[0] > t {
                    poi[1] = poi[0];
                    poi[0] = t;
                    cnt += 1;
                } else {
                    poi[cnt] = t;
                    cnt += 1;
                }
            }
        } else if !real_near(b, 0.0) {
            let t = -c / b;
            if (0.0..=1.0).contains(&t) {
                poi[cnt] = t;
                cnt += 1;
            }
        }
        (cnt, poi)
    }

    /// SplineAddInflections.
    fn spline_add_inflections(&mut self, s: Sid) -> Sid {
        if self.s[s].knownlinear {
            return s;
        }
        let (mut i, mut inflect) = self.points_of_inflection(s);
        if i == 2 {
            if (inflect[0] - inflect[1]).abs() < 0.001 {
                i -= 1;
            } else if inflect[0] > inflect[1] {
                inflect.swap(0, 1);
            }
        }
        let mut split = [-1.0; 3];
        (0..i).for_each(|j| {
            if inflect[j] > 0.001 && inflect[j] < 0.999 {
                split[j] = inflect[j];
            }
        });
        if split[0] == -1.0 {
            return s;
        }
        self.split(s, split)
    }

    /// Runs `f` over the splines of each set the way the C loops do: it
    /// returns the spline to go on from, and the first one it returns ends
    /// the loop.
    fn each_spline(&mut self, mut f: impl FnMut(&mut Splines, Sid) -> Sid) {
        for si in 0..self.sets.len() {
            if self.sets[si].is_none() {
                continue;
            }
            let mut first: Option<Sid> = None;
            let mut s = self.p[self.set(si).first].next;
            while let Some(mut sid) = s {
                if Some(sid) == first {
                    break;
                }
                sid = f(self, sid);
                first.get_or_insert(sid);
                s = self.p[self.s[sid].to].next;
            }
        }
    }

    /// SplineBalance: the line between the controls made parallel to the
    /// chord, keeping the area.
    fn balance(&mut self, s: Sid) -> Sid {
        if self.s[s].knownlinear || self.s[s].order2 {
            return s;
        }
        let (f, t) = (self.s[s].from, self.s[s].to);
        let (fm, tm) = (self.p[f].me, self.p[t].me);
        let mut fromhandle = self.p[f].nextcp.sub(fm);
        let mut tohandle = self.p[t].prevcp.sub(tm);
        let ft = tm.sub(fm);
        let (mut flen, mut tlen, ftlen) = (fromhandle.norm(), tohandle.norm(), ft.norm());
        if (flen == 0.0 && tlen == 0.0) || ftlen == 0.0 {
            return s;
        }
        if flen == 0.0 {
            fromhandle = self.p[t].prevcp.sub(fm);
        }
        if tlen == 0.0 {
            tohandle = self.p[f].nextcp.sub(tm);
        }
        let fromunit = fromhandle.unit();
        let tounit = tohandle.unit();
        let ftunit = ft.scale(1.0 / ftlen);
        let mut aunit = Bp::new(ftunit.dot(fromunit), ftunit.cross(fromunit));
        let mut bunit = Bp::new(ftunit.scale(-1.0).dot(tounit), ftunit.cross(tounit));
        if aunit.y < 0.0 {
            aunit.y = -aunit.y;
            bunit.y = -bunit.y;
        }
        // Fused, this is rarely exactly zero for mirrored handles.
        let sab = aunit.y.mul_add(bunit.x, aunit.x * bunit.y);
        if sab == 0.0 {
            let len = (flen + tlen) / 2.0;
            self.p[f].nextcp = fm.add(fromunit.scale(len));
            self.p[t].prevcp = tm.add(tounit.scale(len));
            self.refigure(s);
            return s;
        }
        if bunit.y <= 0.0 || aunit.y == 0.0 {
            return s;
        }
        flen /= ftlen;
        tlen /= ftlen;
        let asa = flen * aunit.y;
        let bsb = tlen * bunit.y;
        let area = (-(flen * tlen)).mul_add(sab, 2.0 * (asa + bsb));
        let c = aunit.x / aunit.y + bunit.x / bunit.y;
        let discriminant = (-c).mul_add(area, 4.0);
        if discriminant < 0.0 {
            return s;
        }
        let mut h = (2.0 - discriminant.sqrt()) / c;
        if h < 0.0 {
            h = (2.0 + discriminant.sqrt()) / c;
        }
        self.p[f].nextcp = fm.add(fromunit.scale(h / aunit.y * ftlen));
        self.p[t].prevcp = tm.add(tounit.scale(h / bunit.y * ftlen));
        self.refigure(s);
        s
    }

    /// SplinePointHarmonize: the point slides between its controls so the
    /// curvature is continuous through it.
    fn harmonize_point(&mut self, sp: Pid) {
        let p = self.p[sp].clone();
        if p.prev.is_none() || p.next.is_none() || p.prevcp == p.nextcp || !(p.pointtype == Pt::Curve || p.pointtype == Pt::HvCurve) {
            return;
        }
        let (ps, ns) = (p.prev.unwrap(), p.next.unwrap());
        let tangentunit = p.nextcp.sub(p.prevcp).unit();
        let pf = &self.p[self.s[ps].from];
        let nt = &self.p[self.s[ns].to];
        let pp = if self.s[ps].order2 { pf.me } else { pf.nextcp };
        let nn = if self.s[ns].order2 { nt.me } else { nt.prevcp };
        let mut pd = tangentunit.cross(pp.sub(p.me)).abs();
        let nd = tangentunit.cross(nn.sub(p.me)).abs();
        if pd != 0.0 && nd != 0.0 {
            pd = pd.sqrt();
            let t = pd / (pd + nd.sqrt());
            self.p[sp].me = p.prevcp.scale(1.0 - t).add(p.nextcp.scale(t));
        }
        self.refigure(ps);
        self.refigure(ns);
    }
}

// ------------------------------------------------------------ rounding

impl Splines {
    /// SplinePointRound.
    fn point_round(&mut self, sp: Pid, factor: f64) {
        let r = |v: f64| rint(v * factor) / factor;
        let next_o2 = self.p[sp].next.is_some_and(|s| self.s[s].order2);
        let p = &mut self.p[sp];
        if p.prev.is_some() && p.next.is_some() && next_o2 && p.implied {
            p.nextcp = Bp::new(r(p.nextcp.x), r(p.nextcp.y));
            p.prevcp = Bp::new(r(p.prevcp.x), r(p.prevcp.y));
            p.me = Bp::new((p.nextcp.x + p.prevcp.x) / 2.0, (p.nextcp.y + p.prevcp.y) / 2.0);
        } else {
            let noff = Bp::new(r(p.nextcp.x - p.me.x), r(p.nextcp.y - p.me.y));
            let poff = Bp::new(r(p.prevcp.x - p.me.x), r(p.prevcp.y - p.me.y));
            p.me = Bp::new(r(p.me.x), r(p.me.y));
            p.nextcp = p.me.add(noff);
            p.prevcp = p.me.add(poff);
        }
        let (nextcp, prevcp) = (p.nextcp, p.prevcp);
        if next_o2 {
            let nt = self.nto(sp);
            self.p[nt].prevcp = nextcp;
        }
        if let Some(ps) = self.p[sp].prev.filter(|s| self.s[*s].order2) {
            let pf = self.s[ps].from;
            self.p[pf].nextcp = prevcp;
        }
    }

    /// SplineSetsRound2Int.
    fn round_all(&mut self, factor: f64) {
        for si in 0..self.sets.len() {
            if self.sets[si].is_none() {
                continue;
            }
            let first = self.set(si).first;
            let mut sp = first;
            loop {
                self.point_round(sp, factor);
                self.refigure_opt(self.p[sp].prev);
                if self.p[sp].next.is_none() {
                    break;
                }
                sp = self.nto(sp);
                if sp == first {
                    break;
                }
            }
            self.refigure_opt(self.p[first].prev);
        }
    }

    /// SplineSetsChangeCoord: points on a stem edge that rounding moves.
    fn change_coord(&mut self, old: f64, new: f64, k: usize) {
        for si in 0..self.sets.len() {
            if self.sets[si].is_none() {
                continue;
            }
            self.each_point(si, |sp, me| {
                let p = &mut me.p[sp];
                if real_near(p.me.get(k), old) {
                    let m = p.me.get(k);
                    let nv = if real_near(p.nextcp.get(k), old) { new } else { p.nextcp.get(k) + new - m };
                    p.nextcp.set(k, nv);
                    let pv = if real_near(p.prevcp.get(k), old) { new } else { p.prevcp.get(k) + new - m };
                    p.prevcp.set(k, pv);
                    p.me.set(k, new);
                }
            });
        }
    }

    /// The points of every set, each once, from each set's first.
    fn all_points(&self) -> Vec<Pid> {
        let mut out = Vec::new();
        self.sets.iter().flatten().for_each(|ss| {
            let mut sp = ss.first;
            loop {
                out.push(sp);
                if self.p[sp].next.is_none() {
                    break;
                }
                sp = self.nto(sp);
                if sp == ss.first {
                    break;
                }
            }
        });
        out
    }

    fn refigure_all(&mut self) {
        for si in 0..self.sets.len() {
            if self.sets[si].is_some() {
                self.splines_of(si).into_iter().for_each(|s| self.refigure(s));
            }
        }
    }
}

/// countcluster: the run of points around `i` within `within` of each
/// other and `max` of it.
fn count_cluster(pts: &[(f64, usize)], cspace: &mut [Cluster], i: usize, within: f64, max: f64) {
    cspace[i] = Cluster { cnt: 1, first: i, last: i };
    for j in (0..i).rev() {
        if cspace[j].cnt == 0 {
            break;
        }
        if pts[j + 1].0 - pts[j].0 < within && pts[i].0 - pts[j].0 < max {
            cspace[i].cnt += 1;
            cspace[i].first = j;
        } else {
            break;
        }
    }
    for j in i + 1..pts.len() {
        if cspace[j].cnt == 0 {
            break;
        }
        if pts[j].0 - pts[j - 1].0 < within && pts[j].0 - pts[i].0 < max {
            cspace[i].cnt += 1;
            cspace[i].last = j;
        } else {
            break;
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Cluster {
    cnt: usize,
    first: usize,
    last: usize,
}

impl Splines {
    /// _SplineCharRoundToCluster along one axis; hint edges in a cluster
    /// move with it.
    fn round_to_cluster_axis(&mut self, k: usize, hints: Option<&mut Vec<(f64, f64)>>, within: f64, max: f64) -> bool {
        let mut pts: Vec<(f64, usize)> = self.all_points().into_iter().map(|p| (self.p[p].me.get(k), p)).collect();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let n = pts.len();
        let mut changed = false;
        let mut cspace = vec![Cluster { cnt: 1, first: 0, last: 0 }; n];
        (0..n).for_each(|i| count_cluster(&pts, &mut cspace, i, within, max));
        let mut hints = hints;
        loop {
            let (mut j, mut best) = (0, cspace[0].cnt);
            (1..n).for_each(|i| {
                if cspace[i].cnt > best {
                    j = i;
                    best = cspace[i].cnt;
                }
            });
            if best <= 1 {
                return changed;
            }
            let mut i = j + 1;
            while i <= cspace[j].last && cspace[i].cnt == cspace[j].cnt {
                i += 1;
            }
            j = (j + i - 1) / 2;
            let low = pts[cspace[j].first].0;
            let high = pts[cspace[j].last].0;
            let cur = pts[j].0;
            if low == high {
                (cspace[j].first..=cspace[j].last).for_each(|i| cspace[i].cnt = 0);
                continue;
            }
            changed = true;
            for i in cspace[j].first..=cspace[j].last {
                let p = &mut self.p[pts[i].1];
                let off = p.me.get(k) - cur;
                p.nextcp.set(k, p.nextcp.get(k) - off);
                p.prevcp.set(k, p.prevcp.get(k) - off);
                p.me.set(k, p.me.get(k) - off);
                if p.prevcp.get(k) - cur > -within && p.prevcp.get(k) - cur < within {
                    p.prevcp.set(k, cur);
                    if p.prevcp.get(1 - k) == p.me.get(1 - k) {
                        p.prevcp = p.me;
                    }
                }
                if p.nextcp.get(k) - cur > -within && p.nextcp.get(k) - cur < within {
                    p.nextcp.set(k, cur);
                    if p.nextcp.get(1 - k) == p.me.get(1 - k) {
                        p.nextcp = p.me;
                    }
                }
                // The C reads coordinates through its point pointers.
                pts[i].0 = p.me.get(k);
                cspace[i].cnt = 0;
            }
            if let Some(h) = hints.as_deref_mut() {
                for stem in h.iter_mut() {
                    let (mut start, mut width) = (stem.0, stem.1);
                    if start > high {
                        break;
                    }
                    if start >= low {
                        width -= start - cur;
                        start = cur;
                    }
                    if start + width >= low && start + width <= high {
                        width = cur - start;
                    }
                    *stem = (start as f64, width as f64);
                }
            }
            let mut i = cspace[j].first as isize - 1;
            while i >= 0 && pts[i as usize].0 - cur > -max && pts[i as usize].0 - cur < max {
                count_cluster(&pts, &mut cspace, i as usize, within, max);
                i -= 1;
            }
            let mut i = cspace[j].last + 1;
            while i < n && pts[i].0 - cur > -max && pts[i].0 - cur < max {
                count_cluster(&pts, &mut cspace, i, within, max);
                i += 1;
            }
        }
    }
}

// ------------------------------------------------------------- the API

/// The implied-point marks [`crate::order2::IMPLIED`] keeps per contour.
/// Per contour, the points FontForge marked `dontinterpolate`: set when
/// an SFD is read (its 0x100 point flag, and SCDefaultInterpolation for a
/// glyph with instructions), kept until the points change.
pub const DONT: &str = "com.fontworks.attr.ttDontInterpolate";

/// The [`DONT`] marks, when the glyph keeps them.
pub(crate) fn read_dont(g: &Glyph) -> Option<Vec<Vec<usize>>> {
    let cs = g.lib.get(DONT)?.as_array()?;
    Some(cs.iter().map(|c| c.as_array().map_or(Vec::new(), |v| v.iter().filter_map(|i| i.as_unsigned_integer().map(|i| i as usize)).collect())).collect())
}

/// What an SFD read leaves marked `dontinterpolate` in an order 2 glyph:
/// the points flagged so (`flagged`, per contour), and when the glyph has
/// instructions every numbered point TrueType could otherwise imply.
pub(crate) fn sfd_dont_marks(g: &Glyph, flagged: &[Vec<usize>]) -> plist::Value {
    let has_code = g.instructions.as_ref().is_some_and(|c| !c.is_empty());
    let sp = Splines::from_marked(&g.contours, true, &read_marks(g), has_code, Some(flagged), &read_types(g), &[]);
    let mut marks = sp.dont_marks();
    if has_code {
        let derived = Splines::from_marked(&g.contours, true, &read_marks(g), true, None, &read_types(g), &[]).dont_marks();
        marks.iter_mut().zip(derived).for_each(|(m, d)| {
            m.extend(d);
            m.sort_unstable();
            m.dedup();
        });
    }
    plist::Value::Array(marks.iter().map(|m| plist::Value::Array(m.iter().map(|&i| plist::Value::Integer((i as u64).into())).collect())).collect())
}

/// Per-contour index lists kept under `key`.
fn read_lists(g: &Glyph, key: &str) -> Vec<Vec<usize>> {
    g.lib
        .get(key)
        .and_then(plist::Value::as_array)
        .map(|cs| cs.iter().map(|c| c.as_array().map_or(Vec::new(), |v| v.iter().filter_map(|i| i.as_unsigned_integer().map(|i| i as usize)).collect())).collect())
        .unwrap_or_default()
}

fn read_marks(g: &Glyph) -> Vec<Vec<usize>> {
    g.lib
        .get(crate::order2::IMPLIED)
        .and_then(plist::Value::as_array)
        .map(|cs| cs.iter().map(|c| c.as_array().map_or(Vec::new(), |v| v.iter().filter_map(|i| i.as_unsigned_integer().map(|i| i as usize)).collect())).collect())
        .unwrap_or_default()
}

/// The glyph's foreground as spline sets, with what FontForge knows about
/// its order 2 points.
fn glyph_splines(g: &Glyph, order2: bool) -> Splines {
    let has_code = g.instructions.as_ref().is_some_and(|c| !c.is_empty());
    let dont = read_dont(g);
    let keep = read_lists(g, crate::order2::KEEPCP);
    let mut sp = Splines::from_marked_kept(&g.contours, order2, &read_marks(g), has_code, dont.as_deref(), &keep, &read_types(g), &read_selected(g));
    if order2 {
        ff_first_points(&mut sp, &g.contours);
        apply_stale_list(&mut sp, g);
    }
    sp
}

/// SCCategorizePoints as FontForge runs it on glyphs read from `glyf`:
/// the point types (in [`POINT_TYPES`] form, per contour point) its
/// categorizer gives an order 2 outline.
pub(crate) fn categorized_types(g: &Glyph) -> Option<plist::Value> {
    if g.contours.is_empty() {
        return None;
    }
    let mut sp = Splines::from_marked(&g.contours, true, &read_marks(g), false, None, &[], &[]);
    ff_first_points(&mut sp, &g.contours);
    // SplinePointCreate leaves every point a curve before it is categorized.
    sp.p.iter_mut().for_each(|p| p.pointtype = Pt::Curve);
    let sets: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
    sets.iter().for_each(|ss| sp.categorize_set(*ss));
    let contours: Vec<&Contour> = g.contours.iter().filter(|c| !c.points.is_empty()).collect();
    let list = contours
        .iter()
        .zip(&sets)
        .map(|(c, ss)| {
            let n = c.points.len();
            let mut types = vec![-1i64; n];
            // On-curve points in contour order from the first one, as the
            // set's real points run.
            let start = (0..n).find(|&i| c.points[i].on_curve()).unwrap_or(0);
            let ons: Vec<usize> = (0..n).map(|k| (start + k) % n).filter(|&i| c.points[i].on_curve()).collect();
            let mut real = Vec::new();
            let mut p = ss.first;
            loop {
                if !sp.p[p].implied {
                    real.push(p);
                }
                let Some(nx) = sp.p[p].next else { break };
                p = sp.s[nx].to;
                if p == ss.first {
                    break;
                }
            }
            // A walk from an implied first point meets the first real point first anyway.
            ons.iter().zip(&real).for_each(|(&i, &p)| {
                types[i] = match sp.p[p].pointtype {
                    Pt::Curve => 0,
                    Pt::Corner => 1,
                    Pt::Tangent => 2,
                    Pt::HvCurve => 3,
                };
            });
            plist::Value::Array(types.into_iter().map(|t| plist::Value::Integer(t.into())).collect())
        })
        .collect();
    Some(plist::Value::Array(list))
}

/// Starts each closed order 2 spline set where FontForge's does: a
/// TrueType contour that begins with two control points starts at the
/// point implied between them (parsettf.c), not at the first real one.
fn ff_first_points(sp: &mut Splines, contours: &[Contour]) {
    let contours: Vec<&Contour> = contours.iter().filter(|c| !c.points.is_empty()).collect();
    for (si, c) in contours.iter().enumerate() {
        let Some(Some(ss)) = sp.sets.get(si).copied() else { continue };
        let pts = &c.points;
        if !c.is_closed() || pts.len() < 2 || pts[0].on_curve() || pts[1].on_curve() || ss.first != ss.last {
            continue;
        }
        let (a, b) = (Bp::new(pts[0].x, pts[0].y), Bp::new(pts[1].x, pts[1].y));
        let mut p = ss.first;
        loop {
            let q = &sp.p[p];
            if q.implied && !q.noprevcp && !q.nonextcp && q.prevcp == a && q.nextcp == b {
                sp.sets[si] = Some(Ss { first: p, last: p });
                break;
            }
            let Some(n) = q.next else { break };
            p = sp.s[n].to;
            if p == ss.first {
                break;
            }
        }
    }
}

/// The splines [`crate::order2::STALE`] lists keep FontForge's stale
/// coefficients: per contour, the spline from its `k`th on-curve point.
fn apply_stale_list(sp: &mut Splines, g: &Glyph) {
    let Some(cs) = g.lib.get(crate::order2::STALE).and_then(plist::Value::as_array) else { return };
    let sets: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
    let num = |v: &plist::Value| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)).unwrap_or(0.0);
    for (ss, list) in sets.iter().zip(cs) {
        let Some(list) = list.as_array() else { continue };
        let mut splines = Vec::new();
        let mut p = ss.first;
        while let Some(n) = sp.p[p].next {
            splines.push(n);
            p = sp.s[n].to;
            if p == ss.first {
                break;
            }
        }
        for e in list.iter().filter_map(plist::Value::as_array) {
            let v: Vec<f64> = e.iter().map(num).collect();
            if v.len() != 10 {
                continue;
            }
            let Some(&s) = splines.get(v[0] as usize) else { continue };
            let def = [v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9]];
            // Only where the spline still starts about where they did.
            let f = sp.p[sp.s[s].from].me;
            if rint(f.x) == rint(def[3]) && rint(f.y) == rint(def[7]) {
                sp.apply_stale(s, def);
            }
        }
    }
}

/// The points an SFD saved as selected, per contour: the contour's point
/// count, then the indices, so a contour edited since is passed over.
fn read_selected(g: &Glyph) -> Vec<Vec<usize>> {
    g.lib
        .get(POINT_SELECTED)
        .and_then(plist::Value::as_array)
        .map(|cs| cs.iter().map(|c| c.as_array().map_or(Vec::new(), |v| v.iter().filter_map(plist::Value::as_unsigned_integer).map(|i| i as usize).collect())).collect())
        .unwrap_or_default()
}

fn read_types(g: &Glyph) -> Vec<Vec<i64>> {
    g.lib
        .get(POINT_TYPES)
        .and_then(plist::Value::as_array)
        .map(|cs| cs.iter().map(|c| c.as_array().map_or(Vec::new(), |v| v.iter().filter_map(plist::Value::as_signed_integer).collect())).collect())
        .unwrap_or_default()
}

/// Writes the spline sets back as the glyph's foreground, keeping the
/// implied marks in step with the new points.
fn set_glyph(g: &mut Glyph, sp: &Splines) {
    // A contour numbered from the control before its first point keeps
    // that numbering though the rewrite puts the control last.
    let lead_before = if sp.order2 { crate::order2::cp_first_list(g) } else { Vec::new() };
    let kept: Vec<usize> = {
        let mut k = 0;
        g.contours.iter().enumerate().filter(|(_, c)| !c.points.is_empty()).map(|(i, _)| {
            k += 1;
            (i, k - 1)
        }).filter(|&(_, k)| lead_before.get(k).copied().unwrap_or(false)).map(|(i, _)| i).collect()
    };
    g.contours = sp.to_contours();
    if sp.order2 {
        let lead: Vec<plist::Value> = kept
            .iter()
            .filter(|&&i| g.contours.get(i).is_some_and(|c| c.points.first().is_some_and(|p| p.on_curve())))
            .map(|&i| plist::Value::Integer((i as u64).into()))
            .collect();
        if lead.is_empty() {
            g.lib.remove(crate::order2::LEADCP);
        } else {
            g.lib.insert(crate::order2::LEADCP.to_string(), plist::Value::Array(lead));
        }
    }
    g.lib.remove(POINT_SELECTED);
    g.lib.remove(TTF_NUMS);
    if g.lib.contains_key(POINT_TYPES) {
        let list = sp.sets.iter().flatten().map(|ss| plist::Value::Array(sp.point_types(*ss).into_iter().map(|t| plist::Value::Integer(t.into())).collect())).collect();
        g.lib.insert(POINT_TYPES.to_string(), plist::Value::Array(list));
    }
    if sp.order2 && g.lib.contains_key(crate::order2::STALE) {
        let list: Vec<plist::Value> = sp
            .sets
            .iter()
            .flatten()
            .map(|ss| {
                let mut out = Vec::new();
                let (mut p, mut k) = (ss.first, 0usize);
                loop {
                    let Some(n) = sp.p[p].next else { break };
                    if let Some(d) = sp.s[n].stale {
                        out.push(plist::Value::Array(std::iter::once(plist::Value::Integer((k as u64).into())).chain(d.iter().map(|v| plist::Value::Real(*v))).collect()));
                    }
                    k += 1;
                    p = sp.s[n].to;
                    if p == ss.first {
                        break;
                    }
                }
                plist::Value::Array(out)
            })
            .collect();
        g.lib.insert(crate::order2::STALE.to_string(), plist::Value::Array(list));
    }
    if sp.order2 && g.lib.contains_key(crate::order2::KEEPCP) {
        let list = sp.point_marks(|p| p.keepcp).iter().map(|m| plist::Value::Array(m.iter().map(|&i| plist::Value::Integer((i as u64).into())).collect())).collect();
        g.lib.insert(crate::order2::KEEPCP.to_string(), plist::Value::Array(list));
    }
    if sp.order2 && g.lib.contains_key(DONT) {
        let list = sp.dont_marks().iter().map(|m| plist::Value::Array(m.iter().map(|&i| plist::Value::Integer((i as u64).into())).collect())).collect();
        g.lib.insert(DONT.to_string(), plist::Value::Array(list));
    }
    if sp.order2 {
        let marks = sp.implied_marks();
        if marks.iter().any(|m| !m.is_empty()) {
            let list = marks.iter().map(|m| plist::Value::Array(m.iter().map(|&i| plist::Value::Integer((i as u64).into())).collect())).collect();
            g.lib.insert(crate::order2::IMPLIED.to_string(), plist::Value::Array(list));
        } else {
            g.lib.remove(crate::order2::IMPLIED);
        }
    }
}

fn run(g: &mut Glyph, order2: bool, f: impl FnOnce(&mut Splines)) {
    if g.contours.is_empty() {
        return;
    }
    let mut sp = glyph_splines(g, order2);
    f(&mut sp);
    set_glyph(g, &sp);
}

/// What SCFigureHintMasks's two SplineSetReverse passes leave in an order 2
/// glyph with conflicting hints. SplineRefigure2 keeps a control lying on
/// its point when the point before it has a TrueType number, so where the
/// numbers (stale ones included, [`crate::order2::KEEPCP`]) say so, lines
/// become quadratics with the control on one end, and a control on an
/// unnumbered end moves to the start.
pub fn reverse_twice_numbered(g: &mut Glyph) {
    if g.contours.is_empty() {
        return;
    }
    let cp_first = crate::order2::cp_first_list(g);
    let has_refs = !g.components.is_empty();
    run(g, true, |sp| {
        let (_, ncp, _) = stemdb::ttf_number_points(sp, &cp_first, has_refs);
        (0..sp.p.len()).for_each(|p| sp.p[p].cpnumbered = ncp[p] < 0xfffe);
        for si in 0..sp.sets.len() {
            let Some(mut ss) = sp.sets[si] else { continue };
            sp.reverse_set(&mut ss);
            sp.reverse_set(&mut ss);
            sp.sets[si] = Some(ss);
        }
    });
}

/// SplineCharAddExtrema (SplineSetAddExtrema for each contour) on the
/// glyph's foreground.
pub fn add_extrema(g: &mut Glyph, mode: Extrema, emsize: f64, order2: bool) {
    run(g, order2, |sp| (0..sp.sets.len()).for_each(|si| sp.set_add_extrema(si, mode, emsize)));
}

/// SplineCharSimplify. `em` is the font's em size, or `None` for a layer
/// outside a glyph (it sets how long a line Force Lines keeps).
pub fn simplify(g: &mut Glyph, smpl: &Simplify, em: Option<f64>, order2: bool) {
    run(g, order2, |sp| sp.char_simplify(smpl, em));
}

/// SplinePointListSimplify on each contour alone, as the Python contour
/// calls it: no singleton removal, extrema clean-up or point retyping.
pub fn simplify_contour(g: &mut Glyph, smpl: &Simplify, order2: bool) {
    run(g, order2, |sp| (0..sp.sets.len()).for_each(|si| sp.point_list_simplify(si, smpl, None)));
}

/// SplineCharAddInflections.
pub fn add_inflections(g: &mut Glyph, order2: bool) {
    run(g, order2, |sp| sp.each_spline(Splines::spline_add_inflections));
}

/// SplineCharBalance.
pub fn balance(g: &mut Glyph, order2: bool) {
    run(g, order2, |sp| sp.each_spline(Splines::balance));
}

/// SplineSetsCorrect on the glyph's foreground.
pub fn correct_direction(g: &mut Glyph, order2: bool) -> bool {
    let mut changed = false;
    run(g, order2, |sp| changed = sp.sets_correct_all());
    changed
}

/// SplineCharHarmonize.
pub fn harmonize(g: &mut Glyph, order2: bool) {
    run(g, order2, |sp| {
        sp.each_spline(|sp, s| {
            sp.harmonize_point(sp.s[s].from);
            s
        })
    });
}

/// SPLNearlyHvCps: controls within `err` of horizontal or vertical
/// become so.
pub fn nearly_hv_cps(g: &mut Glyph, err: f64, order2: bool) {
    run(g, order2, |sp| (0..sp.sets.len()).for_each(|si| sp.nearly_hv_cps(si, err)));
}

/// SPLNearlyHvLines: lines within `err` of horizontal or vertical
/// become so.
pub fn nearly_hv_lines(g: &mut Glyph, err: f64, order2: bool) {
    run(g, order2, |sp| (0..sp.sets.len()).for_each(|si| sp.nearly_hv_lines(si, err)));
}

/// SPLNearlyLines: curves within `err` of their chord become lines.
pub fn nearly_lines(g: &mut Glyph, err: f64, order2: bool) -> bool {
    let mut changed = false;
    run(g, order2, |sp| (0..sp.sets.len()).for_each(|si| changed |= sp.nearly_lines(si, err)));
    changed
}

/// SPLStartToLeftmost for each contour: a closed contour starts at its
/// leftmost point, the one nearest the baseline among equals.
pub fn canonical_start(g: &mut Glyph, order2: bool) {
    run(g, order2, |sp| {
        for si in 0..sp.sets.len() {
            let ss = sp.set(si);
            if ss.first != ss.last {
                continue;
            }
            let mut best = ss.first;
            sp.each_point(si, |p, me| {
                let (a, b) = (me.p[p].me, me.p[best].me);
                if a.x < b.x || (a.x == b.x && a.y.abs() < b.y.abs()) {
                    best = p;
                }
            });
            *sp.set_mut(si) = Ss { first: best, last: best };
        }
    });
}

/// The leftmost point of each contour, nearest the baseline among equals.
fn leftmost(sp: &Splines) -> Vec<Bp> {
    (0..sp.sets.len())
        .map(|si| {
            let ss = sp.set(si);
            let (mut best, mut p) = (ss.first, ss.first);
            loop {
                let (a, b) = (sp.p[p].me, sp.p[best].me);
                if a.x < b.x || (a.x == b.x && a.y.abs() < b.y.abs()) {
                    best = p;
                }
                if sp.p[p].next.is_none() {
                    break;
                }
                p = sp.nto(p);
                if p == ss.first {
                    break;
                }
            }
            sp.p[best].me
        })
        .collect()
}

/// CanonicalContours over the glyph's foreground layers: contours ordered
/// by their leftmost point, then its distance from the baseline. Nothing
/// moves unless some layer has two contours.
pub fn canonical_contours(g: &mut Glyph) {
    if std::iter::once(&g.contours).chain(g.layers.values()).all(|l| l.len() <= 1) {
        return;
    }
    let reorder = |cs: &[Contour]| -> Option<Vec<usize>> {
        let keys = leftmost(&Splines::from_contours(cs, false));
        let mut order: Vec<usize> = (0..cs.len()).collect();
        order.sort_by(|&i, &j| keys[i].x.total_cmp(&keys[j].x).then(keys[i].y.abs().total_cmp(&keys[j].y.abs())));
        // The C's check for a change compares every contour with the first
        // sorted one, so two or more contours always count as changed.
        (order.len() > 1).then_some(order)
    };
    if let Some(order) = reorder(&g.contours) {
        g.contours = order.iter().map(|&i| g.contours[i].clone()).collect();
        // Per-contour lib lists follow their contours.
        for key in [crate::order2::IMPLIED, POINT_TYPES, POINT_SELECTED] {
            if let Some(plist::Value::Array(list)) = g.lib.get(key) {
                let moved = order.iter().map(|&i| list.get(i).cloned().unwrap_or(plist::Value::Array(Vec::new()))).collect();
                g.lib.insert(key.to_string(), plist::Value::Array(moved));
            }
        }
    }
    g.layers.values_mut().for_each(|cs| {
        if let Some(order) = reorder(cs) {
            *cs = order.iter().map(|&i| cs[i].clone()).collect();
        }
    });
}

/// SCRound2Int on a glyph's foreground: stem hints round, points on a
/// rounded stem edge follow it, then each point rounds with its controls
/// keeping their rounded offsets; reference offsets and anchors round too.
/// The advance is left alone (FontForge's is already an integer).
pub fn round_glyph(g: &mut Glyph, factor: f64, order2: bool) {
    let mut sp = glyph_splines(g, order2);
    let r = |v: f64| rint(v * factor) / factor;
    for (stems, k) in [(&mut g.stems.h, 1), (&mut g.stems.v, 0)] {
        for stem in stems.iter_mut() {
            let (start, width) = (stem.0, stem.1);
            let old = start + width;
            let (start, width) = (r(start), r(width));
            let new = start + width;
            if old != new {
                sp.change_coord(old, new, k);
            }
            *stem = (start as f64, width as f64);
        }
    }
    sp.round_all(factor);
    if !g.contours.is_empty() {
        set_glyph(g, &sp);
    }
    g.components.iter_mut().for_each(|c| {
        c.transform[4] = r(c.transform[4]) as f64;
        c.transform[5] = r(c.transform[5]) as f64;
    });
    g.anchors.iter_mut().for_each(|a| {
        a.x = r(a.x) as f64;
        a.y = r(a.y) as f64;
    });
}

/// SCRoundToCluster: coordinates within `within` of a neighbour, in
/// clusters no wider than `max`, move to the cluster's middle point, x then
/// y; stem hint edges in a cluster move with it. `all_layers` takes every
/// foreground layer together (`ly_all`), else just the foreground.
pub fn cluster(g: &mut Glyph, all_layers: bool, within: f64, max: f64, order2: bool) {
    let mut all = g.contours.clone();
    let extra: Vec<String> = if all_layers { g.layers.keys().cloned().collect() } else { Vec::new() };
    extra.iter().for_each(|k| all.extend(g.layers[k].iter().cloned()));
    let fore = g.contours.len();
    let has_code = g.instructions.as_ref().is_some_and(|c| !c.is_empty());
    let dont = read_dont(g);
    let mut sp = Splines::from_marked(&all, order2, &read_marks(g), has_code, dont.as_deref(), &read_types(g), &read_selected(g));
    if sp.all_points().len() <= 1 {
        return;
    }
    let x = sp.round_to_cluster_axis(0, Some(&mut g.stems.v), within, max);
    let y = sp.round_to_cluster_axis(1, Some(&mut g.stems.h), within, max);
    if !(x || y) {
        return;
    }
    sp.refigure_all();
    let mut out = sp.to_contours().into_iter();
    g.contours = out.by_ref().take(fore).collect();
    extra.iter().for_each(|k| {
        let n = g.layers[k].len();
        let made = out.by_ref().take(n).collect();
        g.layers.insert(k.clone(), made);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f64, y: f64, typ: PointType) -> Point {
        Point::new(x, y, typ)
    }

    #[test]
    fn extrema_rounding_and_contour_order_follow_fontforge() {
        use PointType::*;
        // An arch: its top is an extremum mid-curve, long enough to keep.
        let arch = Contour { points: vec![pt(0., 0., Line), pt(0., 100., OffCurve), pt(100., 100., OffCurve), pt(100., 0., Curve)] };
        let mut g = Glyph { contours: vec![arch], ..Default::default() };
        add_extrema(&mut g, Extrema::OnlyGood, 1000.0, false);
        let on: Vec<(f64, f64)> = g.contours[0].points.iter().filter(|p| p.on_curve()).map(|p| (p.x, p.y)).collect();
        assert_eq!(on, vec![(0., 0.), (50., 75.), (100., 0.)]);

        // A point on a stem edge follows the rounded stem (50 + 50), not
        // its own coordinate (100.6 would round to 101).
        let mut g = Glyph { contours: vec![Contour { points: vec![pt(0., 0., Line), pt(10., 100.6, Line), pt(20., 0., Line)] }], ..Default::default() };
        g.stems.h = vec![(50.3, 50.3)];
        round_glyph(&mut g, 1.0, false);
        assert_eq!(g.contours[0].points[1].y, 100.0);
        assert_eq!(g.stems.h, vec![(50.0, 50.0)]);

        // CanonicalContours reorders whenever there are two contours, even
        // when the first stays first.
        let square = |x: f64| Contour { points: vec![pt(x, 0., Line), pt(x, 10., Line), pt(x + 10., 10., Line), pt(x + 10., 0., Line)] };
        let mut g = Glyph { contours: vec![square(0.), square(50.), square(20.)], ..Default::default() };
        canonical_contours(&mut g);
        assert_eq!(g.contours.iter().map(|c| c.points[0].x).collect::<Vec<_>>(), vec![0., 20., 50.]);
    }
}

/// SFDDumpSplineSet for a glyph's foreground (or, with `background`, its
/// background, which carries no point marks): each spline set from its
/// first point, `m`, then `l` after a linear spline with no control into
/// the point, else `c` with both controls; the closed set's first point
/// again at the end. Flags: point type, selection (SaveEditorState is on),
/// TrueType-implied, never-interpolate, and the open-path end; order 2
/// points add `,ttfindex,nextcpindex` (SSTtfNumberPoints). Coordinates
/// in "%.12g".
pub(crate) fn sfd_spline_text(g: &Glyph, order2: bool, background: bool) -> String {
    let sp = if background { Splines::from_contours(&g.background, order2) } else { glyph_splines(g, order2) };
    let (ttf, ncp) = if order2 {
        let cp_first = if background { Vec::new() } else { crate::order2::cp_first_list(g) };
        let (t, n, _) = stemdb::ttf_number_points(&sp, &cp_first, !background && !g.components.is_empty());
        (t, n)
    } else {
        (Vec::new(), Vec::new())
    };
    let f = |v: f64| crate::ffscript::format_g_prec(v, 12);
    // The file's other flag bits, per set, while its point count stands.
    let key = if background { "ptflagsback" } else { "ptbits" };
    let kept: Vec<Vec<i64>> = g.lib.get(&format!("{}{key}", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_array).map_or(Vec::new(), |cs| cs.iter().map(|c| c.as_array().map_or(Vec::new(), |v| v.iter().filter_map(plist::Value::as_signed_integer).collect())).collect());
    let mut o = String::new();
    let mut lines: Vec<(String, String)> = Vec::new();
    for (si, ss) in sp.sets.iter().flatten().enumerate() {
        let open = sp.p[ss.first].prev.is_none();
        let pts = sp.set_points(*ss);
        let bits = kept.get(si).filter(|b| b.len() == pts.len());
        let mut first: Option<Pid> = None;
        let mut p = ss.first;
        loop {
            let pt = &sp.p[p];
            match (first, pt.prev) {
                (None, _) | (_, None) => o += &format!("{} {} m ", f(pt.me.x), f(pt.me.y)),
                (Some(_), Some(s)) if sp.s[s].islinear && pt.noprevcp => o += &format!(" {} {} l ", f(pt.me.x), f(pt.me.y)),
                (Some(_), Some(s)) => {
                    let from = &sp.p[sp.s[s].from];
                    o += &format!(" {} {} {} {} {} {} c ", f(from.nextcp.x), f(from.nextcp.y), f(pt.prevcp.x), f(pt.prevcp.y), f(pt.me.x), f(pt.me.y));
                }
            }
            let ty = match pt.pointtype {
                Pt::Curve => 0,
                Pt::Corner => 1,
                Pt::Tangent => 2,
                Pt::HvCurve => 3,
            };
            let mut flags = ty | (u32::from(pt.selected) << 2) | (u32::from(order2 && pt.implied) << 7) | (u32::from(pt.dontinterpolate) << 8);
            if pt.next.is_none() && open {
                flags |= 0x400;
            }
            if let Some(b) = bits.and_then(|b| pts.iter().position(|&q| q == p).map(|k| b[k])) {
                // A background's kept flags stand for all but the open end.
                flags = if background { (flags & 0x400) | b as u32 } else { flags | b as u32 };
            }
            o += &flags.to_string();
            let mut nums = String::new();
            if order2 {
                let (t, n) = (ttf.get(p).copied().unwrap_or(0xfffe), ncp.get(p).copied().unwrap_or(0xfffe));
                if t != 0xfffe && n != 0xfffe {
                    nums += &format!(",{}", if t == 0xffff { "-1".to_string() } else { t.to_string() });
                    nums += &format!(",{}", if n == 0xffff { "-1".to_string() } else { n.to_string() });
                }
            }
            lines.push((std::mem::take(&mut o), nums));
            if Some(p) == first {
                break;
            }
            first.get_or_insert(p);
            let Some(n) = pt.next else { break };
            p = sp.s[n].to;
        }
    }
    // An unedited glyph keeps the file's TrueType numbers (FontForge only
    // renumbers through SCNumberPoints).
    let kept_nums: Option<Vec<String>> = (order2 && !background && !g.edited)
        .then(|| g.lib.get(TTF_NUMS)?.as_array().map(|a| a.iter().filter_map(|v| v.as_string().map(str::to_string)).collect()))
        .flatten()
        .filter(|k: &Vec<String>| k.len() == lines.len());
    lines.into_iter().enumerate().map(|(k, (line, nums))| format!("{line}{}\n", kept_nums.as_ref().map_or(nums.as_str(), |n| n[k].as_str()))).collect()
}

/// The `,ttfindex,nextcpindex` suffix of each point line an `.sfd` file gave
/// an order 2 glyph.
pub const TTF_NUMS: &str = "com.fontworks.attr.ttfNums";
