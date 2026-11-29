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

use crate::font::{Component, Font, Format, Glyph, Source};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::outline::{Contour, Point, PointType, infer_smooth};
use crate::{LoadError, SaveError};

pub(crate) fn load(path: &Path, data: Vec<u8>) -> Result<Font, LoadError> {
    let font = FontRef::new(&data)?;
    let os2 = font.os2().ok();
    let hhea = font.hhea()?;
    let name = |id: u16| {
        let table = font.name().ok()?;
        table
            .name_record()
            .iter()
            .filter(|r| r.name_id().to_u16() == id)
            .find_map(|r| r.string(table.string_data()).ok())
            .map(|s| s.chars().collect::<String>())
    };
    let o = |f: &dyn Fn(&read_fonts::tables::os2::Os2) -> f32, fallback: f32| os2.as_ref().map_or(fallback, f);
    let (asc, desc) = (hhea.ascender().to_i16() as f32, hhea.descender().to_i16() as f32);
    let version = name(5).map_or("1.000".to_string(), |v| {
        // "Version 2.104; build 3" → "2.104"
        v.trim_start_matches("Version ").split([';', ' ']).next().unwrap_or("1.000").to_string()
    });
    let info = Info {
        family: name(16).or_else(|| name(1)).unwrap_or_default(),
        style: name(17).or_else(|| name(2)).unwrap_or_default(),
        version,
        postscript_name: name(6).unwrap_or_default(),
        designer: name(9).unwrap_or_default(),
        copyright: name(0).unwrap_or_default(),
        license: name(13).unwrap_or_default(),
        weight_class: o(&|o| o.us_weight_class() as f32, 400.0),
        units_per_em: font.head()?.units_per_em() as f32,
        typo_ascender: o(&|o| o.s_typo_ascender() as f32, asc),
        typo_descender: o(&|o| o.s_typo_descender() as f32, desc),
        typo_line_gap: o(&|o| o.s_typo_line_gap() as f32, 0.0),
        hhea_ascender: asc,
        hhea_descender: desc,
        hhea_line_gap: hhea.line_gap().to_i16() as f32,
        win_ascent: o(&|o| o.us_win_ascent() as f32, asc),
        win_descent: o(&|o| o.us_win_descent() as f32, -desc),
        cap_height: o(&|o| o.s_cap_height().unwrap_or(0) as f32, 0.0),
        x_height: o(&|o| o.sx_height().unwrap_or(0) as f32, 0.0),
        italic_angle: font.post().map_or(0.0, |p| p.italic_angle().to_f64() as f32),
        use_typo_metrics: o(&|o| f32::from(u8::from(o.fs_selection().bits() & (1 << 7) != 0)), 0.0) > 0.0,
        ps: cff_private(&font).unwrap_or_default(),
        vhea: font.vhea().ok().map(|v| [v.ascender().to_i16() as f32, v.descender().to_i16() as f32, v.line_gap().to_i16() as f32]),
    };
    let count = font.maxp()?.num_glyphs() as u32;
    // skrifa reads names from `post` or, for CFF fonts, the CFF charset,
    // and synthesizes `gidN` where neither has one.
    let glyph_names = font.glyph_names();
    let cid = cid_keyed(&font, count);
    let mut names: Vec<String> = match &cid {
        // CID 0 is the .notdef glyph, which compilers expect by that name.
        Some((_, cids, _)) => cids.iter().map(|c| if *c == 0 { ".notdef".to_string() } else { format!("cid{c:05}") }).collect(),
        None => (0..count).map(|gid| glyph_names.get(GlyphId::new(gid)).map_or_else(|| format!("glyph{gid:05}"), |n| n.as_str().to_string())).collect(),
    };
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
    let (vmtx, vorg) = (font.vmtx().ok(), font.vorg().ok());
    let glyf = font.glyf().ok().zip(font.loca(None).ok());
    let outlines = font.outline_glyphs();
    let mut stems = if glyf.is_none() { cff_stems(&font, count).unwrap_or_default() } else { Vec::new() };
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
                height: vmtx.as_ref().and_then(|v| v.advance(id)).map(f32::from),
                // VORG names the origin outright; otherwise the top bearing
                // sits above the glyph's yMax.
                vertical_origin: match (&vorg, &vmtx, &glyf) {
                    (Some(vorg), _, _) => Some(vorg.vertical_origin_y(id) as f32),
                    (None, Some(vmtx), Some((glyf, loca))) => {
                        let y_max = loca.get_glyf(id, glyf).ok().flatten().map_or(0, |g| g.y_max());
                        vmtx.side_bearing(id).map(|tsb| (tsb + y_max) as f32)
                    }
                    _ => None,
                },
                contours,
                components,
                stems: stems.get_mut(gid as usize).map(std::mem::take).unwrap_or_default(),
                edited: false,
                ..Default::default()
            })
        })
        .collect::<Result<Vec<_>, read_fonts::ReadError>>()?;
    let format = if glyf.is_some() { Format::TrueType } else { Format::Cff };
    // Shapers use the legacy `kern` table only when GPOS has no kerning.
    let vkerning = gpos_kerning(&font, &names, true);
    let programs = crate::hinting::Programs::read(&font);
    let anchors = gpos_anchors(&font, count as usize, info.x_height);
    let (math, base, jstf) = (crate::tables::read_math(&font, &names), crate::tables::read_base(&font), crate::jstf::read(&font, &names));
    let kerning = Some(gpos_kerning(&font, &names, false)).filter(|k| !k.is_empty()).unwrap_or_else(|| legacy_kerning(&font, &names));
    // Embedded strikes (EBDT/EBLC, bdat/bloc). A font with bitmaps and no
    // outlines (OTB) is read as a bitmap font.
    let chars: Vec<Option<char>> = glyphs.iter().map(|g| g.unicode()).collect();
    let embedded = crate::ebdt::read(&font, &names, &chars);
    if font.glyf().is_err() && font.cff().is_err() && font.cff2().is_err() && !embedded.is_empty() {
        let mut bitmap_font = crate::bitfonts::to_font(embedded.into_iter().map(|s| crate::bitfonts::Strike { family: info.family.clone(), ..s }).collect(), path)?;
        bitmap_font.info = Info { units_per_em: bitmap_font.info.units_per_em, ..info };
        return Ok(bitmap_font);
    }
    let layout = crate::ot_read::lookups(&font, &names);
    // FontForge's full name is the name table's (ID 4).
    let full_name = name(4);
    let pfed = font.table_data(read_fonts::types::Tag::new(b"PfEd")).map(|d| d.as_bytes().to_vec());
    let mut font = Font::new(info, String::new(), glyphs, path.to_path_buf(), format, Source::Binary { data }, kerning);
    embedded.into_iter().for_each(|s| {
        font.strikes.insert(s.ppem, s.glyphs.into_iter().map(|(n, _, b)| (n, b)).collect());
    });
    font.vkerning = vkerning;
    if let Some(full) = full_name {
        font.extra.lib.insert(format!("{}fullname", crate::ufo::ATTR_PREFIX), plist::Value::String(full));
    }
    font.programs = programs;
    font.glyphs.iter_mut().zip(anchors).for_each(|(g, a)| g.anchors = a);
    if let Some((_, _, fds)) = &cid {
        font.glyphs.iter_mut().zip(fds).for_each(|(g, fd)| g.fd = *fd);
    }
    font.cid = cid.map(|c| c.0);
    (font.math, font.base, font.jstf) = (math, base, jstf);
    if let Some(pfed) = pfed {
        crate::pfed::read(&pfed, &mut font);
    }
    // GSUB and GPOS as FontForge's lookups, so generating keeps them.
    if !layout.is_empty() {
        // Pairs kept as rules are not also kerning.
        layout.iter().filter(|l| l.kind == "gpos_pair" && l.features.iter().any(|(t, _)| t == "kern" || t == "vkrn")).flat_map(|l| &l.subtables).filter(|s| !s.kerning).for_each(|s| {
            s.rules.iter().for_each(|r| {
                if let crate::lookups::Rule::Pair { glyph, other, .. } = r {
                    let k = if s.vertical { &mut font.vkerning } else { &mut font.kerning };
                    k.set(glyph, other, None);
                }
            })
        });
        font.lookups = layout;
        crate::lookups::sync(&mut font);
    }
    Ok(font)
}

/// Anchors from GPOS mark-to-base lookups. GPOS keeps classes, not names,
/// so each class is named by where its marks attach: `top` when the mark
/// anchors sit above half the x-height, else `bottom`, numbered on repeats.
fn gpos_anchors(font: &FontRef, count: usize, x_height: f32) -> Vec<Vec<crate::font::Anchor>> {
    use read_fonts::tables::gpos::{MarkBasePos, PositionSubtables};
    let mut out: Vec<Vec<crate::font::Anchor>> = vec![Vec::new(); count];
    let Ok(gpos) = font.gpos() else { return out };
    let Ok(lookups) = gpos.lookup_list() else { return out };
    let mut used: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    lookups.lookups().iter().flatten().for_each(|lookup| {
        let Ok(PositionSubtables::MarkToBase(subs)) = lookup.subtables() else { return };
        subs.iter().flatten().for_each(|sub| {
            let MarkBasePos::Format1(sub) = sub else { return };
            let (Ok(mcov), Ok(bcov), Ok(marks), Ok(bases)) = (sub.mark_coverage(), sub.base_coverage(), sub.mark_array(), sub.base_array()) else { return };
            let classes = sub.mark_class_count() as usize;
            let mark_anchors: Vec<(u32, u16, (f32, f32))> = mcov
                .iter()
                .zip(marks.mark_records())
                .filter_map(|(g, r)| {
                    let a = r.mark_anchor(marks.offset_data()).ok()?;
                    Some((g.to_u32(), r.mark_class(), (a.x_coordinate() as f32, a.y_coordinate() as f32)))
                })
                .collect();
            let names: Vec<String> = (0..classes)
                .map(|c| {
                    let ys: Vec<f32> = mark_anchors.iter().filter(|m| m.1 as usize == c).map(|m| m.2.1).collect();
                    let above = ys.is_empty() || ys.iter().sum::<f32>() / ys.len() as f32 >= x_height / 2.0;
                    let stem = if above { "top" } else { "bottom" };
                    let n = used.entry(stem.to_string()).or_insert(0);
                    *n += 1;
                    if *n == 1 { stem.to_string() } else { format!("{stem}{}", *n - 1) }
                })
                .collect();
            mark_anchors.iter().for_each(|(g, c, (x, y))| {
                if let (Some(slot), Some(name)) = (out.get_mut(*g as usize), names.get(*c as usize)) {
                    slot.push(crate::font::Anchor { name: format!("_{name}"), x: *x, y: *y });
                }
            });
            bcov.iter().zip(bases.base_records().iter()).for_each(|(g, rec)| {
                let Ok(rec) = rec else { return };
                rec.base_anchors(bases.offset_data()).iter().enumerate().for_each(|(c, a)| {
                    if let (Some(Ok(a)), Some(slot), Some(name)) = (a, out.get_mut(g.to_u32() as usize), names.get(c)) {
                        slot.push(crate::font::Anchor { name: name.clone(), x: a.x_coordinate() as f32, y: a.y_coordinate() as f32 });
                    }
                });
            });
        });
    });
    out
}

/// Blue zones and stem snaps from a CFF font's Private DICT; for a
/// CID-keyed font, the first font dict's. StdHW and StdVW stand in where a
/// font has no snap lists.
fn cff_private(font: &FontRef) -> Option<crate::pshints::PsHints> {
    use read_fonts::FontRead;
    use read_fonts::ps::cff::dict::{Entry, entries};
    let data = font.table_data(read_fonts::types::Tag::new(b"CFF "))?;
    let bytes = data.as_bytes();
    let cff = read_fonts::ps::cff::v1::Cff::read(data).ok()?;
    let top = cff.top_dicts().get(0)?;
    let range = |dict: &[u8]| entries(dict, None).flatten().find_map(|e| if let Entry::PrivateDictRange(r) = e { Some(r) } else { None });
    let range = range(top).or_else(|| {
        let at = entries(top, None).flatten().find_map(|e| if let Entry::FdArrayOffset(o) = e { Some(o) } else { None })?;
        let fds = read_fonts::ps::cff::index::Index1::read(read_fonts::FontData::new(bytes.get(at..)?)).ok()?;
        range(fds.get(0)?)
    })?;
    let mut ps = crate::pshints::PsHints::default();
    let (mut std_h, mut std_v) = (None, None);
    let pairs = |b: &read_fonts::ps::Blues| b.values().iter().flat_map(|(lo, hi)| [lo.to_f32(), hi.to_f32()]).collect::<Vec<_>>();
    entries(bytes.get(range)?, None).flatten().for_each(|e| match e {
        Entry::BlueValues(b) => ps.blue_values = pairs(&b),
        Entry::OtherBlues(b) => ps.other_blues = pairs(&b),
        Entry::StemSnapH(s) => ps.stem_snap_h = s.values().iter().map(|v| v.to_f32()).collect(),
        Entry::StemSnapV(s) => ps.stem_snap_v = s.values().iter().map(|v| v.to_f32()).collect(),
        Entry::StdHw(v) => std_h = Some(v.to_f32()),
        Entry::StdVw(v) => std_v = Some(v.to_f32()),
        _ => {}
    });
    if ps.stem_snap_h.is_empty() {
        ps.stem_snap_h = std_h.into_iter().collect();
    }
    if ps.stem_snap_v.is_empty() {
        ps.stem_snap_v = std_v.into_iter().collect();
    }
    Some(ps)
}

/// For a CID-keyed CFF font: its registry, ordering and supplement, and
/// each glyph's CID from the charset (glyphs are named `cidNNNNN` after it,
/// the way AFDKO names them).
fn cid_keyed(font: &FontRef, count: u32) -> Option<(crate::font::Cid, Vec<u16>, Vec<Option<u16>>)> {
    use read_fonts::FontRead;
    use read_fonts::ps::cff::dict::{Entry, entries};
    let data = font.table_data(read_fonts::types::Tag::new(b"CFF "))?;
    let cff = read_fonts::ps::cff::v1::Cff::read(data).ok()?;
    let top = cff.top_dicts().get(0)?;
    let (registry, ordering, supplement) = entries(top, None).flatten().find_map(|e| match e {
        Entry::Ros { registry, ordering, supplement } => Some((registry, ordering, supplement)),
        _ => None,
    })?;
    let fref = read_fonts::ps::cff::CffFontRef::new(data.as_bytes(), 0, None).ok()?;
    let strings = cff.strings();
    let text = |sid: read_fonts::ps::Sid| {
        let bytes = match sid.resolve_standard() {
            Ok(b) => Some(b),
            Err(i) => strings.get(i),
        };
        bytes.map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
    };
    let charset = fref.charset()?;
    let cids = (0..count).map(|g| charset.string_id(GlyphId::new(g)).map_or(g as u16, |s| s.to_u16())).collect();
    // Font dict names from the FDArray, and which one each glyph uses.
    let fds = entries(top, None)
        .flatten()
        .find_map(|e| if let Entry::FdArrayOffset(o) = e { Some(o) } else { None })
        .and_then(|at| read_fonts::ps::cff::index::Index1::read(read_fonts::FontData::new(data.as_bytes().get(at..)?)).ok())
        .map_or_else(Vec::new, |index| {
            (0..index.count() as usize)
                .map(|i| index.get(i).and_then(|d| entries(d, None).flatten().find_map(|e| if let Entry::FontName(s) = e { Some(text(s)) } else { None })).unwrap_or_else(|| format!("FD {i}")))
                .collect()
        });
    let fd_of = (0..count).map(|g| fref.subfont_index(GlyphId::new(g)).map(|i| i as u16)).collect();
    Some((crate::font::Cid { registry: text(registry), ordering: text(ordering), supplement: supplement.to_f32() as i32, fds }, cids, fd_of))
}

/// Glyph pairs from format 0 subtables of the old `kern` table.
fn legacy_kerning(font: &FontRef, names: &[String]) -> Kerning {
    use read_fonts::tables::kern::SubtableKind;
    let Ok(kern) = font.kern() else { return Kerning::default() };
    let mut pairs = std::collections::BTreeMap::new();
    kern.subtables().flatten().filter(|s| s.is_horizontal() && !s.is_cross_stream() && !s.is_variable()).for_each(|s| {
        if let Ok(SubtableKind::Format0(t)) = s.kind() {
            t.pairs().iter().for_each(|p| {
                let (l, r) = (names.get(p.left().to_u32() as usize), names.get(p.right().to_u32() as usize));
                if let (Some(l), Some(r)) = (l, r)
                    && p.value() != 0
                {
                    pairs.entry((l.clone(), r.clone())).or_insert(p.value() as f32);
                }
            });
        }
    });
    Kerning::new(pairs, Default::default())
}

/// Pair kerning from the `kern` (or `vkrn`) feature's GPOS lookups, as UFO
/// pairs and groups. Format 1 subtables give glyph pairs; format 2 classes
/// become groups. Earlier subtables win, as they do when shaping. A class
/// whose glyphs already belong to another group is written out as glyph
/// pairs instead, since UFO allows one group per glyph and side.
fn gpos_kerning(font: &FontRef, names: &[String], vertical: bool) -> Kerning {
    use read_fonts::tables::gpos::{PairPos, PositionSubtables};
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    let Ok(gpos) = font.gpos() else { return Kerning::default() };
    let (Ok(features), Ok(lookups)) = (gpos.feature_list(), gpos.lookup_list()) else { return Kerning::default() };
    let wanted: BTreeSet<u16> = features
        .feature_records()
        .iter()
        .filter(|r| r.feature_tag() == read_fonts::types::Tag::new(if vertical { b"vkrn" } else { b"kern" }))
        .filter_map(|r| r.feature(features.offset_data()).ok())
        .flat_map(|f| f.lookup_list_indices().iter().map(|i| i.get()).collect::<Vec<_>>())
        .collect();
    let name = |g: u32| names.get(g as usize).cloned();
    let mut pairs: BTreeMap<(String, String), f32> = BTreeMap::new();
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // glyph -> group, per side
    let mut owner: [HashMap<String, String>; 2] = [HashMap::new(), HashMap::new()];
    let put = |pairs: &mut BTreeMap<(String, String), f32>, l: String, r: String, v: i16| {
        if v != 0 {
            pairs.entry((l, r)).or_insert(v as f32);
        }
    };
    // Turns a class into a group key, or `None` when its glyphs are split
    // across existing groups and must be kerned one by one.
    let mut claim = |side: usize, members: &[String], groups: &mut BTreeMap<String, Vec<String>>| -> Option<String> {
        let prefix = if side == 0 { crate::kerning::LEFT_PREFIX } else { crate::kerning::RIGHT_PREFIX };
        let existing: BTreeSet<Option<&String>> = members.iter().map(|m| owner[side].get(m)).collect();
        match existing.into_iter().collect::<Vec<_>>().as_slice() {
            [Some(g)] if groups.get(*g).is_some_and(|m| m.len() == members.len()) => Some((*g).clone()),
            [None] => {
                let key = format!("{prefix}{}", members[0]);
                members.iter().for_each(|m| {
                    owner[side].insert(m.clone(), key.clone());
                });
                groups.insert(key.clone(), members.to_vec());
                Some(key)
            }
            _ => None,
        }
    };
    let mut indices: Vec<u16> = wanted.into_iter().collect();
    indices.sort();
    indices.iter().filter_map(|&i| lookups.lookups().get(i as usize).ok()).for_each(|lookup| {
        let Ok(PositionSubtables::Pair(subtables)) = lookup.subtables() else { return };
        subtables.iter().flatten().for_each(|sub| match sub {
            PairPos::Format1(f) => {
                let Ok(cov) = f.coverage() else { return };
                cov.iter().zip(f.pair_sets().iter()).for_each(|(first, set)| {
                    let (Some(l), Ok(set)) = (name(first.to_u32()), set) else { return };
                    set.pair_value_records().iter().flatten().for_each(|rec| {
                        let value = rec.value_record1();
                        if let (Some(r), Some(v)) = (name(rec.second_glyph().to_u32()), if vertical { value.y_advance() } else { value.x_advance() }) {
                            put(&mut pairs, l.clone(), r, v);
                        }
                    });
                });
            }
            PairPos::Format2(f) => {
                let (Ok(cov), Ok(cd1), Ok(cd2)) = (f.coverage(), f.class_def1(), f.class_def2()) else { return };
                let records = f.class_value_records();
                let mut class1: BTreeMap<u32, Vec<String>> = BTreeMap::new();
                cov.iter().for_each(|g| class1.entry(cd1.get(g)).or_default().extend(name(g.to_u32())));
                let mut class2: BTreeMap<u32, Vec<String>> = BTreeMap::new();
                cd2.iter().filter(|(_, c)| *c != 0).for_each(|(g, c)| class2.entry(c).or_default().extend(name(g.to_u32())));
                let lefts: Vec<(u32, Option<String>, Vec<String>)> =
                    class1.into_iter().map(|(c, m)| (c, claim(0, &m, &mut groups), m)).collect();
                let rights: Vec<(u32, Option<String>, Vec<String>)> =
                    class2.into_iter().map(|(c, m)| (c, claim(1, &m, &mut groups), m)).collect();
                lefts.iter().for_each(|(c1, lg, lm)| {
                    rights.iter().for_each(|(c2, rg, rm)| {
                        let Some(v) = records.get(*c1 as u16, *c2 as u16).and_then(|[a, _]| if vertical { a.y_advance() } else { a.x_advance() }).filter(|v| *v != 0) else { return };
                        let ls: Vec<String> = lg.clone().map_or_else(|| lm.clone(), |g| vec![g]);
                        let rs: Vec<String> = rg.clone().map_or_else(|| rm.clone(), |g| vec![g]);
                        ls.iter().for_each(|l| rs.iter().for_each(|r| put(&mut pairs, l.clone(), r.clone(), v)));
                    });
                });
            }
            _ => {}
        });
    });
    Kerning::new(pairs, groups)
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

/// Each glyph's `hstem`/`vstem` hints from the CFF charstrings.
fn cff_stems(font: &FontRef, count: u32) -> Option<Vec<crate::pshints::Stems>> {
    use read_fonts::ps::charstring::CommandSink;
    use read_fonts::types::Fixed;
    #[derive(Default)]
    struct Sink(crate::pshints::Stems);
    impl CommandSink for Sink {
        fn move_to(&mut self, _: Fixed, _: Fixed) {}
        fn line_to(&mut self, _: Fixed, _: Fixed) {}
        fn curve_to(&mut self, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed) {}
        fn close(&mut self) {}
        // read-fonts passes both edges of the stem, not position and width.
        fn hstem(&mut self, lo: Fixed, hi: Fixed) {
            self.0.add(true, lo.to_f32(), hi.to_f32() - lo.to_f32());
        }
        fn vstem(&mut self, lo: Fixed, hi: Fixed) {
            self.0.add(false, lo.to_f32(), hi.to_f32() - lo.to_f32());
        }
    }
    let data = font.table_data(read_fonts::types::Tag::new(b"CFF "))?;
    let cff = read_fonts::ps::cff::CffFontRef::new(data.as_bytes(), 0, None).ok()?;
    Some(
        (0..count)
            .map(|g| {
                let gid = GlyphId::new(g);
                let mut sink = Sink::default();
                if let Some(sub) = cff.subfont_index(gid).and_then(|i| cff.subfont(i, &[]).ok()) {
                    let _ = cff.evaluate_charstring(&sub, gid, &[], &mut sink);
                }
                sink.0
            })
            .collect(),
    )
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
            // Hints stay valid while the point structure is unchanged; a
            // program typed in by hand is written as it is.
            if let Some(code) = &g.instructions {
                simple.instructions = code.clone();
            } else if let Some(GlyfGlyph::Simple(o)) = &original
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

    // Fonts with vertical metrics get vmtx and vhea rebuilt from the model,
    // the top bearing measured down from each glyph's vertical origin.
    let vertical = src.vmtx().ok().zip(src.vhea().ok()).map(|(old, vhea)| {
        let metrics: Vec<LongMetric> = font
            .glyphs
            .iter()
            .zip(&built)
            .enumerate()
            .map(|(gid, (g, w))| {
                let id = GlyphId::new(gid as u32);
                let y_max = bbox_of(w).map_or(0, |b| b.y_max);
                let advance = g.height.map_or_else(|| old.advance(id).unwrap_or(0), |h| h.round() as u16);
                let tsb = g.vertical_origin.map_or_else(|| old.side_bearing(id).unwrap_or(0), |o| o.round() as i16 - y_max);
                LongMetric { advance, side_bearing: tsb }
            })
            .collect();
        let mut vhea: write_fonts::tables::vhea::Vhea = vhea.to_owned_table();
        if let Some([a, d, g]) = font.info.vhea {
            (vhea.ascender, vhea.descender, vhea.line_gap) = ((a.round() as i16).into(), (d.round() as i16).into(), (g.round() as i16).into());
        }
        vhea.number_of_long_ver_metrics = metrics.len() as u16;
        vhea.advance_height_max = metrics.iter().map(|m| m.advance).max().unwrap_or(0).into();
        (write_fonts::tables::vmtx::Vmtx { v_metrics: metrics, top_side_bearings: Vec::new() }, vhea)
    });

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
        let longest = font.glyphs.iter().filter_map(|g| g.instructions.as_ref().map(Vec::len)).max().unwrap_or(0) as u16;
        maxp.max_size_of_instructions = Some(longest.max(maxp.max_size_of_instructions.unwrap_or(0)));
        // Programs replaced wholesale (autohinting) bring their own limits.
        if let Some(p) = font.programs.as_ref().filter(|p| p.limits[0] != 0) {
            let [zones, twilight, storage, fdefs, idefs, stack] = p.limits;
            (maxp.max_zones, maxp.max_twilight_points, maxp.max_storage) = (Some(zones), Some(twilight), Some(storage));
            (maxp.max_function_defs, maxp.max_instruction_defs, maxp.max_stack_elements) = (Some(fdefs), Some(idefs), Some(stack));
        }
    }

    let mut builder = FontBuilder::new();
    if let Some((vmtx, vhea)) = &vertical {
        builder.add_table(vmtx)?.add_table(vhea)?;
    }
    if let Some(p) = &font.programs {
        [(b"fpgm", p.fpgm.clone()), (b"prep", p.prep.clone()), (b"cvt ", p.cvt_bytes())].into_iter().filter(|(_, b)| !b.is_empty()).for_each(|(tag, bytes)| {
            builder.add_raw(read_fonts::types::Tag::new(tag), bytes);
        });
    }
    // MATH is rebuilt only when edited, so an untouched table keeps the
    // advances its maker chose.
    let names: Vec<String> = font.glyphs.iter().map(|g| g.name.clone()).collect();
    if let Some(m) = font.math.as_ref().filter(|m| crate::tables::read_math(&src, &names).as_ref() != Some(*m)) {
        let table = crate::tables::compile_math(m, &|n| font.index_of(n).map(|i| i as u16), &|n| font.index_of(n).and_then(|i| font.bounds(i))).map_err(SaveError::Write)?;
        builder.add_raw(read_fonts::types::Tag::new(b"MATH"), table);
    }
    // BASE likewise; a font whose baselines were all removed drops it (a
    // BASE that could not be read is copied as it was).
    let source_base = crate::tables::read_base(&src);
    if source_base != font.base
        && let Some(b) = &font.base
    {
        builder.add_raw(read_fonts::types::Tag::new(b"BASE"), crate::tables::compile_base(b).map_err(SaveError::Write)?);
    }
    let mut dropped: Vec<&[u8; 4]> = if font.base.is_none() && source_base.is_some() { vec![b"BASE"] } else { Vec::new() };
    if crate::jstf::read(&src, &names) != font.jstf {
        match font.jstf.is_empty() {
            true => dropped.push(b"JSTF"),
            false => drop(builder.add_raw(read_fonts::types::Tag::new(b"JSTF"), crate::jstf::write(&font.jstf, &|n| font.index_of(n).map(|i| i as u16)))),
        }
    }
    let bytes = builder
        .add_table(&new_glyf)?
        .add_table(&new_loca)?
        .add_table(&hmtx)?
        .add_table(&hhea)?
        .add_table(&head)?
        .add_table(&maxp)?;
    // The model's programs replace the source's whole: an empty one is
    // left out, not copied back from the source.
    let replaced: &[&[u8; 4]] = if font.programs.is_some() { &[b"fpgm", b"prep", b"cvt "] } else { &[] };
    let missing: Vec<_> = src.table_directory().table_records().iter().map(|r| r.tag()).filter(|t| !bytes.contains(*t) && !replaced.iter().chain(dropped.iter()).any(|r| read_fonts::types::Tag::new(r) == *t)).collect();
    missing.into_iter().for_each(|tag| {
        if let Some(data) = src.data_for_tag(tag) {
            bytes.add_raw(tag, data);
        }
    });
    Ok(bytes.build())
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
