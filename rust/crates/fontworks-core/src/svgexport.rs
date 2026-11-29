//! One glyph as an SVG drawing, as FontForge's _ExportSVG and
//! svg_pathdump (svg.cpp) write it: references unlinked, the outline
//! flipped to SVG's downward y about the ascent, a view box padded around
//! the glyph and its advance, and a path of absolute moves and relative
//! segments (h, v, l, c, s, q, t, z) wrapped before 255 columns.

use crate::font::Font;
use crate::outline::PathEl;

const MIN_LR_PAD: i64 = 10;

fn g(v: f64) -> String {
    crate::ffscript::format_g(v)
}

/// FontForge's widening of a stored coordinate.
fn w(v: f32) -> f64 {
    if v.fract() == 0.0 { v as f64 } else { v.to_string().parse().unwrap_or(v as f64) }
}

/// svg_pathdump for one glyph's contours, starting at column `lineout`.
fn path_dump(contours: &[crate::outline::Contour], mut lineout: usize, out: &mut String) -> usize {
    let mut put = |out: &mut String, lineout: &mut usize, s: &str| {
        if *lineout + s.len() >= 255 {
            out.push('\n');
            *lineout = 0;
        }
        out.push_str(s);
        *lineout += s.len();
    };
    for c in contours {
        if c.points.is_empty() {
            continue;
        }
        // Start at FontForge's first point: path() starts a closed contour
        // at its last on-curve point.
        let mut c = c.clone();
        let closed_contour = c.is_closed();
        if closed_contour && c.points[0].on_curve() {
            c.points.rotate_left(1);
        }
        let els = c.path();
        let segs: Vec<PathEl> = els.iter().copied().filter(|e| !matches!(e, PathEl::MoveTo(..) | PathEl::Close)).collect();
        let Some(PathEl::MoveTo(sx, sy)) = els.first().copied() else { continue };
        let (sx, sy) = (w(sx), w(sy));
        put(out, &mut lineout, &format!("M{} {}", g(sx), g(sy)));
        let mut last = (sx, sy);
        let mut prev_cp: Option<(f64, f64)> = None;
        let mut closed = false;
        let n = segs.len();
        for (k, s) in segs.iter().enumerate() {
            let back_to_start = closed_contour && k + 1 == n;
            let from = last;
            // A segment is linear when it is a line or its controls sit on
            // its ends (SplineRefigure's islinear).
            let (kind, c1, c2, to) = match *s {
                PathEl::LineTo(x, y) => ('l', None, None, (w(x), w(y))),
                PathEl::QuadTo(a, b, x, y) => ('q', Some((w(a), w(b))), None, (w(x), w(y))),
                PathEl::CubicTo(a, b, cx, cy, x, y) => {
                    let (p1, p2, t) = ((w(a), w(b)), (w(cx), w(cy)), (w(x), w(y)));
                    // SplineRefigure marks straight curves (SplineIsLinear).
                    let linear = crate::autowidth::Spline::cubic([from.0, from.1], [p1.0, p1.1], [p2.0, p2.1], [t.0, t.1]).known_linear;
                    if linear { ('l', None, None, t) } else { ('c', Some(p1), Some(p2), t) }
                }
                _ => continue,
            };
            let smooth = |cp: (f64, f64)| k > 0 && prev_cp.is_some_and(|p| from.0 - p.0 == cp.0 - from.0 && from.1 - p.1 == cp.1 - from.1);
            let text = match kind {
                'l' => {
                    if to.0 == from.0 {
                        format!("v{}", g(to.1 - last.1))
                    } else if to.1 == from.1 {
                        format!("h{}", g(to.0 - last.0))
                    } else if back_to_start {
                        closed = true;
                        "z".to_string()
                    } else {
                        format!("l{} {}", g(to.0 - last.0), g(to.1 - last.1))
                    }
                }
                'q' => {
                    let q = c1.unwrap();
                    if smooth(q) { format!("t{} {}", g(to.0 - last.0), g(to.1 - last.1)) } else { format!("q{} {} {} {}", g(q.0 - last.0), g(q.1 - last.1), g(to.0 - last.0), g(to.1 - last.1)) }
                }
                _ => {
                    let (p1, p2) = (c1.unwrap(), c2.unwrap());
                    if smooth(p1) {
                        format!("s{} {} {} {}", g(p2.0 - last.0), g(p2.1 - last.1), g(to.0 - last.0), g(to.1 - last.1))
                    } else {
                        format!("c{} {} {} {} {} {}", g(p1.0 - last.0), g(p1.1 - last.1), g(p2.0 - last.0), g(p2.1 - last.1), g(to.0 - last.0), g(to.1 - last.1))
                    }
                }
            };
            put(out, &mut lineout, &text);
            prev_cp = match kind {
                'l' => Some(to),
                'q' => c1,
                _ => c2,
            };
            last = to;
        }
        if !closed && closed_contour {
            if lineout >= 254 {
                out.push('\n');
                lineout = 0;
            }
            out.push('z');
            lineout += 1;
        }
    }
    lineout
}

/// _ExportSVG for glyph `index`'s foreground.
pub fn export(font: &Font, index: usize) -> String {
    let glyph = &font.glyphs[index];
    let b = font.exact_bounds(index).unwrap_or((0.0, 0.0, 0.0, 0.0));
    let ascent = crate::pfminfo::ascent(font) as f64;
    let em = ascent + crate::pfminfo::descent(font) as f64;
    let minx = b.0.min(0.0);
    let mut xstart = minx.floor() as i64;
    if xstart > MIN_LR_PAD {
        xstart = 0;
    } else {
        xstart -= MIN_LR_PAD;
    }
    let width = glyph.advance as f64;
    let mut xend = b.2.ceil() as i64;
    if xend < width.ceil() as i64 - MIN_LR_PAD {
        xend = width.ceil() as i64;
    } else {
        xend += MIN_LR_PAD;
    }
    let mut out = String::from("<?xml version=\"1.0\" standalone=\"no\"?>\n<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\" >\n");
    out += &format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" version=\"1.1\" viewBox=\"{xstart} 0 {} {}\">\n", xend - xstart, em.ceil() as i64);
    // References unlinked, then flipped about the ascent (FVTrans with the
    // width left alone).
    let mut copy = glyph.clone();
    crate::ops::unlink_refs(font, &mut copy, None);
    let mut one = font.clone();
    one.glyphs[index] = copy;
    crate::fvtrans::trans_glyph(&mut one, index, [1.0, 0.0, 0.0, -1.0, 0.0, ascent], &[], crate::fvtrans::Flags { keep_width: true, ..Default::default() });
    let contours = &one.glyphs[index].contours;
    if contours.iter().all(|c| c.points.is_empty()) && glyph.image.is_none() {
        out += "   <g ";
        out += " />\n";
    } else {
        out += "   <path fill=\"currentColor\"\n";
        out += "d=\"";
        let lineout = path_dump(contours, 3, &mut out);
        if lineout >= 255 - 4 {
            out.push('\n');
        }
        out += "\" />\n";
    }
    out += "</svg>\n";
    out
}
