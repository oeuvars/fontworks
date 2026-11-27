//! TrueType and OpenType binaries: read through read-fonts and skrifa, saved
//! back through write-fonts.
//!
//! Saving rebuilds only `glyf`, `loca`, `hmtx`, `hhea`, `head` and `maxp`, and
//! copies every other table byte for byte. Glyphs not edited since opening
//! are copied with their instructions intact. This is why TTF saving uses
//! write-fonts and not fontc: fontc compiles from sources and would drop
//! hinting, `GPOS`, `GSUB` and any table it does not generate.

use std::path::Path;

use read_fonts::tables::glyf::{Anchor, Glyph as GlyfGlyph};
use read_fonts::types::GlyphId;
use read_fonts::{FontRef, TableProvider};
use skrifa::MetadataProvider;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::prelude::{LocationRef, Size};
use write_fonts::FontBuilder;
use write_fonts::from_obj::{FromTableRef, ToOwnedTable};
use write_fonts::tables::glyf::{
    Bbox, Component as WComponent, ComponentFlags, CompositeGlyph, GlyfLocaBuilder, Glyph as WGlyph, SimpleGlyph,
};
use write_fonts::tables::hmtx::{Hmtx, LongMetric};
use write_fonts::types::F2Dot14;

use crate::font::{Component, Font, Format, Glyph, Metrics, Source};
use crate::outline::{Contour, Point, PointType, infer_smooth};
use crate::{LoadError, SaveError};

pub(crate) fn load(path: &Path, data: Vec<u8>) -> Result<Font, LoadError> {
    let font = FontRef::new(&data)?;
    let os2 = font.os2().ok();
    let metrics = Metrics {
        units_per_em: font.head()?.units_per_em() as f32,
        ascender: os2.as_ref().map_or(font.hhea()?.ascender().to_i16(), |o| o.s_typo_ascender()) as f32,
        descender: os2.as_ref().map_or(font.hhea()?.descender().to_i16(), |o| o.s_typo_descender()) as f32,
        x_height: os2.as_ref().and_then(|o| o.sx_height()).unwrap_or(0) as f32,
        cap_height: os2.as_ref().and_then(|o| o.s_cap_height()).unwrap_or(0) as f32,
    };
    let name = |id: u16| {
        let table = font.name().ok()?;
        table
            .name_record()
            .iter()
            .filter(|r| r.name_id().to_u16() == id)
            .find_map(|r| r.string(table.string_data()).ok())
            .map(|s| s.chars().collect::<String>())
    };
    let family = name(16).or_else(|| name(1)).unwrap_or_default();
    let style = name(17).or_else(|| name(2)).unwrap_or_default();

    let count = font.maxp()?.num_glyphs() as u32;
    let post = font.post().ok();
    let mut names: Vec<String> = (0..count)
        .map(|gid| {
            post.as_ref()
                .and_then(|p| p.glyph_name(read_fonts::types::GlyphId16::new(gid as u16)))
                .filter(|n| !n.is_empty())
                .map_or_else(|| format!("glyph{gid:05}"), str::to_string)
        })
        .collect();
    // Glyph names must be unique; broken post tables repeat them.
    let mut seen = std::collections::HashSet::new();
    names.iter_mut().enumerate().for_each(|(gid, n)| {
        if !seen.insert(n.clone()) {
            *n = format!("{n}.{gid}");
            seen.insert(n.clone());
        }
    });

    let mut unicodes: Vec<Vec<char>> = vec![Vec::new(); count as usize];
    font.charmap().mappings().for_each(|(cp, gid)| {
        if let (Some(c), Some(slot)) = (char::from_u32(cp), unicodes.get_mut(gid.to_u32() as usize)) {
            slot.push(c);
        }
    });
    unicodes.iter_mut().for_each(|u| u.sort());

    let hmtx = font.hmtx()?;
    let glyf = font.glyf().ok().zip(font.loca(None).ok());
    let outlines = font.outline_glyphs();
    let glyphs = (0..count)
        .map(|gid| {
            let id = GlyphId::new(gid);
            let (contours, components) = match &glyf {
                Some((glyf, loca)) => match loca.get_glyf(id, glyf)? {
                    None => (Vec::new(), Vec::new()),
                    Some(GlyfGlyph::Simple(simple)) => (simple_contours(&simple), Vec::new()),
                    Some(GlyfGlyph::Composite(comp)) => (
                        Vec::new(),
                        comp.components()
                            .map(|c| {
                                let t = c.transform;
                                let (dx, dy) = match c.anchor {
                                    Anchor::Offset { x, y } => (x as f32, y as f32),
                                    // Point-matched anchors are rare; untouched glyphs keep them on save.
                                    Anchor::Point { .. } => (0.0, 0.0),
                                };
                                Component {
                                    base: names.get(c.glyph.to_u32() as usize).cloned().unwrap_or_default(),
                                    transform: [t.xx.to_f32(), t.yx.to_f32(), t.xy.to_f32(), t.yy.to_f32(), dx, dy],
                                }
                            })
                            .collect(),
                    ),
                },
                None => (cff_contours(&outlines, id), Vec::new()),
            };
            Ok(Glyph {
                name: names[gid as usize].clone(),
                unicodes: std::mem::take(&mut unicodes[gid as usize]),
                advance: hmtx.advance(id).unwrap_or(0) as f32,
                contours,
                components,
                edited: false,
            })
        })
        .collect::<Result<Vec<_>, read_fonts::ReadError>>()?;
    let format = if glyf.is_some() { Format::TrueType } else { Format::Cff };
    Ok(Font::new(family, style, metrics, glyphs, path.to_path_buf(), format, Source::Binary { data }))
}

fn simple_contours(simple: &read_fonts::tables::glyf::SimpleGlyph) -> Vec<Contour> {
    let points: Vec<_> = simple.points().collect();
    let mut start = 0;
    simple
        .end_pts_of_contours()
        .iter()
        .map(|e| {
            let end = e.get() as usize;
            let slice = &points[start..=end.min(points.len().saturating_sub(1))];
            start = end + 1;
            let n = slice.len();
            let mut contour = Contour {
                points: (0..n)
                    .map(|i| {
                        let p = slice[i];
                        let typ = match (p.on_curve, slice[(i + n - 1) % n].on_curve) {
                            (false, _) => PointType::OffCurve,
                            (true, true) => PointType::Line,
                            (true, false) => PointType::QCurve,
                        };
                        Point::new(p.x as f32, p.y as f32, typ)
                    })
                    .collect(),
            };
            infer_smooth(&mut contour);
            contour
        })
        .collect()
}

/// Collects CFF outlines into UFO-style cubic contours.
#[derive(Default)]
struct ContourPen {
    contours: Vec<Contour>,
}

impl ContourPen {
    fn push(&mut self, x: f32, y: f32, typ: PointType) {
        if let Some(c) = self.contours.last_mut() {
            c.points.push(Point::new(x, y, typ));
        }
    }
}

impl OutlinePen for ContourPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.contours.push(Contour { points: vec![Point::new(x, y, PointType::Line)] });
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.push(x, y, PointType::Line);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.push(cx0, cy0, PointType::OffCurve);
        self.push(x, y, PointType::QCurve);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.push(cx0, cy0, PointType::OffCurve);
        self.push(cx1, cy1, PointType::OffCurve);
        self.push(x, y, PointType::Curve);
    }
    fn close(&mut self) {
        // The pen repeats the start point at the end of a closed contour; the
        // UFO model closes implicitly, so the duplicate carries the segment type.
        if let Some(c) = self.contours.last_mut()
            && c.points.len() > 1
        {
            let (first, last) = (c.points[0], c.points[c.points.len() - 1]);
            if first.x == last.x && first.y == last.y {
                c.points[0].typ = last.typ;
                c.points.pop();
            }
        }
    }
}

fn cff_contours(outlines: &skrifa::outline::OutlineGlyphCollection, id: GlyphId) -> Vec<Contour> {
    let mut pen = ContourPen::default();
    if let Some(g) = outlines.get(id) {
        let _ = g.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut pen);
    }
    pen.contours.iter_mut().for_each(infer_smooth);
    pen.contours
}

pub(crate) fn save(font: &Font) -> Result<Vec<u8>, SaveError> {
    let Source::Binary { data } = &font.source else { return Err(SaveError::NotBinary) };
    if font.format != Format::TrueType {
        return Err(SaveError::CffNotWritable);
    }
    let src = FontRef::new(data)?;
    let (glyf, loca) = (src.glyf()?, src.loca(None)?);

    let built: Vec<WGlyph> = font
        .glyphs
        .iter()
        .enumerate()
        .map(|(gid, g)| {
            let original = loca.get_glyf(GlyphId::new(gid as u32), &glyf)?;
            if !g.edited {
                return Ok(original.map_or(WGlyph::Empty, |o| WGlyph::from_table_ref(&o)));
            }
            if !g.contours.is_empty() && !g.components.is_empty() {
                return Err(SaveError::MixedGlyph(g.name.clone()));
            }
            if !g.components.is_empty() {
                return composite(font, g);
            }
            if g.contours.is_empty() {
                return Ok(WGlyph::Empty);
            }
            if g.contours.iter().flat_map(|c| &c.points).any(|p| p.typ == PointType::Curve) {
                return Err(SaveError::Cubic(g.name.clone()));
            }
            let mut simple = SimpleGlyph {
                contours: g
                    .contours
                    .iter()
                    .map(|c| {
                        c.points
                            .iter()
                            .map(|p| read_fonts::tables::glyf::CurvePoint::new(p.x.round() as i16, p.y.round() as i16, p.on_curve()))
                            .collect::<Vec<_>>()
                            .into()
                    })
                    .collect(),
                ..Default::default()
            };
            // Hints stay valid while the point structure is unchanged.
            if let Some(GlyfGlyph::Simple(o)) = &original
                && o.num_points() == g.point_count()
            {
                simple.instructions = o.instructions().to_vec();
            }
            simple.recompute_bounding_box();
            Ok(WGlyph::Simple(simple))
        })
        .collect::<Result<_, SaveError>>()?;

    let mut builder = GlyfLocaBuilder::new();
    built.iter().try_for_each(|g| builder.add_glyph(g).map(|_| ()))?;
    let (new_glyf, new_loca, loca_format) = builder.build();

    let bbox_of = |g: &WGlyph| g.bbox();
    let metrics: Vec<LongMetric> = font
        .glyphs
        .iter()
        .zip(&built)
        .map(|(g, w)| LongMetric { advance: g.advance.round() as u16, side_bearing: bbox_of(w).map_or(0, |b| b.x_min) })
        .collect();
    let hmtx = Hmtx { h_metrics: metrics.clone(), left_side_bearings: Vec::new() };

    let mut hhea: write_fonts::tables::hhea::Hhea = src.hhea()?.to_owned_table();
    hhea.number_of_h_metrics = metrics.len() as u16;
    hhea.advance_width_max = metrics.iter().map(|m| m.advance).max().unwrap_or(0).into();
    let extents: Vec<(i16, i16, i16)> = metrics
        .iter()
        .zip(&built)
        .filter_map(|(m, w)| bbox_of(w).map(|b| (b.x_min, m.advance as i16 - b.x_max, b.x_max)))
        .collect();
    hhea.min_left_side_bearing = extents.iter().map(|e| e.0).min().unwrap_or(0).into();
    hhea.min_right_side_bearing = extents.iter().map(|e| e.1).min().unwrap_or(0).into();
    hhea.x_max_extent = extents.iter().map(|e| e.2).max().unwrap_or(0).into();

    let mut head: write_fonts::tables::head::Head = src.head()?.to_owned_table();
    head.index_to_loc_format = loca_format as i16;
    if let Some(b) = built.iter().filter_map(bbox_of).reduce(Bbox::union) {
        (head.x_min, head.y_min, head.x_max, head.y_max) = (b.x_min, b.y_min, b.x_max, b.y_max);
    }

    let mut maxp: write_fonts::tables::maxp::Maxp = src.maxp()?.to_owned_table();
    if maxp.max_points.is_some() {
        let simple = built.iter().filter_map(|g| match g {
            WGlyph::Simple(s) => Some(s),
            _ => None,
        });
        let (pts, cts) = simple.fold((0u16, 0u16), |(p, c), s| {
            (p.max(s.contours.iter().map(|c| c.len()).sum::<usize>() as u16), c.max(s.contours.len() as u16))
        });
        maxp.max_points = Some(pts.max(maxp.max_points.unwrap_or(0)));
        maxp.max_contours = Some(cts.max(maxp.max_contours.unwrap_or(0)));
    }

    let bytes = FontBuilder::new()
        .add_table(&new_glyf)?
        .add_table(&new_loca)?
        .add_table(&hmtx)?
        .add_table(&hhea)?
        .add_table(&head)?
        .add_table(&maxp)?
        .copy_missing_tables(src)
        .build();
    Ok(bytes)
}

fn composite(font: &Font, g: &Glyph) -> Result<WGlyph, SaveError> {
    let comps = g.components.iter().map(|c| {
        let gid = font.index_of(&c.base).ok_or_else(|| SaveError::MissingBase(c.base.clone()))?;
        let [xx, xy, yx, yy, dx, dy] = c.transform;
        let transform = read_fonts::tables::glyf::Transform {
            xx: F2Dot14::from_f32(xx),
            yx: F2Dot14::from_f32(xy),
            xy: F2Dot14::from_f32(yx),
            yy: F2Dot14::from_f32(yy),
        };
        let anchor = Anchor::Offset { x: dx.round() as i16, y: dy.round() as i16 };
        // Base bounds moved by the offset; scaled components are rare enough
        // that their box is only approximate here.
        let bbox = font.bounds(gid).map_or(Bbox::default(), |(a, b, c, d)| Bbox {
            x_min: (a + dx).round() as i16,
            y_min: (b + dy).round() as i16,
            x_max: (c + dx).round() as i16,
            y_max: (d + dy).round() as i16,
        });
        Ok((WComponent::new(GlyphId::new(gid as u32), anchor, transform, ComponentFlags::default()), bbox))
    });
    let comps: Vec<_> = comps.collect::<Result<_, SaveError>>()?;
    let mut iter = comps.into_iter();
    let (first, bbox) = iter.next().expect("caller checked components");
    let mut glyph = CompositeGlyph::new(first, bbox);
    iter.for_each(|(c, b)| glyph.add_component(c, b));
    Ok(WGlyph::Composite(glyph))
}
