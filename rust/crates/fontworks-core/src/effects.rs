//! FontForge's Shadow and Wireframe effects (`effects.c` SSShadow and
//! everything under it), on the [`Splines`] arena.
//!
//! The glyph is rotated so the shadow runs along +x, the vertical extrema
//! become points, scan lines mark each contour's right edges
//! (`OrientEdges`), and those edges are pulled out by the shadow length:
//! joined to the glyph and overlap-removed for Shadow, or copied as hidden-
//! line-clipped strokes for Wireframe. Then it is rotated back.

use super::splineoverlap::Overlap;
use super::splinestroke::{Rmov, StrokeInfo};
use super::{Bp, Pid, Sid, Sp, Splines, Ss};
use crate::autowidth::{find_extrema, iterate_spline_solve, real_approx, real_near, Spline1};

/// SplineAtInflection.
fn at_inflection(sp: &Spline1, t: f64) -> bool {
    real_near((3.0 * sp.a * t + 2.0 * sp.b) * t + sp.c, 0.0) && real_near(6.0 * sp.a * t + 2.0 * sp.b, 0.0)
}

/// SplineAtMinMax.
fn at_min_max(sp: &Spline1, t: f64) -> bool {
    real_near((3.0 * sp.a * t + 2.0 * sp.b) * t + sp.c, 0.0) && !real_near(6.0 * sp.a * t + 2.0 * sp.b, 0.0)
}

/// An open contour being built: `first` is unset until a point arrives.
#[derive(Clone, Copy)]
struct Building {
    first: Option<Pid>,
    last: Pid,
}

impl Splines {
    /// SplinePointListTransform(tpt_AllPoints): `_BpTransform` trims each
    /// value to 1/1024, then every spline is refigured.
    pub(super) fn transform_trim(&mut self, sets: &[Ss], t: &[f64; 6]) {
        let trim = |v: f64| (1024.0 * v).round_ties_even() / 1024.0;
        let tr = |p: Bp| Bp::new(trim(t[0] * p.x + t[2] * p.y + t[4]), trim(t[1] * p.x + t[3] * p.y + t[5]));
        for &ss in sets {
            for sp in self.set_points(ss) {
                let p = &mut self.p[sp];
                p.me = tr(p.me);
                p.nextcp = if !p.nonextcp { tr(p.nextcp) } else { p.me };
                p.prevcp = if !p.noprevcp { tr(p.prevcp) } else { p.me };
                if p.pointtype == super::Pt::HvCurve && !((p.nextcp.x == p.me.x && p.prevcp.x == p.me.x && p.nextcp.y != p.me.y) || (p.nextcp.y == p.me.y && p.prevcp.y == p.me.y && p.nextcp.x != p.me.x)) {
                    p.pointtype = super::Pt::Curve;
                }
            }
            for s in self.set_splines(ss) {
                self.refigure(s);
            }
        }
    }

    /// `SSCleanup`: rounds to 1/64 and straightens nearly horizontal or
    /// vertical lines and controls the two rotations bent.
    fn ss_cleanup(&mut self, sets: &[Ss]) {
        let r64 = |v: f64| (v * 64.0).round_ties_even() / 64.0;
        for &ss in sets {
            for sp in self.set_points(ss) {
                let p = &mut self.p[sp];
                p.me = Bp::new(r64(p.me.x), r64(p.me.y));
                p.nextcp = Bp::new(r64(p.nextcp.x), r64(p.nextcp.y));
                p.prevcp = Bp::new(r64(p.prevcp.x), r64(p.prevcp.y));
            }
            for s in self.set_splines(ss) {
                let (f, t) = (self.s[s].from, self.s[s].to);
                let xdiff = self.p[t].me.x - self.p[f].me.x;
                let ydiff = self.p[t].me.y - self.p[f].me.y;
                if (xdiff < 0.01 && xdiff > -0.01) && (ydiff < -10.0 || ydiff > 10.0) {
                    let xdiff = xdiff / 2.0;
                    self.p[f].me.x += xdiff;
                    self.p[t].me.x = self.p[f].me.x;
                    self.p[f].prevcp.x += xdiff;
                    self.p[f].nextcp.x += xdiff;
                    self.p[t].prevcp.x -= xdiff;
                    self.p[t].nextcp.x -= xdiff;
                    if self.p[t].nonextcp {
                        self.p[t].nextcp.x = self.p[t].me.x;
                    }
                    if self.p[t].noprevcp {
                        self.p[t].prevcp.x = self.p[t].me.x;
                    }
                } else if (ydiff < 0.01 && ydiff > -0.01) && (xdiff < -10.0 || xdiff > 10.0) {
                    let ydiff = ydiff / 2.0;
                    self.p[f].me.y += ydiff;
                    self.p[t].me.y = self.p[f].me.y;
                    self.p[f].prevcp.y += ydiff;
                    self.p[f].nextcp.y += ydiff;
                    self.p[t].prevcp.y -= ydiff;
                    self.p[t].nextcp.y -= ydiff;
                    if self.p[t].nonextcp {
                        self.p[t].nextcp.y = self.p[t].me.y;
                    }
                    if self.p[t].noprevcp {
                        self.p[t].prevcp.y = self.p[t].me.y;
                    }
                }
                let (fm, fnx) = (self.p[f].me, self.p[f].nextcp);
                let (xdiff, ydiff) = (fnx.x - fm.x, fnx.y - fm.y);
                if (xdiff < 0.01 && xdiff > -0.01) && (ydiff < -10.0 || ydiff > 10.0) {
                    self.p[f].nextcp.x = fm.x;
                }
                if (ydiff < 0.01 && ydiff > -0.01) && (xdiff < -10.0 || xdiff > 10.0) {
                    self.p[f].nextcp.y = fm.y;
                }
                let (tm, tpv) = (self.p[t].me, self.p[t].prevcp);
                let (xdiff, ydiff) = (tpv.x - tm.x, tpv.y - tm.y);
                if (xdiff < 0.01 && xdiff > -0.01) && (ydiff < -10.0 || ydiff > 10.0) {
                    self.p[t].prevcp.x = tm.x;
                }
                if (ydiff < 0.01 && ydiff > -0.01) && (xdiff < -10.0 || xdiff > 10.0) {
                    self.p[t].prevcp.y = tm.y;
                }
                let (fme, fnc, tpc, tme) = (self.p[f].me, self.p[f].nextcp, self.p[t].prevcp, self.p[t].me);
                let (x, y) = (fme.x, fme.y);
                if x == fnc.x && x == tpc.x && x == tme.x && ((y < tme.y && fnc.y >= y && fnc.y <= tpc.y && tpc.y <= tme.y) || (y >= tme.y && fnc.y <= y && fnc.y >= tpc.y && tpc.y >= tme.y)) {
                    self.p[f].nextcp = self.p[f].me;
                    self.p[t].prevcp = self.p[t].me;
                }
                let (fnc, tpc) = (self.p[f].nextcp, self.p[t].prevcp);
                if y == fnc.y && y == tpc.y && y == tme.y && ((x < tme.x && fnc.x >= x && fnc.x <= tpc.x && tpc.x <= tme.x) || (x >= tme.x && fnc.x <= x && fnc.x >= tpc.x && tpc.x >= tme.x)) {
                    self.p[f].nextcp = self.p[f].me;
                    self.p[t].prevcp = self.p[t].me;
                }
                self.refigure(s);
            }
        }
    }

    /// `Crossings` (SSPointWithin's per-spline count).
    fn crossings(&self, s: Sid, pt: Bp) -> i32 {
        let sy = self.s[s].s[1];
        let sx = self.s[s].s[0];
        let mut ext = [0.0, -1.0, -1.0, 1.0];
        let (e1, e2) = find_extrema(&sy);
        ext[1] = e1;
        ext[2] = e2;
        if ext[2] != -1.0 && at_inflection(&sy, ext[2]) {
            ext[2] = -1.0;
        }
        if ext[1] != -1.0 && at_inflection(&sy, ext[1]) {
            ext[1] = ext[2];
            ext[2] = -1.0;
        }
        if ext[1] == -1.0 {
            ext[1] = 1.0;
        } else if ext[2] == -1.0 {
            ext[2] = 1.0;
        }
        let mut cnt = 0;
        let mut yi = sy.d;
        let mut i = 0;
        while ext[i] != 1.0 {
            let yi1 = ((sy.a * ext[i + 1] + sy.b) * ext[i + 1] + sy.c) * ext[i + 1] + sy.d;
            cnt += self.crossing_step(s, pt, &sx, &sy, ext[i], ext[i + 1], yi, yi1);
            yi = yi1;
            i += 1;
        }
        cnt
    }

    /// One monotonic piece of `Crossings`, from `e0` to `e1`.
    #[allow(clippy::too_many_arguments)]
    fn crossing_step(&self, s: Sid, pt: Bp, sx: &Spline1, sy: &Spline1, e0: f64, e1: f64, yi: f64, yi1: f64) -> i32 {
        if yi == yi1 {
            return 0;
        }
        if (yi > yi1 && (pt.y < yi1 || pt.y > yi)) || (yi < yi1 && (pt.y < yi || pt.y > yi1)) {
            return 0;
        }
        let t = iterate_spline_solve(sy, e0, e1, pt.y);
        if t == -1.0 {
            return 0;
        }
        let x = ((sx.a * t + sx.b) * t + sx.c) * t + sx.d;
        if x >= pt.x {
            return 0;
        }
        if (e0 != 0.0 && real_approx(t, e0) && at_min_max(sy, e0)) || (e1 != 1.0 && real_approx(t, e1) && at_min_max(sy, e1)) {
            return 0;
        }
        if (real_approx(t, 0.0) && self.prev_min_max(s, yi1 > yi)) || (real_approx(t, 1.0) && self.next_min_max(s, yi1 > yi)) {
            return 0;
        }
        if pt.y == yi1 {
            return 0;
        }
        if yi1 > yi { 1 } else { -1 }
    }

    /// `SplinePrevMinMax`.
    fn prev_min_max(&self, s: Sid, up: bool) -> bool {
        let t = 0.9999;
        let mut s = self.p[self.s[s].from].prev.expect("closed");
        while self.p[self.s[s].from].me.y == self.p[self.s[s].to].me.y && self.s[s].islinear {
            s = self.p[self.s[s].from].prev.expect("closed");
        }
        let sy = self.s[s].s[1];
        let y = ((sy.a * t + sy.b) * t + sy.c) * t + sy.d;
        (self.p[self.s[s].to].me.y > y) != up
    }

    /// `SplineNextMinMax`.
    fn next_min_max(&self, s: Sid, up: bool) -> bool {
        let t = 0.0001;
        let mut s = self.p[self.s[s].to].next.expect("closed");
        while self.p[self.s[s].from].me.y == self.p[self.s[s].to].me.y && self.s[s].islinear {
            s = self.p[self.s[s].to].next.expect("closed");
        }
        let sy = self.s[s].s[1];
        let y = ((sy.a * t + sy.b) * t + sy.c) * t + sy.d;
        (y > self.p[self.s[s].from].me.y) != up
    }

    /// `SSPointWithin`: whether `pt` is inside the closed contours of
    /// `sets` (a ray to the left, counting crossings).
    fn ss_point_within(&self, sets: &[Ss], pt: Bp) -> bool {
        let mut cnt = 0;
        for &ss in sets {
            if self.p[ss.first].prev.is_none() {
                continue;
            }
            for s in self.set_splines(ss) {
                let (f, t) = (&self.p[self.s[s].from], &self.p[self.s[s].to]);
                if (f.me.x > pt.x && f.nextcp.x > pt.x && t.me.x > pt.x && t.prevcp.x > pt.x)
                    || (f.me.y > pt.y && f.nextcp.y > pt.y && t.me.y > pt.y && t.prevcp.y > pt.y)
                    || (f.me.y < pt.y && f.nextcp.y < pt.y && t.me.y < pt.y && t.prevcp.y < pt.y)
                {
                    continue;
                }
                cnt += self.crossings(s, pt);
            }
        }
        cnt != 0
    }

    /// `SpMove`: a copy of `sp` moved right by `offset` joins `cur`; where
    /// the run from the point to its copy starts outside the glyph it is
    /// also kept as a line (put at the front of `lines`).
    fn sp_move(&mut self, sp: Pid, offset: f64, cur: &mut Building, lines: &mut Vec<Ss>, base: &[Ss]) {
        let order2 = self.s[self.p[sp].next.expect("closed")].order2;
        let mut new = self.p[sp].clone();
        new.me.x += offset;
        new.nextcp.x += offset;
        new.prevcp.x += offset;
        new.next = None;
        new.prev = None;
        let (me, newme) = (self.p[sp].me, new.me);
        self.p.push(new);
        let new = self.p.len() - 1;
        if cur.first.is_none() {
            cur.first = Some(new);
        } else {
            self.make(cur.last, new, order2);
        }
        cur.last = new;
        let test = Bp::new(me.x + 1.0, me.y);
        if !self.ss_point_within(base, test) {
            let first = self.new_point(me);
            let last = self.new_point(newme);
            self.make(first, last, order2);
            lines.insert(0, Ss { first, last });
        }
    }

    /// `AddVerticalExtremaAndMove`. Shadow: the right edges of each closed
    /// contour move out. Wireframe: they are copied as open contours (the
    /// bottoms, returned) and `lines` collects the visible runs joining
    /// them to the glyph.
    fn add_vertical_extrema_and_move(&mut self, base: &[Ss], shadow_length: f64, wireframe: bool, lines: &mut Vec<Ss>) -> Vec<Building> {
        let mut head: Vec<Building> = Vec::new();
        if shadow_length == 0.0 {
            return head;
        }
        let closed = |me: &Splines, ss: Ss| me.p[ss.first].prev.is_some_and(|pr| me.s[pr].from != ss.first);
        let mut t = [0.0f64; 2];
        for &ss in base {
            if !closed(self, ss) {
                continue;
            }
            let mut first: Option<Sid> = None;
            let mut s = self.p[ss.first].next.expect("closed");
            while Some(s) != first {
                if first.is_none() {
                    first = Some(s);
                }
                let sy = self.s[s].s[1];
                let mut p = 0usize;
                if sy.a != 0.0 {
                    // Fused as clang contracts the C.
                    let d = (4.0 * sy.b).mul_add(sy.b, -(4.0 * 3.0 * sy.a * sy.c));
                    if d > 0.0 {
                        let d = d.sqrt();
                        t[p] = (-2.0f64).mul_add(sy.b, d) / (2.0 * 3.0 * sy.a);
                        p += 1;
                        t[p] = (-2.0f64).mul_add(sy.b, -d) / (2.0 * 3.0 * sy.a);
                        p += 1;
                    }
                } else if sy.b != 0.0 {
                    t[p] = -sy.c / (2.0 * sy.b);
                    p += 1;
                }
                if p == 2 && (t[1] <= 0.0001 || t[1] >= 0.9999) {
                    p -= 1;
                }
                if p >= 1 && (t[0] <= 0.0001 || t[0] >= 0.9999) {
                    t[0] = t[1];
                    p -= 1;
                }
                if p == 2 && t[0] > t[1] {
                    t[0] = t[1];
                }
                if p > 0 {
                    let sp = self.bisect(s, t[0]);
                    let half = self.p[sp].prev.expect("bisected");
                    // SplineBisect frees the spline and its first half takes
                    // the freed memory, so the loop's sentinel becomes it.
                    if first == Some(s) {
                        first = Some(half);
                    }
                    s = half;
                }
                s = self.p[self.s[s].to].next.expect("closed");
            }
        }

        let right = self.orient_edges(base);
        if std::env::var_os("FONTWORKS_SHADOW_DEBUG").is_some() {
            for &ss in base {
                for s in self.set_splines(ss) {
                    let (f, t) = (self.p[self.s[s].from].me, self.p[self.s[s].to].me);
                    eprintln!("RE {:.4} {:.4} {:.4} {:.4} {}", f.x, f.y, t.x, t.y, i32::from(right.get(s).copied().unwrap_or(false)));
                }
            }
        }
        let re = |s: Option<Sid>| s.is_some_and(|s| right.get(s).copied().unwrap_or(false));
        for &ss in base {
            if !closed(self, ss) {
                continue;
            }
            if !wireframe {
                let mut sp = ss.first;
                loop {
                    let (n, pr) = (self.p[sp].next, self.p[sp].prev);
                    if re(n) && re(pr) {
                        let p = &mut self.p[sp];
                        p.me.x += shadow_length;
                        p.nextcp.x += shadow_length;
                        p.prevcp.x += shadow_length;
                        self.refigure(pr.unwrap());
                    } else if re(n) || re(pr) {
                        let mut new: Sp = self.p[sp].clone();
                        new.ticked = false;
                        self.p[sp].ticked = false;
                        if re(n) {
                            let n = n.unwrap();
                            let order2 = self.s[pr.unwrap()].order2;
                            new.me.x += shadow_length;
                            new.nextcp.x += shadow_length;
                            new.prevcp = new.me;
                            self.p.push(new);
                            let new = self.p.len() - 1;
                            self.s[n].from = new;
                            self.p[sp].nextcp = self.p[sp].me;
                            self.make(sp, new, order2);
                            sp = new;
                        } else {
                            let pr = pr.unwrap();
                            let order2 = self.s[n.unwrap()].order2;
                            new.me.x += shadow_length;
                            new.prevcp.x += shadow_length;
                            new.nextcp = new.me;
                            self.p.push(new);
                            let new = self.p.len() - 1;
                            self.s[pr].to = new;
                            self.p[sp].prevcp = self.p[sp].me;
                            self.make(new, sp, order2);
                            self.refigure(pr);
                        }
                    }
                    sp = self.nto(sp);
                    if sp == ss.first {
                        break;
                    }
                }
                let pr = self.p[ss.first].prev;
                self.refigure_opt(pr);
            } else {
                let mut cur: Option<usize> = None;
                // FontForge loops forever on a contour with no run of right
                // edges; such a contour adds nothing here.
                let mut sp = ss.first;
                let mut found = None;
                loop {
                    if !(re(self.p[sp].prev) || !re(self.p[sp].next)) {
                        found = Some(sp);
                        break;
                    }
                    sp = self.nto(sp);
                    if sp == ss.first {
                        break;
                    }
                }
                let Some(found) = found else { continue };
                let mut sp = found;
                loop {
                    let (n, pr) = (self.p[sp].next, self.p[sp].prev);
                    if re(n) && re(pr) {
                        let mut b = head[cur.expect("a run of right edges")];
                        self.sp_move(sp, shadow_length, &mut b, lines, base);
                        head[cur.unwrap()] = b;
                    } else if re(n) {
                        head.push(Building { first: None, last: 0 });
                        cur = Some(head.len() - 1);
                        let mut b = head[cur.unwrap()];
                        self.sp_move(sp, shadow_length, &mut b, lines, base);
                        head[cur.unwrap()] = b;
                    } else if re(pr) {
                        let mut b = head[cur.expect("a run of right edges")];
                        self.sp_move(sp, shadow_length, &mut b, lines, base);
                        head[cur.unwrap()] = b;
                        cur = None;
                    }
                    sp = self.nto(sp);
                    if sp == found {
                        break;
                    }
                }
            }
        }
        head
    }

    /// `IntersectLine`: the first crossing of `line` with `s` away from the
    /// line's ends, or -1.
    fn intersect_line(&self, line: Sid, s: Sid) -> f64 {
        let c = self.splines_intersect(line, s);
        if c.found == 0 {
            return -1.0;
        }
        let mut mint = 1.0;
        for &t in c.t1s.iter().take_while(|&&t| t != -1.0) {
            if t < 0.001 || t > 0.999 {
                // too close to an end point
            } else if t < mint {
                mint = t;
            }
        }
        if mint == 1.0 { -1.0 } else { mint }
    }

    /// `ClipLineTo3D`: cuts `line` where it first enters the glyph.
    /// Returns the line's new end when it was cut.
    fn clip_line_to_3d(&mut self, line: Sid, sets: &[Ss]) -> Option<Pid> {
        let mut t = -1.0;
        for &ss in sets {
            for s in self.set_splines(ss) {
                let cur = self.intersect_line(line, s);
                if cur > 0.001 && (t == -1.0 || cur < t) {
                    t = cur;
                }
            }
        }
        if t == -1.0 {
            return None;
        }
        let mid = self.bisect(line, t);
        self.p[mid].next = None;
        Some(mid)
    }

    /// `BottomFindIntersections`: sorted, distinct times on `bottom` where
    /// the glyph or a line crosses it.
    fn bottom_find_intersections(&self, bottom: Sid, lines: &[Ss], sets: &[Ss]) -> Vec<f64> {
        let mut ts: Vec<f64> = Vec::new();
        for &ss in sets.iter().chain(lines) {
            for s in self.set_splines(ss) {
                let c = self.splines_intersect(bottom, s);
                if c.found == 0 {
                    continue;
                }
                for i in 0..10 {
                    if c.t1s[i] == -1.0 {
                        break;
                    }
                    if c.t2s[i] > 0.001 && c.t2s[i] < 0.999 {
                        ts.push(c.t1s[i]);
                    }
                }
            }
        }
        ts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        ts.dedup();
        ts
    }

    /// SplinePointMidCreate.
    fn mid_create(&mut self, s: Sid, t: f64) -> Pid {
        let [sx, sy] = self.s[s].s;
        self.new_point(Bp::new(((sx.a * t + sx.b) * t + sx.c) * t + sx.d, ((sy.a * t + sy.b) * t + sy.c) * t + sy.d))
    }

    /// `MidLineCompetes`: whether a shadow line ending at `s(t)` reaches it
    /// without entering the glyph.
    fn mid_line_competes(&mut self, s: Sid, t: f64, shadow_length: f64, sets: &[Ss]) -> bool {
        let to = self.mid_create(s, t);
        let from = self.new_point(Bp::new(self.p[to].me.x - shadow_length, self.p[to].me.y));
        let order2 = self.s[s].order2;
        let line = self.make(from, to, order2);
        self.clip_line_to_3d(line, sets).is_none()
    }

    /// `SplineComplete`: the part of `s` from `t_of_from` to `t_of_to`
    /// joins `cur`.
    fn spline_complete(&mut self, cur: &mut Building, s: Sid, t_of_from: f64, t_of_to: f64) {
        let to = self.mid_create(s, t_of_to);
        let dt = t_of_to - t_of_from;
        let [sx, sy] = self.s[s].s;
        let last = cur.last;
        for (k, sp) in [(0, sx), (1, sy)] {
            let d = self.p[last].me.get(k);
            let c = dt * (sp.c + t_of_from * (2.0 * sp.b + 3.0 * sp.a * t_of_from));
            let b = dt * dt * (sp.b + 3.0 * sp.a * t_of_from);
            let ncp = c / 3.0 + d;
            self.p[last].nextcp.set(k, ncp);
            self.p[to].prevcp.set(k, ncp + (b + c) / 3.0);
        }
        let order2 = self.s[s].order2;
        self.make(last, to, order2);
        cur.last = to;
    }

    /// `ClipBottomTo3D`: the parts of each bottom that show.
    fn clip_bottom_to_3d(&mut self, bottoms: Vec<Building>, lines: &[Ss], sets: &[Ss], shadow_length: f64) -> Vec<Building> {
        let mut head: Vec<Building> = Vec::new();
        for bottom in bottoms {
            let Some(bfirst) = bottom.first else { continue };
            let mut cur: Option<usize> = None;
            let mut s = self.p[bfirst].next;
            while let Some(sid) = s {
                let from_me = self.p[self.s[sid].from].me;
                if cur.is_none() && lines.iter().any(|l| self.p[l.last].me == from_me) {
                    let p = self.new_point(from_me);
                    head.push(Building { first: Some(p), last: p });
                    cur = Some(head.len() - 1);
                }
                let ts = self.bottom_find_intersections(sid, lines, sets);
                if ts.is_empty() {
                    if let Some(c) = cur {
                        let (f, t) = (self.s[sid].from, self.s[sid].to);
                        let last = head[c].last;
                        self.p[last].nextcp = self.p[f].nextcp;
                        let sp = self.new_point(self.p[t].me);
                        self.p[sp].prevcp = self.p[t].prevcp;
                        let order2 = self.s[sid].order2;
                        self.make(last, sp, order2);
                        head[c].last = sp;
                    }
                } else {
                    let mut ts = ts;
                    ts.push(-1.0);
                    let mut i = 0;
                    if let Some(c) = cur {
                        let mut b = head[c];
                        self.spline_complete(&mut b, sid, 0.0, ts[0]);
                        head[c] = b;
                        cur = None;
                        i = 1;
                    }
                    while ts[i] != -1.0 {
                        let tend = if ts[i + 1] == -1.0 { 1.0 } else { ts[i + 1] };
                        if self.mid_line_competes(sid, (ts[i] + tend) / 2.0, shadow_length, sets) {
                            let p = self.mid_create(sid, ts[i]);
                            let mut b = Building { first: Some(p), last: p };
                            self.spline_complete(&mut b, sid, ts[i], tend);
                            head.push(b);
                            cur = Some(head.len() - 1);
                            if ts[i + 1] == -1.0 {
                                break;
                            }
                            cur = None;
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                }
                s = self.p[self.s[sid].to].next;
            }
        }
        head
    }

    /// `MergeLinesToBottoms`: a line ending where a bottom starts or ends
    /// becomes part of it.
    fn merge_lines_to_bottoms(&mut self, bottoms: &mut [Ss], lines: &mut Vec<Ss>) {
        for b in bottoms.iter_mut() {
            if let Some(i) = lines.iter().position(|l| self.p[l.last].me == self.p[b.first].me) {
                let l = lines.remove(i);
                let order2 = self.s[self.p[l.first].next.expect("line")].order2;
                self.make(l.first, b.first, order2);
                b.first = l.first;
            }
            if let Some(i) = lines.iter().position(|l| self.p[l.last].me == self.p[b.last].me) {
                let l = lines.remove(i);
                let order2 = self.s[self.p[l.first].next.expect("line")].order2;
                self.make(b.last, l.first, order2);
                b.last = l.first;
                self.p[l.first].next = None;
            }
        }
    }

    /// `ClipTo3D`: the visible lines, then the visible bottoms.
    fn clip_to_3d(&mut self, bottoms: Vec<Building>, mut lines: Vec<Ss>, sets: &[Ss], shadow_length: f64) -> Vec<Ss> {
        for l in lines.iter_mut() {
            let line = self.p[l.first].next.expect("line");
            self.clip_line_to_3d(line, sets);
            let line = self.p[l.first].next.expect("line");
            l.last = self.s[line].to;
        }
        let head = self.clip_bottom_to_3d(bottoms, &lines, sets, shadow_length);
        let mut head: Vec<Ss> = head.into_iter().filter_map(|b| b.first.map(|first| Ss { first, last: b.last })).collect();
        self.merge_lines_to_bottoms(&mut head, &mut lines);
        lines.into_iter().chain(head).collect()
    }

    /// `SSShadow` on every contour of the arena, with the foreground's
    /// shift right when the shadow points left.
    fn shadow(&mut self, angle: f64, outline_width: f64, shadow_length: f64, wireframe: bool) {
        let spl: Vec<Ss> = self.sets.iter().flatten().copied().collect();
        if spl.is_empty() {
            return;
        }
        let order2 = spl.iter().find_map(|ss| self.p[ss.first].next).map(|s| self.s[s].order2).unwrap_or(false);
        let (sn, co) = (angle.sin(), angle.cos());
        let mut trans = [co, -sn, sn, co, 0.0, 0.0];
        self.transform_trim(&spl, &trans);
        self.ss_cleanup(&spl);

        let mut internal: Vec<Ss> = Vec::new();
        if outline_width != 0.0 && !wireframe {
            let si = StrokeInfo { removeexternal: true, width: outline_width * 2.0, rmov: Rmov::None, ..Default::default() };
            let temp: Vec<Ss> = spl.iter().map(|&ss| self.copy_set(ss)).collect();
            internal = self.stroke_sets(temp, &si, order2);
            internal = self.with_sets(internal, |sp| {
                sp.sets_correct_all();
                for si in 0..sp.sets.len() {
                    if let Some(mut ss) = sp.sets[si] {
                        sp.reverse_set(&mut ss);
                        sp.sets[si] = Some(ss);
                    }
                }
            });
        }

        let mut lines: Vec<Ss> = Vec::new();
        let bottom = self.add_vertical_extrema_and_move(&spl, shadow_length, wireframe, &mut lines);
        let mut out: Vec<Ss> = if !wireframe {
            self.with_sets(spl, |sp| sp.remove_overlap(Overlap::Remove))
        } else {
            let lines = self.clip_to_3d(bottom, lines, &spl, shadow_length);
            let all: Vec<Ss> = spl.into_iter().chain(lines).collect();
            if outline_width != 0.0 {
                let si = StrokeInfo { width: outline_width, ..Default::default() };
                self.stroke_sets(all, &si, order2)
            } else {
                all
            }
        };
        out.extend(internal);

        trans[1] = -trans[1];
        trans[2] = -trans[2];
        self.transform_trim(&out, &trans);
        self.ss_cleanup(&out);
        if trans[0] < 0.0 {
            let t = [1.0, 0.0, 0.0, 1.0, -trans[0] * shadow_length, 0.0];
            self.transform_trim(&out, &t);
        }
        self.sets = out.into_iter().map(Some).collect();
    }
}

/// FVShadow on one glyph (Wireframe when `wireframe`; FontForge's
/// Wireframe passes half the angle). `angle` is in radians. The
/// foreground also gets `|cos(angle)|·shadow_length` more width, and
/// moves right by that much when the shadow points left.
pub fn shadow(g: &mut crate::font::Glyph, angle: f64, outline_width: f64, shadow_length: f64, wireframe: bool, order2: bool) {
    if g.contours.is_empty() {
        return;
    }
    super::run(g, order2, |sp| sp.shadow(angle, outline_width, shadow_length, wireframe));
    // Widths are integers in FontForge: the sum is truncated.
    g.advance = (g.advance + (angle.cos() * shadow_length).abs()).trunc();
}
