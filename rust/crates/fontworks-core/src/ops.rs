//! Whole-glyph outline operations from FontForge's Element menu: remove
//! overlap, correct direction, round, add extrema, simplify, canonical start
//! points, transforms, expand stroke, decompose and build composites.
//!
//! Each works on one glyph and is applied through `Document::edit` (or
//! `edit_many` for a selection of glyphs) so it undoes in one step.

use kurbo::{BezPath, CubicBez, ParamCurve, ParamCurveExtrema, PathEl as KEl, Point as KPoint, QuadBez, Shape};

use crate::edit::{insert_point, is_quadratic, nearest_segment};
use crate::font::{Component, Font, Glyph};
use crate::outline::{Contour, PathEl, Point, PointType};
use crate::problems::reverse;

pub(crate) fn to_kurbo(contours: &[Contour]) -> BezPath {
    let mut p = BezPath::new();
    let k = |x: f32, y: f32| KPoint::new(x as f64, y as f64);
    contours.iter().filter(|c| c.is_closed()).flat_map(|c| c.path()).for_each(|el| match el {
        PathEl::MoveTo(x, y) => p.move_to(k(x, y)),
        PathEl::LineTo(x, y) => p.line_to(k(x, y)),
        PathEl::QuadTo(a, b, x, y) => p.quad_to(k(a, b), k(x, y)),
        PathEl::CubicTo(a, b, c, d, x, y) => p.curve_to(k(a, b), k(c, d), k(x, y)),
        PathEl::Close => p.close_path(),
    });
    p
}

/// Converts kurbo subpaths to closed contours, quadratic or cubic.
pub(crate) fn from_kurbo(path: &BezPath, quadratic: bool) -> Vec<Contour> {
    let mut out: Vec<Contour> = Vec::new();
    let mut cur: Vec<Point> = Vec::new();
    let mut last = KPoint::ZERO;
    let pt = |p: KPoint, typ| Point { x: p.x as f32, y: p.y as f32, typ, smooth: false };
    let finish = |cur: &mut Vec<Point>, out: &mut Vec<Contour>| {
        if cur.len() > 1 {
            let (f, l) = (cur[0], cur[cur.len() - 1]);
            if (f.x - l.x).abs() < 0.01 && (f.y - l.y).abs() < 0.01 {
                let closing = cur.pop().unwrap();
                cur[0].typ = closing.typ;
            }
            if cur[0].typ == PointType::Move {
                cur[0].typ = PointType::Line;
            }
            out.push(Contour { points: std::mem::take(cur) });
        }
        cur.clear();
    };
    path.elements().iter().for_each(|el| match *el {
        KEl::MoveTo(p) => {
            finish(&mut cur, &mut out);
            cur.push(pt(p, PointType::Move));
            last = p;
        }
        KEl::LineTo(p) => {
            cur.push(pt(p, PointType::Line));
            last = p;
        }
        KEl::QuadTo(a, p) => {
            if quadratic {
                cur.push(pt(a, PointType::OffCurve));
                cur.push(pt(p, PointType::QCurve));
            } else {
                let c = QuadBez::new(last, a, p).raise();
                cur.push(pt(c.p1, PointType::OffCurve));
                cur.push(pt(c.p2, PointType::OffCurve));
                cur.push(pt(p, PointType::Curve));
            }
            last = p;
        }
        KEl::CurveTo(a, b, p) => {
            if quadratic {
                CubicBez::new(last, a, b, p).to_quads(0.5).for_each(|(_, _, q)| {
                    cur.push(pt(q.p1, PointType::OffCurve));
                    cur.push(pt(q.p2, PointType::QCurve));
                });
            } else {
                cur.push(pt(a, PointType::OffCurve));
                cur.push(pt(b, PointType::OffCurve));
                cur.push(pt(p, PointType::Curve));
            }
            last = p;
        }
        KEl::ClosePath => finish(&mut cur, &mut out),
    });
    finish(&mut cur, &mut out);
    out.iter_mut().for_each(crate::outline::infer_smooth);
    out
}

/// Merges overlapping contours into their union. Open contours are kept
/// as they are.
pub fn remove_overlap(g: &mut Glyph, quadratic: bool) -> Result<(), String> {
    let closed = to_kurbo(&g.contours);
    if closed.elements().is_empty() {
        return Ok(());
    }
    let result = linesweeper::binary_op(&closed, &BezPath::new(), linesweeper::FillRule::NonZero, linesweeper::BinaryOp::Union).map_err(|e| e.to_string())?;
    let mut merged: Vec<Contour> = result.contours().flat_map(|c| from_kurbo(&c.path, quadratic)).collect();
    merged.extend(g.contours.iter().filter(|c| !c.is_closed()).cloned());
    g.contours = merged;
    correct_direction(g, quadratic);
    Ok(())
}

/// Keeps only the area covered by two or more contours (FontForge's
/// Intersect). Contours are first set to one direction so overlaps count.
pub fn intersect(g: &mut Glyph, quadratic: bool) -> Result<(), String> {
    let closed: Vec<Contour> = g.contours.iter().filter(|c| c.is_closed()).map(|c| {
            let mut c = c.clone();
            if signed_area(&c) < 0.0 {
                reverse(&mut c);
            }
            c
        })
        .collect();
    if closed.len() < 2 {
        return Err("intersect needs two overlapping contours".into());
    }
    let top = linesweeper::topology::Topology::from_paths_binary(&to_kurbo(&closed), &BezPath::new(), 1e-3).map_err(|e| e.to_string())?;
    let out = top.contours(|w: &linesweeper::topology::BinaryWindingNumber| w.shape_a.abs() >= 2);
    g.contours = out.contours().flat_map(|c| from_kurbo(&c.path, quadratic)).collect();
    correct_direction(g, quadratic);
    Ok(())
}

/// Removes `amount` units of weight: the outline shrinks inward by half of
/// it on every side, and the advance narrows to keep the sidebearings.
pub fn thin(g: &mut Glyph, amount: f32, quadratic: bool) -> Result<(), String> {
    let original: Vec<Contour> = g.contours.iter().filter(|c| c.is_closed()).cloned().collect();
    let mut stroke = Glyph { contours: original.clone(), ..Default::default() };
    expand_stroke(&mut stroke, amount, quadratic)?;
    let (a, b) = (to_kurbo(&original), to_kurbo(&stroke.contours));
    let result = linesweeper::binary_op(&a, &b, linesweeper::FillRule::NonZero, linesweeper::BinaryOp::Difference).map_err(|e| e.to_string())?;
    g.contours = result.contours().flat_map(|c| from_kurbo(&c.path, quadratic)).collect();
    correct_direction(g, quadratic);
    transform(g, [1.0, 0.0, 0.0, 1.0, -amount / 2.0, 0.0]);
    g.advance -= amount;
    Ok(())
}

/// The outline drawn as a hollow line `width` units thick, inside the
/// original edge (FontForge's Outline effect).
pub fn outline_effect(g: &mut Glyph, width: f32, quadratic: bool) -> Result<(), String> {
    let original = g.clone();
    let mut inner = g.clone();
    thin(&mut inner, width * 2.0, quadratic)?;
    transform(&mut inner, [1.0, 0.0, 0.0, 1.0, width, 0.0]);
    let result = linesweeper::binary_op(&to_kurbo(&original.contours), &to_kurbo(&inner.contours), linesweeper::FillRule::NonZero, linesweeper::BinaryOp::Difference).map_err(|e| e.to_string())?;
    g.contours = result.contours().flat_map(|c| from_kurbo(&c.path, quadratic)).collect();
    correct_direction(g, quadratic);
    Ok(())
}

/// A thin line cut into the glyph `gap` units inside its edge (Inline).
pub fn inline_effect(g: &mut Glyph, gap: f32, width: f32, quadratic: bool) -> Result<(), String> {
    let original = g.contours.clone();
    let shrunk = |amount: f32| -> Result<Vec<Contour>, String> {
        let mut h = Glyph { contours: original.clone(), advance: g.advance, ..Default::default() };
        thin(&mut h, amount * 2.0, quadratic)?;
        transform(&mut h, [1.0, 0.0, 0.0, 1.0, amount, 0.0]);
        Ok(h.contours)
    };
    let (outer, inner) = (shrunk(gap)?, shrunk(gap + width)?);
    let ring = linesweeper::binary_op(&to_kurbo(&outer), &to_kurbo(&inner), linesweeper::FillRule::NonZero, linesweeper::BinaryOp::Difference).map_err(|e| e.to_string())?;
    let cut = linesweeper::binary_op(&to_kurbo(&original), &ring.contours().fold(BezPath::new(), |mut p, c| {
        p.extend(c.path.iter());
        p
    }), linesweeper::FillRule::NonZero, linesweeper::BinaryOp::Difference).map_err(|e| e.to_string())?;
    g.contours = cut.contours().flat_map(|c| from_kurbo(&c.path, quadratic)).collect();
    correct_direction(g, quadratic);
    Ok(())
}

/// A drop shadow offset by `(dx, dy)`, merged with the glyph.
pub fn shadow(g: &mut Glyph, dx: f32, dy: f32, quadratic: bool) -> Result<(), String> {
    let mut copy = g.clone();
    transform(&mut copy, [1.0, 0.0, 0.0, 1.0, dx, dy]);
    g.contours.extend(copy.contours);
    remove_overlap(g, quadratic)?;
    g.advance += dx.max(0.0);
    Ok(())
}

/// A capital scaled to `scale` of its height with its stems kept: scaled
/// down, then given back the weight the scaling took off (small capitals,
/// superiors and inferiors are built this way). `stem` is the font's
/// vertical stem width.
pub fn scaled_form(g: &mut Glyph, scale: f32, stem: f32, raise: f32, quadratic: bool) -> Result<(), String> {
    transform(g, [scale, 0.0, 0.0, scale, 0.0, 0.0]);
    g.advance = (g.advance * scale).round();
    thicken_stems(g, (stem * (1.0 - scale)).round(), quadratic)?;
    transform(g, [1.0, 0.0, 0.0, 1.0, 0.0, raise]);
    Ok(())
}

/// Adds `amount` to the vertical stems only: emboldens, then maps the
/// height back, since the stroke also grows the top and bottom.
pub fn thicken_stems(g: &mut Glyph, amount: f32, quadratic: bool) -> Result<(), String> {
    let ys = |g: &Glyph| g.contours.iter().flat_map(|c| c.points.iter().map(|p| p.y)).fold((f32::MAX, f32::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
    let (lo, hi) = ys(g);
    if amount >= 2.0 && hi > lo {
        embolden(g, amount, quadratic)?;
        let (nlo, nhi) = ys(g);
        let k = (hi - lo) / (nhi - nlo);
        transform(g, [1.0, 0.0, 0.0, k, 0.0, lo - nlo * k]);
    }
    Ok(())
}

/// Which derived glyph set `build_scaled` makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaledSet {
    /// `a.sc`…`z.sc` from A–Z, scaled to the x-height.
    SmallCaps,
    /// `zero.sups`… from the figures, 60% high, top on the cap height.
    Superiors,
    /// `zero.subs`… from the figures, 60% high, hanging below the baseline.
    Inferiors,
}

/// Builds small capitals, superiors or inferiors from existing glyphs with
/// their stems thickened back to the font's stem width, skipping names the
/// font already has. Components are decomposed first.
pub fn build_scaled(font: &Font, set: ScaledSet, quadratic: bool) -> Vec<Glyph> {
    const FIGURES: [&str; 10] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
    let stem = crate::pshints::histogram(font, false).into_iter().max_by_key(|(_, n)| *n).map_or(font.info.units_per_em * 0.08, |(w, _)| w as f32);
    let cap = font.info.cap_height.max(1.0);
    let sources: Vec<(char, String)> = match set {
        ScaledSet::SmallCaps => ('A'..='Z').map(|c| (c, format!("{}.sc", c.to_ascii_lowercase()))).collect(),
        ScaledSet::Superiors => ('0'..='9').zip(FIGURES).map(|(c, n)| (c, format!("{n}.sups"))).collect(),
        ScaledSet::Inferiors => ('0'..='9').zip(FIGURES).map(|(c, n)| (c, format!("{n}.subs"))).collect(),
    };
    let (scale, raise) = match set {
        ScaledSet::SmallCaps => (font.info.x_height / cap, 0.0),
        ScaledSet::Superiors => (0.6, cap * 0.4),
        ScaledSet::Inferiors => (0.6, -cap * 0.2),
    };
    sources
        .into_iter()
        .filter(|(_, name)| font.index_of(name).is_none())
        .filter_map(|(c, name)| {
            let i = font.index_of_char(c)?;
            let mut g = font.glyphs[i].clone();
            decompose(font, &mut g);
            scaled_form(&mut g, scale, stem, raise, quadratic).ok()?;
            Some(Glyph { name, unicodes: Vec::new(), edited: true, background: Vec::new(), mark: None, instructions: None, ..g })
        })
        .collect()
}

fn signed_area(c: &Contour) -> f64 {
    to_kurbo(std::slice::from_ref(c)).area()
}

/// Turns outer contours clockwise in TrueType outlines and counter-clockwise
/// in PostScript ones, and holes the other way, by nesting depth.
pub fn correct_direction(g: &mut Glyph, quadratic: bool) {
    let paths: Vec<BezPath> = g.contours.iter().map(|c| to_kurbo(std::slice::from_ref(c))).collect();
    let depths: Vec<usize> = g
        .contours
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let Some(p) = c.points.iter().find(|p| p.on_curve()) else { return 0 };
            let probe = KPoint::new(p.x as f64, p.y as f64);
            (0..paths.len()).filter(|&j| j != i && paths[j].winding(probe) != 0).count()
        })
        .collect();
    g.contours.iter_mut().zip(depths).filter(|(c, _)| c.is_closed()).for_each(|(c, depth)| {
        let area = signed_area(c);
        let outer = depth % 2 == 0;
        // Positive area is counter-clockwise with y up.
        let want_ccw = outer != quadratic;
        if area != 0.0 && (area > 0.0) != want_ccw {
            reverse(c);
        }
    });
}

/// FontForge's Correct Direction (SplineSetsCorrect): the outermost
/// contours run clockwise and each contour inside runs the other way to
/// the one around it, whatever the curve order. A reversed closed contour
/// keeps its first point (SplineSetReverse).
pub fn ff_correct_direction(g: &mut Glyph) -> bool {
    let paths: Vec<BezPath> = g.contours.iter().map(|c| to_kurbo(std::slice::from_ref(c))).collect();
    let depths: Vec<usize> = g
        .contours
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let Some(p) = c.points.iter().find(|p| p.on_curve()) else { return 0 };
            let probe = KPoint::new(p.x as f64, p.y as f64);
            (0..paths.len()).filter(|&j| j != i && paths[j].winding(probe) != 0).count()
        })
        .collect();
    let mut changed = false;
    g.contours.iter_mut().zip(depths).filter(|(c, _)| c.is_closed()).for_each(|(c, depth)| {
        let area = signed_area(c);
        // Positive area is counter-clockwise with y up.
        let want_ccw = depth % 2 == 1;
        if area != 0.0 && (area > 0.0) != want_ccw {
            crate::problems::reverse_keeping_start(c);
            changed = true;
        }
    });
    changed
}

/// FVCorrectDir: references flipped by their transform cannot be
/// corrected, so they are unlinked first, then the contours corrected.
pub fn ff_correct_direction_unlinking(font: &Font, g: &mut Glyph) {
    let flipped = |c: &Component| {
        let t = c.transform;
        t[0] * t[3] < 0.0 || (t[0] == 0.0 && t[1] * t[2] > 0.0)
    };
    let (flip, keep): (Vec<Component>, Vec<Component>) = std::mem::take(&mut g.components).into_iter().partition(|c| flipped(c));
    g.components = flip;
    unlink_refs(font, g, None);
    g.components = keep;
    ff_correct_direction(g);
}

pub fn round(g: &mut Glyph) {
    g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| {
        p.x = p.x.round();
        p.y = p.y.round();
    });
    g.components.iter_mut().for_each(|c| {
        c.transform[4] = c.transform[4].round();
        c.transform[5] = c.transform[5].round();
    });
    g.advance = g.advance.round();
}

/// Adds an on-curve point wherever a curve reaches its furthest point in x
/// or y without one. Each split keeps the curve's shape.
pub fn add_extrema(g: &mut Glyph) -> usize {
    let mut added = 0;
    for _ in 0..8 {
        let found = (0..g.contours.len()).find_map(|ci| {
            let c = &g.contours[ci];
            c.path().windows(2).find_map(|w| {
                let start = match w[0] {
                    PathEl::MoveTo(x, y) | PathEl::LineTo(x, y) | PathEl::QuadTo(_, _, x, y) | PathEl::CubicTo(_, _, _, _, x, y) => KPoint::new(x as f64, y as f64),
                    PathEl::Close => return None,
                };
                let k = |x: f32, y: f32| KPoint::new(x as f64, y as f64);
                let ts: Vec<f64> = match w[1] {
                    PathEl::QuadTo(a, b, x, y) => QuadBez::new(start, k(a, b), k(x, y)).extrema().to_vec(),
                    PathEl::CubicTo(a, b, cc, d, x, y) => CubicBez::new(start, k(a, b), k(cc, d), k(x, y)).extrema().to_vec(),
                    _ => Vec::new(),
                };
                let t = ts.into_iter().find(|t| *t > 0.02 && *t < 0.98)?;
                let at = match w[1] {
                    PathEl::QuadTo(a, b, x, y) => QuadBez::new(start, k(a, b), k(x, y)).eval(t),
                    PathEl::CubicTo(a, b, cc, d, x, y) => CubicBez::new(start, k(a, b), k(cc, d), k(x, y)).eval(t),
                    _ => return None,
                };
                Some((ci, at))
            })
        });
        let Some((ci, at)) = found else { break };
        // Locate the segment in point terms and split it there.
        let probe = Glyph { contours: vec![g.contours[ci].clone()], ..Default::default() };
        let Some((_, seg, t)) = nearest_segment(&probe, at.x as f32, at.y as f32, 2.0) else { break };
        if insert_point(g, ci, seg, t).is_some() {
            added += 1;
        } else {
            break;
        }
    }
    added
}

/// Drops on-curve points that sit on a straight line between their
/// neighbours, and points stacked on the one before.
pub fn simplify(g: &mut Glyph) -> usize {
    let mut removed = 0;
    g.contours.iter_mut().filter(|c| c.is_closed()).for_each(|c| loop {
        let n = c.points.len();
        if n <= 3 {
            break;
        }
        let redundant = (0..n).find(|&i| {
            let (a, p, b) = (c.points[(i + n - 1) % n], c.points[i], c.points[(i + 1) % n]);
            let lines = p.typ == PointType::Line && b.typ == PointType::Line && a.on_curve();
            let stacked = p.on_curve() && a.on_curve() && (p.x - a.x).abs() < 0.5 && (p.y - a.y).abs() < 0.5 && p.typ == PointType::Line;
            let collinear = lines && ((p.x - a.x) * (b.y - a.y) - (p.y - a.y) * (b.x - a.x)).abs() < 0.5 * (b.x - a.x).hypot(b.y - a.y);
            stacked || collinear
        });
        match redundant {
            Some(i) => {
                c.points.remove(i);
                removed += 1;
            }
            None => break,
        }
    });
    removed
}

/// Starts every closed contour at its bottom-most, then left-most, on-curve
/// point, which keeps masters' start points comparable.
pub fn canonical_start(g: &mut Glyph) {
    g.contours.iter_mut().filter(|c| c.is_closed()).for_each(|c| {
        let best = c.points.iter().enumerate().filter(|(_, p)| p.on_curve()).min_by(|a, b| a.1.y.total_cmp(&b.1.y).then(a.1.x.total_cmp(&b.1.x))).map(|(i, _)| i);
        if let Some(i) = best {
            c.points.rotate_left(i);
        }
    });
}

/// Applies `[xx, xy, yx, yy, dx, dy]` to points and component offsets. A
/// mirror turns contours around, so their direction is restored.
pub fn transform(g: &mut Glyph, t: [f32; 6]) {
    g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| {
        let (x, y) = (p.x, p.y);
        p.x = t[0] * x + t[2] * y + t[4];
        p.y = t[1] * x + t[3] * y + t[5];
    });
    g.components.iter_mut().for_each(|c| {
        let [a, b, cc, d, e, f] = c.transform;
        c.transform = [t[0] * a + t[2] * b, t[1] * a + t[3] * b, t[0] * cc + t[2] * d, t[1] * cc + t[3] * d, t[0] * e + t[2] * f + t[4], t[1] * e + t[3] * f + t[5]];
    });
    if t[0] * t[3] - t[1] * t[2] < 0.0 {
        g.contours.iter_mut().for_each(reverse);
    }
    // Stems follow a scale and move; a slant or rotation leaves no
    // horizontal or vertical stems to keep.
    if t[1] == 0.0 && t[2] == 0.0 {
        let map = |list: &mut Vec<(f32, f32)>, k: f32, d: f32| {
            list.iter_mut().for_each(|(a, w)| {
                // Ghost hints (-20, -21) keep their marker widths.
                if *w >= 0.0 {
                    (*a, *w) = ((*a * k + d).min(*a * k + d + *w * k), (*w * k).abs());
                } else {
                    *a = *a * k + d;
                }
            });
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
        };
        map(&mut g.stems.h, t[3], t[5]);
        map(&mut g.stems.v, t[0], t[4]);
    } else {
        g.stems = Default::default();
    }
}

/// Mirrors left to right around the middle of the advance.
pub fn flip_horizontal(g: &mut Glyph) {
    let w = g.advance;
    transform(g, [-1.0, 0.0, 0.0, 1.0, w, 0.0]);
}

/// Mirrors top to bottom around half the x-height-free midline `mid`.
pub fn flip_vertical(g: &mut Glyph, mid: f32) {
    transform(g, [1.0, 0.0, 0.0, -1.0, 0.0, 2.0 * mid]);
}

/// Slants by `degrees` (positive leans right), as Italic/Oblique does.
pub fn slant(g: &mut Glyph, degrees: f32) {
    transform(g, [1.0, 0.0, degrees.to_radians().tan(), 1.0, 0.0, 0.0]);
}

/// Replaces every contour with the outline of a stroke `width` wide along
/// it, open contours included, then merges the result.
pub fn expand_stroke(g: &mut Glyph, width: f32, quadratic: bool) -> Result<(), String> {
    let mut path = BezPath::new();
    let k = |x: f32, y: f32| KPoint::new(x as f64, y as f64);
    g.contours.iter().flat_map(|c| c.path()).for_each(|el| match el {
        PathEl::MoveTo(x, y) => path.move_to(k(x, y)),
        PathEl::LineTo(x, y) => path.line_to(k(x, y)),
        PathEl::QuadTo(a, b, x, y) => path.quad_to(k(a, b), k(x, y)),
        PathEl::CubicTo(a, b, c, d, x, y) => path.curve_to(k(a, b), k(c, d), k(x, y)),
        PathEl::Close => path.close_path(),
    });
    let style = kurbo::Stroke::new(width as f64).with_join(kurbo::Join::Round).with_caps(kurbo::Cap::Round);
    let outline = kurbo::stroke(path, &style, &kurbo::StrokeOpts::default(), 0.25);
    g.contours = from_kurbo(&outline, quadratic);
    remove_overlap(g, quadratic)
}

/// Thickens every stem by `amount` units (half on each side) by stroking
/// the outline and merging the stroke with it, as Change Weight does for a
/// positive change. Widens the advance by the same amount.
pub fn embolden(g: &mut Glyph, amount: f32, quadratic: bool) -> Result<(), String> {
    if amount <= 0.0 {
        return Err("only positive weight changes are supported".into());
    }
    let original: Vec<Contour> = g.contours.iter().filter(|c| c.is_closed()).cloned().collect();
    let mut stroke = Glyph { contours: original.clone(), ..Default::default() };
    expand_stroke(&mut stroke, amount, quadratic)?;
    g.contours = original.into_iter().chain(stroke.contours).collect();
    remove_overlap(g, quadratic)?;
    transform(g, [1.0, 0.0, 0.0, 1.0, amount / 2.0, 0.0]);
    g.advance += amount;
    Ok(())
}

/// Replaces components with their outlines, resolving nested components.
pub fn decompose(font: &Font, g: &mut Glyph) {
    fn contours_of(font: &Font, name: &str, t: [f32; 6], depth: usize) -> Vec<Contour> {
        let Some(base) = font.glyph(name).filter(|_| depth < 16) else { return Vec::new() };
        let mut probe = base.clone();
        let mut out: Vec<Contour> = base.components.iter().flat_map(|c| contours_of(font, &c.base, c.transform, depth + 1)).collect();
        probe.components.clear();
        out.append(&mut probe.contours);
        let mut holder = Glyph { contours: out, ..Default::default() };
        transform(&mut holder, t);
        holder.contours
    }
    let comps = std::mem::take(&mut g.components);
    comps.iter().for_each(|c| g.contours.extend(contours_of(font, &c.base, c.transform, 0)));
}

/// FontForge's unlinking (SCRefToSplines for each reference, or each one
/// naming `only`): a reference's contours go in front of the glyph's own,
/// so after several the last one unlinked comes first. Whether any was.
pub fn unlink_refs(font: &Font, g: &mut Glyph, only: Option<&str>) -> bool {
    let (unlink, keep): (Vec<Component>, Vec<Component>) = std::mem::take(&mut g.components).into_iter().partition(|c| only.is_none_or(|n| c.base == n));
    g.components = keep;
    // A reference's outline as SCReinstanciateRefChar makes it: the
    // glyph's contours, then its own references', each point moved by the
    // composed transform (trimmed to 1/1024) and never reversed.
    fn instance(font: &Font, name: &str, t: [f64; 6], depth: usize) -> Vec<Contour> {
        let Some(base) = font.glyph(name).filter(|_| depth < 16) else { return Vec::new() };
        let mut out: Vec<Contour> = base.contours.iter().map(|c| {
            let mut c = c.clone();
            c.points.iter_mut().for_each(|p| (p.x, p.y) = crate::fvtrans::apply(&t, p.x, p.y));
            c
        }).collect();
        base.components.iter().for_each(|r| {
            let m = r.transform.map(crate::fvtrans::widen);
            let composed = [m[0] * t[0] + m[1] * t[2], m[0] * t[1] + m[1] * t[3], m[2] * t[0] + m[3] * t[2], m[2] * t[1] + m[3] * t[3], m[4] * t[0] + m[5] * t[2] + t[4], m[4] * t[1] + m[5] * t[3] + t[5]];
            out.extend(instance(font, &r.base, composed, depth + 1));
        });
        out
    }
    unlink.iter().for_each(|c| {
        let contours = instance(font, &c.base, c.transform.map(crate::fvtrans::widen), 0);
        let own = std::mem::take(&mut g.contours);
        g.contours = contours.into_iter().chain(own).collect();
    });
    !unlink.is_empty()
}

/// Mark names that build accented letters: `aacute` is `a` + `acute`.
const MARKS: [&str; 14] = ["acute", "grave", "circumflex", "tilde", "dieresis", "ring", "cedilla", "caron", "macron", "breve", "dotaccent", "ogonek", "hungarumlaut", "commaaccent"];

/// Marks that sit below the base instead of above it.
const BELOW: [&str; 3] = ["cedilla", "ogonek", "commaaccent"];

/// FontForge's Correct References: a glyph mixing outlines with references,
/// or holding a flipped or skewed reference, cannot be written as a
/// TrueType composite, so its references are unlinked into outlines. Plain
/// composites and plain outlines are left alone.
pub fn correct_references(font: &Font, g: &mut Glyph) {
    let skewed = g.components.iter().any(|c| {
        let [a, b, cc, d, _, _] = c.transform;
        a * d - b * cc <= 0.0 || b != 0.0 || cc != 0.0
    });
    if !g.components.is_empty() && (!g.contours.is_empty() || skewed) {
        decompose(font, g);
    }
}

/// Combining marks and the spacing accents fonts often draw instead.
const SPACING_MARKS: [(char, char); 16] = [
    ('\u{0300}', '\u{0060}'),
    ('\u{0301}', '\u{00B4}'),
    ('\u{0302}', '\u{02C6}'),
    ('\u{0303}', '\u{02DC}'),
    ('\u{0304}', '\u{00AF}'),
    ('\u{0306}', '\u{02D8}'),
    ('\u{0307}', '\u{02D9}'),
    ('\u{0308}', '\u{00A8}'),
    ('\u{030A}', '\u{02DA}'),
    ('\u{030B}', '\u{02DD}'),
    ('\u{030C}', '\u{02C7}'),
    ('\u{0327}', '\u{00B8}'),
    ('\u{0328}', '\u{02DB}'),
    ('\u{0313}', '\u{1FBD}'),
    ('\u{0314}', '\u{1FFE}'),
    ('\u{0342}', '\u{1FC0}'),
];

/// Builds a composite for any precomposed character the font can assemble
/// (Latin, Greek, Cyrillic and so on): the Unicode decomposition names the
/// base and marks. Marks land on matching anchors (`top`/`_top`,
/// `bottom`/`_bottom`, stacking through a mark's own `top`) when both
/// glyphs have them, else they are centred and lifted by bounds. Falls back
/// to building from the glyph name.
pub fn build_composite(font: &Font, name: &str) -> Option<Glyph> {
    let target = font.glyph(name).and_then(|g| g.unicode()).or_else(|| crate::agl::unicode(name));
    let parts: Vec<char> = target.map_or_else(Vec::new, |c| icu_normalizer::DecomposingNormalizerBorrowed::new_nfd().normalize(&c.to_string()).chars().collect());
    if parts.len() < 2 {
        return build_accented(font, name);
    }
    let upper = parts[0].is_uppercase();
    let above_any = parts[1..].iter().any(|m| !matches!(*m as u32, 0x0316..=0x0333));
    // i and j lose their dots under a mark above.
    let base_glyph = match parts[0] {
        'i' if above_any => font.index_of("dotlessi").or_else(|| font.index_of_char('ı')),
        'j' if above_any => font.index_of("dotlessj").or_else(|| font.index_of_char('ȷ')),
        _ => None,
    }
    .or_else(|| font.index_of_char(parts[0]))?;
    let bb = font.bounds(base_glyph)?;
    let mid = (bb.1 + bb.3) / 2.0;
    let mut components = vec![Component { base: font.glyphs[base_glyph].name.clone(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }];
    // Open attachment points: the base's anchors, replaced on each side by
    // the last mark's own anchors as marks stack.
    let mut points: Vec<(String, f32, f32)> = font.glyphs[base_glyph].anchors.iter().filter(|a| !a.name.starts_with('_')).map(|a| (a.name.clone(), a.x, a.y)).collect();
    let mut top_edge = bb.3;
    parts[1..].iter().try_for_each(|m| {
        let below = matches!(*m as u32, 0x0316..=0x0333);
        let spacing = SPACING_MARKS.iter().find(|(c, _)| c == m).map(|(_, s)| *s);
        let plain = [Some(*m), spacing].into_iter().flatten().find_map(|c| font.index_of_char(c))?;
        // Capitals take a `.case` mark when the font has one.
        let mi = upper.then(|| font.index_of(&format!("{}.case", font.glyphs[plain].name))).flatten().unwrap_or(plain);
        let mb = font.bounds(mi)?;
        let side = |y: f32| if below { y < mid } else { y >= mid };
        // An open point on the mark's side whose name the mark carries as `_name`.
        let attach = points.iter().filter(|p| side(p.2)).find_map(|(n, x, y)| {
            let h = font.glyphs[mi].anchors.iter().find(|a| a.name == format!("_{n}"))?;
            Some((x - h.x, y - h.y))
        });
        let (dx, dy) = attach.unwrap_or_else(|| {
            let dx = ((bb.0 + bb.2) - (mb.0 + mb.2)) / 2.0;
            let dy = if below { (bb.1.min(0.0) - mb.3.min(0.0)).min(0.0) } else if top_edge > font.metrics.x_height + 20.0 { top_edge - font.metrics.x_height } else { 0.0 };
            (dx, dy)
        });
        let (dx, dy) = (dx.round(), dy.round());
        let own: Vec<(String, f32, f32)> = font.glyphs[mi].anchors.iter().filter(|a| !a.name.starts_with('_')).map(|a| (a.name.clone(), a.x + dx, a.y + dy)).collect();
        if !own.is_empty() {
            points.retain(|p| !side(p.2));
            points.extend(own);
        }
        if !below {
            top_edge = mb.3 + dy + font.metrics.units_per_em * 0.03;
        }
        components.push(Component { base: font.glyphs[mi].name.clone(), transform: [1.0, 0.0, 0.0, 1.0, dx, dy] });
        Some(())
    })?;
    Some(Glyph {
        name: name.to_string(),
        unicodes: font.glyph(name).map_or_else(|| target.into_iter().collect(), |g| g.unicodes.clone()),
        advance: font.glyphs[base_glyph].advance,
        components,
        edited: true,
        ..Default::default()
    })
}

/// Builds an accented glyph from its name, as FontForge's Build Accented
/// Glyph does for the Latin set: the base as one component and the mark as
/// another, centred over the base and raised for capitals. Returns `None`
/// when the name is not base + mark or either part is missing.
pub fn build_accented(font: &Font, name: &str) -> Option<Glyph> {
    let (base, mark) = MARKS.iter().filter_map(|m| name.strip_suffix(m).map(|b| (b, *m))).find(|(b, _)| !b.is_empty() && font.glyph(b).is_some())?;
    // Capitals use the `.case` or `cap` variant of the mark when there is one.
    let upper = base.chars().next().is_some_and(|c| c.is_uppercase());
    let mark_name = [format!("{mark}.case"), format!("{mark}cmb.case"), format!("{mark}comb.case"), mark.to_string(), format!("{mark}comb"), format!("{mark}cmb")]
        .into_iter()
        .filter(|m| upper || !m.ends_with(".case"))
        .find(|m| font.glyph(m).is_some())?;
    let (bi, mi) = (font.index_of(base)?, font.index_of(&mark_name)?);
    let bb = font.bounds(bi)?;
    let mb = font.bounds(mi)?;
    let below = BELOW.contains(&mark);
    let dx = ((bb.0 + bb.2) - (mb.0 + mb.2)) / 2.0;
    // Marks are drawn for lowercase: lift them by the difference between the
    // base's top and the x-height, and drop below-marks under the base.
    let dy = if below { (bb.1.min(0.0) - mb.3.min(0.0)).min(0.0) } else { (bb.3 - font.metrics.x_height).max(0.0) * f32::from(u8::from(upper || bb.3 > font.metrics.x_height + 20.0)) };
    let unicode = font.glyph(name).map_or_else(Vec::new, |g| g.unicodes.clone());
    Some(Glyph {
        name: name.to_string(),
        unicodes: unicode,
        advance: font.glyphs[bi].advance,
        contours: Vec::new(),
        components: vec![
            Component { base: base.to_string(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] },
            Component { base: mark_name, transform: [1.0, 0.0, 0.0, 1.0, dx.round(), dy.round()] },
        ],
        edited: true,
        ..Default::default()
    })
}

/// Rebuilds a glyph's outline as quadratic or cubic, whichever the font uses.
pub fn match_curve_type(g: &mut Glyph, quadratic: bool) {
    if is_quadratic(g) == quadratic || g.contours.iter().all(|c| c.points.iter().all(Point::on_curve)) {
        return;
    }
    let path = to_kurbo(&g.contours);
    g.contours = from_kurbo(&path, quadratic);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{add_ellipse, add_rectangle};

    fn square(x: f32, y: f32, s: f32) -> Contour {
        let mut g = Glyph::default();
        add_rectangle(&mut g, (x, y), (x + s, y + s), false);
        g.contours.remove(0)
    }

    #[test]
    fn intersect_keeps_the_overlap_and_find_intersections_adds_points() {
        let mut g = Glyph { contours: vec![square(0.0, 0.0, 100.0), square(50.0, 50.0, 100.0)], ..Default::default() };
        let mut h = g.clone();
        intersect(&mut g, false).unwrap();
        assert_eq!(g.contours.len(), 1);
        let xs: Vec<f32> = g.contours[0].points.iter().filter(|p| p.on_curve()).map(|p| p.x.round()).collect();
        assert!(xs.iter().all(|x| *x == 50.0 || *x == 100.0), "{xs:?}");
        // Two squares cross twice; each crossing splits both segments.
        assert_eq!(crate::edit::find_intersections(&mut h), 4);
        assert_eq!(h.point_count(), 12);
        assert!(h.contours.iter().flat_map(|c| &c.points).any(|p| (p.x, p.y) == (100.0, 50.0)));
        let before = h.clone();
        let n = crate::edit::find_intersections(&mut h);
        assert_eq!(n, 0, "points already sit on the crossings: {before:?} -> {h:?}");
    }

    #[test]
    fn small_caps_and_figures_are_built_from_the_font() {
        let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let sc = build_scaled(&font, ScaledSet::SmallCaps, true);
        assert_eq!(sc.len(), 26);
        let h = sc.iter().find(|g| g.name == "h.sc").unwrap();
        let top = h.contours.iter().flat_map(|c| c.points.iter().map(|p| p.y)).fold(f32::MIN, f32::max);
        assert!((top - font.info.x_height).abs() < 20.0, "h.sc top {top} vs x-height {}", font.info.x_height);
        let sups = build_scaled(&font, ScaledSet::Superiors, true);
        assert_eq!(sups.len(), 10);
        let one = sups.iter().find(|g| g.name == "one.sups").unwrap();
        let bottom = one.contours.iter().flat_map(|c| c.points.iter().map(|p| p.y)).fold(f32::MAX, f32::min);
        assert!(bottom > font.info.x_height * 0.5, "superiors sit high: {bottom}");
    }

    #[test]
    fn composites_build_from_unicode_and_anchors() {
        let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let name = |c: char| font.glyphs[font.index_of_char(c).unwrap()].name.clone();
        let bases = |g: &Glyph| g.components.iter().map(|c| c.base.clone()).collect::<Vec<_>>();
        // Cyrillic short i: и and a breve.
        let short_i = build_composite(&font, &name('й')).unwrap();
        assert_eq!(bases(&short_i)[0], name('и'));
        assert_eq!(short_i.components.len(), 2);
        // Greek alpha with tonos, and i loses its dot under an acute.
        assert_eq!(bases(&build_composite(&font, &name('ά')).unwrap())[0], name('α'));
        assert_eq!(bases(&build_composite(&font, &name('í')).unwrap())[0], "dotlessi");
        // Two marks stack: ǖ is u, dieresis, macron, the macron above.
        let stacked = build_composite(&font, &name('ǖ')).unwrap();
        assert_eq!(stacked.components.len(), 3);
        assert!(stacked.components[2].transform[5] > stacked.components[1].transform[5]);
        // With anchors the mark's _top lands on the base's top.
        let a = font.index_of_char('a').unwrap();
        let mut anchored = font.clone();
        anchored.glyphs.iter_mut().for_each(|g| g.anchors.clear());
        anchored.glyphs[a].anchors.push(crate::font::Anchor { name: "top".into(), x: 600.0, y: 1000.0 });
        let accents: Vec<usize> = ['\u{0301}', '´'].iter().filter_map(|c| anchored.index_of_char(*c)).collect();
        accents.into_iter().for_each(|i| anchored.glyphs[i].anchors.push(crate::font::Anchor { name: "_top".into(), x: 300.0, y: 900.0 }));
        let aacute = build_composite(&anchored, &name('á')).unwrap();
        assert_eq!(aacute.components[1].transform[4..], [300.0, 100.0]);
        // DejaVu's SFD calls its class `above`; the acute lands on it.
        let dv = crate::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/DejaVuSerif.sfd")).unwrap();
        let built = build_composite(&dv, "aacute").unwrap();
        let (base, mark) = (dv.glyph(&built.components[0].base).unwrap(), dv.glyph(&built.components[1].base).unwrap());
        let at = |g: &Glyph, n: &str| g.anchors.iter().find(|a| a.name == n).map(|a| (a.x, a.y)).unwrap();
        let t = &built.components[1].transform;
        assert_eq!((at(mark, "_above").0 + t[4], at(mark, "_above").1 + t[5]), at(base, "above"));
    }

    #[test]
    fn style_effects_change_weight_and_shape() {
        let bar = || Glyph { advance: 300.0, contours: vec![square(50.0, 0.0, 200.0)], ..Default::default() };
        let width = |g: &Glyph| {
            let xs: Vec<f32> = g.contours.iter().flat_map(|c| c.points.iter().map(|p| p.x)).collect();
            xs.iter().copied().fold(f32::MIN, f32::max) - xs.iter().copied().fold(f32::MAX, f32::min)
        };
        let mut t = bar();
        thin(&mut t, 40.0, false).unwrap();
        assert!((width(&t) - 160.0).abs() < 2.0, "{}", width(&t));
        assert_eq!(t.advance, 260.0);
        let mut o = bar();
        outline_effect(&mut o, 20.0, false).unwrap();
        assert_eq!(o.contours.len(), 2, "outline is a ring");
        let mut i = bar();
        inline_effect(&mut i, 30.0, 10.0, false).unwrap();
        assert_eq!(i.contours.len(), 3, "inline cuts a ring inside the shape");
        let mut s = bar();
        shadow(&mut s, 30.0, -30.0, false).unwrap();
        assert_eq!(s.contours.len(), 1);
        assert_eq!(s.advance, 330.0);
        let mut sc = bar();
        scaled_form(&mut sc, 0.75, 80.0, 0.0, false).unwrap();
        assert!((width(&sc) - (150.0 + 20.0)).abs() < 2.0, "{}", width(&sc));
    }

    #[test]
    fn outline_operations() {
        // Two overlapping squares merge into one contour of eight points.
        let mut g = Glyph { contours: vec![square(0.0, 0.0, 100.0), square(50.0, 50.0, 100.0)], ..Default::default() };
        remove_overlap(&mut g, false).unwrap();
        assert_eq!(g.contours.len(), 1);
        assert!(signed_area(&g.contours[0]) > 0.0, "PostScript outer runs counter-clockwise");
        assert_eq!(g.contours[0].points.iter().filter(|p| p.on_curve()).count(), 8);

        // A hole inside a square ends up running the other way.
        let mut h = Glyph { contours: vec![square(0.0, 0.0, 100.0), square(30.0, 30.0, 20.0)], ..Default::default() };
        correct_direction(&mut h, true);
        assert!(signed_area(&h.contours[0]) < 0.0 && signed_area(&h.contours[1]) > 0.0);

        // An ellipse rotated 45° has no points at its extrema until added.
        let mut e = Glyph::default();
        add_ellipse(&mut e, (0.0, 0.0), (200.0, 100.0), false);
        transform(&mut e, [0.707, 0.707, -0.707, 0.707, 0.0, 0.0]);
        let before = e.point_count();
        assert!(add_extrema(&mut e) >= 4);
        assert!(e.point_count() > before);
        assert!(crate::problems::check(&crate::Font::new(Default::default(), String::new(), vec![Glyph { name: "e".into(), ..e.clone() }], Default::default(), crate::Format::Ufo, crate::Source::Imported, Default::default())).iter().all(|p| p.message != "missing extremum"));

        // A point in the middle of a straight edge goes away.
        let mut s = Glyph { contours: vec![square(0.0, 0.0, 100.0)], ..Default::default() };
        s.contours[0].points.insert(1, Point::new(50.0, 0.0, PointType::Line));
        assert_eq!(simplify(&mut s), 1);
        assert_eq!(s.contours[0].points.len(), 4);

        // Flipping keeps the advance box and the direction.
        let mut f = Glyph { advance: 300.0, contours: vec![square(10.0, 0.0, 50.0)], ..Default::default() };
        let area = signed_area(&f.contours[0]);
        flip_horizontal(&mut f);
        assert_eq!(f.contours[0].points.iter().map(|p| p.x).fold(f32::MIN, f32::max), 290.0);
        assert_eq!(signed_area(&f.contours[0]).signum(), area.signum());

        // Emboldening a square grows it by the amount on each axis.
        let mut b = Glyph { advance: 200.0, contours: vec![square(50.0, 0.0, 100.0)], ..Default::default() };
        embolden(&mut b, 20.0, false).unwrap();
        let xs: Vec<f32> = b.contours.iter().flat_map(|c| c.points.iter().map(|p| p.x)).collect();
        let w = xs.iter().copied().fold(f32::MIN, f32::max) - xs.iter().copied().fold(f32::MAX, f32::min);
        assert!((w - 120.0).abs() < 1.0, "{w}");
        assert_eq!(b.advance, 220.0);

        // A stroke around an open line becomes one closed contour.
        let mut line = Glyph { contours: vec![Contour { points: vec![Point::new(0.0, 0.0, PointType::Move), Point::new(100.0, 0.0, PointType::Line)] }], ..Default::default() };
        expand_stroke(&mut line, 20.0, false).unwrap();
        assert_eq!(line.contours.len(), 1);
        assert!(line.contours[0].is_closed());
    }

    #[test]
    fn builds_and_decomposes_accented_glyphs() {
        let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let built = build_accented(&font, "eacute").unwrap();
        assert_eq!(built.components[0].base, "e");
        assert_eq!(built.components[1].base, "acute");
        // Centring by bounding box (FontForge's rule without anchors) lands
        // within 3% of an em of Georgia's hand placement, which shifts the
        // slanted acute right for optical balance.
        let theirs = font.glyph("eacute").unwrap();
        let their_dx = theirs.components.iter().find(|c| c.base == "acute").map(|c| c.transform[4]).unwrap();
        assert!((built.components[1].transform[4] - their_dx).abs() < 0.03 * font.metrics.units_per_em, "{} vs {their_dx}", built.components[1].transform[4]);
        let mut d = built.clone();
        decompose(&font, &mut d);
        assert!(d.components.is_empty());
        assert_eq!(d.contours.len(), font.glyph("e").unwrap().contours.len() + font.glyph("acute").unwrap().contours.len());
        assert!(build_accented(&font, "eflat").is_none());
    }
}

/// A pen to stroke with (FontForge's stroke nib types).
#[derive(Clone, Debug, PartialEq)]
pub enum Nib {
    Circular { width: f64 },
    /// Width along the angle, minor width across it.
    Elliptical { width: f64, minor: f64, angle: f64 },
    /// A rectangle: FontForge's calligraphic and rectangular pens.
    Rectangular { width: f64, height: f64, angle: f64 },
    /// Any convex polygon, rotated by `angle`.
    Polygonal { points: Vec<(f64, f64)>, angle: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StrokeCap {
    Butt,
    Round,
    Square,
    Nib,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StrokeJoin {
    Miter,
    MiterClip,
    Round,
    Bevel,
    Nib,
    Arcs,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrokeOptions {
    pub cap: StrokeCap,
    pub join: StrokeJoin,
    pub join_limit: f64,
    pub remove_internal: bool,
    pub remove_external: bool,
    pub remove_overlap: bool,
    pub extrema: bool,
    pub simplify: bool,
    pub accuracy: f64,
}

impl Default for StrokeOptions {
    fn default() -> Self {
        StrokeOptions { cap: StrokeCap::Nib, join: StrokeJoin::Nib, join_limit: 20.0, remove_internal: false, remove_external: false, remove_overlap: true, extrema: true, simplify: true, accuracy: 0.25 }
    }
}

/// Strokes the glyph's outlines with a nib, as FontForge's Expand Stroke:
/// round and elliptical nibs exactly (an ellipse is a scaled circle), any
/// other convex nib as the Minkowski sum of the nib along the path.
pub fn stroke_nib(g: &mut Glyph, nib: &Nib, o: &StrokeOptions, quadratic: bool) -> Result<(), String> {
    let mut path = BezPath::new();
    let k = |x: f32, y: f32| KPoint::new(x as f64, y as f64);
    g.contours.iter().flat_map(|c| c.path()).for_each(|el| match el {
        PathEl::MoveTo(x, y) => path.move_to(k(x, y)),
        PathEl::LineTo(x, y) => path.line_to(k(x, y)),
        PathEl::QuadTo(a, b, x, y) => path.quad_to(k(a, b), k(x, y)),
        PathEl::CubicTo(a, b, c, d, x, y) => path.curve_to(k(a, b), k(c, d), k(x, y)),
        PathEl::Close => path.close_path(),
    });
    let fill = to_kurbo(&g.contours);
    let round_stroke = |path: &BezPath, width: f64| {
        let join = match o.join {
            StrokeJoin::Miter | StrokeJoin::MiterClip | StrokeJoin::Arcs => kurbo::Join::Miter,
            StrokeJoin::Bevel => kurbo::Join::Bevel,
            StrokeJoin::Round | StrokeJoin::Nib => kurbo::Join::Round,
        };
        let cap = match o.cap {
            StrokeCap::Butt => kurbo::Cap::Butt,
            StrokeCap::Square => kurbo::Cap::Square,
            StrokeCap::Round | StrokeCap::Nib => kurbo::Cap::Round,
        };
        let style = kurbo::Stroke::new(width).with_join(join).with_caps(cap).with_miter_limit(o.join_limit.max(1.0));
        kurbo::stroke(path.iter(), &style, &kurbo::StrokeOpts::default(), o.accuracy.max(0.01))
    };
    let stroked: BezPath = match nib {
        Nib::Circular { width } => round_stroke(&path, *width),
        Nib::Elliptical { width, minor, angle } => {
            // Stroke a unit circle in the ellipse's own space.
            let a = kurbo::Affine::rotate(*angle) * kurbo::Affine::scale_non_uniform(width / 2.0, minor / 2.0);
            a * round_stroke(&(a.inverse() * path.clone()), 2.0)
        }
        Nib::Rectangular { width, height, angle } => {
            let (w, h) = (width / 2.0, height / 2.0);
            minkowski(&path, &rotate_points(&[(-w, -h), (w, -h), (w, h), (-w, h)], *angle), o.accuracy)?
        }
        Nib::Polygonal { points, angle } => minkowski(&path, &rotate_points(points, *angle), o.accuracy)?,
    };
    // Boolean operations need every subpath closed.
    let closed = |p: &BezPath| -> BezPath {
        let mut out = BezPath::new();
        let mut open = false;
        p.elements().iter().for_each(|el| {
            if matches!(el, KEl::MoveTo(_)) && open {
                out.close_path();
            }
            out.push(*el);
            open = !matches!(el, KEl::ClosePath);
        });
        if open {
            out.close_path();
        }
        out
    };
    let union = |a: &BezPath, b: &BezPath, op| -> Result<BezPath, String> {
        let r = linesweeper::binary_op(&closed(a), &closed(b), linesweeper::FillRule::NonZero, op).map_err(|e| e.to_string())?;
        Ok(r.contours().fold(BezPath::new(), |mut p, c| {
            p.extend(c.path.iter());
            p
        }))
    };
    // Removing a side of closed contours: the stroke with the fill added
    // (no inner edge) or the fill with the stroke cut away (no outer edge).
    let mut out = if o.remove_internal {
        union(&stroked, &fill, linesweeper::BinaryOp::Union)?
    } else if o.remove_external {
        union(&fill, &stroked, linesweeper::BinaryOp::Difference)?
    } else if o.remove_overlap {
        union(&stroked, &BezPath::new(), linesweeper::BinaryOp::Union)?
    } else {
        stroked
    };
    if out.elements().is_empty() {
        out = BezPath::new();
    }
    g.contours = from_kurbo(&out, quadratic);
    if o.extrema {
        add_extrema(g);
    }
    if o.simplify {
        simplify(g);
    }
    Ok(())
}

fn rotate_points(points: &[(f64, f64)], angle: f64) -> Vec<KPoint> {
    let (s, c) = angle.sin_cos();
    points.iter().map(|(x, y)| KPoint::new(x * c - y * s, x * s + y * c)).collect()
}

/// The convex hull of points (Andrew's monotone chain), counterclockwise.
fn hull(mut pts: Vec<KPoint>) -> Vec<KPoint> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: KPoint, a: KPoint, b: KPoint| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let mut lower: Vec<KPoint> = Vec::new();
    for p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], *p) <= 0.0 {
            lower.pop();
        }
        lower.push(*p);
    }
    let mut upper: Vec<KPoint> = Vec::new();
    for p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], *p) <= 0.0 {
            upper.pop();
        }
        upper.push(*p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// The area a convex nib sweeps along a path: the union of the hulls of
/// the nib at the ends of each flattened piece.
fn minkowski(path: &BezPath, nib: &[KPoint], accuracy: f64) -> Result<BezPath, String> {
    let mut pieces = BezPath::new();
    let mut last = KPoint::ZERO;
    let mut add = |a: KPoint, b: KPoint, pieces: &mut BezPath| {
        let h = hull(nib.iter().flat_map(|n| [a + n.to_vec2(), b + n.to_vec2()]).collect());
        if let Some(first) = h.first() {
            pieces.move_to(*first);
            h[1..].iter().for_each(|p| pieces.line_to(*p));
            pieces.close_path();
        }
    };
    let mut start = KPoint::ZERO;
    kurbo::flatten(path.iter(), accuracy.max(0.05), |el| match el {
        KEl::MoveTo(p) => {
            last = p;
            start = p;
            // A lone point still leaves the nib's print.
            add(p, p, &mut pieces);
        }
        KEl::LineTo(p) => {
            add(last, p, &mut pieces);
            last = p;
        }
        KEl::ClosePath => {
            add(last, start, &mut pieces);
            last = start;
        }
        _ => {}
    });
    let r = linesweeper::binary_op(&pieces, &BezPath::new(), linesweeper::FillRule::NonZero, linesweeper::BinaryOp::Union).map_err(|e| e.to_string())?;
    Ok(r.contours().fold(BezPath::new(), |mut p, c| {
        p.extend(c.path.iter());
        p
    }))
}
