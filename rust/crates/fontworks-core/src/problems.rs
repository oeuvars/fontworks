//! Validation checks behind the Problems screen, after FontForge's
//! "Find Problems": open and reversed contours, missing extrema, stacked
//! points, encoding clashes, names, and metrics. Masters and features add
//! their own problems from `family` and `layout`.

use std::collections::HashMap;

use crate::font::{Font, Glyph};
use crate::outline::{Contour, PointType};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => "Error",
            Severity::Warning => "Warning",
            Severity::Note => "Note",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Check {
    Outlines,
    Metrics,
    Masters,
    Features,
    Encoding,
    /// Differences from another font being compared.
    Comparison,
}

impl Check {
    pub const ALL: [Check; 6] = [Check::Outlines, Check::Metrics, Check::Masters, Check::Features, Check::Encoding, Check::Comparison];

    pub fn label(self) -> &'static str {
        match self {
            Check::Outlines => "Outlines",
            Check::Metrics => "Metrics",
            Check::Masters => "Masters",
            Check::Features => "Features",
            Check::Encoding => "Encoding",
            Check::Comparison => "Comparison",
        }
    }
}

/// A repair the app can apply as one undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    CloseContour(usize),
    ReverseContours,
    RemovePoint(usize, usize),
}

impl Fix {
    pub fn label(self) -> &'static str {
        match self {
            Fix::CloseContour(_) => "Close contour",
            Fix::ReverseContours => "Reverse direction",
            Fix::RemovePoint(..) => "Remove duplicate point",
        }
    }

    pub fn apply(self, g: &mut Glyph) {
        match self {
            Fix::CloseContour(c) => {
                if let Some(p) = g.contours.get_mut(c).and_then(|k| k.points.first_mut()) {
                    p.typ = PointType::Line;
                }
            }
            Fix::ReverseContours => g.contours.iter_mut().for_each(reverse),
            Fix::RemovePoint(c, p) => {
                if let Some(k) = g.contours.get_mut(c)
                    && p < k.points.len()
                {
                    k.points.remove(p);
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub severity: Severity,
    pub check: Check,
    /// Glyph name, or `None` for font-wide problems.
    pub glyph: Option<String>,
    pub message: String,
    /// Longer explanation for the inspector.
    pub detail: String,
    pub fix: Option<Fix>,
    /// Where to draw the ring, in font units.
    pub at: Option<(f32, f32)>,
}

/// SplineSetReverse: reverses a closed contour and keeps its first point
/// first.
pub fn reverse_keeping_start(c: &mut Contour) {
    let Some(first) = c.points.first().map(|p| (p.x, p.y)) else { return };
    let closed = c.is_closed();
    reverse(c);
    if closed {
        if let Some(k) = c.points.iter().position(|p| p.on_curve() && (p.x, p.y) == first) {
            c.points.rotate_left(k);
        }
    }
}

/// Reverses a contour's direction, moving each segment type to the point
/// that now ends that segment.
pub fn reverse(c: &mut Contour) {
    let n = c.points.len();
    if n < 2 {
        return;
    }
    if !c.is_closed() {
        c.points.reverse();
        c.points.iter_mut().for_each(|p| {
            if p.typ == PointType::Move {
                p.typ = PointType::Line;
            }
        });
        c.points[0].typ = PointType::Move;
        return;
    }
    let ons: Vec<usize> = (0..n).filter(|&i| c.points[i].on_curve()).collect();
    if ons.is_empty() {
        c.points.reverse();
        return;
    }
    let types: Vec<PointType> = ons.iter().map(|&i| c.points[i].typ).collect();
    ons.iter().enumerate().for_each(|(k, &i)| c.points[i].typ = types[(k + 1) % ons.len()]);
    c.points.reverse();
}

/// Twice the signed area (shoelace over all points); positive is
/// counter-clockwise with y up.
fn signed_area(c: &Contour) -> f32 {
    let n = c.points.len();
    (0..n).map(|i| {
        let (a, b) = (c.points[i], c.points[(i + 1) % n]);
        a.x * b.y - b.x * a.y
    })
    .sum()
}

/// Cubic or quadratic extremum strictly inside a segment that sticks out
/// past both ends by more than a unit, for one coordinate.
fn inner_extremum(pts: &[f32]) -> Option<f32> {
    let bez = |t: f32| match pts.len() {
        3 => (1.0 - t).powi(2) * pts[0] + 2.0 * (1.0 - t) * t * pts[1] + t * t * pts[2],
        _ => (1.0 - t).powi(3) * pts[0] + 3.0 * (1.0 - t).powi(2) * t * pts[1] + 3.0 * (1.0 - t) * t * t * pts[2] + t.powi(3) * pts[3],
    };
    let (lo, hi) = (pts[0].min(pts[pts.len() - 1]), pts[0].max(pts[pts.len() - 1]));
    (1..20).map(|k| k as f32 / 20.0).map(bez).find(|v| *v < lo - 1.0 || *v > hi + 1.0)
}

fn outline_problems(quadratic: bool, g: &Glyph, out: &mut Vec<Problem>) {
    let name = Some(g.name.clone());
    g.contours.iter().enumerate().for_each(|(ci, c)| {
        if !c.is_closed() && c.points.len() > 1 {
            let (a, b) = (c.points[0], c.points[c.points.len() - 1]);
            out.push(Problem {
                severity: Severity::Error,
                check: Check::Outlines,
                glyph: name.clone(),
                message: "open contour".into(),
                detail: format!("Contour {} ends {} units from where it starts. Open contours fill unpredictably and fail export.", ci + 1, (a.x - b.x).hypot(a.y - b.y).round()),
                fix: Some(Fix::CloseContour(ci)),
                at: Some((a.x, a.y)),
            });
        }
        let n = c.points.len();
        if let Some(i) = (0..n).find(|&i| {
            let (a, b) = (c.points[i], c.points[(i + 1) % n]);
            n > 2 && a.on_curve() && b.on_curve() && (a.x - b.x).hypot(a.y - b.y) < 1.0 && (c.is_closed() || i + 1 < n)
        }) {
            let p = c.points[i];
            out.push(Problem {
                severity: Severity::Warning,
                check: Check::Outlines,
                glyph: name.clone(),
                message: "points on top of each other".into(),
                detail: format!("Two on-curve points in contour {} sit less than a unit apart; the zero-length segment between them breaks hinting and rasterizers.", ci + 1),
                fix: Some(Fix::RemovePoint(ci, (i + 1) % n)),
                at: Some((p.x, p.y)),
            });
        }
        // Missing extrema: walk on-curve to on-curve segments.
        let ons: Vec<usize> = (0..n).filter(|&i| c.points[i].on_curve()).collect();
        if c.is_closed() && ons.len() >= 2 {
            let missing = (0..ons.len()).find_map(|k| {
                let (s, e) = (ons[k], ons[(k + 1) % ons.len()]);
                let idx: Vec<usize> = std::iter::successors(Some(s), |&i| Some((i + 1) % n)).take_while(|&i| i != e).chain([e]).collect();
                if !(3..=4).contains(&idx.len()) {
                    return None;
                }
                let xs: Vec<f32> = idx.iter().map(|&i| c.points[i].x).collect();
                let ys: Vec<f32> = idx.iter().map(|&i| c.points[i].y).collect();
                inner_extremum(&xs).or_else(|| inner_extremum(&ys)).map(|_| c.points[s])
            });
            if let Some(p) = missing {
                out.push(Problem {
                    severity: Severity::Note,
                    check: Check::Outlines,
                    glyph: name.clone(),
                    message: "missing extremum".into(),
                    detail: "A curve bulges past both of its ends without a point at its furthest reach. Points at extrema keep hinting and interpolation predictable.".into(),
                    fix: None,
                    at: Some((p.x, p.y)),
                });
            }
        }
    });
    // Direction: the largest contour should run clockwise in TrueType
    // (quadratic) outlines and counter-clockwise in PostScript ones.
    if let Some(outer) = g.contours.iter().filter(|c| c.is_closed()).max_by(|a, b| signed_area(a).abs().total_cmp(&signed_area(b).abs())) {
        let ccw = signed_area(outer) > 0.0;
        if ccw == quadratic && signed_area(outer).abs() > 1.0 {
            let p = outer.points[0];
            out.push(Problem {
                severity: Severity::Warning,
                check: Check::Outlines,
                glyph: name.clone(),
                message: "wrong direction".into(),
                detail: format!(
                    "The outer contour runs {}; {} outlines run {}. Reversed contours can fill as holes after overlap removal.",
                    if ccw { "counter-clockwise" } else { "clockwise" },
                    if quadratic { "TrueType" } else { "PostScript" },
                    if quadratic { "clockwise" } else { "counter-clockwise" }
                ),
                fix: Some(Fix::ReverseContours),
                at: Some((p.x, p.y)),
            });
        }
    }
}

/// Runs every font-level check.
pub fn check(font: &Font) -> Vec<Problem> {
    let mut out = Vec::new();
    // Direction follows the font's curve type: a glyph of straight lines in
    // a TrueType-derived font is still TrueType.
    let quadratic = font.format == crate::Format::TrueType || font.glyphs.iter().any(crate::edit::is_quadratic);
    font.glyphs.iter().for_each(|g| outline_problems(quadratic, g, &mut out));
    let mut seen: HashMap<char, &str> = HashMap::new();
    font.glyphs.iter().for_each(|g| {
        g.unicodes.iter().for_each(|c| {
            if let Some(first) = seen.insert(*c, &g.name) {
                out.push(Problem {
                    severity: Severity::Error,
                    check: Check::Encoding,
                    glyph: Some(g.name.clone()),
                    message: format!("U+{:04X} also maps to {first}", *c as u32),
                    detail: "Two glyphs claim the same Unicode value; the character map can hold only one, so the other becomes unreachable.".into(),
                    fix: None,
                    at: None,
                });
            }
        });
        let valid = !g.name.is_empty()
            && g.name.len() <= 63
            && g.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
            && !g.name.starts_with(|c: char| c.is_ascii_digit());
        if !valid && g.name != ".notdef" {
            out.push(Problem {
                severity: Severity::Note,
                check: Check::Encoding,
                glyph: Some(g.name.clone()),
                message: "name breaks production rules".into(),
                detail: "Production glyph names use A–Z, a–z, 0–9, period and underscore, do not start with a digit, and stay within 63 characters.".into(),
                fix: None,
                at: None,
            });
        }
    });
    font.info.problems().into_iter().for_each(|(_, m)| {
        out.push(Problem { severity: Severity::Warning, check: Check::Metrics, glyph: None, message: m.clone(), detail: m, fix: None, at: None });
    });
    out.sort_by(|a, b| a.severity.cmp(&b.severity).then(a.glyph.cmp(&b.glyph)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outline::Point;

    #[test]
    fn finds_and_fixes_open_reversed_and_stacked_contours() {
        let mut font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        assert!(check(&font).iter().all(|p| p.check != Check::Encoding || p.severity != Severity::Error), "Georgia encodes cleanly");
        let o = font.index_of("o").unwrap();
        let before = check(&font).len();
        // Break o three ways: open its outer contour, stack a point, reverse it.
        let g = &mut font.glyphs[o];
        reverse(&mut g.contours[0]);
        reverse(&mut g.contours[1]);
        let found: Vec<Problem> = check(&font).into_iter().filter(|p| p.glyph.as_deref() == Some("o")).collect();
        assert!(found.iter().any(|p| p.message == "wrong direction"), "{found:?}");
        let mut g = font.glyphs[o].clone();
        Fix::ReverseContours.apply(&mut g);
        font.glyphs[o] = g;
        assert_eq!(check(&font).len(), before, "reversing twice restores the outline");

        let g = &mut font.glyphs[o];
        let p0 = g.contours[0].points[0];
        g.contours[0].points.insert(1, Point { x: p0.x + 0.2, ..p0 });
        g.contours[0].points[0].typ = PointType::Move;
        let found: Vec<Problem> = check(&font).into_iter().filter(|p| p.glyph.as_deref() == Some("o")).collect();
        assert!(found.iter().any(|p| p.fix == Some(Fix::CloseContour(0))));
        assert!(found.iter().any(|p| matches!(p.fix, Some(Fix::RemovePoint(0, 1)))));
        let mut g = font.glyphs[o].clone();
        Fix::CloseContour(0).apply(&mut g);
        Fix::RemovePoint(0, 1).apply(&mut g);
        font.glyphs[o] = g;
        assert_eq!(check(&font).len(), before);
    }
}
