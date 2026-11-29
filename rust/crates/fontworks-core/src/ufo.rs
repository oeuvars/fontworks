//! UFO sources, read and written through norad.
//!
//! A loaded UFO is kept whole in [`Source::Ufo`] so saving writes back
//! kerning, groups, features, lib data and other layers untouched; only edited
//! glyphs in the default layer are replaced.

use std::path::Path;

use norad::{AffineTransform, Codepoints, ContourPoint, Name};

use crate::font::{Anchor, Component, Font, Format, Glyph, Source};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::outline::{Contour, Point, PointType};
use crate::{LoadError, SaveError};

/// The character collection of a CID-keyed font (no UFO standard key).
const CID_KEY: &str = "com.fontworks.cid";
/// A CID-keyed glyph's font dict index.
const FD_KEY: &str = "com.fontworks.fd";
/// Font and glyph lib keys for FontForge attributes with no model field.
pub const ATTR_PREFIX: &str = "com.fontworks.attr.";
/// Preserved sfnt tables, by tag.
const TABLES_KEY: &str = "com.fontworks.tables";

pub(crate) fn load(path: &Path) -> Result<Font, LoadError> {
    let ufo = norad::Font::load(path)?;
    let info = Info::from_ufo(&ufo.font_info);
    let order = glyph_order(&ufo);
    let layer = ufo.default_layer();
    let background = ufo.layers.get(crate::font::BACKGROUND);
    let named: Vec<&norad::Layer> = ufo.layers.iter().filter(|l| !l.is_default() && l.name().as_str() != crate::font::BACKGROUND).collect();
    let glyphs = order
        .iter()
        .filter_map(|n| layer.get_glyph(n))
        .map(|g| Glyph {
            name: g.name().to_string(),
            unicodes: g.codepoints.iter().collect(),
            advance: g.width as f64,
            height: (g.height != 0.0).then_some(g.height as f64),
            vertical_origin: g.lib.get("public.verticalOrigin").and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64))).map(|v| v as f64),
            contours: contours_in(&g.contours),
            background: background.and_then(|l| l.get_glyph(g.name())).map_or_else(Vec::new, |b| contours_in(&b.contours)),
            layers: named.iter().filter_map(|l| l.get_glyph(g.name()).map(|b| (l.name().to_string(), contours_in(&b.contours)))).collect(),
            mark: g.lib.get("public.markColor").and_then(|v| v.as_string()).map(str::to_string),
            fd: g.lib.get(FD_KEY).and_then(plist::Value::as_unsigned_integer).map(|v| v as u16),
            stems: g.lib.get(crate::pshints::GLYPH_KEY).map(crate::pshints::Stems::from_plist).unwrap_or_default(),
            components: g
                .components
                .iter()
                .map(|c| {
                    let t = c.transform;
                    Component {
                        base: c.base.to_string(),
                        transform: [t.x_scale, t.xy_scale, t.yx_scale, t.y_scale, t.x_offset, t.y_offset].map(|v| v as f64),
                    }
                })
                .collect(),
            anchors: g.anchors.iter().map(|a| Anchor { name: a.name.as_ref().map_or(String::new(), |n| n.to_string()), x: a.x as f64, y: a.y as f64 }).collect(),
            image: g.image.as_ref().and_then(|im| {
                let data = ufo.images.get(im.file_name())?.ok()?;
                let t = im.transform;
                Some(crate::font::GlyphImage { png: data.to_vec(), transform: [t.x_scale, t.xy_scale, t.yx_scale, t.y_scale, t.x_offset, t.y_offset].map(|v| v as f64) })
            }),
            instructions: g.lib.get(crate::hinting::GLYPH_KEY).and_then(|v| crate::hinting::from_glyph_lib(v, g.contours.iter().map(|c| c.points.len()).sum())),
            lib: g.lib.iter().filter(|(k, _)| k.starts_with(ATTR_PREFIX)).map(|(k, v)| (k.clone(), v.clone())).collect(),
            edited: false,
        })
        .collect::<Vec<Glyph>>();
    // MATH glyph data rides on glyph libs and `math.*` anchors (ufo2ft's
    // form); the anchors move into the MATH model so they are not taken
    // for mark anchors.
    let mut glyphs = glyphs;
    let math = ufo.lib.get(crate::tables::MATH_KEY).or_else(|| ufo.lib.get(crate::tables::LEGACY_MATH_KEY)).and_then(crate::tables::math_from_plist).map(|mut m| {
        m.extended = ufo.lib.get(crate::tables::MATH_EXTENDED_KEY).and_then(plist::Value::as_array).map_or_else(Default::default, |a| a.iter().filter_map(|n| n.as_string().map(str::to_string)).collect());
        let mut points = Default::default();
        glyphs.iter_mut().for_each(|g| {
            if let Some(v) = layer.get_glyph(g.name.as_str()).and_then(|lg| lg.lib.get(crate::tables::MATH_VARIANTS_KEY)) {
                crate::tables::variants_from_plist(&mut m, &g.name, v);
            }
            let (name, width) = (g.name.clone(), g.advance);
            g.anchors.retain(|a| !crate::tables::read_math_anchor(&mut m, &mut points, &name, width, &a.name, a.x, a.y));
        });
        crate::tables::finish_math_anchors(&mut m, points);
        m
    });
    let kerning = Kerning::new(
        ufo.kerning
            .iter()
            .flat_map(|(l, rs)| rs.iter().map(move |(r, v)| ((l.to_string(), r.to_string()), *v as f64)))
            .collect(),
        ufo.groups.iter().map(|(g, m)| (g.to_string(), m.iter().map(|n| n.to_string()).collect())).collect(),
    );
    let features = crate::tables::strip(&crate::kerning::vertical::strip(&ufo.features));
    let base = ufo.lib.get(crate::tables::BASE_KEY).and_then(crate::tables::base_from_plist);
    let jstf = ufo.lib.get(crate::jstf::LIB_KEY).map(crate::jstf::from_plist).unwrap_or_default();
    let cid = ufo.lib.get(CID_KEY).and_then(plist::Value::as_dictionary).map(|d| {
        let text = |k: &str| d.get(k).and_then(plist::Value::as_string).unwrap_or_default().to_string();
        crate::font::Cid { registry: text("registry"), ordering: text("ordering"), supplement: d.get("supplement").and_then(plist::Value::as_signed_integer).unwrap_or(0) as i32,
            fds: d.get("fontDicts").and_then(plist::Value::as_array).map_or_else(Vec::new, |a| a.iter().filter_map(|n| n.as_string().map(str::to_string)).collect()),
        }
    });
    let vkerning = ufo.lib.get(crate::kerning::vertical::LIB_KEY).map(crate::kerning::vertical::from_plist).unwrap_or_default();
    let programs = ufo.lib.get(crate::hinting::FONT_KEY).and_then(crate::hinting::Programs::from_plist);
    let strikes = ufo.lib.get(crate::bitmaps::LIB_KEY).map(crate::bitmaps::from_plist).unwrap_or_default();
    let layers = named.iter().map(|l| l.name().to_string()).collect();
    let ufo_lib = ufo.lib.clone();
    let mut font = Font::new(
        info,
        features,
        glyphs,
        path.to_path_buf(),
        Format::Ufo,
        Source::Ufo(Box::new(ufo)),
        kerning,
    );
    font.lookups = ufo_lib.get(crate::lookups::LIB_KEY).map(crate::lookups::from_plist).unwrap_or_default();
    font.extra.lib = ufo_lib.iter().filter(|(k, _)| k.starts_with(ATTR_PREFIX) || k.as_str() == "public.openTypeCategories").map(|(k, v)| (k.clone(), v.clone())).collect();
    font.extra.tables = ufo_lib.get(TABLES_KEY).and_then(plist::Value::as_dictionary).map_or_else(Default::default, |d| d.iter().filter_map(|(k, v)| Some((k.clone(), v.as_data()?.to_vec()))).collect());
    font.strikes = strikes;
    font.layers = layers;
    font.vkerning = vkerning;
    font.programs = programs;
    (font.math, font.base, font.cid, font.jstf) = (math, base, cid, jstf);
    Ok(font)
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

fn contours_in(cs: &[norad::Contour]) -> Vec<Contour> {
    cs.iter()
        .map(|c| Contour { points: c.points.iter().map(|p| Point { x: p.x as f64, y: p.y as f64, typ: from_norad(p.typ), smooth: p.smooth }).collect() })
        .collect()
}

fn contours_out(cs: &[Contour]) -> Vec<norad::Contour> {
    cs.iter()
        .map(|c| norad::Contour::new(c.points.iter().map(|p| ContourPoint::new(p.x as f64, p.y as f64, to_norad(p.typ), p.smooth && p.on_curve(), None, None)).collect(), None))
        .collect()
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
        Source::Binary { .. } | Source::Imported => (new_ufo(font), true),
    };
    font.info.write_ufo(&mut ufo.font_info);
    if !font.extra.info.is_empty() || crate::pfminfo::stored(font) {
        let mut v = plist::to_value(&ufo.font_info).map_err(|e| SaveError::Write(e.to_string()))?;
        if let Some(d) = v.as_dictionary_mut() {
            font.extra.info.iter().for_each(|(k, x)| drop(d.insert(k.clone(), x.clone())));
            crate::pfminfo::write_fontinfo(font, d);
        }
        ufo.font_info = plist::from_value(&v).map_err(|e| SaveError::Write(format!("font info: {e}")))?;
    }
    let stale: Vec<String> = ufo.lib.keys().filter(|k| k.starts_with(ATTR_PREFIX) || k.as_str() == "public.openTypeCategories").cloned().collect();
    stale.iter().for_each(|k| drop(ufo.lib.remove(k)));
    font.extra.lib.iter().for_each(|(k, v)| drop(ufo.lib.insert(k.clone(), v.clone())));
    match font.lookups.is_empty() {
        true => drop(ufo.lib.remove(crate::lookups::LIB_KEY)),
        false => drop(ufo.lib.insert(crate::lookups::LIB_KEY.into(), crate::lookups::to_plist(&font.lookups))),
    }
    match font.extra.tables.is_empty() {
        true => drop(ufo.lib.remove(TABLES_KEY)),
        false => drop(ufo.lib.insert(TABLES_KEY.into(), plist::Value::Dictionary(font.extra.tables.iter().map(|(k, v)| (k.clone(), plist::Value::Data(v.clone()))).collect()))),
    }
    if font.strikes.values().all(|s| s.is_empty()) {
        ufo.lib.remove(crate::bitmaps::LIB_KEY);
    } else {
        ufo.lib.insert(crate::bitmaps::LIB_KEY.into(), crate::bitmaps::to_plist(&font.strikes));
    }
    ufo.features = crate::tables::with_base(&crate::kerning::vertical::with_feature(&font.features, &font.vkerning), font.base.as_ref());
    let lib = [(crate::tables::MATH_KEY, font.math.as_ref().map(crate::tables::math_to_plist)), (crate::tables::BASE_KEY, font.base.as_ref().map(crate::tables::base_to_plist))];
    let cid = font.cid.as_ref().map(|c| {
        plist::Value::Dictionary(plist::Dictionary::from_iter([
            ("registry", plist::Value::String(c.registry.clone())),
            ("ordering", plist::Value::String(c.ordering.clone())),
            ("supplement", plist::Value::Integer((c.supplement as i64).into())),
            ("fontDicts", plist::Value::Array(c.fds.iter().cloned().map(plist::Value::String).collect())),
        ]))
    });
    let programs = font.programs.as_ref().map(crate::hinting::Programs::to_plist);
    let jstf = (!font.jstf.is_empty()).then(|| crate::jstf::to_plist(&font.jstf));
    lib.into_iter().chain([(CID_KEY, cid), (crate::hinting::FONT_KEY, programs), (crate::jstf::LIB_KEY, jstf)]).for_each(|(key, value)| match value {
        Some(v) => {
            ufo.lib.insert(key.into(), v);
        }
        None => {
            ufo.lib.remove(key);
        }
    });
    if font.vkerning.is_empty() {
        ufo.lib.remove(crate::kerning::vertical::LIB_KEY);
    } else {
        ufo.lib.insert(crate::kerning::vertical::LIB_KEY.into(), crate::kerning::vertical::to_plist(&font.vkerning));
    }
    // Glyphs removed or renamed in the model leave the UFO too. Each goes
    // through `remove_glyph`: norad's `retain` leaves the file map behind,
    // and saving then panics.
    let layer = ufo.default_layer_mut();
    let gone: Vec<String> = layer.iter().map(|g| g.name().to_string()).filter(|n| font.index_of(n).is_none()).collect();
    gone.iter().for_each(|n| {
        layer.remove_glyph(n);
    });
    // Every non-default layer is rewritten from the model. A layer the
    // model no longer draws on keeps its (emptied) entry so layer order and
    // names survive.
    let names = std::iter::once(crate::font::BACKGROUND.to_string()).chain(font.layer_names());
    names.into_iter().try_for_each(|name| -> Result<(), SaveError> {
        let outlines: Vec<norad::Glyph> = font
            .glyphs
            .iter()
            .filter_map(|g| {
                let contours = if name == crate::font::BACKGROUND { &g.background } else { g.layers.get(&name)? };
                (!contours.is_empty()).then(|| {
                    let mut b = norad::Glyph::new(&g.name);
                    b.width = g.advance as f64;
                    b.contours = contours_out(contours);
                    b
                })
            })
            .collect();
        if outlines.is_empty() && ufo.layers.get(&name).is_none() {
            return Ok(());
        }
        let layer = ufo.layers.get_or_create_layer(&name).map_err(|e| SaveError::Write(e.to_string()))?;
        let old: Vec<String> = layer.iter().map(|g| g.name().to_string()).collect();
        old.iter().for_each(|n| {
            layer.remove_glyph(n);
        });
        outlines.into_iter().for_each(|b| layer.insert_glyph(b));
        Ok(())
    })?;
    let layer = ufo.default_layer_mut();
    let todo: Vec<(usize, &Glyph)> = font.glyphs.iter().enumerate().filter(|(_, g)| all || g.edited || !layer.contains_glyph(&g.name)).collect();
    let mut images: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
    todo.into_iter().try_for_each(|(index, g)| {
        Name::new(&g.name).map_err(|_| SaveError::BadName(g.name.clone()))?;
        let mut out = layer.get_glyph(&g.name).cloned().unwrap_or_else(|| norad::Glyph::new(&g.name));
        out.width = g.advance as f64;
        out.height = g.height.unwrap_or(0.0) as f64;
        match g.vertical_origin {
            Some(o) => {
                out.lib.insert("public.verticalOrigin".into(), plist::Value::Integer((o.round() as i64).into()));
            }
            None => {
                out.lib.remove("public.verticalOrigin");
            }
        }
        match crate::hinting::glyph_lib(font, index) {
            Some(v) => {
                out.lib.insert(crate::hinting::GLYPH_KEY.into(), v);
            }
            None => {
                out.lib.remove(crate::hinting::GLYPH_KEY);
            }
        }
        out.codepoints = Codepoints::new(g.unicodes.iter().copied());
        out.contours = contours_out(&g.contours);
        out.image = g.image.as_ref().and_then(|im| {
            let file = std::path::PathBuf::from(format!("glyph{index}.png"));
            images.push((file.clone(), im.png.clone()));
            let [a, b, c, d, e, f] = im.transform.map(|v| v as f64);
            norad::Image::new(file, None, AffineTransform { x_scale: a, xy_scale: b, yx_scale: c, y_scale: d, x_offset: e, y_offset: f }).ok()
        });
        match &g.mark {
            Some(m) => {
                out.lib.insert("public.markColor".into(), plist::Value::String(m.clone()));
            }
            None => {
                out.lib.remove("public.markColor");
            }
        }
        if g.stems.is_empty() {
            out.lib.remove(crate::pshints::GLYPH_KEY);
        } else {
            out.lib.insert(crate::pshints::GLYPH_KEY.into(), g.stems.to_plist());
        }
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
        out.anchors = g.anchors.iter().map(|a| norad::Anchor::new(a.x as f64, a.y as f64, Name::new(&a.name).ok(), None, None)).collect();
        layer.insert_glyph(out);
        Ok::<_, SaveError>(())
    })?;
    images.into_iter().try_for_each(|(file, data)| ufo.images.insert(file, data)).map_err(|e| SaveError::Write(e.to_string()))?;
    let name = |n: &str| Name::new(n).map_err(|_| SaveError::BadName(n.to_string()));
    ufo.groups = font.kerning.groups().iter().map(|(g, m)| Ok((name(g)?, m.iter().map(|x| name(x)).collect::<Result<_, _>>()?))).collect::<Result<_, SaveError>>()?;
    ufo.kerning = norad::Kerning::new();
    font.kerning.pairs().iter().try_for_each(|((l, r), v)| {
        ufo.kerning.entry(name(l)?).or_default().insert(name(r)?, *v as f64);
        Ok::<_, SaveError>(())
    })?;
    // MATH glyph data goes on every glyph, edited or not: it changes with
    // the MATH model, not with the outlines.
    ufo.lib.remove(crate::tables::LEGACY_MATH_KEY);
    match &font.math {
        Some(m) if !m.extended.is_empty() => drop(ufo.lib.insert(crate::tables::MATH_EXTENDED_KEY.into(), plist::Value::Array(m.extended.iter().cloned().map(plist::Value::String).collect()))),
        _ => drop(ufo.lib.remove(crate::tables::MATH_EXTENDED_KEY)),
    }
    let anchored = font.math.as_ref().map(crate::tables::italics_with_assemblies);
    let layer = ufo.default_layer_mut();
    font.glyphs.iter().for_each(|g| {
        let Some(out) = layer.get_glyph_mut(g.name.as_str()) else { return };
        out.anchors.retain(|a| !a.name.as_ref().is_some_and(|n| n.starts_with("math.")));
        out.lib.remove(crate::tables::MATH_VARIANTS_KEY);
        match g.fd {
            Some(fd) => drop(out.lib.insert(FD_KEY.into(), plist::Value::Integer((fd as u64).into()))),
            None => drop(out.lib.remove(FD_KEY)),
        }
        out.lib.retain(|k, _| !k.starts_with(ATTR_PREFIX));
        g.lib.iter().for_each(|(k, v)| drop(out.lib.insert(k.clone(), v.clone())));
        out.note = g.lib.get(&format!("{ATTR_PREFIX}comment")).and_then(plist::Value::as_string).map(str::to_string).filter(|n| !n.is_empty());
        if let Some(m) = &anchored {
            crate::tables::math_anchors(m, &g.name, g.advance).into_iter().for_each(|(n, x, y)| out.anchors.push(norad::Anchor::new(x as f64, y as f64, Name::new(&n).ok(), None, None)));
            if let Some(v) = crate::tables::variants_to_plist(m, &g.name) {
                out.lib.insert(crate::tables::MATH_VARIANTS_KEY.into(), v);
            }
        }
    });
    let order = font.glyphs.iter().map(|g| plist::Value::String(g.name.clone())).collect();
    ufo.lib.insert("public.glyphOrder".into(), plist::Value::Array(order));
    let _ = all;
    // Write beside the target and swap in, so a failed write leaves the old UFO intact.
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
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
    // Font info and features are written by `save` for every source; a
    // binary source also gives the fontinfo values the model lacks.
    let mut ufo = norad::Font::new();
    crate::fontinfo::seed(font, &mut ufo.font_info);
    ufo
}

/// A glyph as GLIF text, for the system clipboard: other UFO editors read
/// and write the same format.
pub fn to_glif(g: &Glyph) -> Option<String> {
    let mut out = norad::Glyph::new(&g.name);
    out.width = g.advance as f64;
    out.codepoints = Codepoints::new(g.unicodes.iter().copied());
    out.contours = contours_out(&g.contours);
    out.components = g
        .components
        .iter()
        .filter_map(|c| {
            let [a, b, cc, d, e, f] = c.transform.map(|v| v as f64);
            Some(norad::Component::new(Name::new(&c.base).ok()?, AffineTransform { x_scale: a, xy_scale: b, yx_scale: cc, y_scale: d, x_offset: e, y_offset: f }, None))
        })
        .collect();
    out.encode_xml().ok().and_then(|b| String::from_utf8(b).ok())
}

/// Reads GLIF text back into a glyph; `None` when the text is not GLIF.
pub fn from_glif(text: &str) -> Option<Glyph> {
    let g = norad::Glyph::parse_raw(text.trim().as_bytes()).ok()?;
    Some(Glyph {
        name: g.name().to_string(),
        unicodes: g.codepoints.iter().collect(),
        advance: g.width as f64,
        contours: contours_in(&g.contours),
        components: g
            .components
            .iter()
            .map(|c| {
                let t = c.transform;
                Component { base: c.base.to_string(), transform: [t.x_scale, t.xy_scale, t.yx_scale, t.y_scale, t.x_offset, t.y_offset].map(|v| v as f64) }
            })
            .collect(),
        ..Default::default()
    })
}

/// Writes a UFO 2, as FontForge's "UFO 2" output does: the UFO 3 is
/// written, then taken down a version. Only the default layer is kept,
/// glyphs become GLIF format 1 (anchors as one-point `move` contours, no
/// identifiers, guidelines or images), kerning groups take the `@MMK_L_` /
/// `@MMK_R_` names UFO 2 tools use, and UFO 3-only font info is dropped.
pub fn save_ufo2(font: &Font, path: &Path) -> Result<(), SaveError> {
    save(font, path)?;
    let io = |e: std::io::Error| SaveError::Write(e.to_string());
    let layers: Vec<String> = std::fs::read_dir(path).map_err(io)?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("glyphs.")).collect();
    layers.iter().try_for_each(|l| std::fs::remove_dir_all(path.join(l))).map_err(io)?;
    let _ = std::fs::remove_file(path.join("layercontents.plist"));
    let _ = std::fs::remove_dir_all(path.join("images"));
    let _ = std::fs::remove_dir_all(path.join("data"));
    let set_plist = |name: &str, f: &dyn Fn(&mut plist::Dictionary)| -> Result<(), SaveError> {
        let file = path.join(name);
        if !file.exists() {
            return Ok(());
        }
        let mut v = plist::Value::from_file(&file).map_err(|e| SaveError::Write(e.to_string()))?;
        if let Some(d) = v.as_dictionary_mut() {
            f(d);
        }
        v.to_file_xml(&file).map_err(|e| SaveError::Write(e.to_string()))
    };
    set_plist("metainfo.plist", &|d| drop(d.insert("formatVersion".into(), plist::Value::Integer(2.into()))))?;
    set_plist("fontinfo.plist", &|d| {
        let gone: Vec<String> = d.keys().filter(|k| k.starts_with("woff") || ["guidelines", "openTypeGaspRangeRecords", "openTypeNameRecords"].contains(&k.as_str())).cloned().collect();
        gone.iter().for_each(|k| drop(d.remove(k)));
    })?;
    let rename = |n: &str| n.replacen("public.kern1.", "@MMK_L_", 1).replacen("public.kern2.", "@MMK_R_", 1);
    set_plist("groups.plist", &|d| {
        let renamed: plist::Dictionary = std::mem::take(d).into_iter().map(|(k, v)| (rename(&k), v)).collect();
        *d = renamed;
    })?;
    set_plist("kerning.plist", &|d| {
        let renamed: plist::Dictionary = std::mem::take(d)
            .into_iter()
            .map(|(k, v)| {
                let v = match v {
                    plist::Value::Dictionary(inner) => plist::Value::Dictionary(inner.into_iter().map(|(k, v)| (rename(&k), v)).collect()),
                    other => other,
                };
                (rename(&k), v)
            })
            .collect();
        *d = renamed;
    })?;
    let glyphs = path.join("glyphs");
    std::fs::read_dir(&glyphs).map_err(io)?.filter_map(|e| e.ok()).filter(|e| e.path().extension().is_some_and(|x| x == "glif")).try_for_each(|e| {
        let text = std::fs::read_to_string(e.path())?;
        std::fs::write(e.path(), glif_v1(&text))
    }).map_err(io)?;
    Ok(())
}

/// GLIF 2 text as GLIF 1.
fn glif_v1(text: &str) -> String {
    let attr = |line: &str, name: &str| line.split(&format!(" {name}=\"")).nth(1).and_then(|r| r.split('"').next()).map(str::to_string);
    let strip_ids = |line: &str| match line.find(" identifier=\"") {
        Some(i) => {
            let rest = &line[i + 13..];
            format!("{}{}", &line[..i], &rest[rest.find('"').map_or(0, |j| j + 1)..])
        }
        None => line.to_string(),
    };
    let mut anchors = Vec::new();
    let mut out: Vec<String> = Vec::new();
    text.lines().for_each(|l| {
        let t = l.trim_start();
        if t.starts_with("<anchor ") {
            anchors.push(format!("    <contour>\n      <point x=\"{}\" y=\"{}\" type=\"move\" name=\"{}\"/>\n    </contour>", attr(t, "x").unwrap_or_default(), attr(t, "y").unwrap_or_default(), attr(t, "name").unwrap_or_default()));
        } else if !t.starts_with("<guideline ") && !t.starts_with("<image ") {
            out.push(strip_ids(&l.replacen("format=\"2\"", "format=\"1\"", 1)));
        }
    });
    if !anchors.is_empty() {
        match out.iter().position(|l| l.trim_start().starts_with("</outline>")) {
            Some(i) => anchors.into_iter().rev().for_each(|a| out.insert(i, a)),
            None => {
                let at = out.iter().position(|l| l.trim_start().starts_with("</glyph>") || l.trim_start().starts_with("<lib>")).unwrap_or(out.len());
                let block = std::iter::once("  <outline>".to_string()).chain(anchors).chain(["  </outline>".to_string()]);
                out.splice(at..at, block);
            }
        }
    }
    out.join("\n") + "\n"
}
