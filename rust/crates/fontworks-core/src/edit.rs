//! Outline editing operations used by the drawing tools. Each works on one
//! glyph; the caller wraps it in `Document::begin`/`end` for undo.

use std::collections::BTreeSet;

use crate::font::Glyph;
use crate::outline::{Contour, Point, PointType};

/// Selected points as `(contour, point)` indices.
pub type Selection = BTreeSet<(usize, usize)>;

fn prev(n: usize, i: usize) -> usize {
    (i + n - 1) % n
}

fn next(n: usize, i: usize) -> usize {
    (i + 1) % n
}

/// Moves the selected points. Handles of a moved on-curve point travel with
/// it; moving one handle of a smooth point turns the opposite handle to stay
/// collinear, keeping its length.
pub fn move_points(glyph: &mut Glyph, sel: &Selection, dx: f64, dy: f64) {
    let mut moved: BTreeSet<(usize, usize)> = BTreeSet::new();
    sel.iter().filter(|(c, p)| glyph.contours.get(*c).is_some_and(|k| *p < k.points.len())).for_each(|&(ci, pi)| {
        let c = &glyph.contours[ci];
        let n = c.points.len();
        moved.insert((ci, pi));
        if c.points[pi].on_curve() {
            // Open contours do not wrap from the last point to the first.
            let closed = c.is_closed();
            let neighbours = [(pi > 0 || closed).then(|| prev(n, pi)), (pi + 1 < n || closed).then(|| next(n, pi))];
            neighbours.into_iter().flatten().filter(|&j| !c.points[j].on_curve()).for_each(|j| {
                moved.insert((ci, j));
            });
        }
    });
    moved.iter().for_each(|&(ci, pi)| {
        let p = &mut glyph.contours[ci].points[pi];
        p.x += dx;
        p.y += dy;
    });
    // Keep smooth joins smooth when only one handle moved.
    sel.iter().for_each(|&(ci, pi)| {
        let Some(c) = glyph.contours.get_mut(ci) else { return };
        let n = c.points.len();
        if pi >= n || c.points[pi].on_curve() || n < 3 {
            return;
        }
        let (anchor, opposite) = if c.points[next(n, pi)].on_curve() {
            (next(n, pi), next(n, next(n, pi)))
        } else if c.points[prev(n, pi)].on_curve() {
            (prev(n, pi), prev(n, prev(n, pi)))
        } else {
            return;
        };
        if !c.points[anchor].smooth || c.points[opposite].on_curve() || moved.contains(&(ci, opposite)) || moved.contains(&(ci, anchor)) {
            return;
        }
        let a = c.points[anchor];
        let h = c.points[pi];
        let o = c.points[opposite];
        let (hx, hy) = (h.x - a.x, h.y - a.y);
        let len_h = hx.hypot(hy);
        if len_h == 0.0 {
            return;
        }
        let len_o = (o.x - a.x).hypot(o.y - a.y);
        c.points[opposite].x = (a.x - hx / len_h * len_o).round();
        c.points[opposite].y = (a.y - hy / len_h * len_o).round();
    });
}

/// Fixes on-curve types after points were removed: an on-curve point with no
/// control points before it is a line; one with controls is a curve.
fn normalize(c: &mut Contour, quadratic: bool) {
    let n = c.points.len();
    let closed = c.is_closed();
    (0..n).for_each(|i| {
        if !c.points[i].on_curve() || (!closed && i == 0) {
            return;
        }
        let offs = (1..n).take_while(|k| !c.points[(i + n - k) % n].on_curve()).count();
        let offs = if closed { offs } else { offs.min(i) };
        let t = &mut c.points[i].typ;
        *t = match (offs, *t) {
            (0, _) => PointType::Line,
            (_, PointType::Line) => {
                if offs == 1 || quadratic {
                    PointType::QCurve
                } else {
                    PointType::Curve
                }
            }
            (_, t) => t,
        };
    });
}

/// Deletes the selected points. Removing an on-curve point of a cubic curve
/// also removes the two handles next to it, so the neighbouring segments
/// merge into one curve. Contours left with fewer than two on-curve points
/// are removed.
pub fn delete_points(glyph: &mut Glyph, sel: &Selection) {
    let quadratic = is_quadratic(glyph);
    let mut doomed: BTreeSet<(usize, usize)> = sel.clone();
    sel.iter().filter(|(c, p)| glyph.contours.get(*c).is_some_and(|k| *p < k.points.len())).for_each(|&(ci, pi)| {
        let c = &glyph.contours[ci];
        let n = c.points.len();
        let p = c.points[pi];
        if p.on_curve() && p.typ != PointType::QCurve {
            [prev(n, pi), next(n, pi)].into_iter().filter(|&j| !c.points[j].on_curve()).for_each(|j| {
                doomed.insert((ci, j));
            });
        }
    });
    let contours = std::mem::take(&mut glyph.contours);
    glyph.contours = contours
        .into_iter()
        .enumerate()
        .filter_map(|(ci, mut c)| {
            let open_start = (!c.is_closed()).then(|| c.points[0]);
            c.points = c.points.iter().enumerate().filter(|(pi, _)| !doomed.contains(&(ci, *pi))).map(|(_, p)| *p).collect();
            // An open contour keeps a Move at its start.
            if open_start.is_some() {
                while c.points.first().is_some_and(|p| !p.on_curve()) {
                    c.points.remove(0);
                }
                if let Some(first) = c.points.first_mut() {
                    first.typ = PointType::Move;
                }
            }
            normalize(&mut c, quadratic);
            (c.points.iter().filter(|p| p.on_curve()).count() >= 2).then_some(c)
        })
        .collect();
}

/// TrueType-derived glyphs draw with quadratic curves; everything else cubic.
pub fn is_quadratic(glyph: &Glyph) -> bool {
    glyph.contours.iter().flat_map(|c| &c.points).any(|p| p.typ == PointType::QCurve)
}

/// Turns selected on-curve points between smooth and corner. A point made
/// smooth gets its handles turned onto one line, keeping their lengths.
pub fn toggle_smooth(glyph: &mut Glyph, sel: &Selection) {
    sel.iter().for_each(|&(ci, pi)| {
        let Some(c) = glyph.contours.get_mut(ci) else { return };
        let n = c.points.len();
        if pi >= n || !c.points[pi].on_curve() {
            return;
        }
        let smooth = !c.points[pi].smooth;
        c.points[pi].smooth = smooth;
        let (a, b) = (prev(n, pi), next(n, pi));
        if !smooth || n < 3 {
            return;
        }
        let p = c.points[pi];
        let dir = |q: Point| ((q.x - p.x), (q.y - p.y));
        let (ax, ay) = dir(c.points[a]);
        let (bx, by) = dir(c.points[b]);
        let (la, lb) = (ax.hypot(ay), bx.hypot(by));
        if la == 0.0 || lb == 0.0 {
            return;
        }
        // Common direction: the bisector of the incoming and outgoing tangents.
        let (tx, ty) = (bx / lb - ax / la, by / lb - ay / la);
        let lt = tx.hypot(ty);
        if lt == 0.0 {
            return;
        }
        let (ux, uy) = (tx / lt, ty / lt);
        if !c.points[a].on_curve() {
            c.points[a].x = (p.x - ux * la).round();
            c.points[a].y = (p.y - uy * la).round();
        }
        if !c.points[b].on_curve() {
            c.points[b].x = (p.x + ux * lb).round();
            c.points[b].y = (p.y + uy * lb).round();
        }
    });
}

/// One drawable segment of a contour, with the indices of its points.
#[derive(Clone, Debug)]
struct Segment {
    /// Indices: start on-curve, controls, end on-curve.
    idx: Vec<usize>,
}

fn segments(c: &Contour) -> Vec<Segment> {
    let n = c.points.len();
    let ons: Vec<usize> = (0..n).filter(|&i| c.points[i].on_curve()).collect();
    if ons.len() < 2 && !(c.is_closed() && ons.len() == 1) {
        return Vec::new();
    }
    let pairs: Vec<(usize, usize)> = if c.is_closed() {
        (0..ons.len()).map(|k| (ons[k], ons[(k + 1) % ons.len()])).collect()
    } else {
        ons.windows(2).map(|w| (w[0], w[1])).collect()
    };
    pairs
        .into_iter()
        .map(|(s, e)| {
            let mut idx = vec![s];
            let mut j = next(n, s);
            while j != e {
                idx.push(j);
                j = next(n, j);
            }
            idx.push(e);
            Segment { idx }
        })
        .collect()
}

fn lerp(a: (f64, f64), b: (f64, f64), t: f64) -> (f64, f64) {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// Point on a segment at `t`, for nearest-point search.
fn eval(pts: &[(f64, f64)], t: f64) -> (f64, f64) {
    match pts.len() {
        2 => lerp(pts[0], pts[1], t),
        3 => lerp(lerp(pts[0], pts[1], t), lerp(pts[1], pts[2], t), t),
        _ => {
            let k = pts.len();
            let (p0, p1, p2, p3) = (pts[0], pts[1], pts[k - 2], pts[k - 1]);
            let (a, b, c) = (lerp(p0, p1, t), lerp(p1, p2, t), lerp(p2, p3, t));
            lerp(lerp(a, b, t), lerp(b, c, t), t)
        }
    }
}

/// Writes the implied on-curve points of quadratic splines as real points,
/// so every quadratic segment has exactly one control point. The outline
/// does not change.
fn explicit_quads(c: &mut Contour) {
    let n = c.points.len();
    if n == 0 || c.points.iter().all(|p| !p.on_curve()) {
        // An all-control loop: make every implied midpoint explicit.
        let pts = c.points.clone();
        c.points = (0..n)
            .flat_map(|i| {
                let (a, b) = (pts[i], pts[next(n, i)]);
                [a, Point { x: (a.x + b.x) / 2.0, y: (a.y + b.y) / 2.0, typ: PointType::QCurve, smooth: true }]
            })
            .collect();
        return;
    }
    let pts = c.points.clone();
    c.points = (0..n)
        .flat_map(|i| {
            let p = pts[i];
            let nx = pts[next(n, i)];
            // Only runs of controls that end on a QCurve point are quadratic
            // splines; consecutive cubic handles are left alone.
            let ends_quad = (1..=n).map(|k| pts[(i + k) % n]).find(|q| q.on_curve()).is_some_and(|q| q.typ == PointType::QCurve);
            let implied = !p.on_curve() && !nx.on_curve() && ends_quad && (c.is_closed() || i + 1 < n);
            let mut v = vec![p];
            if implied {
                v.push(Point { x: (p.x + nx.x) / 2.0, y: (p.y + nx.y) / 2.0, typ: PointType::QCurve, smooth: true });
            }
            v
        })
        .collect();
}

/// The nearest outline position to `(x, y)` within `tolerance` font units:
/// `(contour, segment, t)`.
pub fn nearest_segment(glyph: &Glyph, x: f64, y: f64, tolerance: f64) -> Option<(usize, usize, f64)> {
    let mut best: Option<(usize, usize, f64, f64)> = None;
    glyph.contours.iter().enumerate().for_each(|(ci, c)| {
        let mut c = c.clone();
        explicit_quads(&mut c);
        segments(&c).iter().enumerate().for_each(|(si, s)| {
            let pts: Vec<(f64, f64)> = s.idx.iter().map(|&i| (c.points[i].x, c.points[i].y)).collect();
            (0..=64).for_each(|k| {
                let t = k as f64 / 64.0;
                let (px, py) = eval(&pts, t);
                let d = (px - x).hypot(py - y);
                if best.is_none_or(|b| d < b.3) {
                    best = Some((ci, si, t, d));
                }
            });
        });
    });
    best.filter(|b| b.3 <= tolerance).map(|(c, s, t, _)| (c, s, t))
}

/// Inserts an on-curve point on segment `seg` of contour `ci` at `t`,
/// splitting the curve so the outline keeps its shape. Returns the new
/// point's index.
pub fn insert_point(glyph: &mut Glyph, ci: usize, seg: usize, t: f64) -> Option<usize> {
    let c = glyph.contours.get_mut(ci)?;
    explicit_quads(c);
    let s = segments(c).into_iter().nth(seg)?;
    let pts: Vec<(f64, f64)> = s.idx.iter().map(|&i| (c.points[i].x, c.points[i].y)).collect();
    let mk = |(x, y): (f64, f64), typ| Point { x: x.round(), y: y.round(), typ, smooth: false };
    let end = *s.idx.last().unwrap();
    let new_points: Vec<Point> = match pts.len() {
        2 => vec![mk(lerp(pts[0], pts[1], t), PointType::Line)],
        3 => {
            let (a, b) = (lerp(pts[0], pts[1], t), lerp(pts[1], pts[2], t));
            let m = lerp(a, b, t);
            vec![mk(a, PointType::OffCurve), Point { smooth: true, ..mk(m, PointType::QCurve) }, mk(b, PointType::OffCurve)]
        }
        _ => {
            let k = pts.len();
            let (p0, p1, p2, p3) = (pts[0], pts[1], pts[k - 2], pts[k - 1]);
            let (a, b, cc) = (lerp(p0, p1, t), lerp(p1, p2, t), lerp(p2, p3, t));
            let (d, e) = (lerp(a, b, t), lerp(b, cc, t));
            let m = lerp(d, e, t);
            // The old controls are replaced: a and d before m, e and cc after.
            vec![mk(a, PointType::OffCurve), mk(d, PointType::OffCurve), Point { smooth: true, ..mk(m, PointType::Curve) }, mk(e, PointType::OffCurve), mk(cc, PointType::OffCurve)]
        }
    };
    let controls: Vec<usize> = s.idx[1..s.idx.len() - 1].to_vec();
    let first_ctrl = controls.first().copied();
    // Remove the old controls (cubic) and insert the new run before `end`.
    let replace = pts.len() == 4;
    let mut out: Vec<Point> = Vec::with_capacity(c.points.len() + 5);
    let n = c.points.len();
    let mut new_index = None;
    (0..n).for_each(|i| {
        if replace && controls.contains(&i) {
            if Some(i) == first_ctrl {
                new_index = Some(out.len() + 2);
                out.extend(new_points.iter().copied());
            }
            return;
        }
        if !replace && pts.len() == 3 && controls.contains(&i) {
            new_index = Some(out.len() + 1);
            out.extend(new_points.iter().copied());
            return;
        }
        if i == end && pts.len() == 2 {
            new_index = Some(out.len());
            out.extend(new_points.iter().copied());
        }
        out.push(c.points[i]);
    });
    c.points = out;
    new_index
}

/// The first crossing found, as `(contour, segment, t)` on one side.
fn first_crossing(glyph: &Glyph) -> Option<(usize, usize, f64)> {
    const STEPS: usize = 24;
    // Each segment as a polyline with its parameter at every vertex.
    let polys: Vec<(usize, usize, usize, Vec<(f64, f64)>)> = glyph
        .contours
        .iter()
        .enumerate()
        .flat_map(|(ci, c)| {
            let mut c = c.clone();
            explicit_quads(&mut c);
            let segs = segments(&c);
            let count = segs.len();
            segs.into_iter()
                .enumerate()
                .map(|(si, s)| {
                    let pts: Vec<(f64, f64)> = s.idx.iter().map(|&i| (c.points[i].x, c.points[i].y)).collect();
                    (ci, si, count, (0..=STEPS).map(|k| eval(&pts, k as f64 / STEPS as f64)).collect())
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let cross = |a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)| -> Option<(f64, f64)> {
        let den = (b.0 - a.0) * (d.1 - c.1) - (b.1 - a.1) * (d.0 - c.0);
        if den.abs() < 1e-9 {
            return None;
        }
        let u = ((c.0 - a.0) * (d.1 - c.1) - (c.1 - a.1) * (d.0 - c.0)) / den;
        let v = ((c.0 - a.0) * (b.1 - a.1) - (c.1 - a.1) * (b.0 - a.0)) / den;
        ((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v)).then_some((u, v))
    };
    let mut hit = None;
    polys.iter().enumerate().for_each(|(i, (ci, si, count, p))| {
        polys[i + 1..].iter().for_each(|(cj, sj, _, q)| {
            // Neighbouring segments meet at their shared point, not a crossing.
            if ci == cj && (si.abs_diff(*sj) <= 1 || si.abs_diff(*sj) == count - 1) {
                return;
            }
            (0..STEPS).for_each(|a| {
                (0..STEPS).for_each(|b| {
                    if let Some((u, v)) = cross(p[a], p[a + 1], q[b], q[b + 1]) {
                        let (t1, t2) = ((a as f64 + u) / STEPS as f64, (b as f64 + v) / STEPS as f64);
                        if hit.is_none() {
                            hit = [(*ci, *si, t1), (*cj, *sj, t2)].into_iter().find(|h| h.2 > 0.01 && h.2 < 0.99);
                        }
                    }
                });
            });
        });
    });
    hit
}

/// Adds an on-curve point wherever two segments of the outline cross
/// (FontForge's Find Intersections), on both segments. Returns how many
/// points were added. Points go in one at a time with a fresh scan, since
/// a split can renumber a contour's segments.
pub fn find_intersections(glyph: &mut Glyph) -> usize {
    (0..1000).take_while(|_| first_crossing(glyph).is_some_and(|(ci, si, t)| insert_point(glyph, ci, si, t).is_some())).count()
}

/// Adds a closed rectangle from two corners.
pub fn add_rectangle(glyph: &mut Glyph, (x0, y0): (f64, f64), (x1, y1): (f64, f64), quadratic: bool) {
    let (l, r, b, t) = (x0.min(x1).round(), x0.max(x1).round(), y0.min(y1).round(), y0.max(y1).round());
    // PostScript outer contours run counter-clockwise, TrueType clockwise.
    let corners = if quadratic { [(l, b), (l, t), (r, t), (r, b)] } else { [(l, b), (r, b), (r, t), (l, t)] };
    glyph.contours.push(Contour { points: corners.iter().map(|&(x, y)| Point::new(x, y, PointType::Line)).collect() });
}

/// Adds a closed ellipse inscribed in the box between two corners.
pub fn add_ellipse(glyph: &mut Glyph, (x0, y0): (f64, f64), (x1, y1): (f64, f64), quadratic: bool) {
    let (cx, cy, rx, ry) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0).abs() / 2.0, (y1 - y0).abs() / 2.0);
    let pt = |x: f64, y: f64, typ| Point { x: x.round(), y: y.round(), typ, smooth: typ != PointType::OffCurve };
    let points = if quadratic {
        // Eight control points at 22.5° steps around a slightly larger
        // octagon; their implied midpoints sit on the ellipse.
        let k = 1.0 / (std::f64::consts::PI / 8.0).cos();
        (0..8)
            .rev()
            .map(|i| {
                let a = std::f64::consts::PI / 8.0 + i as f64 * std::f64::consts::PI / 4.0;
                pt(cx + rx * k * a.cos(), cy + ry * k * a.sin(), PointType::OffCurve)
            })
            .collect()
    } else {
        let k = 0.552_284_8;
        let (ox, oy) = (rx * k, ry * k);
        vec![
            pt(cx + rx, cy, PointType::Curve),
            pt(cx + rx, cy + oy, PointType::OffCurve),
            pt(cx + ox, cy + ry, PointType::OffCurve),
            pt(cx, cy + ry, PointType::Curve),
            pt(cx - ox, cy + ry, PointType::OffCurve),
            pt(cx - rx, cy + oy, PointType::OffCurve),
            pt(cx - rx, cy, PointType::Curve),
            pt(cx - rx, cy - oy, PointType::OffCurve),
            pt(cx - ox, cy - ry, PointType::OffCurve),
            pt(cx, cy - ry, PointType::Curve),
            pt(cx + ox, cy - ry, PointType::OffCurve),
            pt(cx + rx, cy - oy, PointType::OffCurve),
        ]
    };
    glyph.contours.push(Contour { points });
}

/// Pen tool: adds an on-curve point at `at` to the open contour being drawn,
/// or starts one. `handle` is the drag vector for a curve point; the incoming
/// curve gets a mirrored control. Returns `(contour, point)` of the new point.
pub fn pen_add(glyph: &mut Glyph, drawing: Option<usize>, at: (f64, f64), handle: Option<(f64, f64)>, quadratic: bool) -> (usize, usize) {
    let (x, y) = (at.0.round(), at.1.round());
    let Some(ci) = drawing.filter(|&c| c < glyph.contours.len()) else {
        glyph.contours.push(Contour { points: vec![Point::new(x, y, PointType::Move)] });
        return (glyph.contours.len() - 1, 0);
    };
    let c = &mut glyph.contours[ci];
    match handle {
        None => c.points.push(Point::new(x, y, PointType::Line)),
        Some((hx, hy)) => {
            let incoming = (x - hx, y - hy);
            if quadratic {
                c.points.push(Point::new(incoming.0.round(), incoming.1.round(), PointType::OffCurve));
                c.points.push(Point { smooth: true, ..Point::new(x, y, PointType::QCurve) });
            } else {
                let last = *c.points.last().unwrap();
                let from = lerp((last.x, last.y), (x, y), 1.0 / 3.0);
                c.points.push(Point::new(from.0.round(), from.1.round(), PointType::OffCurve));
                c.points.push(Point::new(incoming.0.round(), incoming.1.round(), PointType::OffCurve));
                c.points.push(Point { smooth: true, ..Point::new(x, y, PointType::Curve) });
            }
        }
    }
    (ci, c.points.len() - 1)
}

/// Closes the pen's open contour onto its first point.
pub fn pen_close(glyph: &mut Glyph, ci: usize) {
    let Some(c) = glyph.contours.get_mut(ci) else { return };
    if c.points.len() < 3 {
        return;
    }
    // The last point lands on the first: drop it and let the first point
    // carry the closing segment's type.
    let last = c.points.pop().unwrap();
    c.points[0].typ = last.typ;
    c.points[0].smooth = last.smooth;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outline::PathEl;

    fn square() -> Glyph {
        let mut g = Glyph::default();
        add_rectangle(&mut g, (0.0, 0.0), (100.0, 100.0), false);
        g
    }

    #[test]
    fn insert_and_delete_keep_outlines_consistent() {
        let mut g = square();
        // A point on the bottom edge splits the line.
        let (ci, seg, t) = nearest_segment(&g, 50.0, 2.0, 10.0).unwrap();
        let i = insert_point(&mut g, ci, seg, t).unwrap();
        assert_eq!(g.contours[0].points.len(), 5);
        assert_eq!((g.contours[0].points[i].x, g.contours[0].points[i].y), (50.0, 0.0));
        delete_points(&mut g, &Selection::from([(0, i)]));
        assert_eq!(g.contours[0].points.len(), 4);

        // Splitting a cubic keeps the curve: the midpoint lies on the old path.
        let mut e = Glyph::default();
        add_ellipse(&mut e, (0.0, 0.0), (200.0, 100.0), false);
        let before = e.contours[0].path();
        let (ci, seg, t) = nearest_segment(&e, 171.0, 86.0, 10.0).unwrap();
        let i = insert_point(&mut e, ci, seg, t).unwrap();
        assert_eq!(e.contours[0].points[i].typ, PointType::Curve);
        assert_eq!(e.contours[0].path().iter().filter(|p| matches!(p, PathEl::CubicTo(..))).count(), 5);
        assert_eq!(before.len() + 1, e.contours[0].path().len());
        // Deleting it merges back into four cubic segments.
        delete_points(&mut e, &Selection::from([(0, i)]));
        assert_eq!(e.contours[0].path().iter().filter(|p| matches!(p, PathEl::CubicTo(..))).count(), 4);

        // Quadratic ellipse: all control points, split makes implied points real.
        let mut q = Glyph::default();
        add_ellipse(&mut q, (0.0, 0.0), (200.0, 200.0), true);
        let (ci, seg, t) = nearest_segment(&q, 100.0, 200.0, 10.0).unwrap();
        let i = insert_point(&mut q, ci, seg, t).unwrap();
        assert_eq!(q.contours[0].points[i].typ, PointType::QCurve);
        assert!(q.contours[0].points.iter().all(|p| (p.x - 100.0).hypot(p.y - 100.0) < 120.0));
    }

    #[test]
    fn moving_points_drags_handles_and_keeps_smooth_joins() {
        let mut e = Glyph::default();
        add_ellipse(&mut e, (0.0, 0.0), (200.0, 100.0), false);
        let before = e.contours[0].points.clone();
        // Moving on-curve point 0 moves its handles 1 and 11.
        move_points(&mut e, &Selection::from([(0, 0)]), 10.0, 0.0);
        [0, 1, 11].iter().for_each(|&i| assert_eq!(e.contours[0].points[i].x, before[i].x + 10.0));
        assert_eq!(e.contours[0].points[2], before[2]);
        // Moving handle 2 of smooth point 3 turns handle 4 to stay opposite.
        move_points(&mut e, &Selection::from([(0, 2)]), 0.0, 20.0);
        let (a, h, o) = (e.contours[0].points[3], e.contours[0].points[2], e.contours[0].points[4]);
        let cross = (h.x - a.x) * (o.y - a.y) - (h.y - a.y) * (o.x - a.x);
        assert!(cross.abs() < 60.0, "handles stay collinear, cross {cross}");

        let mut s = square();
        toggle_smooth(&mut s, &Selection::from([(0, 0)]));
        assert!(s.contours[0].points[0].smooth);
    }

    #[test]
    fn pen_draws_and_closes_a_contour() {
        let mut g = Glyph::default();
        let (ci, _) = pen_add(&mut g, None, (0.0, 0.0), None, false);
        pen_add(&mut g, Some(ci), (100.0, 0.0), None, false);
        pen_add(&mut g, Some(ci), (100.0, 100.0), Some((0.0, 40.0)), false);
        pen_add(&mut g, Some(ci), (0.0, 0.0), None, false);
        pen_close(&mut g, ci);
        let c = &g.contours[ci];
        assert!(c.is_closed());
        assert_eq!(c.path().last(), Some(&PathEl::Close));
        assert_eq!(c.path().iter().filter(|p| matches!(p, PathEl::CubicTo(..))).count(), 1);
    }
}
