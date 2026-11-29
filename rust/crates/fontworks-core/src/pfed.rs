//! FontForge's private `PfEd` table (fontforge/ttfspecial.c, PfEd.h): glyph
//! comments, the font comment and FONTLOG, glyph colours, guidelines and
//! the background and other layers, carried inside a TrueType or OpenType
//! file. Read, glyph ids are indices into `font.glyphs`; written for a
//! compiled sfnt, glyphs are matched to its glyph ids by name.
//!
//! Not carried, for lack of a model: cvt comments (`cvtc`, read and
//! dropped), lookup names (`GSUB`/`GPOS`, neither written nor read), spiro
//! layers, contour names and references inside layers.

use plist::Value;

use crate::font::{Font, Glyph};
use crate::outline::{Contour, Point, PointType, infer_smooth};

/// FontForge's 'PfEd-*' output flags. `background` and `layers` both mean
/// `ttf_flag_pfed_layers`, which writes every layer beside the foreground.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flags {
    /// Leave out the FFTM timestamp table (fm_flag_nofftm).
    pub no_fftm: bool,
    pub comments: bool,
    pub colors: bool,
    pub lookups: bool,
    pub guides: bool,
    pub background: bool,
    pub layers: bool,
}

/// The reader takes at most this many subtables (MAX_SUBTABLE_TYPES+30).
const MAX_READ_SUBTABLES: usize = 50;
/// FontForge keeps at most this many vertical and horizontal guides each.
const MAX_GUIDES: usize = 100;
const COLOR_DEFAULT: u32 = 0xffff_fffe;

// Contour verbs: the verb in the high bits, the data size in the low two.
const V_B: u8 = 0;
const V_S: u8 = 1;
const V_F: u8 = 2;
const V_MOVE_TO: u8 = 0;
const V_LINE_TO: u8 = 4;
const V_HLINE_TO: u8 = 8;
const V_VLINE_TO: u8 = 12;
const V_QCURVE_TO: u8 = 16;
const V_QIMPLICIT: u8 = 20;
const V_QHIMPLICIT: u8 = 24;
const V_QVIMPLICIT: u8 = 28;
const V_CURVE_TO: u8 = 32;
const V_VHCURVE_TO: u8 = 36;
const V_HVCURVE_TO: u8 = 40;
const V_CLOSE: u8 = 44;
const V_END: u8 = 45;

fn attr(name: &str) -> String {
    format!("{}{name}", crate::ufo::ATTR_PREFIX)
}

fn put16(o: &mut Vec<u8>, v: u16) {
    o.extend_from_slice(&v.to_be_bytes());
}

fn put32(o: &mut Vec<u8>, v: u32) {
    o.extend_from_slice(&v.to_be_bytes());
}

fn patch16(o: &mut [u8], at: usize, v: u16) {
    o[at..at + 2].copy_from_slice(&v.to_be_bytes());
}

fn patch32(o: &mut [u8], at: usize, v: u32) {
    o[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

/// Every subtable ends on a four-byte boundary.
fn pad4(o: &mut Vec<u8>) {
    if o.len() & 1 != 0 {
        o.push(0);
    }
    if o.len() & 2 != 0 {
        put16(o, 0);
    }
}

/// Glyph ranges where `has` holds. A run absorbs single-glyph gaps (but
/// not two in a row), so the offset arrays of a range carry zeros there.
fn ranges(has: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < has.len() {
        if !has[i] {
            i += 1;
            continue;
        }
        let (mut last, mut skipped) = (i, false);
        for (k, &h) in has.iter().enumerate().skip(i + 1) {
            if !h && skipped {
                break;
            }
            if h {
                (last, skipped) = (k, false);
            } else {
                skipped = true;
            }
        }
        out.push((i, last));
        i = last + 1;
    }
    out
}

pub fn contours_to_plist(cs: &[Contour]) -> Value {
    Value::Array(
        cs.iter()
            .map(|c| Value::Array(c.points.iter().map(|p| Value::Array(vec![Value::Real(p.x as f64), Value::Real(p.y as f64), Value::Integer((p.typ as i64).into())])).collect()))
            .collect(),
    )
}

pub fn contours_from_plist(v: &Value) -> Vec<Contour> {
    let typ = |i: i64| [PointType::Move, PointType::Line, PointType::OffCurve, PointType::Curve, PointType::QCurve].into_iter().find(|t| *t as i64 == i).unwrap_or(PointType::Line);
    let real = |v: Option<&Value>| v.and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)));
    v.as_array().map_or_else(Vec::new, |a| {
        a.iter()
            .map(|c| Contour {
                points: c.as_array().map_or_else(Vec::new, |ps| {
                    ps.iter()
                        .filter_map(|p| {
                            let p = p.as_array()?;
                            Some(Point { x: real(p.first())? as f32, y: real(p.get(1))? as f32, typ: typ(p.get(2)?.as_signed_integer()?), smooth: false })
                        })
                        .collect()
                }),
            })
            .collect()
    })
}

/// Whether the font's own outlines are quadratic, as the Python layer
/// reads it: the stored `order2`, else a TrueType source or any qcurve.
fn quadratic(font: &Font) -> bool {
    font.extra.lib.get(&attr("order2")).and_then(Value::as_boolean).unwrap_or_else(|| font.format == crate::Format::TrueType || font.glyphs.iter().any(crate::edit::is_quadratic))
}

/// `[quadratic, background]` of a named layer.
fn layer_flags(font: &Font, name: &str) -> (bool, bool) {
    let a = font.extra.lib.get(&attr(&format!("layer.{name}"))).and_then(Value::as_array);
    let flag = |i: usize| a.and_then(|a| a.get(i)).and_then(Value::as_boolean).unwrap_or(false);
    (flag(0), flag(1))
}

// ------------------------------------------------------------------ output

/// The `PfEd` table for `font` with glyph id = index in `font.glyphs`, or
/// `None` when the flags select nothing the font has.
pub fn table(font: &Font, flags: &Flags) -> Option<Vec<u8>> {
    build(font, &font.glyphs.iter().map(Some).collect::<Vec<_>>(), flags)
}

/// [`table`] for `sfnt`, compiled from `font`. Compilers may reorder glyphs
/// or add `.notdef`, so glyph ids follow the sfnt's glyph names.
pub fn table_for_sfnt(font: &Font, sfnt: &[u8], flags: &Flags) -> Option<Vec<u8>> {
    use read_fonts::TableProvider;
    use skrifa::MetadataProvider;
    let f = read_fonts::FontRef::new(sfnt).ok()?;
    let names = f.glyph_names();
    let order: Vec<Option<&Glyph>> = (0..f.maxp().ok()?.num_glyphs() as u32).map(|gid| names.get(read_fonts::types::GlyphId::new(gid)).and_then(|n| font.glyph(n.as_str()))).collect();
    build(font, &order, flags)
}

/// The table with `glyphs[gid]` the font glyph at each glyph id.
fn build(font: &Font, glyphs: &[Option<&Glyph>], flags: &Flags) -> Option<Vec<u8>> {
    let mut subs: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
    if flags.comments {
        let note = crate::fontinfo::get(font, "note").and_then(|v| v.as_string().map(str::to_string));
        if let Some(t) = note.as_deref().and_then(font_comment) {
            subs.push((b"fcmt", t));
        }
        if let Some(t) = font.extra.lib.get(&attr("fontlog")).and_then(Value::as_string).and_then(font_comment) {
            subs.push((b"flog", t));
        }
        if let Some(t) = glyph_comments(glyphs) {
            subs.push((b"cmnt", t));
        }
    }
    if flags.colors
        && let Some(t) = colours(glyphs)
    {
        subs.push((b"colr", t));
    }
    if flags.guides
        && let Some(t) = guides(font)
    {
        subs.push((b"guid", t));
    }
    if (flags.background || flags.layers)
        && let Some(t) = layers(font, glyphs)
    {
        subs.push((b"layr", t));
    }
    if subs.is_empty() {
        return None;
    }
    let mut o = Vec::new();
    put32(&mut o, 0x0001_0000);
    put32(&mut o, subs.len() as u32);
    let mut offset = 8 + 8 * subs.len();
    subs.iter().for_each(|(tag, data)| {
        o.extend_from_slice(*tag);
        put32(&mut o, offset as u32);
        offset += data.len();
    });
    subs.iter().for_each(|(_, data)| o.extend_from_slice(data));
    Some(o)
}

fn font_comment(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() {
        return None;
    }
    let mut o = Vec::new();
    put16(&mut o, 1); // version 1: UTF-8
    put16(&mut o, text.len() as u16);
    o.extend_from_slice(text.as_bytes());
    put16(&mut o, 0);
    pad4(&mut o);
    Some(o)
}

fn glyph_comments(glyphs: &[Option<&Glyph>]) -> Option<Vec<u8>> {
    let key = attr("comment");
    let comments: Vec<Option<&str>> = glyphs.iter().map(|g| g.and_then(|g| g.lib.get(&key)).and_then(Value::as_string).filter(|c| !c.is_empty())).collect();
    let rs = ranges(&comments.iter().map(Option::is_some).collect::<Vec<_>>());
    if rs.is_empty() {
        return None;
    }
    let mut o = Vec::new();
    put16(&mut o, 1); // version 1: UTF-8
    put16(&mut o, rs.len() as u16);
    let mut offset = 4 + rs.len() * 8;
    rs.iter().for_each(|&(i, last)| {
        put16(&mut o, i as u16);
        put16(&mut o, last as u16);
        put32(&mut o, offset as u32);
        // One offset per glyph, and a guard giving the last string's end.
        offset += 4 * (last - i + 2);
    });
    rs.iter().for_each(|&(i, last)| {
        comments[i..=last].iter().for_each(|c| match c {
            None => put32(&mut o, 0),
            Some(c) => {
                put32(&mut o, offset as u32);
                offset += c.len() + 1;
            }
        });
        put32(&mut o, offset as u32);
    });
    rs.iter().for_each(|&(i, last)| {
        comments[i..=last].iter().flatten().for_each(|c| {
            o.extend_from_slice(c.as_bytes());
            o.push(0);
        });
    });
    pad4(&mut o);
    Some(o)
}

/// `glyph.mark` ("r,g,b,a", 0 to 1) as FontForge's 0xRRGGBB.
fn mark_rgb(mark: &str) -> u32 {
    mark.split(',').filter_map(|x| x.trim().parse::<f64>().ok()).take(3).fold(0u32, |acc, c| acc << 8 | (c * 255.0).round().clamp(0.0, 255.0) as u32)
}

fn colours(glyphs: &[Option<&Glyph>]) -> Option<Vec<u8>> {
    let cols: Vec<u32> = glyphs.iter().map(|g| g.and_then(|g| g.mark.as_deref()).map_or(COLOR_DEFAULT, mark_rgb)).collect();
    if cols.iter().all(|&c| c == COLOR_DEFAULT) {
        return None;
    }
    // Runs of one colour, unbroken.
    let mut runs = Vec::new();
    let mut i = 0;
    while i < cols.len() {
        if cols[i] == COLOR_DEFAULT {
            i += 1;
            continue;
        }
        let last = (i + 1..cols.len()).take_while(|&k| cols[k] == cols[i]).last().unwrap_or(i);
        runs.push((i, last, cols[i]));
        i = last + 1;
    }
    let mut o = Vec::new();
    put16(&mut o, 0);
    put16(&mut o, runs.len() as u16);
    runs.iter().for_each(|&(i, last, c)| {
        put16(&mut o, i as u16);
        put16(&mut o, last as u16);
        put32(&mut o, c);
    });
    pad4(&mut o);
    Some(o)
}

fn guides(font: &Font) -> Option<Vec<u8>> {
    let grid = font.extra.lib.get(&attr("guide")).map(contours_from_plist).unwrap_or_default();
    let grid: Vec<Contour> = grid.into_iter().filter(|c| !c.points.is_empty()).collect();
    if grid.is_empty() {
        return None;
    }
    let (mut vs, mut hs): (Vec<f32>, Vec<f32>) = (Vec::new(), Vec::new());
    grid.iter().for_each(|c| {
        let (start, segs, _) = segments(c);
        let mut from = start;
        segs.iter().for_each(|s| {
            let to = s.end();
            if from.0 == to.0 {
                if from.1 != to.1 && vs.len() < MAX_GUIDES {
                    vs.push(from.0);
                }
            } else if from.1 == to.1 && hs.len() < MAX_GUIDES {
                hs.push(from.1);
            }
            from = to;
        });
    });
    // Sorted, in range, without repeats.
    let sort_uniq = |a: &mut Vec<f32>| {
        a.sort_by(|x, y| x.total_cmp(y));
        a.dedup();
        a.retain(|p| (-32768.0..=32767.0).contains(p));
    };
    sort_uniq(&mut vs);
    sort_uniq(&mut hs);
    let mut o = Vec::new();
    // Guides carry no names, so the spline data follows the positions.
    let name_off = 10 + (vs.len() + hs.len()) * 4;
    put16(&mut o, 1);
    put16(&mut o, vs.len() as u16);
    put16(&mut o, hs.len() as u16);
    put16(&mut o, 0); // diagonal guides: none
    put16(&mut o, name_off as u16);
    vs.iter().chain(&hs).for_each(|p| {
        put16(&mut o, p.round_ties_even() as i16 as u16);
        put16(&mut o, 0);
    });
    glyph_layer(&mut o, &grid);
    pad4(&mut o);
    Some(o)
}

fn layers(font: &Font, glyphs: &[Option<&Glyph>]) -> Option<Vec<u8>> {
    // (type, name, contours of each glyph) for every layer some glyph
    // draws in. The foreground goes in the font's own tables.
    let mut list: Vec<(u16, String, Vec<&[Contour]>)> = Vec::new();
    let back: Vec<&[Contour]> = glyphs.iter().map(|g| g.map_or(&[][..], |g| g.background.as_slice())).collect();
    if back.iter().any(|c| !c.is_empty()) {
        list.push((if quadratic(font) { 2 } else { 3 }, "Back".into(), back));
    }
    font.layers.iter().for_each(|name| {
        let per: Vec<&[Contour]> = glyphs.iter().map(|g| g.and_then(|g| g.layers.get(name)).map_or(&[][..], Vec::as_slice)).collect();
        if per.iter().any(|c| !c.is_empty()) {
            let (q, bg) = layer_flags(font, name);
            list.push((if q { 2 } else { 3 } | if bg { 0 } else { 0x100 }, name.clone(), per));
        }
    });
    if list.is_empty() {
        return None;
    }
    let mut o = Vec::new();
    put16(&mut o, 1);
    put16(&mut o, list.len() as u16);
    let mut name_off = 4 + 8 * list.len();
    list.iter().for_each(|(t, name, _)| {
        put16(&mut o, *t);
        put16(&mut o, name_off as u16);
        name_off += name.len() + 1;
        put32(&mut o, 0); // filled in below
    });
    list.iter().for_each(|(_, name, _)| {
        o.extend_from_slice(name.as_bytes());
        o.push(0);
    });
    list.iter().enumerate().for_each(|(l, (_, _, per))| {
        let pos = o.len() as u32;
        patch32(&mut o, 4 + l * 8 + 4, pos);
        layer(&mut o, per);
    });
    pad4(&mut o);
    Some(o)
}

/// One layer: glyph ranges, then each range's glyph offsets (relative to
/// the subtable, as everything in `layr` is), then the glyph data.
fn layer(o: &mut Vec<u8>, per: &[&[Contour]]) {
    let ticked: Vec<bool> = per.iter().map(|c| !c.is_empty()).collect();
    let rs = ranges(&ticked);
    let mut offset = o.len() + 2 + rs.len() * 8;
    put16(o, rs.len() as u16);
    rs.iter().for_each(|&(i, last)| {
        put16(o, i as u16);
        put16(o, last as u16);
        put32(o, offset as u32);
        offset += 4 * (last - i + 1);
    });
    let mut slots = vec![0usize; per.len()];
    rs.iter().for_each(|&(i, last)| {
        (i..=last).for_each(|g| {
            if ticked[g] {
                slots[g] = o.len();
            }
            put32(o, 0);
        });
    });
    rs.iter().for_each(|&(i, last)| {
        (i..=last).filter(|&g| ticked[g]).for_each(|g| {
            let pos = o.len() as u32;
            patch32(o, slots[g], pos);
            glyph_layer(o, per[g]);
        });
    });
}

/// A glyph's contours: counts, each contour's data offset (relative to the
/// start of this record) and name offset, then the verb streams.
fn glyph_layer(o: &mut Vec<u8>, contours: &[Contour]) {
    let contours: Vec<&Contour> = contours.iter().filter(|c| !c.points.is_empty()).collect();
    let base = o.len();
    put16(o, contours.len() as u16);
    put16(o, 0); // references
    put16(o, 0); // images
    contours.iter().for_each(|_| {
        put16(o, 0); // filled in below
        put16(o, 0); // no contour name
    });
    contours.iter().enumerate().for_each(|(k, c)| {
        let pos = o.len();
        patch16(o, base + 6 + 4 * k, (pos - base) as u16);
        contour_verbs(o, c);
    });
}

type P = (f32, f32);

#[derive(Clone, Copy)]
enum Seg {
    Line(P),
    Quad(P, P),
    Cubic(P, P, P),
}

impl Seg {
    fn end(&self) -> P {
        match *self {
            Seg::Line(p) | Seg::Quad(_, p) | Seg::Cubic(_, _, p) => p,
        }
    }
}

fn mid(a: P, b: P) -> P {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

/// A contour as FontForge holds it: a start point and the splines from
/// it. A closed contour starts at its first on-curve point and ends with
/// the segment back to it; one of only quadratic controls starts at the
/// implied point between its last and first.
fn segments(c: &Contour) -> (P, Vec<Seg>, bool) {
    let pts = &c.points;
    let closed = c.is_closed();
    let xy = |p: &Point| (p.x, p.y);
    let (start, order): (P, Vec<Point>) = if !closed {
        (xy(&pts[0]), pts[1..].to_vec())
    } else {
        match pts.iter().position(Point::on_curve) {
            Some(s) => (xy(&pts[s]), pts[s + 1..].iter().chain(&pts[..=s]).copied().collect()),
            None => {
                let m = mid(xy(&pts[pts.len() - 1]), xy(&pts[0]));
                (m, pts.iter().copied().chain(std::iter::once(Point::new(m.0, m.1, PointType::QCurve))).collect())
            }
        }
    };
    let mut segs = Vec::new();
    let mut offs: Vec<P> = Vec::new();
    order.iter().for_each(|p| {
        if !p.on_curve() {
            offs.push(xy(p));
            return;
        }
        let to = xy(p);
        match (p.typ, offs.len()) {
            (_, 0) => segs.push(Seg::Line(to)),
            (PointType::QCurve, _) => {
                offs.windows(2).for_each(|w| segs.push(Seg::Quad(w[0], mid(w[0], w[1]))));
                segs.push(Seg::Quad(offs[offs.len() - 1], to));
            }
            (_, 1) => segs.push(Seg::Quad(offs[0], to)),
            (_, k) => segs.push(Seg::Cubic(offs[0], offs[k - 1], to)),
        }
        offs.clear();
    });
    (start, segs, closed)
}

/// The smallest data size holding `v` exactly: byte, short or 24.8 fixed.
fn data_size(v: f32) -> u8 {
    let i = v.round_ties_even();
    if i != v || !(-32768.0..=32767.0).contains(&i) {
        V_F
    } else if !(-128.0..=127.0).contains(&i) {
        V_S
    } else {
        V_B
    }
}

fn put_verb(o: &mut Vec<u8>, verb: u8, vals: &[f32]) {
    let m = vals.iter().map(|&v| data_size(v)).max().unwrap_or(V_B);
    o.push(verb | m);
    vals.iter().for_each(|&v| match m {
        V_F => put32(o, (v * 256.0).round_ties_even() as i32 as u32),
        V_S => put16(o, v.round_ties_even() as i32 as u16),
        _ => o.push(v.round_ties_even() as i32 as u8),
    });
}

fn contour_verbs(o: &mut Vec<u8>, c: &Contour) {
    let (start, segs, closed) = segments(c);
    // A closing line is left to the close verb.
    let n = if closed && matches!(segs.last(), Some(Seg::Line(_))) { segs.len() - 1 } else { segs.len() };
    put_verb(o, V_MOVE_TO, &[start.0, start.1]);
    let (mut cur, mut last_cp, mut was_implicit) = (start, start, false);
    segs[..n].iter().enumerate().for_each(|(k, seg)| {
        let to = seg.end();
        let (dx, dy) = (to.0 - cur.0, to.1 - cur.1);
        if dx == 0.0 && dy == 0.0 {
            // FontForge writes nothing for a spline that ends where it starts.
        } else {
            match *seg {
                Seg::Line(_) if dx == 0.0 => put_verb(o, V_VLINE_TO, &[dy]),
                Seg::Line(_) if dy == 0.0 => put_verb(o, V_HLINE_TO, &[dx]),
                Seg::Line(_) => put_verb(o, V_LINE_TO, &[dx, dy]),
                Seg::Quad(cp, _) => {
                    let base = if was_implicit { last_cp } else { cur };
                    let (x1, y1) = (cp.0 - base.0, cp.1 - base.1);
                    // An on-curve point midway between its controls is implied,
                    // as TrueType leaves it out (SPInterpolate). Never the start.
                    let implicit = match segs.get(k + 1) {
                        Some(Seg::Quad(next, _)) => {
                            let m = mid(cp, *next);
                            (to.0 - m.0).abs() <= 0.1 && (to.1 - m.1).abs() <= 0.1
                        }
                        _ => false,
                    };
                    if implicit {
                        match (x1 == 0.0, y1 == 0.0) {
                            (true, _) => put_verb(o, V_QVIMPLICIT, &[y1]),
                            (_, true) => put_verb(o, V_QHIMPLICIT, &[x1]),
                            _ => put_verb(o, V_QIMPLICIT, &[x1, y1]),
                        }
                    } else {
                        put_verb(o, V_QCURVE_TO, &[x1, y1, to.0 - cp.0, to.1 - cp.1]);
                    }
                    was_implicit = implicit;
                }
                Seg::Cubic(c1, c2, _) => {
                    let (o1, o2, o3) = ((c1.0 - cur.0, c1.1 - cur.1), (c2.0 - c1.0, c2.1 - c1.1), (to.0 - c2.0, to.1 - c2.1));
                    if o1.0 == 0.0 && o3.1 == 0.0 {
                        put_verb(o, V_VHCURVE_TO, &[o1.1, o2.0, o2.1, o3.0]);
                    } else if o1.1 == 0.0 && o3.0 == 0.0 {
                        put_verb(o, V_HVCURVE_TO, &[o1.0, o2.0, o2.1, o3.1]);
                    } else {
                        put_verb(o, V_CURVE_TO, &[o1.0, o1.1, o2.0, o2.1, o3.0, o3.1]);
                    }
                }
            }
        }
        if let Seg::Quad(cp, _) = *seg {
            last_cp = cp;
        }
        cur = to;
    });
    o.push(if closed { V_CLOSE } else { V_END });
}

// ------------------------------------------------------------------- input

struct Cur<'a> {
    d: &'a [u8],
    at: usize,
}

impl Cur<'_> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.d.get(self.at)?;
        self.at += 1;
        Some(v)
    }
    fn u16(&mut self) -> Option<u16> {
        let b = self.d.get(self.at..self.at + 2)?;
        self.at += 2;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        let b = self.d.get(self.at..self.at + 4)?;
        self.at += 4;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn coord(&mut self, m: u8) -> Option<f32> {
        Some(match m {
            V_B => self.u8()? as i8 as f32,
            V_S => self.u16()? as i16 as f32,
            _ => self.u32()? as i32 as f32 / 256.0,
        })
    }
}

fn at(d: &[u8], at: usize) -> Cur<'_> {
    Cur { d, at }
}

/// A NUL-terminated UTF-8 string.
fn cstr(d: &[u8], at: usize) -> String {
    let s = d.get(at..).unwrap_or(&[]);
    String::from_utf8_lossy(&s[..s.iter().position(|&b| b == 0).unwrap_or(s.len())]).into_owned()
}

/// Applies a `PfEd` table to a font read from the same sfnt.
pub fn read(data: &[u8], font: &mut Font) {
    let mut r = at(data, 0);
    if r.u32() != Some(0x0001_0000) {
        return;
    }
    let Some(n) = r.u32() else { return };
    let subs: Vec<([u8; 4], usize)> = (0..(n as usize).min(MAX_READ_SUBTABLES)).map_while(|_| Some((r.u32()?.to_be_bytes(), r.u32()? as usize))).collect();
    subs.iter().for_each(|(tag, off)| match tag {
        b"fcmt" | b"flog" => read_font_comment(data, *off, tag == b"flog", font),
        b"cmnt" => read_glyph_comments(data, *off, font),
        b"colr" => read_colours(data, *off, font),
        b"guid" => read_guides(data, *off, font),
        b"layr" => read_layers(data, *off, font),
        // cvt comments and lookup names have nowhere to go.
        _ => {}
    });
}

fn read_font_comment(d: &[u8], base: usize, fontlog: bool, font: &mut Font) {
    let mut r = at(d, base);
    let Some(version @ (0 | 1)) = r.u16() else { return };
    let Some(len) = r.u16() else { return };
    let text = if version == 1 {
        let b = d.get(r.at..(r.at + len as usize).min(d.len())).unwrap_or(&[]);
        String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]).into_owned()
    } else {
        // Version 0: one 16-bit unit per character, Latin-1 in its low byte.
        (0..len).map_while(|_| r.u16()).take_while(|&u| u != 0).map(|u| char::from(u as u8)).collect()
    };
    if fontlog {
        font.extra.lib.insert(attr("fontlog"), Value::String(text));
    } else {
        crate::fontinfo::set(font, "note", Some(Value::String(text)));
    }
}

fn read_glyph_comments(d: &[u8], base: usize, font: &mut Font) {
    let mut r = at(d, base);
    let Some(version @ (0 | 1)) = r.u16() else { return };
    let Some(n) = r.u16() else { return };
    let count = font.glyphs.len();
    let ranges: Vec<(usize, usize, usize)> = (0..n).map_while(|_| Some((r.u16()? as usize, r.u16()? as usize, r.u32()? as usize))).filter(|&(s, e, _)| s <= e && e < count).collect();
    let key = attr("comment");
    ranges.iter().for_each(|&(start, end, off)| {
        let mut r = at(d, base + off);
        // One offset per glyph and a guard; zero for a glyph with none.
        let offs: Vec<usize> = (start..=end + 1).map_while(|_| r.u32().map(|v| v as usize)).collect();
        (start..=end).zip(0..).for_each(|(g, k)| {
            let Some(&o) = offs.get(k).filter(|&&o| o != 0) else { return };
            // A glyph's string ends where the next one present starts.
            let Some(&next) = offs[k + 1..].iter().find(|&&x| x != 0) else { return };
            let Some(len) = next.checked_sub(o) else { return };
            let text = if version == 1 {
                let b = d.get(base + o..(base + o + len).min(d.len())).unwrap_or(&[]);
                String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]).into_owned()
            } else {
                let mut r = at(d, base + o);
                let units: Vec<u16> = (0..len / 2).map_while(|_| r.u16()).take_while(|&u| u != 0).collect();
                char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
            };
            font.glyphs[g].lib.insert(key.clone(), Value::String(text));
        });
    });
}

fn read_colours(d: &[u8], base: usize, font: &mut Font) {
    let mut r = at(d, base);
    if r.u16() != Some(0) {
        return;
    }
    let Some(n) = r.u16() else { return };
    let count = font.glyphs.len();
    (0..n).map_while(|_| Some((r.u16()? as usize, r.u16()? as usize, r.u32()?))).filter(|&(s, e, _)| s <= e && e < count).for_each(|(s, e, col)| {
        let mark = (col != COLOR_DEFAULT).then(|| format!("{},{},{},1", ((col >> 16) & 255) as f64 / 255.0, ((col >> 8) & 255) as f64 / 255.0, (col & 255) as f64 / 255.0));
        font.glyphs[s..=e].iter_mut().for_each(|g| g.mark = mark.clone());
    });
}

fn read_guides(d: &[u8], base: usize, font: &mut Font) {
    let mut r = at(d, base);
    let Some(version @ 0..=1) = r.u16() else { return };
    let (Some(v), Some(h), Some(_), Some(off)) = (r.u16(), r.u16(), r.u16(), r.u16()) else { return };
    let guides = if off != 0 {
        read_glyph_layer(d, base + off as usize, version).unwrap_or_default()
    } else {
        // Positions only: lines across three ems, newest first as
        // FontForge prepends them.
        let em = font.info.units_per_em;
        let pos: Vec<f32> = (0..v as usize + h as usize).map_while(|_| {
                let p = r.u16()? as i16 as f32;
                r.u16()?; // name offset
                Some(p)
            })
            .collect();
        let line = |a: P, b: P| Contour { points: vec![Point::new(a.0, a.1, PointType::Move), Point::new(b.0, b.1, PointType::Line)] };
        let (vs, hs) = pos.split_at((v as usize).min(pos.len()));
        hs.iter().rev().map(|&y| line((-em, y), (2.0 * em, y))).chain(vs.iter().rev().map(|&x| line((x, -em), (x, 2.0 * em)))).collect()
    };
    if !guides.is_empty() {
        font.extra.lib.insert(attr("guide"), contours_to_plist(&guides));
    }
}

/// A glyph's contours in one layer. References and spiros have no place
/// in the model and are skipped.
fn read_glyph_layer(d: &[u8], base: usize, version: u16) -> Option<Vec<Contour>> {
    let mut r = at(d, base);
    let cc = r.u16()?;
    if version == 1 {
        r.u16()?; // references
    }
    r.u16()?; // images
    let offs: Vec<u16> = (0..cc).map(|_| r.u16().zip(r.u16()).map(|(o, _)| o)).collect::<Option<_>>()?;
    Some(offs.iter().filter_map(|&o| read_contour(d, base + o as usize)).collect())
}

fn read_contour(d: &[u8], base: usize) -> Option<Contour> {
    let mut r = at(d, base);
    let verb = r.u8()?;
    if verb & !3 != V_MOVE_TO {
        // FontForge puts a lone point at the origin for a contour that
        // does not begin with a move.
        return Some(Contour { points: vec![Point::new(0.0, 0.0, PointType::Move)] });
    }
    let start = (r.coord(verb & 3)?, r.coord(verb & 3)?);
    let mut pts = vec![Point::new(start.0, start.1, PointType::Move)];
    let (mut cur, mut last_cp, mut was_implicit) = (start, start, false);
    let pt = |p: P, typ: PointType| Point::new(p.0, p.1, typ);
    let close = loop {
        let Some(verb) = r.u8() else { break false };
        let (v, m) = (verb & !3, verb & 3);
        if m == 3 {
            break false;
        }
        if verb == V_CLOSE || verb == V_END {
            break verb == V_CLOSE;
        }
        let Some(()) = (|| {
            match v {
                V_LINE_TO..=V_VLINE_TO => {
                    let (dx, dy) = match v {
                        V_LINE_TO => (r.coord(m)?, r.coord(m)?),
                        V_HLINE_TO => (r.coord(m)?, 0.0),
                        _ => (0.0, r.coord(m)?),
                    };
                    cur = (cur.0 + dx, cur.1 + dy);
                    pts.push(pt(cur, PointType::Line));
                    was_implicit = false;
                }
                V_QCURVE_TO..=V_QVIMPLICIT => {
                    let off = match v {
                        V_QHIMPLICIT => (r.coord(m)?, 0.0),
                        V_QVIMPLICIT => (0.0, r.coord(m)?),
                        _ => (r.coord(m)?, r.coord(m)?),
                    };
                    // After an implied point the control is relative to the
                    // previous control, as the writer puts it.
                    let b = if was_implicit { last_cp } else { cur };
                    let cp = (b.0 + off.0, b.1 + off.1);
                    if was_implicit {
                        cur = mid(last_cp, cp);
                    }
                    pts.push(pt(cp, PointType::OffCurve));
                    last_cp = cp;
                    if v == V_QCURVE_TO {
                        let off2 = (r.coord(m)?, r.coord(m)?);
                        cur = (cp.0 + off2.0, cp.1 + off2.1);
                        pts.push(pt(cur, PointType::QCurve));
                        was_implicit = false;
                    } else {
                        was_implicit = true;
                    }
                }
                V_CURVE_TO..=V_HVCURVE_TO => {
                    let (o1, o2, o3) = match v {
                        V_CURVE_TO => ((r.coord(m)?, r.coord(m)?), (r.coord(m)?, r.coord(m)?), (r.coord(m)?, r.coord(m)?)),
                        V_VHCURVE_TO => {
                            let y1 = r.coord(m)?;
                            let o2 = (r.coord(m)?, r.coord(m)?);
                            ((0.0, y1), o2, (r.coord(m)?, 0.0))
                        }
                        _ => {
                            let x1 = r.coord(m)?;
                            let o2 = (r.coord(m)?, r.coord(m)?);
                            ((x1, 0.0), o2, (0.0, r.coord(m)?))
                        }
                    };
                    let c1 = (cur.0 + o1.0, cur.1 + o1.1);
                    let c2 = (c1.0 + o2.0, c1.1 + o2.1);
                    cur = (c2.0 + o3.0, c2.1 + o3.1);
                    pts.extend([pt(c1, PointType::OffCurve), pt(c2, PointType::OffCurve), pt(cur, PointType::Curve)]);
                    was_implicit = false;
                }
                _ => return None,
            }
            Some(())
        })() else {
            break false;
        };
    };
    if close {
        if was_implicit {
            // Trailing controls run into the start through implied points.
            pts[0].typ = PointType::QCurve;
        } else if pts.len() > 1 && cur == start {
            // The last point lands on the first: they are one point.
            let last = pts.pop().unwrap();
            pts[0].typ = last.typ;
        } else {
            pts[0].typ = PointType::Line;
        }
    }
    let mut c = Contour { points: pts };
    infer_smooth(&mut c);
    Some(c)
}

fn read_layers(d: &[u8], base: usize, font: &mut Font) {
    let mut r = at(d, base);
    let Some(version @ 0..=1) = r.u16() else { return };
    let Some(lcnt) = r.u16() else { return };
    let entries: Vec<(u16, u16, u32)> = (0..lcnt).map_while(|_| Some((r.u16()?, r.u16()?, r.u32()?))).collect();
    let name = |off: u16| if off == 0 { "Unnamed".to_string() } else { cstr(d, base + off as usize) };
    // Each quadratic or cubic layer gets a font layer: the first, unless it
    // is a foreground layer, replaces the background; the rest follow the
    // foreground in order. Spiro layers (type 1) are skipped.
    let start = usize::from(entries.first().is_some_and(|e| e.0 & 0xff == 1));
    let mut l = if entries.get(start).is_some_and(|e| e.0 & 0x100 != 0) { 2 } else { 0 };
    let mut targets: Vec<(usize, &(u16, u16, u32))> = Vec::new();
    entries.iter().skip(start).filter(|e| matches!(e.0 & 0xff, 2 | 3)).for_each(|e| {
        targets.push((l, e));
        l = if l == 0 { 2 } else { l + 1 };
    });
    let count = font.glyphs.len();
    targets.into_iter().for_each(|(l, &(typ, name_off, data_off))| {
        let layer_name = (l >= 2).then(|| name(name_off));
        if let Some(n) = &layer_name {
            if !font.layers.contains(n) {
                font.layers.push(n.clone());
            }
            font.extra.lib.insert(attr(&format!("layer.{n}")), Value::Array(vec![Value::Boolean(typ & 0xff == 2), Value::Boolean(typ & 0x100 == 0)]));
        }
        let mut r = at(d, base + data_off as usize);
        let Some(rcnt) = r.u16() else { return };
        let ranges: Vec<(usize, usize, usize)> = (0..rcnt).map_while(|_| Some((r.u16()? as usize, r.u16()? as usize, r.u32()? as usize))).filter(|&(s, e, _)| s <= e && e < count).collect();
        ranges.iter().for_each(|&(s, e, off)| {
            let mut r = at(d, base + off);
            let loca: Vec<u32> = (s..=e).map_while(|_| r.u32()).collect();
            (s..=e).zip(loca).filter(|&(_, o)| o != 0).for_each(|(g, o)| {
                let Some(cs) = read_glyph_layer(d, base + o as usize, version) else { return };
                let glyph = &mut font.glyphs[g];
                match &layer_name {
                    None => glyph.background = cs,
                    Some(n) => drop(glyph.layers.insert(n.clone(), cs)),
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::Glyph;

    fn pt(x: f32, y: f32, typ: PointType) -> Point {
        Point::new(x, y, typ)
    }

    fn shape(cs: &[Contour]) -> Vec<Vec<(f32, f32, PointType)>> {
        cs.iter().map(|c| c.points.iter().map(|p| (p.x, p.y, p.typ)).collect()).collect()
    }

    #[test]
    fn round_trips_comments_colours_and_layers() {
        use PointType::*;
        let glyph = |name: &str| Glyph { name: name.into(), ..Default::default() };
        let mut font = Font::new(Default::default(), String::new(), vec![glyph(".notdef"), glyph("A"), glyph("B"), glyph("C")], Default::default(), crate::Format::Ufo, crate::Source::Imported, Default::default());
        font.layers = vec!["Sketch".into()];
        crate::fontinfo::set(&mut font, "note", Some(Value::String("Font note".into())));
        let background = vec![
            Contour { points: vec![pt(0., 0., Curve), pt(10., 0., Line), pt(10., 5., OffCurve), pt(0., 5., OffCurve)] },
            // A closed contour of one on-curve point.
            Contour { points: vec![pt(1., 1., Line)] },
            Contour { points: vec![pt(0., 0., Line), pt(0., 10., OffCurve), pt(10., 10., OffCurve), pt(10., 0., QCurve)] },
            Contour { points: vec![pt(0.5, -300., Move), pt(2000., 70000.25, Line)] },
        ];
        let sketch = vec![Contour { points: vec![pt(0., 0., Line), pt(100., 0., Line), pt(100., 100., Line)] }];
        {
            let a = &mut font.glyphs[1];
            a.lib.insert(attr("comment"), Value::String("Comment on A".into()));
            a.mark = Some("1,0,0,1".into());
            a.background = background.clone();
        }
        font.glyphs[3].lib.insert(attr("comment"), Value::String("C".into()));
        font.glyphs[3].mark = Some("1,0,0,1".into());
        font.glyphs[3].layers.insert("Sketch".into(), sketch.clone());
        font.extra.lib.insert(attr("guide"), contours_to_plist(&[Contour { points: vec![pt(0., -1000., Move), pt(0., 2000., Line)] }]));

        let all = Flags { no_fftm: false, comments: true, colors: true, lookups: true, guides: true, background: true, layers: true };
        assert!(table(&font, &Flags::default()).is_none());
        let data = table(&font, &all).unwrap();
        assert_eq!(data.len() % 4, 0);

        let mut back = Font::new(Default::default(), String::new(), vec![glyph(".notdef"), glyph("A"), glyph("B"), glyph("C")], Default::default(), crate::Format::Ufo, crate::Source::Imported, Default::default());
        read(&data, &mut back);
        let comment = |f: &Font, g: usize| f.glyphs[g].lib.get(&attr("comment")).and_then(Value::as_string).map(str::to_string);
        assert_eq!(comment(&back, 1).as_deref(), Some("Comment on A"));
        assert_eq!(comment(&back, 2), None);
        assert_eq!(comment(&back, 3).as_deref(), Some("C"));
        assert_eq!(crate::fontinfo::get(&back, "note").and_then(|v| v.as_string().map(str::to_string)).as_deref(), Some("Font note"));
        assert_eq!(back.glyphs[1].mark.as_deref(), Some("1,0,0,1"));
        assert_eq!(back.glyphs[2].mark, None);
        assert_eq!(back.glyphs[3].mark.as_deref(), Some("1,0,0,1"));
        assert_eq!(shape(&back.glyphs[1].background), shape(&background));
        assert!(back.glyphs[3].background.is_empty());
        assert_eq!(back.layers, vec!["Sketch".to_string()]);
        assert_eq!(shape(&back.glyphs[3].layers["Sketch"]), shape(&sketch));
        assert_eq!(shape(&back.extra.lib.get(&attr("guide")).map(contours_from_plist).unwrap()), vec![vec![(0., -1000., Move), (0., 2000., Line)]]);
    }
}
