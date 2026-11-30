//! Outline geometry shared by every source format.
//!
//! Points use the UFO point types so cubic (CFF, UFO) and quadratic (glyf)
//! outlines live in one model. Drawing code asks a contour for path elements
//! instead of walking points itself.

/// UFO point types. `OffCurve` points are control points; the on-curve point
/// after them says whether they form a cubic (`Curve`) or quadratic (`QCurve`)
/// segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointType {
    Move,
    Line,
    Curve,
    QCurve,
    OffCurve,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub typ: PointType,
    pub smooth: bool,
}

impl Point {
    pub fn new(x: f64, y: f64, typ: PointType) -> Self {
        Point { x, y, typ, smooth: false }
    }

    pub fn on_curve(&self) -> bool {
        self.typ != PointType::OffCurve
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contour {
    pub points: Vec<Point>,
}

/// One step of an outline, in font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathEl {
    MoveTo(f64, f64),
    LineTo(f64, f64),
    QuadTo(f64, f64, f64, f64),
    CubicTo(f64, f64, f64, f64, f64, f64),
    Close,
}

impl PathEl {
    /// Applies an affine transform `[xx, xy, yx, yy, dx, dy]` (UFO order).
    pub fn transform(self, t: &[f64; 6]) -> PathEl {
        let p = |x: f64, y: f64| (t[0] * x + t[2] * y + t[4], t[1] * x + t[3] * y + t[5]);
        match self {
            PathEl::MoveTo(x, y) => {
                let (x, y) = p(x, y);
                PathEl::MoveTo(x, y)
            }
            PathEl::LineTo(x, y) => {
                let (x, y) = p(x, y);
                PathEl::LineTo(x, y)
            }
            PathEl::QuadTo(a, b, x, y) => {
                let ((a, b), (x, y)) = (p(a, b), p(x, y));
                PathEl::QuadTo(a, b, x, y)
            }
            PathEl::CubicTo(a, b, c, d, x, y) => {
                let ((a, b), (c, d), (x, y)) = (p(a, b), p(c, d), p(x, y));
                PathEl::CubicTo(a, b, c, d, x, y)
            }
            PathEl::Close => PathEl::Close,
        }
    }
}

impl Contour {
    pub fn is_closed(&self) -> bool {
        self.points.first().is_none_or(|p| p.typ != PointType::Move)
    }

    /// [`path`](Self::path) starting where FontForge's spline set does: a
    /// closed contour at its first on-curve point.
    pub fn path_ff(&self) -> Vec<PathEl> {
        match self.points.iter().position(Point::on_curve) {
            Some(i) if self.is_closed() && i + 1 < self.points.len() => {
                let mut pts = self.points.clone();
                // Rotate so the first on-curve point is the last one: path()
                // starts a closed contour at its last on-curve point.
                pts.rotate_left(i + 1);
                Contour { points: pts }.path()
            }
            _ => self.path(),
        }
    }

    /// Converts UFO points to path elements. A closed contour is cyclic: it
    /// is rotated so it starts on an on-curve point and trailing control
    /// points wrap to the front. A closed contour made only of control points
    /// is a TrueType quadratic loop that starts on an implied midpoint.
    pub fn path(&self) -> Vec<PathEl> {
        let pts = &self.points;
        let n = pts.len();
        if n == 0 {
            return Vec::new();
        }
        let closed = self.is_closed();
        let Some(last_on) = pts.iter().rposition(Point::on_curve) else {
            return quad_loop(pts);
        };
        // Closed: start at the last on-curve point so every control point
        // precedes the on-curve point that ends its segment.
        let (start, order): (Point, Vec<Point>) = if closed {
            (pts[last_on], (1..=n).map(|k| pts[(last_on + k) % n]).collect())
        } else {
            (pts[0], pts[1..].to_vec())
        };
        let mut out = vec![PathEl::MoveTo(start.x, start.y)];
        let mut offs: Vec<Point> = Vec::new();
        order.into_iter().for_each(|p| {
            if !p.on_curve() {
                offs.push(p);
                return;
            }
            match (p.typ, offs.len()) {
                (_, 0) => out.push(PathEl::LineTo(p.x, p.y)),
                (PointType::QCurve, _) => {
                    // Quadratic spline: implied on-curve points between consecutive controls.
                    offs.windows(2).for_each(|w| {
                        let (mx, my) = ((w[0].x + w[1].x) / 2.0, (w[0].y + w[1].y) / 2.0);
                        out.push(PathEl::QuadTo(w[0].x, w[0].y, mx, my));
                    });
                    let c = offs[offs.len() - 1];
                    out.push(PathEl::QuadTo(c.x, c.y, p.x, p.y));
                }
                (_, 1) => out.push(PathEl::QuadTo(offs[0].x, offs[0].y, p.x, p.y)),
                (_, k) => {
                    let (a, b) = (offs[0], offs[k - 1]);
                    out.push(PathEl::CubicTo(a.x, a.y, b.x, b.y, p.x, p.y));
                }
            }
            offs.clear();
        });
        if closed {
            out.push(PathEl::Close);
        }
        out
    }

    /// Smooth points keep their handles collinear when edited.
    pub fn is_smooth(&self, index: usize) -> bool {
        self.points[index].on_curve() && self.points[index].smooth
    }
}

/// A closed loop of quadratic control points with no on-curve point.
fn quad_loop(pts: &[Point]) -> Vec<PathEl> {
    let n = pts.len();
    let mid = |a: Point, b: Point| ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
    let start = mid(pts[n - 1], pts[0]);
    let mut out = vec![PathEl::MoveTo(start.0, start.1)];
    (0..n).for_each(|i| {
        let (c, next) = (pts[i], pts[(i + 1) % n]);
        let (x, y) = if i == n - 1 { start } else { mid(c, next) };
        out.push(PathEl::QuadTo(c.x, c.y, x, y));
    });
    out.push(PathEl::Close);
    out
}

/// Marks on-curve points whose neighbouring control points sit on one line
/// through them. Binary fonts carry no smooth flag, so it is inferred.
pub fn infer_smooth(contour: &mut Contour) {
    let n = contour.points.len();
    let flags: Vec<bool> = (0..n)
        .map(|i| {
            let (prev, p, next) = (contour.points[(i + n - 1) % n], contour.points[i], contour.points[(i + 1) % n]);
            if !p.on_curve() || prev.on_curve() && next.on_curve() || n < 3 {
                return false;
            }
            let (ax, ay, bx, by) = (p.x - prev.x, p.y - prev.y, next.x - p.x, next.y - p.y);
            let (la, lb) = (ax.hypot(ay), bx.hypot(by));
            la > 0.0 && lb > 0.0 && (ax * by - ay * bx).abs() / (la * lb) < 0.02 && ax * bx + ay * by > 0.0
        })
        .collect();
    contour.points.iter_mut().zip(flags).for_each(|(p, s)| p.smooth = s);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f64, y: f64, typ: PointType) -> Point {
        Point::new(x, y, typ)
    }

    #[test]
    fn path_handles_quadratic_cubic_and_open_contours() {
        use PointType::*;
        let square = Contour { points: vec![pt(0., 0., Line), pt(10., 0., Line), pt(10., 10., Line)] };
        assert_eq!(
            square.path(),
            vec![PathEl::MoveTo(10., 10.), PathEl::LineTo(0., 0.), PathEl::LineTo(10., 0.), PathEl::LineTo(10., 10.), PathEl::Close]
        );

        // All control points: a TrueType loop starts at an implied midpoint.
        let round = Contour { points: vec![pt(0., 10., OffCurve), pt(10., 10., OffCurve), pt(10., 0., OffCurve), pt(0., 0., OffCurve)] };
        let path = round.path();
        assert_eq!(path[0], PathEl::MoveTo(0., 5.));
        assert_eq!(path[1], PathEl::QuadTo(0., 10., 5., 10.));
        assert_eq!(path.iter().filter(|e| matches!(e, PathEl::QuadTo(..))).count(), 4);

        // Two controls before a qcurve imply an on-curve point between them.
        let q = Contour { points: vec![pt(0., 0., QCurve), pt(0., 10., OffCurve), pt(10., 10., OffCurve), pt(10., 0., QCurve)] };
        assert_eq!(q.path()[2..4], [PathEl::QuadTo(0., 10., 5., 10.), PathEl::QuadTo(10., 10., 10., 0.)]);

        // Cubic, with control points wrapping past the end of the list.
        let c = Contour { points: vec![pt(0., 0., Curve), pt(10., 0., Line), pt(10., 5., OffCurve), pt(0., 5., OffCurve)] };
        assert_eq!(c.path(), vec![PathEl::MoveTo(10., 0.), PathEl::CubicTo(10., 5., 0., 5., 0., 0.), PathEl::LineTo(10., 0.), PathEl::Close]);

        let open = Contour { points: vec![pt(0., 0., Move), pt(5., 5., Line)] };
        assert_eq!(open.path(), vec![PathEl::MoveTo(0., 0.), PathEl::LineTo(5., 5.)]);
    }
}
