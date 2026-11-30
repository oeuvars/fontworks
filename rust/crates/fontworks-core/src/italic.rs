//! Italic conversion, after FontForge's Style > Italic: the lowercase is
//! condensed with its stems kept, bottom serifs on the baseline and the
//! descender are cut back to the stem, `a` becomes single-storey (from
//! U+0251 when the font has it, else from `d` with its ascender cut off),
//! `f` gets a tail through the descender, and everything is slanted about
//! half the x-height.

use kurbo::{BezPath, Rect, Shape};

use crate::font::{Font, Glyph};
use crate::info::Info;
use crate::outline::{Contour, PointType};
use crate::ops::{correct_direction, from_kurbo, thicken_stems, to_kurbo, transform};
use crate::pshints::{segments, spans};

/// How far the lowercase is condensed (FontForge's default x-height
/// percentage).
const CONDENSE: f64 = 0.91;

fn op(a: &BezPath, b: &BezPath, how: linesweeper::BinaryOp, quadratic: bool) -> Vec<Contour> {
    linesweeper::binary_op(a, b, linesweeper::FillRule::NonZero, how).map_or_else(|_| Vec::new(), |r| r.contours().flat_map(|c| from_kurbo(&c.path, quadratic)).collect())
}

fn rects(rs: &[Rect]) -> BezPath {
    let mut p = BezPath::new();
    rs.iter().for_each(|r| p.extend(r.path_elements(0.1)));
    p
}

/// Cuts flat-bottomed serifs sitting on `base` back to the width of the
/// stem above them. A serif is a flat run on `base` no longer than 3.6
/// stems whose ink narrows, within one stem's height, to a single column
/// between 0.6 and 1.6 stems wide. Returns whether anything was cut.
pub fn cut_serifs(g: &mut Glyph, base: f64, stem: f64, quadratic: bool) -> bool {
    let feet: Vec<(f64, f64)> = g
        .contours
        .iter()
        .filter(|c| c.is_closed())
        .flat_map(|c| {
            let n = c.points.len();
            // Line segments only: a point of type Line closes a straight
            // segment from the on-curve point before it.
            (0..n).filter_map(move |i| {
                let p = c.points[i];
                let q = c.points[(i + n - 1) % n];
                (p.typ == PointType::Line && q.typ != PointType::OffCurve && (p.y - base).abs() <= 1.0 && (q.y - base).abs() <= 1.0).then(|| (p.x.min(q.x), p.x.max(q.x)))
            })
        })
        .filter(|(a, b)| b - a >= stem * 1.2 && b - a <= stem * 3.6)
        .collect();
    if feet.is_empty() {
        return false;
    }
    let segs = segments(&g.contours.iter().flat_map(|c| c.path()).collect::<Vec<_>>());
    let within = |y: f64, (a, b): (f64, f64)| spans(&segs, y, false).into_iter().filter(|s| s.1 > a && s.0 < b).map(|s| (s.0.max(a), s.1.min(b))).collect::<Vec<_>>();
    let mut cut = Vec::new();
    let mut keep = Vec::new();
    feet.iter().for_each(|&foot| {
        let len = foot.1 - foot.0;
        let top = (1..).map(|k| base + 2.0 * k as f64).take_while(|y| *y <= base + stem).find(|&y| within(y, foot).iter().map(|s| s.1 - s.0).sum::<f64>() <= 0.7 * len);
        let Some(top) = top else { return };
        let cols = within(top + 3.0, foot);
        if cols.len() != 1 || !(stem * 0.6..=stem * 1.6).contains(&(cols[0].1 - cols[0].0)) {
            return;
        }
        let (y0, y1) = ((base - 2.0) as f64, top as f64);
        cut.push(Rect::new(foot.0 as f64 - 1.0, y0, foot.1 as f64 + 1.0, y1));
        keep.push(Rect::new(cols[0].0 as f64, y0, cols[0].1 as f64, y1 + 1.0));
    });
    if cut.is_empty() {
        return false;
    }
    let closed: Vec<Contour> = g.contours.iter().filter(|c| c.is_closed()).cloned().collect();
    let shape = to_kurbo(&closed);
    let rest = op(&shape, &rects(&cut), linesweeper::BinaryOp::Difference, quadratic);
    let stems = op(&shape, &rects(&keep), linesweeper::BinaryOp::Intersection, quadratic);
    let merged = op(&to_kurbo(&rest), &to_kurbo(&stems), linesweeper::BinaryOp::Union, quadratic);
    g.contours = merged.into_iter().chain(g.contours.iter().filter(|c| !c.is_closed()).cloned()).collect();
    correct_direction(g, quadratic);
    true
}

/// Single-storey `a` from `d`: everything above the round tops of the
/// lowercase is cut off, which leaves the stem flat at that height.
fn a_from_d(font: &Font, d: &Glyph, quadratic: bool) -> Option<Glyph> {
    let o = font.bounds(font.index_of_char('o')?)?;
    let box_ = Rect::new(-10_000.0, -10_000.0, 10_000.0, o.3 as f64);
    let contours = op(&to_kurbo(&d.contours), &rects(&[box_]), linesweeper::BinaryOp::Intersection, quadratic);
    let mut a = Glyph { contours, components: Vec::new(), advance: d.advance, ..Default::default() };
    // Boolean results can come out wound the other way, which the stem
    // thickening that follows would turn into rings.
    correct_direction(&mut a, quadratic);
    (!a.contours.is_empty()).then_some(a)
}

/// Extends `f`'s stem through the descender as a straight tail.
fn f_tail(g: &mut Glyph, stem: f64, descender: f64, quadratic: bool) {
    let segs = segments(&g.contours.iter().flat_map(|c| c.path()).collect::<Vec<_>>());
    let cols: Vec<(f64, f64)> = spans(&segs, stem, false).into_iter().filter(|s| (stem * 0.6..=stem * 1.8).contains(&(s.1 - s.0))).collect();
    let [(x0, x1)] = cols[..] else { return };
    let tail = Rect::new(x0 as f64, (descender * 0.85) as f64, x1 as f64, (stem * 1.5) as f64);
    g.contours = op(&to_kurbo(&g.contours), &rects(&[tail]), linesweeper::BinaryOp::Union, quadratic);
    correct_direction(g, quadratic);
}

/// The font made italic at `angle` degrees: every glyph's new state (all
/// marked edited) and the font info with the italic angle and style set.
pub fn italicize(font: &Font, angle: f64) -> (Vec<Glyph>, Info) {
    let quadratic = font.format == crate::Format::TrueType || font.glyphs.iter().any(crate::edit::is_quadratic);
    let stem = crate::pshints::histogram(font, false).into_iter().max_by_key(|(_, n)| *n).map_or(font.info.units_per_em * 0.08, |(w, _)| w as f64);
    let tan = angle.to_radians().tan();
    let mid = font.metrics.x_height / 2.0;
    let alpha = font.index_of_char('\u{0251}').map(|i| font.glyphs[i].clone());
    let d = font.index_of_char('d').map(|i| font.glyphs[i].clone());
    let glyphs = font
        .glyphs
        .iter()
        .map(|g| {
            let mut g = g.clone();
            let lower = g.unicode().is_some_and(|c| c.is_lowercase());
            if g.unicode() == Some('a') {
                let single = alpha.clone().filter(|a| a.components.is_empty()).or_else(|| d.as_ref().and_then(|d| a_from_d(font, d, quadratic)));
                if let Some(s) = single {
                    (g.contours, g.components, g.advance) = (s.contours, s.components, s.advance);
                }
            }
            if lower && g.components.is_empty() {
                cut_serifs(&mut g, 0.0, stem, quadratic);
                cut_serifs(&mut g, font.metrics.descender, stem, quadratic);
                if g.unicode() == Some('f') {
                    f_tail(&mut g, stem, font.metrics.descender, quadratic);
                }
                transform(&mut g, [CONDENSE, 0.0, 0.0, 1.0, 0.0, 0.0]);
                let _ = thicken_stems(&mut g, (stem * (1.0 - CONDENSE)).round(), quadratic);
                g.advance = (g.advance * CONDENSE).round();
            }
            // Contours are slanted; components keep their matrix (their base
            // is slanted already) and only move their offset along the slant.
            let components = std::mem::take(&mut g.components);
            transform(&mut g, [1.0, 0.0, tan, 1.0, -tan * mid, 0.0]);
            g.components = components
                .into_iter()
                .map(|mut c| {
                    c.transform[4] += tan * c.transform[5];
                    c
                })
                .collect();
            g.mark_changed();
            g
        })
        .collect();
    let style = match font.info.style.as_str() {
        "" | "Regular" | "Roman" | "Book" => "Italic".to_string(),
        s if s.contains("Italic") => s.to_string(),
        s => format!("{s} Italic"),
    };
    (glyphs, Info { italic_angle: -angle, style, ..font.info.clone() })
}

#[cfg(test)]
mod tests {
    #[test]
    fn italic_cuts_serifs_and_slants() {
        let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let (glyphs, info) = super::italicize(&font, 12.0);
        assert_eq!((info.italic_angle, info.style.as_str()), (-12.0, "Italic"));
        let n = font.index_of_char('n').unwrap();
        let ink = |g: &crate::Glyph, y: f64| {
            let segs = crate::pshints::segments(&g.contours.iter().flat_map(|c| c.path()).collect::<Vec<_>>());
            crate::pshints::spans(&segs, y, false).iter().map(|s| s.1 - s.0).sum::<f64>()
        };
        // Georgia n's two feet carry serifs; just above the baseline the
        // italic n has only its two stems left.
        let (roman, italic) = (ink(&font.glyphs[n], 3.0), ink(&glyphs[n], 3.0));
        assert!(italic < roman * 0.7, "roman {roman}, italic {italic}");
        // The slant leans the top right: x-height ink starts further right.
        let left = |g: &crate::Glyph, y: f64| {
            let segs = crate::pshints::segments(&g.contours.iter().flat_map(|c| c.path()).collect::<Vec<_>>());
            crate::pshints::spans(&segs, y, false).first().map_or(0.0, |s| s.0)
        };
        let l = font.index_of_char('l').unwrap();
        assert!(left(&glyphs[l], 1200.0) - left(&glyphs[l], 300.0) > 150.0);
        // a is single-storey: one counter, so two contours.
        let a = font.index_of_char('a').unwrap();
        assert_eq!(glyphs[a].contours.len(), 2);
    }
}
