//! FontForge's two scanline edge lists, ported onto the [`Splines`] arena
//! instead of its own linked `SplineChar`/`SplineSet` lists.
//!
//! `autohint.c`'s `EI`/`EIList` (`ElFreeEI`..`EISkipExtremum`) backs
//! `SplinePointListIsClockwise`, always scanning the major (y) axis; the
//! magnification retries scale coordinates on the fly (a uniform scale
//! multiplies a spline's coefficients by the same factor, so there is no
//! need to build a scaled copy of the arena).
//!
//! `splinefill.c`'s general `Edge`/`EdgeList` (`AddEdge`..`FindEdgesSplineSet`,
//! with no hints, no scale and no major-edge bookkeeping, the case
//! `SplineSetsCorrect` itself uses) backs that function: the outermost
//! contour of a set of sets runs clockwise and each one nested inside
//! runs the other way, whatever the curve order.

use super::{Sid, Splines, Ss};
use crate::autowidth::{check_extrema_single_bit, find_extrema, iterate_spline_solve, real_near, Spline1};

fn deriv(s: &Spline1, t: f64) -> f64 {
    (3.0 * s.a).mul_add(t, 2.0 * s.b).mul_add(t, s.c)
}

/// `SplineRemoveExtremaTooClose`: drops an extremum less than a unit from
/// the curve's start, the other extremum, or its end.
fn remove_extrema_too_close(sp: &Spline1, t1: f64, t2: f64) -> (f64, f64) {
    let (mut t1, mut t2) = if t1 > t2 && t2 != -1.0 { (t2, t1) } else { (t1, t2) };
    let mut last = sp.d;
    if t1 != -1.0 {
        let test = sp.at(t1);
        if (test - last) * (test - last) < 1.0 {
            t1 = -1.0;
        } else {
            last = test;
        }
    }
    if t2 != -1.0 {
        let test = sp.at(t2);
        if (test - last) * (test - last) < 1.0 {
            t2 = -1.0;
        } else {
            last = test;
        }
    }
    let test = sp.a + sp.b + sp.c + sp.d;
    if (test - last) * (test - last) < 1.0 {
        if t2 != -1.0 {
            t2 = -1.0;
        } else if t1 != -1.0 {
            t1 = -1.0;
        }
    }
    (t1, t2)
}

// ============================================================ EI (autohint.c)

#[derive(Clone, Debug, Default)]
struct Ei {
    spline: Sid,
    tmin: f64,
    tmax: f64,
    coordmin: [f64; 2],
    coordmax: [f64; 2],
    vert: bool,
    hor: bool,
    hup: bool,
    vup: bool,
    almostvert: bool,
    almosthor: bool,
    vertattmin: bool,
    vertattmax: bool,
    horattmin: bool,
    horattmax: bool,
    up: bool,
    ocur: f64,
    tcur: f64,
    ordered: Option<usize>,
    aenext: Option<usize>,
    splinenext: Option<usize>,
}

#[derive(Default)]
struct Eis {
    ei: Vec<Ei>,
    ordered: Vec<Option<usize>>,
    ends: Vec<bool>,
    low: f64,
    cnt: usize,
    coordmin: [f64; 2],
    coordmax: [f64; 2],
    splinefirst: Option<usize>,
    splinelast: Option<usize>,
}

fn ei_coef(sp: &Splines, mag: f64, spline: Sid, axis: usize) -> Spline1 {
    let s = sp.s[spline].s[axis];
    Spline1 { a: s.a * mag, b: s.b * mag, c: s.c * mag, d: s.d * mag }
}

/// `EIAddEdge`, with `leavetiny` always false as every caller zeroes it.
fn ei_add_edge(sp: &Splines, mag: f64, el: &mut Eis, spline: Sid, tmin: f64, tmax: f64) -> Option<usize> {
    let mut e = Ei { spline, tmin, tmax, ..Default::default() };

    let sy = ei_coef(sp, mag, spline, 1);
    let sx = ei_coef(sp, mag, spline, 0);
    let dydtmin = deriv(&sy, tmin).abs();
    let dydtmax = deriv(&sy, tmax).abs();
    let dxdtmin = deriv(&sx, tmin).abs();
    let dxdtmax = deriv(&sx, tmax).abs();

    // x axis: vert/hup, the edge's slope-at-min/max comparisons for vertattmin/max.
    let (mut min, mut max) = (sx.at(tmin), sx.at(tmax));
    if tmax == 1.0 {
        max = sp.p[sp.s[spline].to].me.x * mag;
    }
    if min.floor() == max.floor() {
        if tmin == 0.0 {
            max = min;
        } else if tmax == 1.0 {
            min = max;
        } else {
            max = min;
        }
    }
    if min == max {
        e.vert = true;
    } else if min < max {
        e.hup = true;
    } else {
        std::mem::swap(&mut min, &mut max);
    }
    if min + 1.0 > max {
        e.almostvert = true;
    }
    if 40.0 * dxdtmin < dydtmin {
        e.vertattmin = true;
    }
    if 40.0 * dxdtmax < dydtmax {
        e.vertattmax = true;
    }
    e.coordmin[0] = min;
    e.coordmax[0] = max;
    el.coordmin[0] = el.coordmin[0].min(min);
    el.coordmax[0] = el.coordmax[0].max(max);

    // y axis: hor/vup.
    let (mut min, mut max) = (sy.at(tmin), sy.at(tmax));
    if tmax == 1.0 {
        max = sp.p[sp.s[spline].to].me.y * mag;
    }
    if min.floor() == max.floor() {
        if tmin == 0.0 {
            max = min;
        } else if tmax == 1.0 {
            min = max;
        } else {
            max = min;
        }
    }
    if min == max {
        e.hor = true;
    } else if min < max {
        e.vup = true;
    } else {
        std::mem::swap(&mut min, &mut max);
    }
    if min + 1.0 > max {
        e.almosthor = true;
    }
    if 40.0 * dydtmin < dxdtmin {
        e.horattmin = true;
    }
    if 40.0 * dydtmax < dxdtmax {
        e.horattmax = true;
    }
    e.coordmin[1] = min;
    e.coordmax[1] = max;
    el.coordmin[1] = el.coordmin[1].min(min);
    el.coordmax[1] = el.coordmax[1].max(max);

    if e.hor && e.vert {
        return None;
    }
    let id = el.ei.len();
    el.ei.push(e);
    if let Some(l) = el.splinelast {
        el.ei[l].splinenext = Some(id);
    }
    el.splinelast = Some(id);
    el.splinefirst.get_or_insert(id);
    Some(id)
}

/// `EIAddSpline`.
fn ei_add_spline(sp: &Splines, mag: f64, el: &mut Eis, spline: Sid) {
    let sx = ei_coef(sp, mag, spline, 0);
    let sy = ei_coef(sp, mag, spline, 1);
    let (ex1, ex2) = find_extrema(&sx);
    let (ey1, ey2) = find_extrema(&sy);
    let (ex1, ex2) = remove_extrema_too_close(&sx, ex1, ex2);
    let (ey1, ey2) = remove_extrema_too_close(&sy, ey1, ey2);
    let mut ts = [0.0, ex1, ex2, ey1, ey2, 1.0];

    for i in 0..4 {
        for j in (i + 1)..5 {
            if ts[i] > ts[j] {
                ts.swap(i, j);
            }
        }
    }
    let mut base = 0usize;
    while ts[base] == -1.0 {
        base += 1;
    }
    let mut i = 5usize;
    while i > base {
        if ts[i] == ts[i - 1] {
            let mut j = i - 1;
            while j > base {
                ts[j] = ts[j - 1];
                j -= 1;
            }
            ts[j] = -1.0;
            base += 1;
        }
        i -= 1;
    }
    let mut last = base;
    for i in base..5 {
        if ei_add_edge(sp, mag, el, spline, ts[last], ts[i + 1]).is_some() {
            last = i + 1;
        }
    }
}

/// `ELFindEdges`, called with a single (closed, more than one point)
/// contour, as `SplinePointListIsClockwise` isolates its spline set.
fn ei_find_edges(sp: &Splines, mag: f64, ss: Ss) -> Eis {
    let mut el = Eis::default();
    let seed = sp.p[ss.first].me;
    el.coordmin = [seed.x * mag, seed.y * mag];
    el.coordmax = el.coordmin;
    let Some(prev) = sp.p[ss.first].prev else { return el };
    if sp.s[prev].from == ss.first {
        return el;
    }
    let mut first: Option<Sid> = None;
    let mut spline = sp.p[ss.first].next;
    while let Some(s) = spline {
        if Some(s) == first {
            break;
        }
        ei_add_spline(sp, mag, &mut el, s);
        first.get_or_insert(s);
        spline = sp.p[sp.s[s].to].next;
    }
    if let Some(l) = el.splinelast {
        el.ei[l].splinenext = el.splinefirst;
    }
    el
}

/// `ELFindEdges` over a layer's contours: the bounds start at the first
/// contour's first point; only closed contours add edges, and each one's
/// edges are linked into their own ring.
fn ei_find_edges_sets(sp: &Splines, sets: &[Ss]) -> Eis {
    let mut el = Eis::default();
    let Some(head) = sets.first() else { return el };
    let seed = sp.p[head.first].me;
    el.coordmin = [seed.x, seed.y];
    el.coordmax = el.coordmin;
    for ss in sets {
        let Some(prev) = sp.p[ss.first].prev else { continue };
        if sp.s[prev].from == ss.first {
            continue;
        }
        let mut first: Option<Sid> = None;
        let mut spline = sp.p[ss.first].next;
        while let Some(s) = spline {
            if Some(s) == first {
                break;
            }
            ei_add_spline(sp, 1.0, &mut el, s);
            first.get_or_insert(s);
            spline = sp.p[sp.s[s].to].next;
        }
        if let (Some(f), Some(l)) = (el.splinefirst, el.splinelast) {
            el.ei[l].splinenext = Some(f);
        }
        el.splinelast = None;
        el.splinefirst = None;
    }
    el
}

/// `IsBiggerSlope`, major fixed at the y axis.
fn is_bigger_slope(sp: &Splines, mag: f64, el: &Eis, test: usize, base: usize) -> bool {
    let t_ei = &el.ei[test];
    let t = if t_ei.vup { t_ei.tmin } else { t_ei.tmax };
    let tdm = deriv(&ei_coef(sp, mag, t_ei.spline, 1), t);
    let tdo = deriv(&ei_coef(sp, mag, t_ei.spline, 0), t);
    let b_ei = &el.ei[base];
    let t2 = if b_ei.vup { b_ei.tmin } else { b_ei.tmax };
    let bdm = deriv(&ei_coef(sp, mag, b_ei.spline, 1), t2);
    let bdo = deriv(&ei_coef(sp, mag, b_ei.spline, 0), t2);
    if tdm == 0.0 && bdm == 0.0 {
        return tdo > bdo;
    }
    if tdo == 0.0 {
        return tdo > 0.0;
    }
    if bdo == 0.0 {
        return bdo > 0.0;
    }
    tdo / tdm > bdo / bdm
}

fn ei_insert_ordered(sp: &Splines, mag: f64, el: &mut Eis, idx: usize, pos: usize) {
    let ocur = el.ei[idx].ocur;
    match el.ordered[pos] {
        None => {
            el.ei[idx].ordered = None;
            el.ordered[pos] = Some(idx);
        }
        Some(head) if ocur < el.ei[head].ocur => {
            el.ei[idx].ordered = Some(head);
            el.ordered[pos] = Some(idx);
        }
        Some(head) => {
            let mut prev = head;
            let mut test = el.ei[prev].ordered;
            while let Some(t) = test {
                if el.ei[t].ocur > ocur || (el.ei[t].ocur == ocur && is_bigger_slope(sp, mag, el, t, idx)) {
                    break;
                }
                prev = t;
                test = el.ei[t].ordered;
            }
            el.ei[idx].ordered = test;
            el.ei[prev].ordered = Some(idx);
        }
    }
}

/// `ELOrder`, major fixed at the y axis.
fn ei_order(sp: &Splines, mag: f64, el: &mut Eis) {
    el.low = el.coordmin[1].floor();
    let high = el.coordmax[1].ceil();
    el.cnt = (high - el.low) as usize + 1;
    el.ordered = vec![None; el.cnt];
    el.ends = vec![false; el.cnt];
    // EIAddEdge prepends to `el->edges`, so the newest edge comes first.
    for idx in (0..el.ei.len()).rev() {
        let maxpos = ((el.ei[idx].coordmax[1].ceil() - el.low) as i64).clamp(0, el.cnt as i64 - 1) as usize;
        el.ends[maxpos] = true;
        let pos = ((el.ei[idx].coordmin[1].floor() - el.low) as i64).clamp(0, el.cnt as i64 - 1) as usize;
        let (hup, vup) = (el.ei[idx].hup, el.ei[idx].vup);
        el.ei[idx].ocur = if hup == vup { el.ei[idx].coordmin[0] } else { el.ei[idx].coordmax[0] };
        el.ei[idx].tcur = if vup { el.ei[idx].tmin } else { el.ei[idx].tmax };
        el.ei[idx].up = vup;
        if el.ei[idx].hor || el.ei[idx].almosthor {
            continue;
        }
        ei_insert_ordered(sp, mag, el, idx, pos);
    }
}

/// `EITOfNextMajor`: bisection, major fixed at the y axis.
fn ei_t_of_next_major(sp: &Splines, mag: f64, el: &Eis, e: usize, sought_m: f64) -> f64 {
    let msp = ei_coef(sp, mag, el.ei[e].spline, 1);
    if msp.a == 0.0 && msp.b == 0.0 {
        if msp.c == 0.0 {
            return 0.0;
        }
        return (sought_m - msp.d) / msp.c;
    }
    let ei = &el.ei[e];
    let (mut t_mmin, mut t_mmax) = if ei.up { (ei.tmin, ei.tmax) } else { (ei.tmax, ei.tmin) };
    loop {
        let new_t = (t_mmin + t_mmax) / 2.0;
        let found_m = msp.at(new_t);
        if found_m > sought_m - 0.001 && found_m < sought_m + 0.001 {
            return new_t;
        }
        if found_m > sought_m {
            t_mmax = new_t;
        } else {
            t_mmin = new_t;
        }
        if t_mmax == t_mmin {
            return new_t;
        }
    }
}

/// `EIActiveListReorder`.
fn ei_active_list_reorder(el: &mut Eis, mut active: Option<usize>) -> (Option<usize>, bool) {
    let mut changed = false;
    if active.is_some() {
        let mut any = true;
        while any {
            any = false;
            let mut pr: Option<usize> = None;
            let mut apt = active.unwrap();
            while let Some(n) = el.ei[apt].aenext {
                if el.ei[apt].ocur <= el.ei[n].ocur {
                    pr = Some(apt);
                    apt = n;
                } else if let Some(p) = pr {
                    el.ei[p].aenext = Some(n);
                    el.ei[apt].aenext = el.ei[n].aenext;
                    el.ei[n].aenext = Some(apt);
                    any = true;
                    changed = true;
                    pr = Some(n);
                } else {
                    active = Some(n);
                    el.ei[apt].aenext = el.ei[n].aenext;
                    el.ei[n].aenext = Some(apt);
                    changed = true;
                    pr = active;
                }
            }
        }
    }
    (active, changed)
}

/// `EIActiveEdgesRefigure`, major fixed at the y axis.
fn ei_active_edges_refigure(sp: &Splines, mag: f64, el: &mut Eis, mut active: Option<usize>, i: usize) -> (Option<usize>, bool) {
    let fi = i as f64;
    let mut change = false;
    let mut pr: Option<usize> = None;
    let mut apt = active;
    while let Some(a) = apt {
        if el.ei[a].coordmax[1] < fi + el.low {
            match pr {
                None => active = el.ei[a].aenext,
                Some(p) => el.ei[p].aenext = el.ei[a].aenext,
            }
            change = true;
        } else {
            pr = Some(a);
        }
        apt = el.ei[a].aenext;
    }
    let mut apt = active;
    while let Some(a) = apt {
        let osp = ei_coef(sp, mag, el.ei[a].spline, 0);
        let t = ei_t_of_next_major(sp, mag, el, a, fi + el.low);
        el.ei[a].tcur = t;
        el.ei[a].ocur = osp.at(t);
        apt = el.ei[a].aenext;
    }
    let (new_active, sub) = ei_active_list_reorder(el, active);
    active = new_active;
    if sub {
        change = true;
    }

    if el.ordered[i].is_some() {
        change = true;
    }
    let mut pr: Option<usize> = None;
    let mut apt = active;
    let mut npt = el.ordered[i];
    while let (Some(a), Some(n)) = (apt, npt) {
        if el.ei[n].ocur < el.ei[a].ocur {
            el.ei[n].aenext = Some(a);
            match pr {
                None => active = Some(n),
                Some(p) => el.ei[p].aenext = Some(n),
            }
            pr = Some(n);
            npt = el.ei[n].ordered;
        } else {
            pr = Some(a);
            apt = el.ei[a].aenext;
        }
    }
    while let Some(n) = npt {
        el.ei[n].aenext = None;
        match pr {
            None => active = Some(n),
            Some(p) => el.ei[p].aenext = Some(n),
        }
        pr = Some(n);
        npt = el.ei[n].ordered;
    }
    (active, change)
}

/// Whether `e` and `n` are the same intersection on this scanline, or
/// connected by a run of lines horizontal (invisible) to the major (y)
/// scan; `Some(n.up == e.up)` when so (`EISameLine`/`EISkipExtremum`
/// share this test, only the wanted sense of `up` differs).
fn ei_linked(el: &Eis, e: usize, n: usize, i: f64) -> Option<bool> {
    let (ee, nn) = (&el.ei[e], &el.ei[n]);
    let near = |v: f64| v.ceil() == i || v.floor() == i;
    if !((near(ee.coordmin[1]) || near(ee.coordmax[1])) && (near(nn.coordmin[1]) || near(nn.coordmax[1]))) {
        return None;
    }
    if (ee.splinenext == Some(n) && nn.tmin == ee.tmax && nn.tcur < nn.tmin + 0.2 && ee.tcur > ee.tmax - 0.2)
        || (nn.splinenext == Some(e) && nn.tmax == ee.tmin && nn.tcur > nn.tmax - 0.2 && ee.tcur < ee.tmin + 0.2)
    {
        return Some(nn.up == ee.up);
    }
    if nn.tmax == 1.0 && ee.tmin == 0.0 && nn.tcur > 0.8 && ee.tcur < 0.2 {
        let mut t = n;
        loop {
            let Some(nx) = el.ei[t].splinenext else { return None };
            t = nx;
            if t == e {
                return Some(nn.up == ee.up);
            }
            if t == n || !el.ei[t].hor {
                return None;
            }
        }
    }
    if nn.tmin == 0.0 && ee.tmax == 1.0 && nn.tcur < 0.2 && ee.tcur > 0.8 {
        let mut t = e;
        loop {
            let Some(nx) = el.ei[t].splinenext else { return None };
            t = nx;
            if t == n {
                return Some(nn.up == ee.up);
            }
            if t == e || !el.ei[t].hor {
                return None;
            }
        }
    }
    None
}

fn ei_same_line(el: &Eis, pr: usize, e: usize, i: f64) -> bool {
    ei_linked(el, pr, e, i).unwrap_or(false)
}

fn ei_skip_extremum(el: &Eis, e: usize, i: f64) -> bool {
    let Some(n) = el.ei[e].aenext else { return false };
    ei_linked(el, e, n, i).is_some_and(|eq| !eq)
}

/// `_SplinePointListIsClockwise`: 1 clockwise, 0 counter-clockwise, -1
/// unreasonable, self-intersecting or otherwise undeterminable, -2 no
/// usable scan line was found (the caller retries at a bigger scale).
fn clockwise_once(sp: &Splines, mag: f64, ss: Ss, max_depth: bool) -> i32 {
    let mut el = ei_find_edges(sp, mag, ss);
    if el.coordmax[1] - el.coordmin[1] > 1.0e6 {
        return -1;
    }
    ei_order(sp, mag, &mut el);

    let (mut cw_cnt, mut ccw_cnt, mut lines_processed) = (0i32, 0i32, 0i32);
    let mut active: Option<usize> = None;
    let mut waschange = false;
    for i in 0..el.cnt {
        let (mut l_cw, mut l_ccw) = (0i32, 0i32);
        let (na, change) = ei_active_edges_refigure(sp, mag, &mut el, active, i);
        active = na;
        let mut cnt = 0i32;
        {
            let mut a = active;
            while let Some(x) = a {
                cnt += 1;
                a = el.ei[x].aenext;
            }
        }
        let skip = el.ordered[i].is_some()
            || el.ends[i]
            || cnt % 2 == 1
            || waschange
            || change
            || (i != el.cnt - 1 && (el.ends[i + 1] || el.ordered[i + 1].is_some()));
        waschange = change;
        if skip {
            continue;
        }
        let mut apt = active;
        while let Some(a) = apt {
            if ei_skip_extremum(&el, a, i as f64 + el.low) {
                apt = el.ei[el.ei[a].aenext.unwrap()].aenext;
                continue;
            }
            if el.ei[a].up {
                l_cw += 1;
            } else {
                l_ccw += 1;
            }
            if cw_cnt + l_cw != 0 && ccw_cnt + l_ccw != 0 {
                return -1;
            }
            let mut winding: i32 = if el.ei[a].up { 1 } else { -1 };
            let mut pr = a;
            let mut e = el.ei[a].aenext;
            while let Some(x) = e {
                if winding == 0 {
                    break;
                }
                if ei_skip_extremum(&el, x, i as f64 + el.low) {
                    e = el.ei[x].aenext;
                    continue;
                }
                if el.ei[pr].up != el.ei[x].up {
                    if (winding <= 0 && !el.ei[x].up) || (winding > 0 && el.ei[x].up) {
                        l_cw = 0;
                        l_ccw = 0;
                        break;
                    }
                    winding += if el.ei[x].up { 1 } else { -1 };
                } else if ei_same_line(&el, pr, x, i as f64 + el.low) {
                    // continues the line, winding unchanged
                } else if (winding <= 0 && !el.ei[x].up) || (winding > 0 && el.ei[x].up) {
                    l_cw = 0;
                    l_ccw = 0;
                    break;
                } else {
                    winding += if el.ei[x].up { 1 } else { -1 };
                }
                pr = x;
                e = el.ei[x].aenext;
            }
            apt = e;
        }
        cw_cnt += l_cw;
        ccw_cnt += l_ccw;
        if l_cw != 0 || l_ccw != 0 {
            lines_processed += 1;
        }
    }

    if (lines_processed > 4 && (lines_processed as f64 / el.cnt as f64) > 0.33) || (max_depth && lines_processed > 0) {
        if cw_cnt != 0 && ccw_cnt == 0 {
            return 1;
        } else if cw_cnt == 0 && ccw_cnt != 0 {
            return 0;
        }
        return -1;
    }
    -2
}

// ======================================================= Edge (splinefill.c)

#[derive(Clone, Debug, Default)]
struct Edge {
    spline: Sid,
    mmin: f64,
    mmax: f64,
    t_mmin: f64,
    t_mmax: f64,
    tmin: f64,
    tmax: f64,
    o_mmin: f64,
    o_mmax: f64,
    t_cur: f64,
    o_cur: f64,
    m_cur: f64,
    up: bool,
    esnext: Option<usize>,
    aenext: Option<usize>,
    before: Option<usize>,
    after: Option<usize>,
}

struct Es {
    edge: Vec<Edge>,
    edges: Vec<Option<usize>>,
    interesting: Vec<bool>,
    cnt: usize,
    mmin: f64,
    last: Option<usize>,
    splinesetfirst: Option<usize>,
}

/// `TOfNextMajor`, `es->is_overlap` false and major fixed at the y axis.
fn ov_t_of_next_major(sp: &Splines, mmin: f64, e: &mut Edge, sought_m: f64) -> f64 {
    let msp = sp.s[e.spline].s[1];
    if sp.s[e.spline].islinear {
        let new_t = e.t_cur + (sought_m - e.m_cur) / msp.c;
        e.m_cur = msp.c.mul_add(new_t, msp.d) - mmin;
        return new_t;
    }
    if sought_m + 1.0 > e.mmax {
        e.m_cur = e.mmax;
        return e.t_mmax;
    }
    let new_t = iterate_spline_solve(&msp, e.t_mmin, e.t_mmax, sought_m + mmin);
    e.m_cur = msp.at(new_t) - mmin;
    new_t
}

/// `SlopeLess`, major fixed at the y axis.
fn ov_slope_less(sp: &Splines, ee: &Edge, pe: &Edge) -> bool {
    let osp = sp.s[ee.spline].s[0];
    let psp = sp.s[pe.spline].s[0];
    let msp = sp.s[ee.spline].s[1];
    let qsp = sp.s[pe.spline].s[1];
    let (mut os, mut ps) = (deriv(&osp, ee.t_cur), deriv(&psp, pe.t_cur));
    let (mut ms, mut qs) = (deriv(&msp, ee.t_cur), deriv(&qsp, pe.t_cur));
    if ms < 0.0001 && ms > -0.0001 {
        ms = 0.0;
    }
    if qs < 0.0001 && qs > -0.0001 {
        qs = 0.0;
    }
    if qs == 0.0 {
        let t = if pe.t_cur == 1.0 { 0.9999 } else { pe.t_cur + 0.0001 };
        qs = deriv(&qsp, t);
        ps = deriv(&psp, t);
    }
    if ms == 0.0 {
        let t = if ee.t_cur == 1.0 { 0.9999 } else { ee.t_cur + 0.0001 };
        ms = deriv(&msp, t);
        os = deriv(&osp, t);
    }
    if ee.t_cur - ee.tmin > ee.tmax - ee.t_cur {
        os = -os;
        ms = -ms;
    }
    if pe.t_cur - pe.tmin > pe.tmax - pe.t_cur {
        ps = -ps;
        qs = -qs;
    }
    if ms != 0.0 && qs != 0.0 {
        os /= ms;
        ps /= qs;
    } else if ms == 0.0 && qs == 0.0 {
    } else if (ms == 0.0 && os > 0.0) || (qs == 0.0 && ps < 0.0) {
        return false;
    } else if (ms == 0.0 && os < 0.0) || (qs == 0.0 && ps > 0.0) {
        return true;
    }
    if os == ps || ms == 0.0 || qs == 0.0 {
        return ee.o_mmax < pe.o_mmax;
    }
    os < ps
}

/// `AddEdge`, with `es->sc` always null (no hints) and `es->scale` always
/// 1 (so dropped).
fn ov_add_edge(sp: &Splines, es: &mut Es, spline: Sid, tmin: f64, tmax: f64) {
    let msp = sp.s[spline].s[1];
    let osp = sp.s[spline].s[0];
    let mut e = Edge { spline, ..Default::default() };
    let (m1, m2) = (msp.at(tmin), msp.at(tmax));
    if m1 > m2 {
        (e.mmin, e.t_mmin, e.mmax, e.t_mmax, e.up) = (m2, tmax, m1, tmin, false);
    } else {
        (e.mmax, e.t_mmax, e.mmin, e.t_mmin, e.up) = (m2, tmax, m1, tmin, true);
    }
    if real_near(e.mmin, es.mmin) {
        e.mmin = es.mmin;
    }
    e.o_mmin = osp.at(e.t_mmin);
    e.o_mmax = osp.at(e.t_mmax);
    e.mmin -= es.mmin;
    e.mmax -= es.mmin;
    e.t_cur = e.t_mmin;
    e.o_cur = e.o_mmin;
    e.m_cur = e.mmin;
    e.tmin = tmin;
    e.tmax = tmax;

    if e.mmin < 0.0 || e.mmin >= e.mmax {
        return;
    }

    let mpos_f = e.m_cur.ceil();
    if mpos_f > e.mmax || mpos_f as i64 as usize >= es.cnt {
        return;
    }
    if e.m_cur != mpos_f {
        e.t_cur = ov_t_of_next_major(sp, es.mmin, &mut e, mpos_f);
        e.o_cur = osp.at(e.t_cur);
    }

    let id = es.edge.len();
    es.edge.push(e);
    es.edge[id].before = es.last;
    if let Some(l) = es.last {
        es.edge[l].after = Some(id);
    }
    if es.last.is_none() {
        es.splinesetfirst = Some(id);
    }
    es.last = Some(id);

    let m = mpos_f as usize;
    let o = es.edge[id].o_cur;
    let head = es.edges[m];
    let goes_first = match head {
        None => true,
        Some(h) => o < es.edge[h].o_cur || (o == es.edge[h].o_cur && ov_slope_less(sp, &es.edge[id], &es.edge[h])),
    };
    if goes_first {
        es.edge[id].esnext = head;
        es.edges[m] = Some(id);
    } else {
        let mut pr = head.unwrap();
        while let Some(n) = es.edge[pr].esnext {
            if es.edge[n].o_cur < o {
                pr = n;
            } else {
                break;
            }
        }
        if let Some(n) = es.edge[pr].esnext
            && es.edge[n].o_cur == o
            && ov_slope_less(sp, &es.edge[id], &es.edge[n])
        {
            pr = n;
        }
        es.edge[id].esnext = es.edge[pr].esnext;
        es.edge[pr].esnext = Some(id);
    }
    let idx = (es.edge[id].mmax.ceil() as i64).clamp(0, es.cnt as i64 - 1) as usize;
    es.interesting[idx] = true;
}

/// `AddSpline`, with `es->genmajoredges` always false (so near-horizontal
/// and pure horizontal splines are simply dropped, as `AddMajorEdge`'s
/// bookkeeping is never read by `SplineSetsCorrect`).
fn ov_add_spline(sp: &Splines, es: &mut Es, spline: Sid) {
    let msp = sp.s[spline].s[1];
    let osp = sp.s[spline].s[0];
    let (mut t1, mut t2) = (2.0f64, 2.0f64);
    if !real_near(msp.a, 0.0) {
        let disc = (4.0 * msp.b).mul_add(msp.b, -(12.0 * msp.a * msp.c));
        if disc >= 0.0 {
            let r = disc.sqrt();
            t1 = (-2.0 * msp.b - r) / (6.0 * msp.a);
            t2 = (-2.0 * msp.b + r) / (6.0 * msp.a);
            t1 = check_extrema_single_bit(&msp, t1, t2);
            t2 = check_extrema_single_bit(&msp, t2, t1);
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            } else if t1 == t2 {
                t2 = 2.0;
            }
            let (fm, tm) = (sp.p[sp.s[spline].from].me.y, sp.p[sp.s[spline].to].me.y);
            if fm == tm {
                let (mut m1, mut m2) = (fm, fm);
                if t1 > 0.0 && t1 < 1.0 {
                    m1 = msp.at(t1);
                }
                if t2 > 0.0 && t2 < 1.0 {
                    m2 = msp.at(t2);
                }
                let (d1, d2) = (m1 - fm, m2 - fm);
                if d1 > -0.5 && d1 < 0.5 && d2 > -0.5 && d2 < 0.5 {
                    return;
                }
            }
        }
    } else if !real_near(msp.b, 0.0) {
        t1 = -msp.c / (2.0 * msp.b);
    } else if !real_near(msp.c, 0.0) {
        // Linear, no points of extrema.
    } else {
        return;
    }
    if real_near(t1, 0.0) {
        t1 = 0.0;
    }
    if real_near(t1, 1.0) {
        t1 = 1.0;
    }
    if real_near(t2, 0.0) {
        t2 = 0.0;
    }
    if real_near(t2, 1.0) {
        t2 = 1.0;
    }
    if real_near(t1, t2) {
        t2 = 2.0;
    }
    let mut t = 0.0;
    if t1 > 0.0 && t1 < 1.0 {
        ov_add_edge(sp, es, spline, 0.0, t1);
        t = t1;
    }
    if t2 > 0.0 && t2 < 1.0 {
        ov_add_edge(sp, es, spline, t, t2);
        t = t2;
    }
    ov_add_edge(sp, es, spline, t, 1.0);

    let (ot1, ot2) = find_extrema(&osp);
    if ot1 > 0.0 && ot1 < 1.0 {
        let idx = ((msp.at(ot1) - es.mmin).ceil() as i64).clamp(0, es.cnt as i64 - 1) as usize;
        es.interesting[idx] = true;
    }
    if ot2 > 0.0 && ot2 < 1.0 {
        let idx = ((msp.at(ot2) - es.mmin).ceil() as i64).clamp(0, es.cnt as i64 - 1) as usize;
        es.interesting[idx] = true;
    }
}

/// `FindEdgesSplineSet` over `sets`, `ignore_clip` false (there is no clip
/// path in the model).
fn ov_find_edges(sp: &Splines, es: &mut Es, sets: &[Ss]) {
    for &ss in sets {
        let Some(prev) = sp.p[ss.first].prev else { continue };
        if sp.s[prev].from == ss.first {
            continue;
        }
        es.last = None;
        es.splinesetfirst = None;
        let mut first: Option<Sid> = None;
        let mut spline = sp.p[ss.first].next;
        while let Some(s) = spline {
            if Some(s) == first {
                break;
            }
            ov_add_spline(sp, es, s);
            first.get_or_insert(s);
            spline = sp.p[sp.s[s].to].next;
        }
        if let Some(l) = es.last {
            let f = es.splinesetfirst.unwrap();
            es.edge[f].before = Some(l);
            es.edge[l].after = Some(f);
        }
    }
}

/// `ActiveEdgesInsertNew`.
fn ov_insert_new(es: &mut Es, mut active: Option<usize>, i: usize) -> Option<usize> {
    let (mut pr, mut apt, mut npt) = (None::<usize>, active, es.edges[i]);
    while let (Some(a), Some(n)) = (apt, npt) {
        if es.edge[n].o_cur < es.edge[a].o_cur {
            es.edge[n].aenext = Some(a);
            match pr {
                None => active = Some(n),
                Some(p) => es.edge[p].aenext = Some(n),
            }
            pr = Some(n);
            npt = es.edge[n].esnext;
        } else {
            pr = Some(a);
            apt = es.edge[a].aenext;
        }
    }
    while let Some(n) = npt {
        es.edge[n].aenext = None;
        match pr {
            None => active = Some(n),
            Some(p) => es.edge[p].aenext = Some(n),
        }
        pr = Some(n);
        npt = es.edge[n].esnext;
    }
    active
}

/// `ActiveEdgesRefigure`.
fn ov_refigure(sp: &Splines, es: &mut Es, mut active: Option<usize>, i: usize) -> Option<usize> {
    let fi = i as f64;
    let mut pr: Option<usize> = None;
    let mut apt = active;
    while let Some(a) = apt {
        if es.edge[a].mmax < fi {
            match pr {
                None => active = es.edge[a].aenext,
                Some(p) => es.edge[p].aenext = es.edge[a].aenext,
            }
        } else {
            pr = Some(a);
        }
        apt = es.edge[a].aenext;
    }
    let mmin = es.mmin;
    let mut apt = active;
    while let Some(a) = apt {
        let t = ov_t_of_next_major(sp, mmin, &mut es.edge[a], fi);
        let osp = sp.s[es.edge[a].spline].s[0];
        es.edge[a].t_cur = t;
        es.edge[a].o_cur = osp.at(t);
        apt = es.edge[a].aenext;
    }
    if active.is_some() {
        let mut any = true;
        while any {
            any = false;
            let mut pr: Option<usize> = None;
            let mut apt = active.unwrap();
            while let Some(n) = es.edge[apt].aenext {
                if es.edge[apt].o_cur <= es.edge[n].o_cur {
                    pr = Some(apt);
                    apt = n;
                } else if let Some(p) = pr {
                    es.edge[p].aenext = Some(n);
                    es.edge[apt].aenext = es.edge[n].aenext;
                    es.edge[n].aenext = Some(apt);
                    any = true;
                    pr = Some(n);
                } else {
                    active = Some(n);
                    es.edge[apt].aenext = es.edge[n].aenext;
                    es.edge[n].aenext = Some(apt);
                    pr = active;
                }
            }
        }
    }
    ov_insert_new(es, active, i)
}

/// `SplineSetTick`: every spline of the contour `isticked`.
fn tick_set(sp: &Splines, ss: Ss, ticked: &mut [bool]) {
    let mut s = sp.p[ss.first].next;
    let mut first: Option<Sid> = None;
    while let Some(sid) = s {
        if Some(sid) == first {
            break;
        }
        ticked[sid] = true;
        first.get_or_insert(sid);
        s = sp.p[sp.s[sid].to].next;
    }
}

/// `EdgeListReverse`.
fn edge_list_reverse(es: &mut Es, set_of: &[Option<usize>], si: usize) {
    for e in es.edge.iter_mut() {
        if set_of[e.spline] == Some(si) {
            e.up = !e.up;
            e.t_mmin = 1.0 - e.t_mmin;
            e.t_mmax = 1.0 - e.t_mmax;
            e.t_cur = 1.0 - e.t_cur;
        }
    }
}

/// `SSCheck`.
fn ss_check(sp: &mut Splines, es: &mut Es, set_of: &[Option<usize>], ticked: &mut [bool], sets: &[Ss], edge_idx: usize, up: bool, changed: &mut bool) -> usize {
    let spline = es.edge[edge_idx].spline;
    if ticked[spline] {
        return 0;
    }
    let Some(si) = set_of[spline] else { return 0 };
    let mut ss = sets[si];
    if es.edge[edge_idx].up != up {
        sp.reverse_set(&mut ss);
        *changed = true;
        edge_list_reverse(es, set_of, si);
    }
    tick_set(sp, ss, ticked);
    1
}

/// Per spline, the index into `sets` of the contour it belongs to.
fn spline_set_index(sp: &Splines, sets: &[Ss]) -> Vec<Option<usize>> {
    let mut idx = vec![None; sp.s.len()];
    for (i, &ss) in sets.iter().enumerate() {
        let mut s = sp.p[ss.first].next;
        let mut first: Option<Sid> = None;
        while let Some(sid) = s {
            if Some(sid) == first {
                break;
            }
            idx[sid] = Some(i);
            first.get_or_insert(sid);
            s = sp.p[sp.s[sid].to].next;
        }
    }
    idx
}

/// `SplineSetsCorrect`.
fn sets_correct(sp: &mut Splines, sets: &[Ss]) -> bool {
    let sscnt = sets.len();
    if sscnt == 0 {
        return false;
    }
    let b = sp.sets_find_bounds(sets);
    let (mmin, mmax) = (b.miny.floor(), b.maxy.ceil());
    let (omin, omax) = (b.minx, b.maxx);
    if !(mmin < 1.0e5 && mmax > -1.0e5 && omin < 1.0e5 && omax > -1.0e5) {
        return false;
    }
    let cnt = (mmax - mmin).ceil() as usize + 1;
    let mut es = Es { edge: Vec::new(), edges: vec![None; cnt], interesting: vec![false; cnt], cnt, mmin, last: None, splinesetfirst: None };
    ov_find_edges(sp, &mut es, sets);

    let set_of = spline_set_index(sp, sets);
    let mut ticked = vec![false; sp.s.len()];
    let mut changed = false;
    let mut active: Option<usize> = None;
    let mut check_cnt = 0usize;
    let mut i = 0usize;
    while i < es.cnt && check_cnt < sscnt {
        active = ov_refigure(sp, &mut es, active, i);
        if es.edges[i].is_some() {
            i += 1;
            continue;
        }
        let fi = i as f64;
        let interesting_here = es.interesting[i]
            || (i > 0 && es.interesting[i - 1])
            || (i > 0 && es.edges[i - 1].is_some())
            || (i < es.cnt - 1 && es.edges[i + 1].is_some())
            || (i < es.cnt - 1 && es.interesting[i + 1]);
        if !interesting_here {
            i += 1;
            continue;
        }
        let mut apt = active;
        while let Some(a) = apt {
            check_cnt += ss_check(sp, &mut es, &set_of, &mut ticked, sets, a, true, &mut changed);
            let mut winding: i32 = if es.edge[a].up { 1 } else { -1 };
            let mut pr = a;
            let mut e = es.edge[a].aenext;
            while let Some(x) = e {
                if winding == 0 {
                    break;
                }
                if !ticked[es.edge[x].spline] {
                    check_cnt += ss_check(sp, &mut es, &set_of, &mut ticked, sets, x, winding < 0, &mut changed);
                }
                if es.edge[pr].up != es.edge[x].up {
                    winding += if es.edge[x].up { 1 } else { -1 };
                } else if (es.edge[pr].before == Some(x) || es.edge[pr].after == Some(x)) && ((es.edge[pr].mmax == fi && es.edge[x].mmin == fi) || (es.edge[pr].mmin == fi && es.edge[x].mmax == fi)) {
                    // continues the line, winding unchanged
                } else {
                    winding += if es.edge[x].up { 1 } else { -1 };
                }
                pr = x;
                e = es.edge[x].aenext;
            }
            // Colour a horizontal line that comes out of the last vertex.
            if let Some(x) = e
                && (es.edge[x].before == Some(pr) || es.edge[x].after == Some(pr))
                && ((es.edge[pr].mmax == fi && es.edge[x].mmin == fi) || (es.edge[pr].mmin == fi && es.edge[x].mmax == fi))
            {
                pr = x;
                e = es.edge[x].aenext;
            }
            let _ = pr;
            apt = e;
        }
        i += 1;
    }
    changed
}

impl Splines {
    /// `SplinePointListIsClockwise`: 1 clockwise, 0 counter-clockwise, -1
    /// open, a single point, self-intersecting or too small to tell even
    /// magnified.
    pub(super) fn is_clockwise(&self, ss: Ss) -> i32 {
        let mut mag = 1.0f64;
        let mut depth = 0;
        while depth < 3 {
            let r = clockwise_once(self, mag, ss, depth == 2);
            if r >= -1 {
                return r;
            }
            if depth == 0 {
                let mut pt_cnt = 0i32;
                let (mut ymin, mut ymax) = (i32::MAX, i32::MIN);
                let mut p = ss.first;
                let open = loop {
                    let Some(n) = self.p[p].next else { break true };
                    pt_cnt += 1;
                    let y = self.p[p].me.y;
                    ymin = ymin.min(y.floor() as i32);
                    ymax = ymax.max(y.ceil() as i32);
                    p = self.s[n].to;
                    if p == ss.first {
                        break false;
                    }
                };
                if open || pt_cnt == 1 {
                    return -1;
                }
                let y = ymax - ymin + 1;
                if y < pt_cnt + 7 {
                    mag = ((7 + pt_cnt) / y) as f64;
                }
            }
            mag *= 3.0;
            depth += 1;
        }
        -1
    }

    /// effects.c `OrientEdges`: per spline, whether it is a right edge
    /// (where the winding count returns to zero going right along a scan
    /// line). Empty when the splines are unreasonably big.
    pub(super) fn orient_edges(&self, sets: &[Ss]) -> Vec<bool> {
        let mut right = vec![false; self.s.len()];
        let mut el = ei_find_edges_sets(self, sets);
        if el.coordmax[1] - el.coordmin[1] > 1.0e6 {
            eprint!("Warning: Unreasonably big splines. They will be ignored.\n");
            return right;
        }
        ei_order(self, 1.0, &mut el);
        let mut active: Option<usize> = None;
        let mut waschange = false;
        for i in 0..el.cnt {
            let (na, change) = ei_active_edges_refigure(self, 1.0, &mut el, active, i);
            active = na;
            if waschange || change || el.ends[i] || el.ordered[i].is_some() || (i != el.cnt - 1 && (el.ends[i + 1] || el.ordered[i + 1].is_some())) {
                waschange = change;
                continue;
            }
            waschange = change;
            let mut winding = 0i32;
            let mut apt = active;
            while let Some(a) = apt {
                if ei_skip_extremum(&el, a, i as f64 + el.low) {
                    apt = el.ei[el.ei[a].aenext.unwrap()].aenext;
                    continue;
                }
                winding += if el.ei[a].up { 1 } else { -1 };
                if winding == 0 {
                    right[el.ei[a].spline] = true;
                }
                apt = el.ei[a].aenext;
            }
        }
        right
    }

    /// `SplineSetsCorrect` on some of the arena's live sets: the
    /// outermost contour runs clockwise and each one nested inside runs
    /// the other way, whatever the curve order. Returns whether anything
    /// was reversed.
    pub(super) fn sets_correct_some(&mut self, sets: &[Ss]) -> bool {
        sets_correct(self, sets)
    }

    /// [`sets_correct_some`] on every set currently in the arena.
    pub(super) fn sets_correct_all(&mut self) -> bool {
        let sets: Vec<Ss> = self.sets.iter().flatten().copied().collect();
        self.sets_correct_some(&sets)
    }
}
