//! OpenType features: checking `features.fea` with fea-rs, and building an
//! in-memory font the preview shapes with harfrust.
//!
//! The kerning in the model is written out as a generated `kern` feature, as
//! fontc's feature writer does, so the preview shows kerning edits without
//! an export. fea-rs 2.0 pins write-fonts 0.55; its compiled tables cross
//! into this crate as raw bytes only, so the older copy stays inside it.

use std::collections::BTreeMap;

use read_fonts::types::GlyphId;
use read_fonts::{FontRef, TableProvider, TopLevelTable};
use write_fonts::FontBuilder;
use write_fonts::tables::cmap::Cmap;
use write_fonts::tables::glyf::{GlyfLocaBuilder, Glyph as WGlyph, SimpleGlyph};
use write_fonts::tables::head::Head;
use write_fonts::tables::hhea::Hhea;
use write_fonts::tables::hmtx::{Hmtx, LongMetric};
use write_fonts::tables::maxp::Maxp;

use crate::font::{Font, Source};
use crate::kerning::{LEFT_PREFIX, RIGHT_PREFIX};
use crate::outline::PathEl;

/// One problem fea-rs reported, with its 1-based line in `features.fea`.
/// Problems in the generated kerning code have no line.
#[derive(Clone, Debug, PartialEq)]
pub struct FeaProblem {
    pub line: Option<usize>,
    pub message: String,
    pub error: bool,
}

/// A feature found in the compiled tables, for the Features screen.
#[derive(Clone, Debug, PartialEq)]
pub struct FeatureSummary {
    pub tag: String,
    pub table: &'static str,
    pub lookups: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Compiled {
    pub problems: Vec<FeaProblem>,
    pub features: Vec<FeatureSummary>,
    /// GSUB, GPOS and GDEF, as compiled; empty when compilation failed.
    tables: Vec<([u8; 4], Vec<u8>)>,
}

/// Escapes a glyph name for feature code.
fn glyph(name: &str) -> String {
    format!("\\{name}")
}

/// A feature-code class name for a kerning group.
fn class(key: &str, index: usize) -> String {
    let short = key.strip_prefix(LEFT_PREFIX).map(|n| ("kern1", n)).or_else(|| key.strip_prefix(RIGHT_PREFIX).map(|n| ("kern2", n)));
    let (side, name) = short.unwrap_or(("kern", key));
    let clean: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '.' { c } else { '_' }).collect();
    format!("@{side}_{clean}_{index}")
}

/// Feature code for the model's kerning: groups as classes, then glyph
/// pairs, exceptions (`enum pos`) and class pairs, in that order so the
/// more specific pairs win.
pub fn kern_feature(font: &Font) -> String {
    let k = &font.kerning;
    if k.is_empty() {
        return String::new();
    }
    let present = |n: &str| font.index_of(n).is_some();
    let names: BTreeMap<&str, String> = k.groups().keys().enumerate().map(|(i, g)| (g.as_str(), class(g, i))).collect();
    let mut out = String::new();
    k.groups().iter().for_each(|(g, members)| {
        let members: Vec<String> = members.iter().filter(|m| present(m)).map(|m| glyph(m)).collect();
        if !members.is_empty() {
            out.push_str(&format!("{} = [{}];\n", names[g.as_str()], members.join(" ")));
        }
    });
    let side = |key: &str| -> Option<(String, bool)> {
        match names.get(key) {
            Some(c) => k.groups().get(key).is_some_and(|m| m.iter().any(|x| present(x))).then(|| (c.clone(), true)),
            None => present(key).then(|| (glyph(key), false)),
        }
    };
    let mut rules: [Vec<String>; 3] = Default::default();
    k.pairs().iter().for_each(|((l, r), v)| {
        let (Some((l, lc)), Some((r, rc))) = (side(l), side(r)) else { return };
        let v = v.round() as i32;
        match (lc, rc) {
            (false, false) => rules[0].push(format!("    pos {l} {r} {v};")),
            (true, true) => rules[2].push(format!("    pos {l} {r} {v};")),
            _ => rules[1].push(format!("    enum pos {l} {r} {v};")),
        }
    });
    out.push_str("feature kern {\n");
    rules.iter().flatten().for_each(|r| {
        out.push_str(r);
        out.push('\n');
    });
    out.push_str("} kern;\n");
    out
}

/// Compiles the font's feature code plus its kerning against its glyph
/// order. A `kern` feature written by hand replaces the generated one.
pub fn compile(font: &Font) -> Compiled {
    compile_text(font, &font.features)
}

/// Like `compile`, for feature code still being edited.
pub fn compile_text(font: &Font, features: &str) -> Compiled {
    use fea_rs::compile::{NopFeatureProvider, NopVariationInfo};
    let user = features.to_string();
    let generated = if user.contains("feature kern") { String::new() } else { kern_feature(font) };
    let text = format!("{user}\n{generated}");
    let user_end = user.len();
    let line_of = |offset: usize| (offset <= user_end).then(|| user[..offset.min(user_end)].matches('\n').count() + 1);
    let Ok(glyph_map) = fea_rs::GlyphMap::new(font.glyphs.iter().map(|g| g.name.as_str())) else {
        return Compiled { problems: vec![FeaProblem { line: None, message: "glyph names repeat".into(), error: true }], ..Default::default() };
    };
    let (tree, parse_diags) = fea_rs::parse::parse_string(text.as_str());
    let to_problems = |set: &fea_rs::DiagnosticSet| -> Vec<FeaProblem> {
        set.diagnostics()
            .iter()
            .map(|d| FeaProblem {
                line: line_of(d.message.span.range().start),
                message: d.message.text.clone(),
                error: d.level == fea_rs::Level::Error,
            })
            .collect()
    };
    let mut problems = to_problems(&parse_diags);
    if parse_diags.has_errors() {
        return Compiled { problems, ..Default::default() };
    }
    // Compilation assumes a validated tree: it panics on unknown glyphs.
    let validation = fea_rs::compile::validate::<NopVariationInfo>(&tree, &glyph_map, None);
    problems.extend(to_problems(&validation));
    if validation.has_errors() {
        return Compiled { problems, ..Default::default() };
    }
    let result = fea_rs::compile::compile::<NopVariationInfo, NopFeatureProvider>(&tree, &glyph_map, None, None, Default::default());
    let compilation = match result {
        Ok((compilation, warnings)) => {
            problems.extend(to_problems(&warnings));
            compilation
        }
        Err(errors) => {
            problems.extend(to_problems(&errors));
            return Compiled { problems, ..Default::default() };
        }
    };
    let Ok(bytes) = compilation.to_binary(&glyph_map) else {
        problems.push(FeaProblem { line: None, message: "compiled tables could not be assembled".into(), error: true });
        return Compiled { problems, ..Default::default() };
    };
    let tables = FontRef::new(&bytes)
        .map(|f| {
            [*b"GSUB", *b"GPOS", *b"GDEF"]
                .into_iter()
                .filter_map(|t| f.data_for_tag(read_fonts::types::Tag::new(&t)).map(|d| (t, d.as_bytes().to_vec())))
                .collect()
        })
        .unwrap_or_default();
    let features = FontRef::new(&bytes).map(|f| summarize(&f)).unwrap_or_default();
    Compiled { problems, features, tables }
}

/// Feature tags in GSUB and GPOS with how many lookups each uses.
pub fn summarize(font: &FontRef) -> Vec<FeatureSummary> {
    let mut out: Vec<FeatureSummary> = Vec::new();
    let mut add = |table: &'static str, list: Option<read_fonts::tables::layout::FeatureList>| {
        let Some(list) = list else { return };
        list.feature_records().iter().for_each(|r| {
            let tag = r.feature_tag().to_string();
            let lookups = r.feature(list.offset_data()).map_or(0, |f| f.lookup_list_indices().len());
            match out.iter_mut().find(|s| s.tag == tag && s.table == table) {
                Some(s) => s.lookups = s.lookups.max(lookups),
                None => out.push(FeatureSummary { tag, table, lookups }),
            }
        });
    };
    add("GSUB", font.gsub().ok().and_then(|t| t.feature_list().ok()));
    add("GPOS", font.gpos().ok().and_then(|t| t.feature_list().ok()));
    out
}

/// Converts an outline to a kurbo path with quadratic curves only, since
/// `glyf` cannot hold cubics.
fn quadratic_path(els: &[PathEl]) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    let mut last = kurbo::Point::ZERO;
    let p = |x: f32, y: f32| kurbo::Point::new(x as f64, y as f64);
    els.iter().for_each(|el| match *el {
        PathEl::MoveTo(x, y) => {
            last = p(x, y);
            path.move_to(last);
        }
        PathEl::LineTo(x, y) => {
            last = p(x, y);
            path.line_to(last);
        }
        PathEl::QuadTo(a, b, x, y) => {
            last = p(x, y);
            path.quad_to(p(a, b), last);
        }
        PathEl::CubicTo(a, b, c, d, x, y) => {
            let cubic = kurbo::CubicBez::new(last, p(a, b), p(c, d), p(x, y));
            cubic.to_quads(1.0).for_each(|(_, _, q)| path.quad_to(q.p1, q.p2));
            last = p(x, y);
        }
        PathEl::Close => path.close_path(),
    });
    path
}

/// Builds a font from the model for shaping: outlines with components
/// resolved, metrics, cmap, and layout tables. UFO sources get features and
/// kerning compiled with fea-rs; binary sources keep their own layout
/// tables, so kerning edits in a binary show only after Save as UFO.
pub fn preview_font(font: &Font) -> Result<Vec<u8>, String> {
    let mut builder = GlyfLocaBuilder::new();
    let glyphs: Vec<WGlyph> = (0..font.glyphs.len())
        .map(|i| {
            let path = quadratic_path(&font.outline(i));
            match SimpleGlyph::from_bezpath(&path) {
                Ok(g) => WGlyph::Simple(g),
                Err(_) => WGlyph::Empty,
            }
        })
        .collect();
    glyphs.iter().try_for_each(|g| builder.add_glyph(g).map(|_| ())).map_err(|e| e.to_string())?;
    let (glyf, loca, loca_format) = builder.build();
    let info = &font.info;
    let metrics: Vec<LongMetric> = font
        .glyphs
        .iter()
        .zip(&glyphs)
        .map(|(g, w)| LongMetric { advance: g.advance.max(0.0).round() as u16, side_bearing: w.bbox().map_or(0, |b| b.x_min) })
        .collect();
    let head = Head { units_per_em: info.units_per_em.round() as u16, index_to_loc_format: loca_format as i16, magic_number: 0x5F0F3CF5, ..Default::default() };
    let hhea = Hhea {
        ascender: (info.hhea_ascender.round() as i16).into(),
        descender: (info.hhea_descender.round() as i16).into(),
        line_gap: (info.hhea_line_gap.round() as i16).into(),
        advance_width_max: metrics.iter().map(|m| m.advance).max().unwrap_or(0).into(),
        caret_slope_rise: 1,
        number_of_h_metrics: metrics.len() as u16,
        ..Default::default()
    };
    let cmap = Cmap::from_mappings(
        font.glyphs.iter().enumerate().flat_map(|(i, g)| g.unicodes.iter().map(move |c| (*c, GlyphId::new(i as u32)))),
    )
    .map_err(|e| e.to_string())?;
    let mut fb = FontBuilder::new();
    fb.add_table(&glyf)
        .and_then(|b| b.add_table(&loca))
        .and_then(|b| b.add_table(&head))
        .and_then(|b| b.add_table(&hhea))
        .and_then(|b| b.add_table(&Hmtx { h_metrics: metrics, left_side_bearings: Vec::new() }))
        .and_then(|b| b.add_table(&Maxp::new(font.glyphs.len() as u16)))
        .and_then(|b| b.add_table(&cmap))
        .map_err(|e| e.to_string())?;
    match &font.source {
        Source::Binary { data } => {
            let src = FontRef::new(data).map_err(|e| e.to_string())?;
            [read_fonts::tables::gsub::Gsub::TAG, read_fonts::tables::gpos::Gpos::TAG, read_fonts::tables::gdef::Gdef::TAG, read_fonts::types::Tag::new(b"kern")]
                .into_iter()
                .for_each(|t| {
                    if let Some(d) = src.data_for_tag(t) {
                        fb.add_raw(t, d.as_bytes().to_vec());
                    }
                });
        }
        Source::Ufo(_) | Source::Imported => compile(font).tables.into_iter().for_each(|(t, d)| {
            fb.add_raw(read_fonts::types::Tag::new(&t), d);
        }),
    }
    Ok(fb.build())
}

/// One shaped glyph: index into the font's glyphs and its position in
/// font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub glyph: usize,
    pub x: f32,
    pub y: f32,
}

/// A built preview font ready to shape text.
pub struct Shaper {
    font: harfrust::Font,
}

impl Shaper {
    pub fn new(bytes: Vec<u8>) -> Option<Shaper> {
        harfrust::Font::new(bytes, 0).map(|font| Shaper { font })
    }

    /// Shapes `text` with features given as `("liga", false)` switches.
    /// Returns the placed glyphs and the run's advance.
    pub fn shape(&self, text: &str, features: &[(&str, bool)]) -> (Vec<Placed>, f32) {
        let shaper = harfrust::ShaperFont::new(&self.font);
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let feats: Vec<harfrust::Feature> =
            features.iter().filter_map(|(tag, on)| format!("{}{tag}", if *on { "+" } else { "-" }).parse().ok()).collect();
        if harfrust::shape(&shaper, &mut buffer, harfrust::ShapeOptions::new().features(&feats)).is_err() {
            return (Vec::new(), 0.0);
        }
        let mut x = 0.0;
        let placed = buffer
            .glyph_infos()
            .iter()
            .zip(buffer.glyph_positions())
            .map(|(info, pos)| {
                let p = Placed { glyph: info.glyph_id as usize, x: x + pos.x_offset as f32, y: pos.y_offset as f32 };
                x += pos.x_advance as f32;
                p
            })
            .collect();
        (placed, x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn features_compile_and_preview_shapes_with_kerning_and_ligatures() {
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-layout", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ufo = dir.join("G.ufo");
        crate::save_ufo(&crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap(), &ufo).unwrap();
        let mut doc = crate::Document::new(crate::open(&ufo).unwrap());

        // A broken rule is reported on its own line.
        doc.set_features("languagesystem DFLT dflt;\nfeature liga {\n    sub f i by nosuchglyph;\n} liga;\n".into());
        let c = compile(&doc.font);
        assert!(c.problems.iter().any(|p| p.error && p.line == Some(3)), "{:?}", c.problems);

        // Georgia has an fi ligature glyph; a real rule compiles.
        let fi = ["fi", "f_i", "uniFB01"].into_iter().find(|n| doc.font.index_of(n).is_some()).expect("Georgia has an fi ligature");
        doc.set_features(format!("languagesystem DFLT dflt;\nfeature liga {{\n    sub f i by {fi};\n}} liga;\n"));
        doc.set_kerning("T", "o", Some(-200.0));
        let c = compile(&doc.font);
        assert!(c.problems.iter().all(|p| !p.error), "{:?}", c.problems);
        assert!(c.features.iter().any(|f| f.tag == "liga") && c.features.iter().any(|f| f.tag == "kern"));

        let shaper = Shaper::new(preview_font(&doc.font).unwrap()).unwrap();
        let (fine, _) = shaper.shape("fi", &[("liga", true)]);
        assert_eq!(fine.len(), 1);
        assert_eq!(fine[0].glyph, doc.font.index_of(fi).unwrap());
        let (off, _) = shaper.shape("fi", &[("liga", false)]);
        assert_eq!(off.len(), 2);
        let (to, _) = shaper.shape("To", &[]);
        let t_adv = doc.font.glyph("T").unwrap().advance;
        assert_eq!(to[1].x, t_adv - 200.0, "kerning from the model applies");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
