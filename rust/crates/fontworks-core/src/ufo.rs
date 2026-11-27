//! UFO sources, read and written through norad.
//!
//! A loaded UFO is kept whole in [`Source::Ufo`] so saving writes back
//! kerning, groups, features, lib data and other layers untouched; only edited
//! glyphs in the default layer are replaced.

use std::path::Path;

use norad::{AffineTransform, Codepoints, ContourPoint, Name};

use crate::font::{Component, Font, Format, Glyph, Metrics, Source};
use crate::kerning::Kerning;
use crate::outline::{Contour, Point, PointType};
use crate::{LoadError, SaveError};

pub(crate) fn load(path: &Path) -> Result<Font, LoadError> {
    let ufo = norad::Font::load(path)?;
    let info = &ufo.font_info;
    let metrics = Metrics {
        units_per_em: info.units_per_em.map_or(1000.0, |u| u.as_f64() as f32),
        ascender: info.ascender.unwrap_or(750.0) as f32,
        descender: info.descender.unwrap_or(-250.0) as f32,
        x_height: info.x_height.unwrap_or(500.0) as f32,
        cap_height: info.cap_height.unwrap_or(700.0) as f32,
    };
    let order = glyph_order(&ufo);
    let layer = ufo.default_layer();
    let glyphs = order
        .iter()
        .filter_map(|n| layer.get_glyph(n))
        .map(|g| Glyph {
            name: g.name().to_string(),
            unicodes: g.codepoints.iter().collect(),
            advance: g.width as f32,
            contours: g
                .contours
                .iter()
                .map(|c| Contour {
                    points: c
                        .points
                        .iter()
                        .map(|p| Point { x: p.x as f32, y: p.y as f32, typ: from_norad(p.typ), smooth: p.smooth })
                        .collect(),
                })
                .collect(),
            components: g
                .components
                .iter()
                .map(|c| {
                    let t = c.transform;
                    Component {
                        base: c.base.to_string(),
                        transform: [t.x_scale, t.xy_scale, t.yx_scale, t.y_scale, t.x_offset, t.y_offset].map(|v| v as f32),
                    }
                })
                .collect(),
            edited: false,
        })
        .collect();
    let kerning = Kerning::new(
        ufo.kerning
            .iter()
            .flat_map(|(l, rs)| rs.iter().map(move |(r, v)| ((l.to_string(), r.to_string()), *v as f32)))
            .collect(),
        ufo.groups.iter().map(|(g, m)| (g.to_string(), m.iter().map(|n| n.to_string()).collect())).collect(),
    );
    Ok(Font::new(
        info.family_name.clone().unwrap_or_default(),
        info.style_name.clone().unwrap_or_default(),
        metrics,
        glyphs,
        path.to_path_buf(),
        Format::Ufo,
        Source::Ufo(Box::new(ufo)),
        kerning,
    ))
}

/// `public.glyphOrder` when present; any glyph it leaves out follows, sorted
/// by Unicode value and then name.
fn glyph_order(ufo: &norad::Font) -> Vec<String> {
    let listed: Vec<String> = ufo
        .lib
        .get("public.glyphOrder")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_string().map(str::to_string)).collect())
        .unwrap_or_default();
    let layer = ufo.default_layer();
    let mut rest: Vec<&norad::Glyph> = layer.iter().filter(|g| !listed.iter().any(|n| n == g.name().as_str())).collect();
    rest.sort_by_key(|g| (g.codepoints.iter().next().map_or(u32::MAX, |c| c as u32), g.name().to_string()));
    listed.into_iter().filter(|n| layer.contains_glyph(n)).chain(rest.into_iter().map(|g| g.name().to_string())).collect()
}

fn from_norad(t: norad::PointType) -> PointType {
    match t {
        norad::PointType::Move => PointType::Move,
        norad::PointType::Line => PointType::Line,
        norad::PointType::Curve => PointType::Curve,
        norad::PointType::QCurve => PointType::QCurve,
        norad::PointType::OffCurve => PointType::OffCurve,
    }
}

fn to_norad(t: PointType) -> norad::PointType {
    match t {
        PointType::Move => norad::PointType::Move,
        PointType::Line => norad::PointType::Line,
        PointType::Curve => norad::PointType::Curve,
        PointType::QCurve => norad::PointType::QCurve,
        PointType::OffCurve => norad::PointType::OffCurve,
    }
}

/// Writes the font as a UFO at `path`. A UFO source keeps everything the
/// model does not hold; a binary source becomes a new UFO with every glyph.
pub(crate) fn save(font: &Font, path: &Path) -> Result<(), SaveError> {
    let (mut ufo, all) = match &font.source {
        Source::Ufo(ufo) => ((**ufo).clone(), false),
        Source::Binary { .. } => (new_ufo(font), true),
    };
    let layer = ufo.default_layer_mut();
    let todo: Vec<&Glyph> = font.glyphs.iter().filter(|g| all || g.edited || !layer.contains_glyph(&g.name)).collect();
    todo.into_iter().try_for_each(|g| {
        Name::new(&g.name).map_err(|_| SaveError::BadName(g.name.clone()))?;
        let mut out = layer.get_glyph(&g.name).cloned().unwrap_or_else(|| norad::Glyph::new(&g.name));
        out.width = g.advance as f64;
        out.codepoints = Codepoints::new(g.unicodes.iter().copied());
        out.contours = g
            .contours
            .iter()
            .map(|c| {
                norad::Contour::new(
                    c.points
                        .iter()
                        .map(|p| ContourPoint::new(p.x as f64, p.y as f64, to_norad(p.typ), p.smooth && p.on_curve(), None, None))
                        .collect(),
                    None,
                )
            })
            .collect();
        out.components = g
            .components
            .iter()
            .map(|c| {
                let [a, b, cc, d, e, f] = c.transform.map(|v| v as f64);
                Ok(norad::Component::new(
                    Name::new(&c.base).map_err(|_| SaveError::BadName(c.base.clone()))?,
                    AffineTransform { x_scale: a, xy_scale: b, yx_scale: cc, y_scale: d, x_offset: e, y_offset: f },
                    None,
                ))
            })
            .collect::<Result<_, SaveError>>()?;
        layer.insert_glyph(out);
        Ok::<_, SaveError>(())
    })?;
    let name = |n: &str| Name::new(n).map_err(|_| SaveError::BadName(n.to_string()));
    ufo.groups = font.kerning.groups().iter().map(|(g, m)| Ok((name(g)?, m.iter().map(|x| name(x)).collect::<Result<_, _>>()?))).collect::<Result<_, SaveError>>()?;
    ufo.kerning = norad::Kerning::new();
    font.kerning.pairs().iter().try_for_each(|((l, r), v)| {
        ufo.kerning.entry(name(l)?).or_default().insert(name(r)?, *v as f64);
        Ok::<_, SaveError>(())
    })?;
    if all {
        let order = font.glyphs.iter().map(|g| plist::Value::String(g.name.clone())).collect();
        ufo.lib.insert("public.glyphOrder".into(), plist::Value::Array(order));
    }
    // Write beside the target and swap in, so a failed write leaves the old UFO intact.
    let tmp = path.with_extension("ufo.fontworks-tmp");
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp)?;
    }
    ufo.save(&tmp)?;
    if path.exists() {
        std::fs::remove_dir_all(path)?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn new_ufo(font: &Font) -> norad::Font {
    let mut ufo = norad::Font::new();
    let m = font.metrics;
    let info = &mut ufo.font_info;
    info.family_name = Some(font.family.clone());
    info.style_name = Some(font.style.clone());
    info.units_per_em = norad::fontinfo::NonNegativeIntegerOrFloat::new(m.units_per_em as f64);
    info.ascender = Some(m.ascender as f64);
    info.descender = Some(m.descender as f64);
    info.x_height = Some(m.x_height as f64);
    info.cap_height = Some(m.cap_height as f64);
    ufo
}
