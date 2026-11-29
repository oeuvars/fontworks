//! FontForge's glyph transformation (FVTrans, SCTransLayer and FVTransFunc
//! in fontviewbase.c): outlines move point by point with no change of
//! direction, references either compose the transform or, when the glyph
//! they use is transformed too, only move their offset, and the advance,
//! anchors, hints, TeX and MATH values follow.

use crate::font::{Font, Glyph};

/// FontForge's `fvtrans_flags` that the scripting interfaces set.
#[derive(Clone, Copy, Default)]
pub struct Flags {
    /// Every layer, background included (fvt_alllayers).
    pub all_layers: bool,
    /// Leave the advance alone (fvt_dontmovewidth).
    pub keep_width: bool,
    /// Round the result to integers (fvt_round_to_int).
    pub round: bool,
    /// Scale kerning and positioning values (fvt_scalepstpos).
    pub scale_positioning: bool,
    /// Scale kerning class offsets and the MATH constants (fvt_scalekernclasses).
    pub scale_kern_classes: bool,
    /// Only move reference offsets (fvt_partialreftrans).
    pub partial_refs: bool,
}

pub(crate) fn widen(v: f32) -> f64 {
    if v.fract() == 0.0 { v as f64 } else { v.to_string().parse().unwrap_or(v as f64) }
}

/// _BpTransform: the point moves, then is trimmed to 1/1024 (rint).
pub(crate) fn apply(t: &[f64; 6], x: f32, y: f32) -> (f32, f32) {
    let (x, y) = (widen(x), widen(y));
    let trim = |v: f64| ((1024.0 * v).round_ties_even() / 1024.0) as f32;
    (trim(t[0] * x + t[2] * y + t[4]), trim(t[1] * x + t[3] * y + t[5]))
}

fn trans_contours(cs: &mut [crate::outline::Contour], t: &[f64; 6]) {
    cs.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| (p.x, p.y) = apply(t, p.x, p.y));
}

/// TransHints for one direction: ghosts keep their marker (negative width
/// here), and a mirror moves the start to the other edge.
fn trans_hints(list: &mut [(f32, f32)], mul: f64, off: f64, round: bool) {
    list.iter_mut().for_each(|(at, w)| {
        let ghost = *w < 0.0;
        let (mut start, mut width) = (widen(*at), widen(w.abs()));
        start = start * mul + off;
        width *= mul;
        if round {
            start = start.round();
            width = width.round();
        }
        if mul < 0.0 {
            start += width;
            width = -width;
        }
        *at = start as f32;
        *w = if ghost { -(width as f32) } else { width as f32 };
    });
}

/// FVTrans for one glyph: `selected` says, per glyph, whether it is being
/// transformed too, which decides how references to it move.
pub fn trans_glyph(font: &mut Font, index: usize, t: [f64; 6], selected: &[bool], flags: Flags) {
    let snapshot_names: Vec<String> = font.glyphs.iter().map(|g| g.name.clone()).collect();
    let attr = |k: &str| format!("{}{k}", crate::ufo::ATTR_PREFIX);
    let alpha = font.glyphs[index].unicode().is_some_and(|c| c.is_alphabetic() && (c as u32) < 0x10000);
    let old_width = font.glyphs[index].advance;
    {
        let g: &mut Glyph = &mut font.glyphs[index];
        // Widths are integers in FontForge: the new value is truncated.
        if !flags.keep_width && t[0] > 0.0 && t[3] > 0.0 && t[1] == 0.0 && t[2] == 0.0 {
            g.advance = (widen(g.advance) * t[0] + t[4]).trunc() as f32;
            if let Some(h) = g.height {
                g.height = Some((widen(h) * t[3] + t[5]).trunc() as f32);
            }
        }
        for (k, axis) in [("texheight", 3), ("texdepth", 3)] {
            if let Some(v) = g.lib.get(&attr(k)).and_then(plist::Value::as_signed_integer) {
                g.lib.insert(attr(k), plist::Value::Integer(((v as f64 * t[axis]).round() as i64).into()));
            }
        }
        g.anchors.iter_mut().for_each(|a| (a.x, a.y) = apply(&t, a.x, a.y));
        trans_contours(&mut g.contours, &t);
        if flags.all_layers {
            trans_contours(&mut g.background, &t);
            g.layers.values_mut().for_each(|l| trans_contours(l, &t));
        }
        g.components.iter_mut().for_each(|c| {
            let m = c.transform.map(widen);
            let referred_selected = snapshot_names.iter().position(|n| *n == c.base).is_some_and(|i| selected.get(i).copied().unwrap_or(false));
            if referred_selected || flags.partial_refs {
                // The referred glyph is transformed itself: only the offset moves.
                c.transform[4] = (m[4] * t[0] + m[5] * t[2]) as f32;
                c.transform[5] = (m[4] * t[1] + m[5] * t[3]) as f32;
            } else {
                c.transform = [
                    m[0] * t[0] + m[1] * t[2],
                    m[0] * t[1] + m[1] * t[3],
                    m[2] * t[0] + m[3] * t[2],
                    m[2] * t[1] + m[3] * t[3],
                    m[4] * t[0] + m[5] * t[2] + t[4],
                    m[4] * t[1] + m[5] * t[3] + t[5],
                ]
                .map(|v| v as f32);
            }
        });
        if t[1] == 0.0 && t[2] == 0.0 {
            if t[0] == 1.0 && t[3] == 1.0 && t[5] == 0.0 && t[4] != 0.0 && alpha {
                // SCSynchronizeLBearing: vertical stems and diagonals move.
                g.stems.v.iter_mut().for_each(|(at, _)| *at = (widen(*at) + t[4]) as f32);
                shift_dhints(g, t[4]);
            } else {
                trans_hints(&mut g.stems.h, t[3], t[5], flags.round);
                trans_hints(&mut g.stems.v, t[0], t[4], flags.round);
                trans_dhints(g, &t, flags.round);
            }
        }
        if flags.round {
            crate::ops::round(g);
        }
        g.edited = true;
    }
    let name = font.glyphs[index].name.clone();
    // SCSynchronizeWidth: glyphs built on a letter, with its old width and
    // not transformed themselves, take its new width.
    let (old, new) = (old_width, font.glyphs[index].advance);
    if alpha && old != new {
        let users: Vec<usize> = font.used_by(&name).into_iter().filter(|&u| font.glyphs[u].advance == old && !selected.get(u).copied().unwrap_or(false)).collect();
        users.into_iter().for_each(|u| font.glyphs[u].advance = new);
    }
    if let Some(m) = font.math.as_mut() {
        if let Some(v) = m.italics.get_mut(&name) {
            *v = (*v as f64 * t[0]).round() as i32;
        }
        if let Some(v) = m.accents.get_mut(&name) {
            *v = (*v as f64 * t[0]).round() as i32;
        }
    }
    if flags.scale_positioning {
        let pairs: Vec<((String, String), f32)> = font.kerning.pairs().iter().filter(|((l, _), _)| *l == name).map(|(k, v)| (k.clone(), *v)).collect();
        pairs.into_iter().for_each(|((l, r), v)| font.kerning.set(&l, &r, Some((v as f64 * t[0]).round() as f32)));
    }
}

fn dhints(g: &Glyph) -> Option<Vec<[f64; 6]>> {
    let n = |v: &plist::Value| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)).unwrap_or(0.0);
    let d = g.lib.get(&format!("{}dhints", crate::ufo::ATTR_PREFIX))?.as_array()?;
    Some(d.iter().filter_map(|s| {
        let p: Vec<f64> = s.as_array()?.iter().flat_map(|pt| pt.as_array().map(|a| a.iter().map(n).collect::<Vec<_>>()).unwrap_or_default()).collect();
        (p.len() == 6).then(|| [p[0], p[1], p[2], p[3], p[4], p[5]])
    }).collect())
}

fn set_dhints(g: &mut Glyph, d: &[[f64; 6]]) {
    let p = |a: f64, b: f64| plist::Value::Array(vec![plist::Value::Real(a), plist::Value::Real(b)]);
    let list = d.iter().map(|s| plist::Value::Array(vec![p(s[0], s[1]), p(s[2], s[3]), p(s[4], s[5])])).collect();
    g.lib.insert(format!("{}dhints", crate::ufo::ATTR_PREFIX), plist::Value::Array(list));
}

fn shift_dhints(g: &mut Glyph, off: f64) {
    if let Some(mut d) = dhints(g) {
        d.iter_mut().for_each(|s| {
            s[0] += off;
            s[2] += off;
        });
        set_dhints(g, &d);
    }
}

/// TransDStemHints: edges scale and move, the unit vector renormalises.
fn trans_dhints(g: &mut Glyph, t: &[f64; 6], round: bool) {
    let Some(mut d) = dhints(g) else { return };
    let (xmul, xoff, ymul, yoff) = (t[0], t[4], t[3], t[5]);
    d.iter_mut().for_each(|s| {
        s[0] = xmul * s[0] + xoff;
        s[1] = ymul * s[1] + yoff;
        s[2] = xmul * s[2] + xoff;
        s[3] = ymul * s[3] + yoff;
        if round {
            (0..4).for_each(|k| s[k] = s[k].round());
        }
        if (xmul < 0.0 && ymul > 0.0) || (xmul > 0.0 && ymul < 0.0) {
            s[5] = -s[5];
        }
        s[4] *= xmul.abs();
        s[5] *= ymul.abs();
        let len = (s[4].powi(2) + s[5].powi(2)).sqrt();
        s[4] /= len;
        s[5] /= len;
    });
    set_dhints(g, &d);
}

/// FVTransFunc: every selected glyph worth outputting, once, around its
/// own centre when `about_centre` (otype 1); then kerning classes and the
/// MATH constants when asked.
pub fn trans_font(font: &mut Font, selected: &[bool], t: [f64; 6], about_centre: bool, flags: Flags) {
    for i in 0..font.glyphs.len() {
        if !selected.get(i).copied().unwrap_or(false) || !font.worth_outputting(i) {
            continue;
        }
        let mut m = t;
        if about_centre {
            if let Some(b) = font.exact_bounds(i) {
                let (bx, by) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
                m[4] = t[4] + bx - (t[0] * bx + t[2] * by);
                m[5] = t[5] + by - (t[1] * bx + t[3] * by);
            }
        }
        trans_glyph(font, i, m, selected, flags);
    }
    if flags.scale_kern_classes {
        // Class kerning lives in group pairs of the font's kerning.
        let pairs: Vec<((String, String), f32)> = font.kerning.pairs().iter().filter(|((l, r), _)| l.starts_with("public.kern") || r.starts_with("public.kern")).map(|(k, v)| (k.clone(), *v)).collect();
        pairs.into_iter().for_each(|((l, r), v)| font.kerning.set(&l, &r, Some((v as f64 * t[0]).round() as f32)));
        if let Some(m) = font.math.as_mut() {
            m.constants.iter_mut().for_each(|(name, v)| {
                let horizontal = ["SpaceAfterScript", "SkewedFractionHorizontalGap", "RadicalKernBeforeDegree", "RadicalKernAfterDegree"].contains(&name.as_str());
                let percent = name.ends_with("Percent") && name != "RadicalDegreeBottomRaisePercent";
                if !percent {
                    *v = (*v as f64 * if horizontal { t[0] } else { t[3] }).round() as i32;
                }
            });
        }
    }
}
