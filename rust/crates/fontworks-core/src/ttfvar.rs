//! GX variations (`parsettfvar.c`, `tottfvar.c`): `fvar`, `avar`, `gvar`
//! and `cvar` folded into FontForge's own Multiple Master model
//! ([`crate::mm`]), the way reading a GX font turns it into an Apple MM
//! set (`MMFillFromVAR`), one master per `gvar` global tuple.

use read_fonts::TableProvider;

use crate::aat::{Cur, mac_string, table_directory};
use crate::family::{Axis, Family, Instance, Master};
use crate::font::{Font, Glyph};
use crate::mm::{MacName, Mm, NamedInstance};

const ALL_POINTS: i64 = 0x1_0001;
const END_OF_POINTS: i64 = 0x1_0000;
const BAD_DELTA: i32 = 0x1_0001;

fn axis_name_from_tag(tag: [u8; 4]) -> String {
    match &tag {
        b"wght" => "Weight".to_string(),
        b"wdth" => "Width".to_string(),
        b"opsz" => "OpticalSize".to_string(),
        b"slnt" => "Slant".to_string(),
        _ => tag.iter().map(|&b| b as char).collect(),
    }
}

fn point_count(g: &Glyph) -> usize {
    if g.components.is_empty() { g.contours.iter().map(|c| c.points.len()).sum() } else { g.components.len() }
}

fn shift_all_by(g: &mut Glyph, xd: f64, yd: f64) {
    if xd == 0.0 && yd == 0.0 {
        return;
    }
    if g.components.is_empty() {
        g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| {
            p.x += xd;
            p.y += yd;
        });
    } else {
        g.components.iter_mut().for_each(|c| {
            c.transform[4] += xd;
            c.transform[5] += yd;
        });
    }
}

/// `VaryGlyph`: applies `points`/`xdeltas`/`ydeltas` (already matched to
/// `g`'s structure) to its coordinates, advance and vertical advance.
fn vary_glyph(g: &mut Glyph, points: &[i64], xdeltas: &[i32], ydeltas: &[i32]) {
    let pcnt = xdeltas.len();
    if pcnt < 4 {
        return;
    }
    if points.first() == Some(&ALL_POINTS) {
        if g.components.is_empty() {
            let mut i = 0;
            g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| {
                p.x += f64::from(xdeltas[i]);
                p.y += f64::from(ydeltas[i]);
                i += 1;
            });
        } else {
            g.components.iter_mut().enumerate().for_each(|(i, c)| {
                if xdeltas[i] != 0 || ydeltas[i] != 0 {
                    c.transform[4] += f64::from(xdeltas[i]);
                    c.transform[5] += f64::from(ydeltas[i]);
                }
            });
        }
        shift_all_by(g, -f64::from(xdeltas[pcnt - 4]), 0.0);
        shift_all_by(g, 0.0, -f64::from(ydeltas[pcnt - 2]));
        g.advance += f64::from(xdeltas[pcnt - 3]);
        if let Some(h) = g.height.as_mut() {
            *h += f64::from(ydeltas[pcnt - 1]);
        }
    } else {
        let mut j = 0usize;
        if g.components.is_empty() {
            let mut idx: i64 = 0;
            g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| {
                if j < points.len() && points[j] == idx {
                    p.x += f64::from(xdeltas[j]);
                    p.y += f64::from(ydeltas[j]);
                    j += 1;
                }
                idx += 1;
            });
        } else {
            g.components.iter_mut().enumerate().for_each(|(i, c)| {
                if j < points.len() && points[j] == i as i64 {
                    if xdeltas[j] != 0 || ydeltas[j] != 0 {
                        c.transform[4] += f64::from(xdeltas[j]);
                        c.transform[5] += f64::from(ydeltas[j]);
                    }
                    j += 1;
                }
            });
        }
        let i = point_count(g) as i64;
        if j < points.len() && points[j] == i {
            shift_all_by(g, -f64::from(xdeltas[j]), 0.0);
            j += 1;
        }
        if j < points.len() && points[j] == i + 1 {
            g.advance += f64::from(xdeltas[j]);
            j += 1;
        }
        if j < points.len() && points[j] == i + 2 {
            shift_all_by(g, 0.0, -f64::from(ydeltas[j]));
            j += 1;
        }
        if j < points.len() && points[j] == i + 3 {
            if let Some(h) = g.height.as_mut() {
                *h += f64::from(ydeltas[j]);
            }
        }
    }
}

/// `readpackeddeltas`.
fn read_packed_deltas(c: &mut Cur, n: usize) -> Vec<i32> {
    let mut deltas = vec![0i32; n];
    let mut i = 0usize;
    while i < n {
        let runcnt = c.byte();
        if runcnt < 0 {
            break;
        }
        let cnt = (runcnt & 0x3f) as usize;
        let mut j = 0usize;
        if runcnt & 0x80 != 0 {
            while j <= cnt && i < n {
                deltas[i] = 0;
                i += 1;
                j += 1;
            }
        } else if runcnt & 0x40 != 0 {
            while j <= cnt && i < n {
                deltas[i] = i32::from(c.u16() as i16);
                i += 1;
                j += 1;
            }
        } else {
            while j <= cnt && i < n {
                deltas[i] = i32::from(c.byte() as i8);
                i += 1;
                j += 1;
            }
        }
        if j <= cnt {
            deltas[0] = BAD_DELTA;
        }
    }
    deltas
}

/// `readpackedpoints`: `[ALL_POINTS]`, or explicit indices ending in
/// `END_OF_POINTS`.
fn read_packed_points(c: &mut Cur) -> Vec<i64> {
    let mut n = c.byte().max(0);
    if n & 0x80 != 0 {
        n = c.byte().max(0) | ((n & 0x7f) << 8);
    }
    let n = n as usize;
    if n == 0 {
        return vec![ALL_POINTS];
    }
    let mut points = Vec::with_capacity(n + 1);
    let mut i = 0usize;
    while i < n {
        let runcnt = c.byte();
        if runcnt < 0 {
            break;
        }
        if runcnt & 0x80 != 0 {
            let run = (runcnt & 0x7f) as usize;
            let mut first = c.u16();
            points.push(first);
            i += 1;
            let mut j = 0;
            while j < run && i < n {
                first += c.u16();
                points.push(first);
                i += 1;
                j += 1;
            }
        } else {
            let run = runcnt as usize;
            let mut first = c.byte();
            points.push(first);
            i += 1;
            let mut j = 0;
            while j < run && i < n {
                first += c.byte();
                points.push(first);
                i += 1;
                j += 1;
            }
        }
    }
    points.push(END_OF_POINTS);
    points
}

/// `TuplesMatch`: whether `dbase`'s variation region covers `vtest`.
fn tuples_match(axis_count: usize, coords: &[Vec<f64>], vtest: usize, dbase: usize) -> bool {
    if dbase >= coords.len() {
        return false;
    }
    if vtest == dbase {
        return true;
    }
    (0..axis_count).all(|i| !(coords[vtest][i] == 0.0 && coords[dbase][i] != 0.0) && !(coords[dbase][i] != 0.0 && coords[dbase][i] != coords[vtest][i]))
}

/// `FindMacName`: the font's `name` table Mac (platform 1) records for
/// `target_id`, in file order.
fn mac_names_for_id(data: &[u8], name_table: i64, target_id: i64) -> Vec<MacName> {
    if target_id < 0 {
        return Vec::new();
    }
    let mut c = Cur { d: data, pos: 0, eof: false };
    c.seek(name_table);
    c.u16();
    let count = c.u16();
    let strings = name_table + c.u16();
    let mut out = Vec::new();
    for _ in 0..count.max(0) {
        let (platform, enc, lang, id, len, off) = (c.u16(), c.u16(), c.u16(), c.u16(), c.u16(), c.u16());
        if c.eof {
            break;
        }
        if platform == 1 && id == target_id {
            let start = usize::try_from(strings + off).unwrap_or(0);
            let end = (start + usize::try_from(len.max(0)).unwrap_or(0)).min(data.len());
            let bytes = data.get(start.min(data.len())..end).unwrap_or_default();
            out.push(MacName { enc: enc as u16, lang: lang as u16, name: mac_string(bytes, enc) });
        }
    }
    out
}

struct TAxis {
    tag: [u8; 4],
    min: f64,
    def: f64,
    max: f64,
    nameid: i64,
}

struct TInstance {
    nameid: i64,
    coords: Vec<f64>,
}

/// `readttfvariations`/`MMFillFromVAR`: a GX font's `fvar`/`avar`/`gvar`
/// (and `cvar`, if it has one) as FontForge's own Multiple Master, one
/// master per `gvar` global tuple, blended at the font's default. `font`
/// is the font as otherwise fully read (its `.glyphs` is the base design
/// FontForge calls `mm->normal`).
pub(crate) fn read(font: &Font, data: &[u8]) -> Option<Mm> {
    let tables = table_directory(data);
    let &(fvar, flen) = tables.get(b"fvar").filter(|t| t.1 != 0)?;
    let &(gvar, _) = tables.get(b"gvar").filter(|t| t.1 != 0)?;
    tables.get(b"glyf")?;
    let count = read_fonts::FontRef::new(data).ok()?.maxp().ok()?.num_glyphs() as usize;
    let name_table = tables.get(b"name").map(|t| t.0).filter(|&o| o != 0);

    let mut c = Cur { d: data, pos: 0, eof: false };
    c.seek(fvar);
    if c.u32() != 0x0001_0000 {
        return None;
    }
    let data_off = c.u16();
    if c.u16() < 2 {
        return None;
    }
    let axis_count_raw = c.u16();
    if !(1..=4).contains(&axis_count_raw) || c.u16() != 20 {
        return None;
    }
    let instance_count = c.u16();
    if c.u16() != 4 + 4 * axis_count_raw || data_off + axis_count_raw * 20 + instance_count * (4 + 4 * axis_count_raw) > flen {
        return None;
    }
    let axis_count = axis_count_raw as usize;

    c.seek(fvar + data_off);
    let axes_raw: Vec<TAxis> = (0..axis_count)
        .map(|_| {
            let tag = (c.u32() as u32).to_be_bytes();
            let (min, def, max) = (c.u32() as f64 / 65536.0, c.u32() as f64 / 65536.0, c.u32() as f64 / 65536.0);
            c.u16();
            let nameid = c.u16();
            TAxis { tag, min, def, max, nameid }
        })
        .collect();
    let instances_raw: Vec<TInstance> = (0..instance_count.max(0))
        .map(|_| {
            let nameid = c.u16();
            c.u16();
            let coords = (0..axis_count).map(|_| c.u32() as f64 / 65536.0).collect();
            TInstance { nameid, coords }
        })
        .collect();
    if c.eof {
        return None;
    }

    // `avar`'s own axis maps never take effect in FontForge: `parseavar`
    // never sets `paircount` on the axes it reads, so `MMFillFromVAR`
    // always finds it zero and synthesizes the plain three-point map.
    // Ported as read (version and axis count still abort on mismatch,
    // per `VariationFree`), but the mapfrom/mapto pairs are discarded.
    if let Some(&(avar, alen)) = tables.get(b"avar").filter(|t| t.1 != 0) {
        c.seek(avar);
        if c.u32() != 0x0001_0000 {
            return None;
        }
        if c.u32() != axis_count as i64 {
            return None;
        }
        for _ in 0..axis_count {
            let pair_count = c.u16();
            for _ in 0..pair_count.max(0) {
                c.u16();
                c.u16();
            }
            if c.eof {
                break;
            }
        }
        if c.pos - avar > alen {
            return None;
        }
    }

    c.seek(gvar);
    if c.u32() != 0x0001_0000 || c.u16() != axis_count as i64 {
        return None;
    }
    let globaltc = c.u16();
    let tupoff = gvar + c.u32();
    let gc = c.u16();
    let gvarflags = c.u16();
    let dataoff = gvar + c.u32();
    if globaltc == 0 || globaltc > 26 || gc > count as i64 {
        return None;
    }
    let gvars: Vec<i64> = (0..=gc).map(|_| if gvarflags & 1 != 0 { c.u32() + dataoff } else { c.u16() * 2 + dataoff }).collect();
    if c.eof {
        return None;
    }
    c.seek(tupoff);
    let tuple_coords: Vec<Vec<f64>> = (0..globaltc).map(|_| (0..axis_count).map(|_| f64::from(c.u16() as i16) / 16384.0).collect()).collect();

    // `InfoCopyGlyphs`: every one of the base font's glyphs, including the
    // placeholders AAT reading may have added past the sfnt's own count.
    let mut glyphs: Vec<Vec<Glyph>> = (0..globaltc as usize).map(|_| font.glyphs.clone()).collect();
    for gid in 0..gc.max(0) as usize {
        if gvars[gid] == gvars[gid + 1] {
            continue;
        }
        c.seek(gvars[gid]);
        let tc = c.u16();
        let mut datoff = gvars[gid] + c.u16();
        let mut shared_points: Option<Vec<i64>> = None;
        if tc & 0x8000 != 0 {
            let here = c.pos;
            c.seek(datoff);
            shared_points = Some(read_packed_points(&mut c));
            datoff = c.pos;
            c.seek(here);
        }
        for _ in 0..(tc & 0xfff).max(0) {
            let tuple_data_size = c.u16();
            let tuple_index = c.u16();
            if tuple_index & 0xc000 != 0 {
                if tuple_index & 0x8000 != 0 {
                    c.pos += 2 * axis_count as i64;
                }
                if tuple_index & 0x4000 != 0 {
                    c.pos += 4 * axis_count as i64;
                }
            } else {
                let here = c.pos;
                c.seek(datoff);
                let local_points = (tuple_index & 0x2000 != 0).then(|| read_packed_points(&mut c));
                let points = local_points.as_ref().or(shared_points.as_ref());
                if let Some(points) = points {
                    let pcnt = if points.first() == Some(&ALL_POINTS) { point_count(&font.glyphs[gid]) + 4 } else { points.len() - 1 };
                    let xdeltas = read_packed_deltas(&mut c, pcnt);
                    let ydeltas = read_packed_deltas(&mut c, pcnt);
                    if xdeltas.first() != Some(&BAD_DELTA) && ydeltas.first() != Some(&BAD_DELTA) {
                        (0..globaltc as usize).filter(|&tcidx| tuples_match(axis_count, &tuple_coords, tcidx, (tuple_index & 0xfff) as usize)).for_each(|tcidx| {
                            vary_glyph(&mut glyphs[tcidx][gid], points, &xdeltas, &ydeltas);
                        });
                    }
                }
                c.seek(here);
            }
            datoff += tuple_data_size;
        }
    }

    // `cvar`: optional, and a failure here only drops cvt variation (no
    // `VariationFree` of the whole model).
    let mut cvt_overrides: Vec<Option<Vec<i16>>> = vec![None; globaltc as usize];
    if let (Some(programs), Some(&(cvar, _))) = (&font.programs, tables.get(b"cvar").filter(|t| t.1 != 0)) {
        if !programs.cvt.is_empty() {
            read_cvar(&mut c, cvar, &programs.cvt, axis_count, globaltc as usize, &tuple_coords, &mut cvt_overrides);
        }
    }

    let axes: Vec<Axis> = axes_raw
        .iter()
        .map(|a| Axis { name: axis_name_from_tag(a.tag), tag: a.tag.iter().map(|&b| b as char).collect(), minimum: a.min, default: a.def, maximum: a.max, map: vec![(a.min, -1.0), (a.def, 0.0), (a.max, 1.0)] })
        .collect();
    let axis_names: Vec<Vec<MacName>> = axes_raw.iter().map(|a| name_table.map_or(Vec::new(), |nt| mac_names_for_id(data, nt, a.nameid))).collect();
    let named_instances: Vec<NamedInstance> = instances_raw.iter().map(|ti| NamedInstance { coords: ti.coords.clone(), names: name_table.map_or(Vec::new(), |nt| mac_names_for_id(data, nt, ti.nameid)) }).collect();
    let family_instances: Vec<Instance> = named_instances.iter().map(|ni| Instance { name: crate::mm::pick_mac_name(&ni.names).unwrap_or_default(), location: axes.iter().zip(&ni.coords).map(|(a, c)| (a.name.clone(), *c)).collect() }).collect();
    let family_masters: Vec<Master> =
        tuple_coords.iter().enumerate().map(|(t, coords)| Master { name: format!("Master {t}"), path: font.path.with_extension(format!("m{t}.ufo")), location: axes.iter().zip(coords).map(|(a, c)| (a.name.clone(), *c)).collect() }).collect();

    let masters: Vec<Font> = glyphs
        .into_iter()
        .zip(&cvt_overrides)
        .map(|(gs, cvt)| {
            let mut m = Font::clone(font);
            m.glyphs = gs;
            m.mm = None;
            if let (Some(p), Some(cvt)) = (&mut m.programs, cvt) {
                p.cvt = cvt.clone();
            }
            m
        })
        .collect();

    let mut mm = Mm { family: Family { path: font.path.with_extension("designspace"), axes, masters: family_masters, instances: family_instances }, masters, blend: vec![0.0; axis_count], apple: true, axis_names, named_instances };
    let names: Vec<(String, String)> = tuple_coords.iter().map(|coords| mm.make_fontname(&font.info.family, coords)).collect();
    names.into_iter().enumerate().for_each(|(t, (ps, full))| {
        mm.masters[t].info.postscript_name = ps.clone();
        mm.masters[t].info.style = "All".to_string();
        crate::fontinfo::set(&mut mm.masters[t], "postscriptWeightName", Some(plist::Value::String("All".to_string())));
        mm.masters[t].extra.lib.insert(format!("{}fullname", crate::ufo::ATTR_PREFIX), plist::Value::String(full));
        mm.family.masters[t].name = ps;
    });
    Some(mm)
}

/// `parsecvar`/`VaryCvts`/`VaryCvt`: adds each matching tuple's cvt
/// deltas to `cvt_overrides[tc]`, lazily cloned from the base `cvt`.
fn read_cvar(c: &mut Cur, cvar: i64, base_cvt: &[i16], axis_count: usize, tuple_count: usize, tuple_coords: &[Vec<f64>], cvt_overrides: &mut [Option<Vec<i16>>]) {
    let cvt_len = base_cvt.len();
    c.seek(cvar);
    if c.u32() != 0x0001_0000 {
        return;
    }
    let tuplecount = c.u16();
    let mut offset = cvar + c.u16();
    let mut shared_points: Option<Vec<i64>> = None;
    if tuplecount & 0x8000 != 0 {
        let here = c.pos;
        c.seek(offset);
        shared_points = Some(read_packed_points(c));
        offset = c.pos;
        c.seek(here);
    }
    for _ in 0..(tuplecount & 0xfff).max(0) {
        let tuple_data_size = c.u16();
        let tuple_index = c.u16();
        if tuple_index & 0x4000 != 0 {
            if tuple_index & 0x8000 != 0 {
                c.pos += 2 * axis_count as i64;
            }
            c.pos += 4 * axis_count as i64;
        } else {
            let mut ti: i64 = tuple_index & 0xfff;
            if tuple_index & 0x8000 != 0 {
                let coords: Vec<f64> = (0..axis_count).map(|_| f64::from(c.u16() as i16) / 16384.0).collect();
                ti = tuple_coords.iter().position(|t| *t == coords).map_or(-1, |k| k as i64);
            }
            if ti >= 0 {
                let here = c.pos;
                c.seek(offset);
                let local_points = (tuple_index & 0x2000 != 0).then(|| read_packed_points(c));
                let points = local_points.as_ref().or(shared_points.as_ref());
                if let Some(points) = points {
                    let pcnt = if points.first() == Some(&ALL_POINTS) { cvt_len } else { points.len() - 1 };
                    let deltas = read_packed_deltas(c, pcnt);
                    if deltas.first() != Some(&BAD_DELTA) {
                        (0..tuple_count).filter(|&tc| tuples_match(axis_count, tuple_coords, tc, ti as usize)).for_each(|tc| {
                            let slot = cvt_overrides[tc].get_or_insert_with(|| base_cvt.to_vec());
                            if points.first() == Some(&ALL_POINTS) {
                                deltas.iter().enumerate().for_each(|(i, d)| slot[i] = slot[i].wrapping_add(*d as i16));
                            } else {
                                points.iter().zip(&deltas).for_each(|(&p, &d)| {
                                    if let Some(s) = usize::try_from(p).ok().and_then(|p| slot.get_mut(p)) {
                                        *s = s.wrapping_add(d as i16);
                                    }
                                });
                            }
                        });
                    }
                }
                c.seek(here);
            }
        }
        offset += tuple_data_size;
    }
}

#[cfg(test)]
mod tests {
    /// Skia, Apple's own reference GX font: two axes (Weight, Width),
    /// eight `gvar` global tuples, ten named instances. Checked against
    /// `fontforge -lang=ff -c 'Open($1); Save($2);'`'s SFD (its `MMCounts`
    /// through `MMNamedInstance`/`MacName` block, and the `H` glyph of the
    /// `Weight` corners), since FontForge's own Python has no `mm` binding.
    #[test]
    fn skia_reads_as_an_apple_multiple_master() {
        let font = crate::open(std::path::Path::new("/System/Library/Fonts/Supplemental/Skia.ttf")).unwrap();
        let mm = font.mm.as_ref().expect("Skia is a GX variable font");
        assert!(mm.apple);
        assert_eq!(mm.family.axes.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Weight", "Width"]);
        assert_eq!(mm.masters.len(), 8);
        assert_eq!(mm.named_instances.len(), 10);
        // Corner master 0 (Weight, Width) = (1, 0): FontForge names it
        // from the matching named instance, "Skia-Black".
        assert_eq!(mm.family.masters[0].location[&"Weight".to_string()], 1.0);
        assert_eq!(mm.make_fontname(&font.info.family, &[1.0, 0.0]).0, "Skia-Black");
        // The base font and the heaviest master differ (gvar moved points).
        let h = font.index_of("H").unwrap();
        assert_ne!(font.glyphs[h].contours, mm.masters[0].glyphs[h].contours);
        assert_eq!(font.glyphs[h].advance, 1599.0);
        assert_eq!(mm.masters[0].glyphs[h].advance, 1679.0);
        assert_eq!(mm.masters[1].glyphs[h].advance, 1499.0);
    }
}
