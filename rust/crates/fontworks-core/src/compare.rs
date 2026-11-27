//! Comparing two fonts and interpolating between them (FontForge's Compare
//! Fonts and Interpolate Fonts). The other font is scaled to this one's em
//! first, so fonts with different units per em still line up.

use std::collections::BTreeMap;

use crate::font::{Font, Format, Glyph, Source};
use crate::kerning::Kerning;
use crate::problems::{Check, Problem, Severity};

fn scaled(other: &Font, upm: f32) -> Font {
    let k = upm / other.info.units_per_em.max(1.0);
    let mut f = other.clone();
    if (k - 1.0).abs() > f32::EPSILON {
        f.glyphs.iter_mut().for_each(|g| {
            crate::ops::transform(g, [k, 0.0, 0.0, k, 0.0, 0.0]);
            g.components.iter_mut().for_each(|c| (c.transform[4], c.transform[5]) = (c.transform[4] * k, c.transform[5] * k));
            g.advance *= k;
        });
    }
    f
}

fn problem(glyph: Option<&str>, message: String, detail: &str) -> Problem {
    Problem { severity: Severity::Warning, check: Check::Comparison, glyph: glyph.map(str::to_string), message, detail: detail.into(), fix: None, at: None }
}

/// What differs between `font` and `other`, glyph by glyph: glyphs only one
/// font has, outlines whose structure or points differ by more than a unit,
/// advances, Unicode values, and kerning pairs.
pub fn compare(font: &Font, other: &Font) -> Vec<Problem> {
    let other = scaled(other, font.info.units_per_em);
    let mut out: Vec<Problem> = font
        .glyphs
        .iter()
        .filter(|g| other.index_of(&g.name).is_none())
        .map(|g| problem(Some(&g.name), "only in this font".into(), "The compared font has no glyph by this name."))
        .collect();
    out.extend(other.glyphs.iter().filter(|g| font.index_of(&g.name).is_none()).map(|g| problem(None, format!("{} is only in the compared font", g.name), "This font has no glyph by that name.")));
    font.glyphs.iter().filter_map(|g| Some((g, other.glyph(&g.name)?))).for_each(|(a, b)| {
        let same_shape = a.contours.len() == b.contours.len() && a.contours.iter().zip(&b.contours).all(|(c, d)| c.points.len() == d.points.len());
        if !same_shape || a.components.iter().map(|c| &c.base).ne(b.components.iter().map(|c| &c.base)) {
            out.push(problem(Some(&a.name), format!("outline differs: {} points against {}", a.point_count(), b.point_count()), "Contours, point counts or references differ."));
        } else {
            let moved = a.contours.iter().zip(&b.contours).flat_map(|(c, d)| c.points.iter().zip(&d.points)).map(|(p, q)| (p.x - q.x).hypot(p.y - q.y)).fold(0.0f32, f32::max);
            if moved > 1.0 {
                out.push(problem(Some(&a.name), format!("points differ by up to {} units", moved.round()), "Same structure, different positions."));
            }
        }
        if (a.advance - b.advance).abs() > 1.0 {
            out.push(problem(Some(&a.name), format!("width {} against {}", a.advance.round(), b.advance.round()), "Advance widths differ."));
        }
        if a.unicodes != b.unicodes {
            out.push(problem(Some(&a.name), "Unicode values differ".into(), "The glyphs map to different characters."));
        }
    });
    let (pa, pb) = (font.kerning.pairs(), other.kerning.pairs());
    let differing = pa.iter().filter(|(k, v)| pb.get(*k).is_none_or(|w| (*v - w).abs() > 1.0)).count() + pb.keys().filter(|k| !pa.contains_key(*k)).count();
    if differing > 0 {
        out.push(problem(None, format!("{differing} kerning pairs differ"), "Pairs present in one font only or with different values."));
    }
    out
}

/// A new font `t` of the way from `font` (0) to `other` (1). Glyphs whose
/// structure differs, or that only one font has, keep this font's design and
/// are listed. Kerning pairs missing from one side count as zero.
pub fn interpolate(font: &Font, other: &Font, t: f32) -> (Font, Vec<String>) {
    let other = scaled(other, font.info.units_per_em);
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    let mut skipped = Vec::new();
    let glyphs: Vec<Glyph> = font
        .glyphs
        .iter()
        .map(|a| {
            let Some(b) = other.glyph(&a.name) else {
                skipped.push(a.name.clone());
                return Glyph { edited: true, ..a.clone() };
            };
            let compatible = a.contours.len() == b.contours.len()
                && a.contours.iter().zip(&b.contours).all(|(c, d)| c.points.len() == d.points.len() && c.points.iter().zip(&d.points).all(|(p, q)| p.on_curve() == q.on_curve()))
                && a.components.iter().map(|c| &c.base).eq(b.components.iter().map(|c| &c.base));
            if !compatible {
                skipped.push(a.name.clone());
                return Glyph { edited: true, ..a.clone() };
            }
            let mut g = Glyph { edited: true, advance: lerp(a.advance, b.advance).round(), ..a.clone() };
            g.contours.iter_mut().zip(&b.contours).for_each(|(c, d)| c.points.iter_mut().zip(&d.points).for_each(|(p, q)| (p.x, p.y) = (lerp(p.x, q.x).round(), lerp(p.y, q.y).round())));
            g.components.iter_mut().zip(&b.components).for_each(|(c, d)| c.transform.iter_mut().zip(d.transform).for_each(|(x, y)| *x = lerp(*x, y)));
            g
        })
        .collect();
    let mut pairs: BTreeMap<(String, String), f32> = BTreeMap::new();
    font.kerning.pairs().keys().chain(other.kerning.pairs().keys()).for_each(|k| {
        let (a, b) = (font.kerning.pairs().get(k).copied().unwrap_or(0.0), other.kerning.pairs().get(k).copied().unwrap_or(0.0));
        let v = lerp(a, b).round();
        if v != 0.0 {
            pairs.insert(k.clone(), v);
        }
    });
    let mut info = font.info.clone();
    let (a, b) = (&font.info, &other.info);
    info.typo_ascender = lerp(a.typo_ascender, b.typo_ascender).round();
    info.typo_descender = lerp(a.typo_descender, b.typo_descender).round();
    info.x_height = lerp(a.x_height, b.x_height).round();
    info.cap_height = lerp(a.cap_height, b.cap_height).round();
    info.weight_class = lerp(a.weight_class, b.weight_class).round();
    info.style = format!("{} {}", info.style, (t * 100.0).round());
    let stem = font.path.file_stem().map_or("Font".into(), |s| s.to_string_lossy().into_owned());
    let path = font.path.with_file_name(format!("{stem}-{}.ufo", (t * 100.0).round()));
    let mut out = Font::new(info, font.features.clone(), glyphs, path, Format::Ufo, Source::Imported, Kerning::new(pairs, font.kerning.groups().clone()));
    out.strikes = Default::default();
    (out, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparing_and_interpolating_two_versions() {
        let a = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let mut b = a.clone();
        let i = b.index_of("a").unwrap();
        crate::ops::transform(&mut b.glyphs[i], [1.0, 0.0, 0.0, 1.0, 40.0, 0.0]);
        b.glyphs[i].advance += 80.0;
        b.remove_glyph("b").unwrap();
        b.kerning.set("T", "o", Some(-100.0));
        let found = compare(&a, &b);
        let about = |name: &str| found.iter().filter(|p| p.glyph.as_deref() == Some(name)).map(|p| p.message.clone()).collect::<Vec<_>>();
        assert_eq!(about("a"), vec!["points differ by up to 40 units".to_string(), "width 1032 against 1112".to_string()]);
        assert_eq!(about("b"), vec!["only in this font".to_string()]);
        assert!(found.iter().any(|p| p.message == "1 kerning pairs differ"));
        assert_eq!(compare(&a, &a).len(), 0);

        let (half, skipped) = interpolate(&a, &b, 0.5);
        assert_eq!(skipped, vec!["b".to_string()]);
        assert_eq!(half.glyph("a").unwrap().advance, 1072.0);
        let (p, q) = (a.glyph("a").unwrap().contours[0].points[0], half.glyph("a").unwrap().contours[0].points[0]);
        assert_eq!(q.x, p.x + 20.0);
        assert_eq!(half.kerning.value("T", "o"), -50.0);
        // A font at a different em is scaled first.
        let mut big = a.clone();
        big.info.units_per_em *= 2.0;
        big.glyphs.iter_mut().for_each(|g| {
            crate::ops::transform(g, [2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
            g.components.iter_mut().for_each(|c| (c.transform[4], c.transform[5]) = (c.transform[4] * 2.0, c.transform[5] * 2.0));
            g.advance *= 2.0;
        });
        assert!(compare(&a, &big).iter().all(|p| p.check == Check::Comparison && !p.message.contains("width")), "{:?}", compare(&a, &big).iter().take(3).map(|p| &p.message).collect::<Vec<_>>());
    }
}
