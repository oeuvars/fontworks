//! Contour operations from FontForge's Python and scripting interfaces
//! that the Element menu does not have: add inflections, balance,
//! harmonize, cluster, bounds along a line, self-intersection, similar
//! contours, merging a point away, non-linear transforms and exclude.

use kurbo::{CubicBez, Line, ParamCurve, ParamCurveArclen, ParamCurveNearest, PathSeg, Point as KPoint, QuadBez};

use crate::font::Glyph;
use crate::outline::{Contour, PathEl, Point, PointType};

/// A contour's segments as kurbo curves, and whether it is closed.
pub fn segments(c: &Contour) -> (Vec<PathSeg>, bool) {
    let mut out = Vec::new();
    let mut last = KPoint::ZERO;
    let mut first = KPoint::ZERO;
    let k = |x: f32, y: f32| KPoint::new(x as f64, y as f64);
    c.path().into_iter().for_each(|el| match el {
        PathEl::MoveTo(x, y) => {
            last = k(x, y);
            first = last;
        }
        PathEl::LineTo(x, y) => {
            out.push(PathSeg::Line(Line::new(last, k(x, y))));
            last = k(x, y);
        }
        PathEl::QuadTo(a, b, x, y) => {
            out.push(PathSeg::Quad(QuadBez::new(last, k(a, b), k(x, y))));
            last = k(x, y);
        }
        PathEl::CubicTo(a, b, c, d, x, y) => {
            out.push(PathSeg::Cubic(CubicBez::new(last, k(a, b), k(c, d), k(x, y))));
            last = k(x, y);
        }
        PathEl::Close => {
            if (last - first).hypot() > 1e-6 {
                out.push(PathSeg::Line(Line::new(last, first)));
            }
        }
    });
    (out, c.is_closed())
}

/// Rebuilds a contour from segments.
pub fn from_segments(segs: &[PathSeg], closed: bool) -> Contour {
    let pt = |p: KPoint, typ| Point { x: p.x as f32, y: p.y as f32, typ, smooth: false };
    let Some(first) = segs.first() else { return Contour::default() };
    let mut pts = vec![pt(first.eval(0.0), PointType::Move)];
    segs.iter().for_each(|s| match s {
        PathSeg::Line(l) => pts.push(pt(l.p1, PointType::Line)),
        PathSeg::Quad(q) => {
            pts.push(pt(q.p1, PointType::OffCurve));
            pts.push(pt(q.p2, PointType::QCurve));
        }
        PathSeg::Cubic(c) => {
            pts.push(pt(c.p1, PointType::OffCurve));
            pts.push(pt(c.p2, PointType::OffCurve));
            pts.push(pt(c.p3, PointType::Curve));
        }
    });
    if closed {
        // The last point ends where the first starts: it takes its place.
        let last = pts.pop().unwrap();
        let close_line = segs.last().is_some_and(|s| matches!(s, PathSeg::Line(_))) && (last.x - pts[0].x).abs() < 1e-3 && (last.y - pts[0].y).abs() < 1e-3;
        pts[0].typ = if close_line { PointType::Line } else { last.typ };
        if !close_line && (last.x - pts[0].x).abs() > 1e-3 {
            pts.push(Point { typ: last.typ, ..last });
            pts[0].typ = PointType::Line;
        }
    }
    let mut c = Contour { points: pts };
    crate::outline::infer_smooth(&mut c);
    c
}

/// Splits cubic segments at their inflection points.
pub fn add_inflections(c: &mut Contour) -> usize {
    let (segs, closed) = segments(c);
    let mut added = 0;
    let out: Vec<PathSeg> = segs
        .into_iter()
        .flat_map(|s| match s {
            PathSeg::Cubic(cb) => {
                let mut ts: Vec<f64> = cb.inflections().into_iter().filter(|t| *t > 1e-3 && *t < 1.0 - 1e-3).collect();
                ts.sort_by(f64::total_cmp);
                added += ts.len();
                let mut parts = Vec::new();
                let mut start = 0.0;
                ts.into_iter().chain([1.0]).for_each(|t| {
                    parts.push(PathSeg::Cubic(cb.subsegment(start..t)));
                    start = t;
                });
                parts
            }
            other => vec![other],
        })
        .collect();
    if added > 0 {
        *c = from_segments(&out, closed);
    }
    added
}

/// Where the lines through `a, b` and `c, d` cross.
fn crossing(a: KPoint, b: KPoint, c: KPoint, d: KPoint) -> Option<KPoint> {
    let (r, s) = (b - a, d - c);
    let den = r.cross(s);
    (den.abs() > 1e-9).then(|| a + r * ((c - a).cross(s) / den))
}

/// Gives both handles of each cubic segment the same share of the way to
/// where their tangents cross (FontForge's Balance).
pub fn balance(c: &mut Contour) {
    let (segs, closed) = segments(c);
    let out: Vec<PathSeg> = segs
        .into_iter()
        .map(|s| match s {
            PathSeg::Cubic(cb) => match crossing(cb.p0, cb.p1, cb.p3, cb.p2) {
                Some(x) if (x - cb.p0).hypot() > 1e-6 && (x - cb.p3).hypot() > 1e-6 => {
                    let f0 = (cb.p1 - cb.p0).hypot() / (x - cb.p0).hypot();
                    let f1 = (cb.p2 - cb.p3).hypot() / (x - cb.p3).hypot();
                    let f = (f0 + f1) / 2.0;
                    if !(0.0..=2.0).contains(&f) {
                        return s;
                    }
                    PathSeg::Cubic(CubicBez::new(cb.p0, cb.p0.lerp(x, f), cb.p3.lerp(x, f), cb.p3))
                }
                _ => s,
            },
            other => other,
        })
        .collect();
    *c = from_segments(&out, closed);
}

/// Moves each smooth on-curve point between its handles so curvature is
/// continuous through it (FontForge's Harmonize): the point divides the
/// handle line in the ratio of the square roots of the outer handles'
/// distances from that line.
pub fn harmonize(c: &mut Contour) {
    let (mut segs, closed) = segments(c);
    let n = segs.len();
    let joins = if closed { n } else { n.saturating_sub(1) };
    (0..joins).for_each(|i| {
        let j = (i + 1) % n;
        let (PathSeg::Cubic(a), PathSeg::Cubic(b)) = (segs[i], segs[j]) else { return };
        let line = b.p1 - a.p2;
        let len = line.hypot();
        // Only smooth joins: the point lies on its handle line.
        if len < 1e-6 || (a.p3 - a.p2).cross(line).abs() / len > 0.5 {
            return;
        }
        let ha = ((a.p1 - a.p2).cross(line) / len).abs();
        let hb = ((b.p2 - a.p2).cross(line) / len).abs();
        if ha + hb < 1e-9 {
            return;
        }
        let t = ha.sqrt() / (ha.sqrt() + hb.sqrt());
        let p = a.p2.lerp(b.p1, t);
        segs[i] = PathSeg::Cubic(CubicBez::new(a.p0, a.p1, a.p2, p));
        segs[j] = PathSeg::Cubic(CubicBez::new(p, b.p1, b.p2, b.p3));
    });
    *c = from_segments(&segs, closed);
}

/// Moves coordinates within `within` of each other to their mean, in
/// clusters no wider than `max` (FontForge's Cluster / RoundToCluster).
pub fn cluster(contours: &mut [Contour], within: f64, max: f64) {
    [true, false].into_iter().for_each(|x_axis| {
        let get = |p: &Point| if x_axis { p.x as f64 } else { p.y as f64 };
        let mut values: Vec<f64> = contours.iter().flat_map(|c| c.points.iter().map(get)).collect();
        values.sort_by(f64::total_cmp);
        let mut groups: Vec<(f64, f64, f64)> = Vec::new(); // lo, hi, mean
        let mut start = 0;
        while start < values.len() {
            let mut end = start + 1;
            while end < values.len() && values[end] - values[end - 1] <= within && values[end] - values[start] <= max {
                end += 1;
            }
            let run = &values[start..end];
            groups.push((run[0], run[run.len() - 1], run.iter().sum::<f64>() / run.len() as f64));
            start = end;
        }
        contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| {
            let v = get(p);
            if let Some(g) = groups.iter().find(|g| g.0 <= v && v <= g.1 && g.1 > g.0) {
                if x_axis {
                    p.x = g.2 as f32;
                } else {
                    p.y = g.2 as f32;
                }
            }
        });
    });
}

/// The least and greatest x (`horizontal`) where the outline crosses the
/// line y = `at`, or y where it crosses x = `at`. With `to`, the extremes
/// over the band between the two lines.
pub fn bounds_at(contours: &[Contour], horizontal: bool, at: f64, to: Option<f64>) -> Option<(f64, f64)> {
    let mut lo = f64::MAX;
    let mut hi = f64::MIN;
    let mut take = |v: f64| {
        lo = lo.min(v);
        hi = hi.max(v);
    };
    let (a, b) = (at.min(to.unwrap_or(at)), at.max(to.unwrap_or(at)));
    contours.iter().for_each(|c| {
        let (segs, _) = segments(c);
        segs.iter().for_each(|s| {
            let far = 1e7;
            [a, b].iter().for_each(|&v| {
                let line = if horizontal { Line::new((-far, v), (far, v)) } else { Line::new((v, -far), (v, far)) };
                s.intersect_line(line).iter().for_each(|i| {
                    let p = line.eval(i.line_t);
                    take(if horizontal { p.x } else { p.y });
                });
            });
            if to.is_some() {
                // Within the band, the segment's own points count too.
                let inside = |p: KPoint| (if horizontal { p.y } else { p.x }) >= a && (if horizontal { p.y } else { p.x }) <= b;
                (0..=32).map(|k| s.eval(k as f64 / 32.0)).filter(|p| inside(*p)).for_each(|p| take(if horizontal { p.x } else { p.y }));
            }
        });
    });
    (lo <= hi).then_some((lo, hi))
}

/// Whether any two segments of the outline cross (touching ends of
/// neighbours do not count).
pub fn self_intersects(contours: &[Contour]) -> bool {
    let mut g = Glyph { contours: contours.to_vec(), ..Default::default() };
    let before: usize = g.contours.iter().map(|c| c.points.len()).sum();
    crate::edit::find_intersections(&mut g) > 0 || g.contours.iter().map(|c| c.points.len()).sum::<usize>() != before
}

/// Whether every point of each outline lies within `error` of the other.
pub fn similar(a: &[Contour], b: &[Contour], error: f64) -> bool {
    let near = |from: &[Contour], to: &[Contour]| {
        let segs: Vec<PathSeg> = to.iter().flat_map(|c| segments(c).0).collect();
        from.iter().flat_map(|c| segments(c).0).all(|s| (0..=8).map(|k| s.eval(k as f64 / 8.0)).all(|p| segs.iter().any(|t| t.nearest(p, 1e-3).distance_sq <= error * error)))
    };
    a.len() == b.len() && near(a, b) && near(b, a)
}

/// Removes on-curve point `index` and fits one curve over the two
/// segments it joined, keeping the outer handles' directions.
pub fn merge_point(c: &mut Contour, index: usize) {
    let (segs, closed) = segments(c);
    let ons: Vec<usize> = c.points.iter().enumerate().filter(|(_, p)| p.on_curve()).map(|(i, _)| i).collect();
    let Some(k) = ons.iter().position(|&i| i == index) else { return };
    // Segment `j` ends at on-curve number `j + 1` (path order starts at the
    // last on-curve point for closed contours).
    let start = if closed { ons.len() - 1 } else { 0 };
    let order: Vec<usize> = (0..ons.len()).map(|j| (start + j) % ons.len()).collect();
    let Some(pos) = order.iter().position(|&o| o == k) else { return };
    if pos == 0 || segs.len() < 2 {
        return;
    }
    let (i, j) = (pos - 1, pos % segs.len());
    let (a, b) = (segs[i], segs[j]);
    let (a_c, b_c) = (a.to_cubic(), b.to_cubic());
    let total = a.arclen(0.1) + b.arclen(0.1);
    let (la, lb) = ((a_c.p1 - a_c.p0).hypot(), (b_c.p2 - b_c.p3).hypot());
    let scale = |v: kurbo::Vec2, len: f64| if v.hypot() < 1e-9 { v } else { v.normalize() * len };
    let merged = CubicBez::new(a_c.p0, a_c.p0 + scale(a_c.p1 - a_c.p0, (la + total / 3.0) / 2.0), b_c.p3 + scale(b_c.p2 - b_c.p3, (lb + total / 3.0) / 2.0), b_c.p3);
    let mut out = segs.clone();
    out[i] = PathSeg::Cubic(merged);
    out.remove(j);
    *c = from_segments(&out, closed);
}

/// Cubic coefficients of the segment that starts at on-curve point
/// `index`: `x(t) = a t³ + b t² + c t + d`, the same for y.
pub fn spline_after(c: &Contour, index: usize) -> Option<([f64; 4], [f64; 4])> {
    let (segs, closed) = segments(c);
    let ons: Vec<usize> = c.points.iter().enumerate().filter(|(_, p)| p.on_curve()).map(|(i, _)| i).collect();
    let k = ons.iter().position(|&i| i == index)?;
    let start = if closed { ons.len() - 1 } else { 0 };
    let pos = (0..ons.len()).position(|j| (start + j) % ons.len() == k)?;
    let s = segs.get(pos)?.to_cubic();
    let coef = |p0: f64, p1: f64, p2: f64, p3: f64| [-p0 + 3.0 * p1 - 3.0 * p2 + p3, 3.0 * p0 - 6.0 * p1 + 3.0 * p2, -3.0 * p0 + 3.0 * p1, p0];
    Some((coef(s.p0.x, s.p1.x, s.p2.x, s.p3.x), coef(s.p0.y, s.p1.y, s.p2.y, s.p3.y)))
}

/// Applies `x' = xe(x, y)`, `y' = ye(x, y)` to every point.
pub fn nonlinear(contours: &mut [Contour], xe: &str, ye: &str) -> Result<(), String> {
    for p in contours.iter_mut().flat_map(|c| c.points.iter_mut()) {
        let (x, y) = (p.x as f64, p.y as f64);
        p.x = eval(xe, x, y)? as f32;
        p.y = eval(ye, x, y)? as f32;
    }
    Ok(())
}

/// Removes the area of `other` from the outline (FontForge's Exclude).
pub fn exclude(g: &mut Glyph, other: &[Contour], quadratic: bool) -> Result<(), String> {
    let a = crate::ops::to_kurbo(&g.contours);
    let b = crate::ops::to_kurbo(other);
    let result = linesweeper::binary_op(&a, &b, linesweeper::FillRule::NonZero, linesweeper::BinaryOp::Difference).map_err(|e| e.to_string())?;
    let path = result.contours().fold(kurbo::BezPath::new(), |mut p, c| {
        p.extend(c.path.iter());
        p
    });
    g.contours = crate::ops::from_kurbo(&path, quadratic);
    Ok(())
}

/// Point-by-point interpolation of two outlines with the same structure.
pub fn interpolate(a: &[Contour], b: &[Contour], t: f32) -> Result<Vec<Contour>, String> {
    if a.len() != b.len() || a.iter().zip(b).any(|(x, y)| x.points.len() != y.points.len()) {
        return Err("the layers are not compatible".into());
    }
    Ok(a.iter()
        .zip(b)
        .map(|(x, y)| Contour { points: x.points.iter().zip(&y.points).map(|(p, q)| Point { x: p.x + (q.x - p.x) * t, y: p.y + (q.y - p.y) * t, ..*p }).collect() })
        .collect())
}

/// FontForge's non-linear transform expressions: x, y, numbers, + - * /
/// ^ (and **), unary minus, comparison and ?: , parentheses, and the
/// functions sin cos tan log exp sqrt abs rint float ceil floor atan2.
pub fn eval(e: &str, x: f64, y: f64) -> Result<f64, String> {
    struct P<'a> {
        s: &'a [u8],
        i: usize,
        x: f64,
        y: f64,
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
                self.i += 1;
            }
        }
        fn eat(&mut self, t: &str) -> bool {
            self.ws();
            if self.s[self.i..].starts_with(t.as_bytes()) {
                self.i += t.len();
                true
            } else {
                false
            }
        }
        fn cond(&mut self) -> Result<f64, String> {
            let c = self.cmp()?;
            if self.eat("?") {
                let a = self.cond()?;
                if !self.eat(":") {
                    return Err("expected :".into());
                }
                let b = self.cond()?;
                return Ok(if c != 0.0 { a } else { b });
            }
            Ok(c)
        }
        fn cmp(&mut self) -> Result<f64, String> {
            let a = self.sum()?;
            for (op, f) in [("<=", (|a, b| a <= b) as fn(f64, f64) -> bool), (">=", |a, b| a >= b), ("==", |a, b| a == b), ("!=", |a, b| a != b), ("<", |a, b| a < b), (">", |a, b| a > b)] {
                if self.eat(op) {
                    let b = self.sum()?;
                    return Ok(f(a, b) as i32 as f64);
                }
            }
            Ok(a)
        }
        fn sum(&mut self) -> Result<f64, String> {
            let mut v = self.term()?;
            loop {
                if self.eat("+") {
                    v += self.term()?;
                } else if self.eat("-") {
                    v -= self.term()?;
                } else {
                    return Ok(v);
                }
            }
        }
        fn term(&mut self) -> Result<f64, String> {
            let mut v = self.unary()?;
            loop {
                self.ws();
                if self.s[self.i..].starts_with(b"**") {
                    return Ok(v);
                }
                if self.eat("*") {
                    v *= self.unary()?;
                } else if self.eat("/") {
                    v /= self.unary()?;
                } else if self.eat("%") {
                    v %= self.unary()?;
                } else {
                    return Ok(v);
                }
            }
        }
        fn power(&mut self) -> Result<f64, String> {
            let b = self.atom()?;
            if self.eat("^") || self.eat("**") {
                return Ok(b.powf(self.unary()?));
            }
            Ok(b)
        }
        fn unary(&mut self) -> Result<f64, String> {
            if self.eat("-") {
                return Ok(-self.unary()?);
            }
            if self.eat("!") {
                return Ok((self.unary()? == 0.0) as i32 as f64);
            }
            self.power()
        }
        fn atom(&mut self) -> Result<f64, String> {
            self.ws();
            if self.eat("(") {
                let v = self.cond()?;
                if !self.eat(")") {
                    return Err("expected )".into());
                }
                return Ok(v);
            }
            let start = self.i;
            if self.s.get(self.i).is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
                while self.s.get(self.i).is_some_and(|c| c.is_ascii_digit() || *c == b'.' || *c == b'e') {
                    self.i += 1;
                }
                return std::str::from_utf8(&self.s[start..self.i]).unwrap().parse().map_err(|_| "bad number".to_string());
            }
            while self.s.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
                self.i += 1;
            }
            let word = std::str::from_utf8(&self.s[start..self.i]).unwrap().to_string();
            match word.as_str() {
                "x" => Ok(self.x),
                "y" => Ok(self.y),
                "pi" => Ok(std::f64::consts::PI),
                "e" => Ok(std::f64::consts::E),
                "" => Err(format!("unexpected input at {}", self.i)),
                f => {
                    if !self.eat("(") {
                        return Err(format!("unknown name {f}"));
                    }
                    let a = self.cond()?;
                    let b = if self.eat(",") { Some(self.cond()?) } else { None };
                    if !self.eat(")") {
                        return Err("expected )".into());
                    }
                    Ok(match f {
                        "sin" => a.sin(),
                        "cos" => a.cos(),
                        "tan" => a.tan(),
                        "log" => a.ln(),
                        "exp" => a.exp(),
                        "sqrt" => a.sqrt(),
                        "abs" => a.abs(),
                        "rint" => a.round(),
                        "float" => a,
                        "ceil" => a.ceil(),
                        "floor" => a.floor(),
                        "atan2" => a.atan2(b.unwrap_or(1.0)),
                        other => return Err(format!("unknown function {other}")),
                    })
                }
            }
        }
    }
    let mut p = P { s: e.as_bytes(), i: 0, x, y };
    let v = p.cond()?;
    p.ws();
    if p.i < p.s.len() {
        return Err(format!("unexpected input at {}", p.i));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> Contour {
        let p = |x: f32, y: f32| Point { x, y, typ: PointType::Line, smooth: false };
        Contour { points: vec![p(0.0, 0.0), p(0.0, 100.0), p(100.0, 100.0), p(100.0, 0.0)] }
    }

    #[test]
    fn contour_operations_work() {
        assert_eq!(eval("x*2 + sin(0) - -y^2", 3.0, 2.0).unwrap(), 10.0);
        assert_eq!(eval("x > 1 ? 5 : 6", 3.0, 0.0).unwrap(), 5.0);
        let sq = [square()];
        assert_eq!(bounds_at(&sq, true, 50.0, None), Some((0.0, 100.0)));
        assert!(!self_intersects(&sq) && similar(&sq, &sq, 0.5));
        // An S curve has one inflection; splitting keeps the shape.
        let pt = |x: f32, y: f32, typ| Point { x, y, typ, smooth: false };
        let mut s = Contour { points: vec![pt(0.0, 0.0, PointType::Move), pt(100.0, 0.0, PointType::OffCurve), pt(0.0, 100.0, PointType::OffCurve), pt(100.0, 100.0, PointType::Curve)] };
        let before = s.clone();
        assert_eq!(add_inflections(&mut s), 1);
        assert_eq!(s.points.iter().filter(|p| p.on_curve()).count(), 3);
        assert!(similar(&[before], &[s.clone()], 1.0));
        let (x, _) = spline_after(&s, 0).unwrap();
        assert_eq!(x[3], 0.0);
        let mut c = vec![square()];
        c[0].points[1].x = 0.4;
        cluster(&mut c, 0.5, 1.0);
        assert_eq!(c[0].points[0].x, c[0].points[1].x);
        let mut g = Glyph { contours: vec![square()], ..Default::default() };
        let mut hole = square();
        hole.points.iter_mut().for_each(|p| p.x += 50.0);
        exclude(&mut g, &[hole], false).unwrap();
        assert_eq!(bounds_at(&g.contours, true, 50.0, None).map(|b| b.1.round()), Some(50.0));
    }
}

/// The contour's signed area along its curves (positive counterclockwise).
pub fn signed_area(c: &Contour) -> f64 {
    use kurbo::ParamCurveArea;
    segments(c).0.iter().map(|s| s.signed_area()).sum()
}
