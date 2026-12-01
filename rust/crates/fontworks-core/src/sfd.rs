//! FontForge `.sfd` import, ported from the parts of `fontforge/sfd.cpp`
//! that carry the design: names and metrics, glyphs with their foreground
//! splines, references, unicode values, and glyph kerning pairs.
//!
//! Hinting, TrueType instructions, OpenType lookups, kerning classes,
//! anchors, bitmaps (`BDFChar`) and background layers are skipped; they are
//! listed in gameplan.md under M7. An imported font saves as a UFO beside
//! the `.sfd`.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::font::{Component, Font, Format, Glyph, Source};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::outline::{Contour, Point, PointType};
use crate::splinesave::{merge_dstem, DStem};
use crate::LoadError;

/// A glyph as read, before references and kerning are resolved to names.
#[derive(Default)]
struct Raw {
    glyph: Glyph,
    enc: i64,
    orig: Option<usize>,
    /// (target index, is-orig-pos, transform)
    refs: Vec<(usize, bool, [f64; 6])>,
    /// (target index, is-orig-pos, value)
    kerns: Vec<(usize, bool, f64)>,
    vkerns: Vec<(usize, bool, f64)>,
    /// PST, `Script:` and kerning lines, for the lookups.
    ot: Vec<String>,
    /// Anchor points: class and FontForge type.
    anchor_types: Vec<(String, String)>,
}

fn nums(s: &str) -> Vec<f64> {
    s.split_whitespace().filter_map(|t| t.parse::<f64>().ok()).collect()
}

/// Parses the spline lines of one layer into contours. A contour closes
/// when its last point lands on its first; FontForge writes the start
/// point again instead of a close command.
fn splines(lines: &[&str], quadratic: bool) -> Vec<Contour> {
    splines_marked(lines, quadratic).0
}

/// Per contour lists of point indices, for the glyph lib.
fn index_lists(lists: &[Vec<usize>]) -> Option<plist::Value> {
    lists.iter().any(|m| !m.is_empty()).then(|| plist::Value::Array(lists.iter().map(|m| plist::Value::Array(m.iter().map(|&i| plist::Value::Integer((i as u64).into())).collect())).collect()))
}

/// [`splines`], with per contour the indices of the on-curve points an
/// order2 file marks as implied (flag 0x80: no TrueType point number), and
/// of the points ending a cubic curve read as a line. In an order2 file a
/// line from a point whose control has a TrueType number (`m`/`l`/`c`
/// flags `,ttf,nextcp`) is a quadratic spline with its control on that
/// point, as FontForge's `SplineRefigure2` keeps it.
/// The flag bits an SFD point keeps that the outline model does not hold
/// otherwise (default controls, rounding, acceptable extrema), per
/// contour, one per point line (the closing repeat left out).
fn point_bits(lines: &[&str]) -> Vec<Vec<i64>> {
    point_flags_masked(lines, 0x278)
}

/// Every flag bit but the open-path end, per point line as [`point_bits`].
fn point_flags_full(lines: &[&str]) -> Vec<Vec<i64>> {
    point_flags_masked(lines, 0x3ff)
}

fn point_flags_masked(lines: &[&str], mask: i64) -> Vec<Vec<i64>> {
    let mut out: Vec<Vec<i64>> = Vec::new();
    let mut first: Option<(f64, f64)> = None;
    for line in lines {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(op_at) = parts.iter().position(|t| *t == "m" || *t == "l" || *t == "c") else { continue };
        let v: Vec<f64> = parts[..op_at].iter().filter_map(|t| t.parse().ok()).collect();
        if v.len() < 2 {
            continue;
        }
        let me = (v[v.len() - 2], v[v.len() - 1]);
        let flags: i64 = parts.get(op_at + 1).and_then(|f| f.split(|c| c == ',' || c == 'x').next()?.parse().ok()).unwrap_or(0);
        if parts[op_at] == "m" {
            out.push(Vec::new());
            first = Some(me);
        } else if first.is_some_and(|f| (f.0 - me.0).abs() < 0.01 && (f.1 - me.1).abs() < 0.01) {
            continue;
        }
        if let Some(c) = out.last_mut() {
            c.push(flags & mask);
        }
    }
    out
}

fn splines_marked(lines: &[&str], quadratic: bool) -> (Vec<Contour>, Vec<Vec<usize>>, Vec<Vec<usize>>, Vec<Vec<usize>>) {
    let mut contours: Vec<Contour> = Vec::new();
    let mut implied: Vec<Vec<usize>> = Vec::new();
    let mut marks: Vec<usize> = Vec::new();
    // Points flagged never to be interpolated (SFD_PTFLAG_INTERPOLATE_NEVER).
    let mut donts: Vec<Vec<usize>> = Vec::new();
    let mut dont: Vec<usize> = Vec::new();
    let mut flats: Vec<Vec<usize>> = Vec::new();
    let mut flat: Vec<usize> = Vec::new();
    // The last point's nextcpindex: 0xfffe none yet, 0xffff not numbered.
    let mut last_ncp: u32 = 0xfffe;
    let mut current: Vec<Point> = Vec::new();
    let finish = |pts: &mut Vec<Point>, out: &mut Vec<Contour>| {
        if pts.is_empty() {
            return;
        }
        let first = pts[0];
        let last = pts[pts.len() - 1];
        if pts.len() > 1 && (first.x - last.x).abs() < 0.01 && (first.y - last.y).abs() < 0.01 {
            let closing = pts.pop().unwrap();
            pts[0].typ = closing.typ;
            pts[0].smooth = closing.smooth;
        }
        out.push(Contour { points: std::mem::take(pts) });
    };
    lines.iter().for_each(|line| {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(op_at) = parts.iter().position(|t| *t == "m" || *t == "l" || *t == "c") else { return };
        let v: Vec<f64> = parts[..op_at].iter().filter_map(|t| t.parse().ok()).collect();
        // Point type in the low bits of the flags: 0 curve, 1 corner, 2 tangent.
        let flags: u32 = parts.get(op_at + 1).and_then(|f| f.split(',').next()?.parse().ok()).unwrap_or(1);
        let smooth = flags & 3 != 1;
        // The closing point of a contour is its first again: its mark is the first's.
        let closing = parts[op_at] != "m" && current.first().is_some_and(|f| v.len() >= 2 && (f.x - v[v.len() - 2]).abs() < 0.01 && (f.y - v[v.len() - 1]).abs() < 0.01);
        let marked = quadratic && flags & 0x80 != 0 && !closing;
        // The point's own `,ttfindex,nextcpindex`, when written.
        let ncp: u32 = parts.get(op_at + 1).and_then(|f| f.split(',').nth(2)).and_then(|v| v.parse::<i64>().ok()).map_or(0xfffe, |v| if v < 0 { 0xffff } else { v as u32 });
        let numbered_line = quadratic && parts[op_at] == "l" && last_ncp < 0xfffe && !current.is_empty();
        if numbered_line {
            let from = current[current.len() - 1];
            current.push(Point::new(from.x, from.y, PointType::OffCurve));
        }
        match (parts[op_at], v.len()) {
            ("m", 2..) => {
                finish(&mut current, &mut contours);
                implied.push(std::mem::take(&mut marks));
                flats.push(std::mem::take(&mut flat));
                donts.push(std::mem::take(&mut dont));
                current.push(Point { x: v[0], y: v[1], typ: PointType::Move, smooth });
            }
            ("l", 2..) => current.push(Point { x: v[0], y: v[1], typ: if numbered_line { PointType::QCurve } else { PointType::Line }, smooth }),
            ("c", 6..) => {
                let prev = current.last().copied();
                let controls_flat = prev.is_some_and(|p| (p.x - v[0]).abs() < 0.01 && (p.y - v[1]).abs() < 0.01 && (v[2] - v[4]).abs() < 0.01 && (v[3] - v[5]).abs() < 0.01);
                if controls_flat {
                    current.push(Point { x: v[4], y: v[5], typ: PointType::Line, smooth });
                    if !quadratic {
                        flat.push(if closing { 0 } else { current.len() - 1 });
                    }
                } else if quadratic {
                    // Order2 fonts write the single control twice.
                    current.push(Point::new(v[0], v[1], PointType::OffCurve));
                    current.push(Point { x: v[4], y: v[5], typ: PointType::QCurve, smooth });
                } else {
                    current.push(Point::new(v[0], v[1], PointType::OffCurve));
                    current.push(Point::new(v[2], v[3], PointType::OffCurve));
                    current.push(Point { x: v[4], y: v[5], typ: PointType::Curve, smooth });
                }
            }
            _ => {}
        }
        if marked && !current.is_empty() {
            marks.push(current.len() - 1);
        }
        if flags & 0x100 != 0 && !closing && !current.is_empty() {
            dont.push(current.len() - 1);
        }
        last_ncp = ncp;
    });
    finish(&mut current, &mut contours);
    implied.push(marks);
    flats.push(flat);
    donts.push(dont);
    // The first entries belong to the contour before the first `m`.
    implied.remove(0);
    flats.remove(0);
    donts.remove(0);
    (contours, implied, flats, donts)
}

/// FontForge's point type (0 curve, 1 corner, 2 tangent, 3 hv curve) for
/// each point [`splines`] makes, -1 for control points, when a layer has a
/// tangent or hv curve the smooth flag cannot tell from a curve. A closed
/// contour's first point keeps its `m` line's type, as SFDCloseCheck does.
fn point_types(lines: &[&str], quadratic: bool) -> (Option<plist::Value>, Option<plist::Value>) {
    let mut all: Vec<Vec<i64>> = Vec::new();
    let mut cur: Vec<i64> = Vec::new();
    let mut at: Vec<(f64, f64)> = Vec::new();
    let finish = |cur: &mut Vec<i64>, at: &mut Vec<(f64, f64)>, all: &mut Vec<Vec<i64>>| {
        if cur.is_empty() {
            return;
        }
        let (f, l) = (at[0], at[at.len() - 1]);
        if at.len() > 1 && (f.0 - l.0).abs() < 0.01 && (f.1 - l.1).abs() < 0.01 {
            cur.pop();
        }
        all.push(std::mem::take(cur));
        at.clear();
    };
    lines.iter().for_each(|line| {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(op_at) = parts.iter().position(|t| *t == "m" || *t == "l" || *t == "c") else { return };
        let v: Vec<f64> = parts[..op_at].iter().filter_map(|t| t.parse().ok()).collect();
        let flags: i64 = parts.get(op_at + 1).and_then(|f| f.split(',').next()?.parse().ok()).unwrap_or(1);
        // The type, with the point's selection (SFD_PTFLAG_IS_SELECTED) above it.
        let typ = flags & 3 | (flags & 4) << 2;
        match (parts[op_at], v.len()) {
            ("m", 2..) => {
                finish(&mut cur, &mut at, &mut all);
                cur.push(typ);
                at.push((v[0], v[1]));
            }
            ("l", 2..) => {
                cur.push(typ);
                at.push((v[0], v[1]));
            }
            ("c", 6..) => {
                let prev = at.last().copied();
                let flat = prev.is_some_and(|p| (p.0 - v[0]).abs() < 0.01 && (p.1 - v[1]).abs() < 0.01 && (v[2] - v[4]).abs() < 0.01 && (v[3] - v[5]).abs() < 0.01);
                let offs = if flat { 0 } else if quadratic { 1 } else { 2 };
                cur.extend(std::iter::repeat_n(-1, offs));
                at.extend(std::iter::repeat_n((f64::NAN, f64::NAN), offs));
                cur.push(typ);
                at.push((v[4], v[5]));
            }
            _ => {}
        }
    });
    finish(&mut cur, &mut at, &mut all);
    let selected = all.iter().flatten().any(|t| *t >= 16).then(|| {
        plist::Value::Array(all.iter().map(|c| plist::Value::Array(std::iter::once(c.len()).chain(c.iter().enumerate().filter(|(_, t)| **t >= 16).map(|(i, _)| i)).map(|i| plist::Value::Integer((i as i64).into())).collect())).collect())
    });
    // A curve point beside a line stays a curve in FontForge (only the
    // categorizer makes it a tangent), so those files need their types too.
    let ops: Vec<&str> = lines.iter().filter_map(|line| line.split_whitespace().find(|t| *t == "m" || *t == "l" || *t == "c")).collect();
    let curve_by_line = ops.iter().enumerate().any(|(i, op)| {
        let ty = lines.iter().filter(|l| l.split_whitespace().any(|t| t == "m" || t == "l" || t == "c")).nth(i).and_then(|l| {
            let parts: Vec<&str> = l.split_whitespace().collect();
            let at = parts.iter().position(|t| *t == "m" || *t == "l" || *t == "c")?;
            parts.get(at + 1)?.split(',').next()?.parse::<i64>().ok()
        });
        ty.is_some_and(|t| t & 3 == 0) && (*op == "l" || ops.get(i + 1) == Some(&"l"))
    });
    let types: Vec<Vec<i64>> = all.into_iter().map(|c| c.into_iter().map(|t| if t < 0 { t } else { t & 3 }).collect()).collect();
    let needed = curve_by_line || types.iter().flatten().any(|t| *t >= 2);
    (needed.then(|| plist::Value::Array(types.into_iter().map(|c| plist::Value::Array(c.into_iter().map(|t| plist::Value::Integer(t.into())).collect())).collect())), selected)
}

/// Reads an `.sfd` file.
pub fn load(path: &Path) -> Result<Font, LoadError> {
    let text = read_text(path)?;
    // A Multiple Master file opened as one font is its blended instance,
    // the last subfont.
    if let Some((header, parts)) = sub_parts(&text, "BeginSubFonts:") {
        return parse_cid(&header, &parts, path);
    }
    match mm_parts(&text) {
        Some((_, parts)) => parse(parts.last().map_or("", String::as_str), path).map(|mut f| {
            f.mm = crate::mm::from_sfd(path).map(Box::new);
            f
        }),
        None => parse(&text, path),
    }
}

/// A FontForge CID-keyed SFD: the master header names the character
/// collection, and each subfont (a font dict) holds the glyphs at their
/// CIDs, its `Encoding:` lines giving each glyph's CID. Glyphs merge in CID
/// order, named `cidNNNNN` as in a CID-keyed CFF (CID 0 is `.notdef`), each remembering its
/// font dict.
fn parse_cid(header: &[&str], parts: &[String], path: &Path) -> Result<Font, LoadError> {
    let field = |k: &str| header.iter().find_map(|l| l.strip_prefix(k)).map(str::trim).unwrap_or("");
    let mut master = parse(&header.join("\n"), path)?;
    let mut glyphs: Vec<(u32, Glyph)> = Vec::new();
    let mut fds = Vec::new();
    parts.iter().enumerate().try_for_each(|(fd, part)| {
        // StartChar name, then its Encoding: CID unicode gid.
        let mut cids: HashMap<String, u32> = HashMap::new();
        let mut name = "";
        part.lines().for_each(|l| {
            if let Some(n) = l.strip_prefix("StartChar: ") {
                name = n.trim();
            } else if let Some(e) = l.strip_prefix("Encoding: ") {
                if let Some(cid) = e.split_whitespace().next().and_then(|c| c.parse().ok()) {
                    cids.insert(name.to_string(), cid);
                }
            }
        });
        let sub = parse(part, path)?;
        fds.push(if sub.info.postscript_name.is_empty() { format!("FD {fd}") } else { sub.info.postscript_name.clone() });
        sub.glyphs.into_iter().for_each(|g| {
            if let Some(&cid) = cids.get(&g.name) {
                let name = if cid == 0 { ".notdef".to_string() } else { format!("cid{cid:05}") };
                glyphs.push((cid, Glyph { name, fd: Some(fd as u16), ..g }));
            }
        });
        Ok::<_, LoadError>(())
    })?;
    glyphs.sort_by_key(|(cid, _)| *cid);
    glyphs.dedup_by_key(|(cid, _)| *cid);
    let mut font = Font::new(master.info.clone(), String::new(), glyphs.into_iter().map(|(_, g)| g).collect(), path.to_path_buf(), Format::Sfd, Source::Imported, Kerning::default());
    master.glyphs.clear();
    font.cid = Some(crate::font::Cid { registry: field("Registry:").to_string(), ordering: field("Ordering:").to_string(), supplement: field("Supplement:").parse().unwrap_or(0), fds });
    Ok(font)
}

/// The header lines before `BeginMMFonts` and each subfont as its own SFD.
fn mm_parts(text: &str) -> Option<(Vec<&str>, Vec<String>)> {
    sub_parts(text, "BeginMMFonts:")
}

/// The header lines before `marker` and each subfont after it as its own
/// SFD, up to `EndSubFonts` for CID fonts. A Multiple Master file runs on
/// past `EndMMFonts` into its blended instance, which becomes the last part.
fn sub_parts<'a>(text: &'a str, marker: &str) -> Option<(Vec<&'a str>, Vec<String>)> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| l.starts_with(marker))?;
    let mut parts = Vec::new();
    // Each subfont keeps the file's version, which decides how its lookups read.
    let version = lines.first().copied().filter(|l| l.starts_with("SplineFontDB:")).unwrap_or("SplineFontDB: 3.0");
    let mut current = vec![version];
    lines[start + 1..].iter().take_while(|l| **l != "EndSubFonts").for_each(|l| {
        if *l == "EndSplineFont" {
            parts.push(current.join("\n"));
            current = vec![version];
        } else {
            current.push(l);
        }
    });
    Some((lines[..start].to_vec(), parts))
}

/// `MacName: enc lang len "text"`, one per Mac name record FontForge keeps
/// on an axis or a named instance.
fn parse_mac_name_line(line: &str) -> Option<crate::mm::MacName> {
    let rest = line.strip_prefix("MacName:")?.trim_start();
    let (nums, body) = rest.split_once('"')?;
    let mut n = nums.split_whitespace();
    let enc: u16 = n.next()?.parse().ok()?;
    let lang: u16 = n.next()?.parse().ok()?;
    let len: usize = n.next()?.parse().ok()?;
    let bytes = octal_unquote(body, len);
    Some(crate::mm::MacName { enc, lang, name: crate::aat::mac_string(&bytes, enc as i64) })
}

/// Groups `header`'s `MacName:` lines under each line starting with
/// `anchor_prefix`, in file order (`SFDDumpMacName` always writes them
/// right after the line they belong to).
fn mac_names_after(header: &[&str], anchor_prefix: &str) -> Vec<Vec<crate::mm::MacName>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < header.len() {
        if header[i].starts_with(anchor_prefix) {
            let mut j = i + 1;
            while j < header.len() && header[j].starts_with("MacName:") {
                j += 1;
            }
            out.push(header[i + 1..j].iter().filter_map(|l| parse_mac_name_line(l)).collect());
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

/// Reverses `SFDDumpMacName`'s octal escaping (`\ooo` for control, `>=0x7f`,
/// `\\` and `"`) for exactly `len` raw bytes.
fn octal_unquote(s: &str, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut chars = s.chars();
    while out.len() < len {
        match chars.next() {
            Some('\\') => {
                let oct: String = (0..3).filter_map(|_| chars.next()).collect();
                out.push(u8::from_str_radix(&oct, 8).unwrap_or(0));
            }
            Some(c) => out.push(c as u8),
            None => break,
        }
    }
    out
}

/// `SFDDumpMacName`'s octal escaping of raw bytes.
pub(crate) fn octal_quote(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| if b < b' ' || b >= 0x7f || b == b'\\' || b == b'"' { format!("\\{b:03o}") } else { (b as char).to_string() }).collect()
}

/// Opens a FontForge Multiple Master `.sfd` as a family: one font per
/// master, axes from `MMAxis` and `MMAxisMap`, and the blended default as
/// an instance. Returns `None` for an ordinary SFD. Masters save as UFOs
/// named after their FontName, beside a designspace named after the file.
/// Also returns whether the file is Apple/GX Multiple Master (`MMCounts`'
/// third number) and the axis and named instance Mac names.
#[allow(clippy::type_complexity)]
pub fn load_mm(path: &Path) -> Result<Option<(crate::family::Family, Vec<Font>, bool, Vec<Vec<crate::mm::MacName>>, Vec<crate::mm::NamedInstance>)>, LoadError> {
    use crate::family::{Axis, Family, Instance, Master};
    let text = read_text(path)?;
    let Some((header, parts)) = mm_parts(&text) else { return Ok(None) };
    let field = |k: &str| header.iter().find_map(|l| l.strip_prefix(k)).map(str::trim).unwrap_or("");
    let numbers = |s: &str| s.split_whitespace().filter_map(|t| t.parse::<f64>().ok()).collect::<Vec<_>>();
    let counts = numbers(field("MMCounts:"));
    let (n_masters, n_axes) = (counts.first().copied().unwrap_or(0.0) as usize, counts.get(1).copied().unwrap_or(1.0) as usize);
    if n_masters == 0 || parts.len() < n_masters {
        return Err(LoadError::Io(std::io::Error::other("the Multiple Master file lists fewer fonts than masters")));
    }
    let apple = counts.get(2).copied().unwrap_or(0.0) != 0.0;
    let names: Vec<String> = field("MMAxis:").split_whitespace().map(str::to_string).collect();
    let positions = numbers(field("MMPositions:"));
    let weights = numbers(field("MMWeights:"));
    // `MMAxisMap: axis count blend=>design …`, one line per axis.
    let maps: Vec<Vec<(f64, f64)>> = (0..n_axes)
        .map(|a| {
            header
                .iter()
                .filter_map(|l| l.strip_prefix("MMAxisMap:"))
                .find(|l| l.split_whitespace().next() == Some(&a.to_string()))
                .map_or(Vec::new(), |l| {
                    l.split_whitespace().filter_map(|t| t.split_once("=>")).filter_map(|(b, d)| Some((d.parse::<f64>().ok()?, b.parse::<f64>().ok()?))).collect()
                })
        })
        .collect();
    let axis_names = mac_names_after(&header, "MMAxisMap:");
    let inst_names = mac_names_after(&header, "MMNamedInstance:");
    let named_instances: Vec<crate::mm::NamedInstance> = header
        .iter()
        .filter_map(|l| l.strip_prefix("MMNamedInstance:"))
        .zip(inst_names)
        .map(|(l, names)| crate::mm::NamedInstance { coords: l.split_whitespace().skip(1).filter_map(|t| t.parse::<f64>().ok()).collect(), names })
        .collect();
    let tag = |name: &str| match name {
        "Weight" => "wght".to_string(),
        "Width" => "wdth".to_string(),
        "OpticalSize" => "opsz".to_string(),
        "Slant" => "slnt".to_string(),
        n if apple => n.chars().chain(std::iter::repeat(' ')).take(4).collect(),
        n => n.to_lowercase().chars().chain(std::iter::repeat(' ')).take(4).collect(),
    };
    let axes: Vec<Axis> = (0..n_axes)
        .map(|a| {
            let name = names.get(a).cloned().unwrap_or_else(|| format!("Axis{a}"));
            let at = |m: usize| positions.get(m * n_axes + a).copied().unwrap_or(0.0);
            let (lo, hi) = (0..n_masters).map(at).fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(v), h.max(v)));
            Axis { tag: tag(&name), name, minimum: lo, default: lo, maximum: hi, map: maps[a].clone() }
        })
        .collect();
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut fonts = Vec::new();
    let mut masters = Vec::new();
    parts.iter().take(n_masters).enumerate().try_for_each(|(m, part)| {
        let mut font = parse(part, path)?;
        let name = part.lines().find_map(|l| l.strip_prefix("FontName: ")).unwrap_or("Master").trim().to_string();
        font.path = dir.join(format!("{name}.sfd"));
        masters.push(Master { name: font.info.style.clone(), path: dir.join(format!("{name}.ufo")), location: axes.iter().enumerate().map(|(a, ax)| (ax.name.clone(), positions.get(m * n_axes + a).copied().unwrap_or(0.0))).collect() });
        fonts.push(font);
        Ok::<_, LoadError>(())
    })?;
    // The blended default: the masters' positions weighted by MMWeights.
    let instances = parts
        .get(n_masters)
        .map(|part| Instance {
            name: part.lines().find_map(|l| l.strip_prefix("FullName: ")).unwrap_or("Default").trim().to_string(),
            location: axes
                .iter()
                .enumerate()
                .map(|(a, ax)| (ax.name.clone(), (0..n_masters).map(|m| weights.get(m).copied().unwrap_or(0.0) * positions.get(m * n_axes + a).copied().unwrap_or(0.0)).sum()))
                .collect(),
        })
        .into_iter()
        .collect();
    let stem = path.file_stem().map_or("Family".into(), |s| s.to_string_lossy().into_owned());
    Ok(Some((Family { path: dir.join(format!("{stem}.designspace")), axes, masters, instances }, fonts, apple, axis_names, named_instances)))
}

/// A font from an SFD header alone: what FontForge's fields give when read
/// from another format (as the Type 1 reader builds them).
pub(crate) fn parse_header(header: &str, path: &Path) -> Result<Font, LoadError> {
    parse(&format!("{header}BeginChars: 0 0\nEndChars\nEndSplineFont\n"), path)
}

fn parse(text: &str, path: &Path) -> Result<Font, LoadError> {
    let lines: Vec<&str> = text.lines().collect();
    let header: HashMap<&str, &str> = lines
        .iter()
        .take_while(|l| !l.starts_with("BeginChars:"))
        .filter_map(|l| l.split_once(": "))
        .collect();
    if !text.starts_with("SplineFontDB:") {
        return Err(LoadError::Io(std::io::Error::other("not a FontForge SFD file")));
    }
    let num = |k: &str| header.get(k).and_then(|v| v.trim().parse::<f64>().ok());
    // The foreground's `Layer: 1 <order2> "Fore" ...` line, which newer
    // files write instead of (or after) Order2.
    let fore_layer = lines.iter().take_while(|l| !l.starts_with("BeginChars:")).filter_map(|l| l.strip_prefix("Layer: ")).filter_map(|r| {
        let mut it = r.split_whitespace();
        (it.next()? == "1").then(|| it.next().and_then(|v| v.parse::<i32>().ok())).flatten()
    }).last();
    let quadratic = fore_layer.map_or(num("Order2") == Some(1.0), |o2| o2 != 0);
    let ascent = num("Ascent").unwrap_or(800.0);
    let descent = num("Descent").unwrap_or(200.0);
    let upm = ascent + descent;
    let style = header.get("Weight").map_or("Regular", |s| s.trim());
    let info = Info {
        family: header.get("FamilyName").map_or("", |s| s.trim()).to_string(),
        style: if style == "Medium" || style == "Book" || style == "Normal" { "Regular" } else { style }.to_string(),
        // The version string as FontForge keeps it.
        version: header.get("Version").map_or("1.000".to_string(), |v| v.trim().to_string()),
        postscript_name: header.get("FontName").map_or("", |s| s.trim()).to_string(),
        designer: String::new(),
        copyright: header.get("Copyright").map_or(String::new(), |s| quoted_eol(s.trim())),
        license: String::new(),
        weight_class: 400.0,
        units_per_em: upm,
        typo_ascender: num("OS2TypoAscent").filter(|v| *v != 0.0).unwrap_or(ascent),
        typo_descender: num("OS2TypoDescent").filter(|v| *v != 0.0).unwrap_or(-descent),
        typo_line_gap: num("OS2TypoLinegap").unwrap_or(0.0),
        hhea_ascender: num("HheadAscent").filter(|v| *v != 0.0).unwrap_or(ascent),
        hhea_descender: num("HheadDescent").filter(|v| *v != 0.0).unwrap_or(-descent),
        hhea_line_gap: num("LineGap").unwrap_or(0.0),
        win_ascent: num("OS2WinAscent").filter(|v| *v != 0.0).unwrap_or(ascent),
        win_descent: num("OS2WinDescent").filter(|v| *v != 0.0).unwrap_or(descent),
        cap_height: upm * 0.7,
        x_height: upm * 0.5,
        italic_angle: num("ItalicAngle").unwrap_or(0.0),
        use_typo_metrics: false,
        vhea: None,
        ps: {
            // Private lines read `Key length [values]`.
            let private = |key: &str| -> Vec<f64> {
                lines
                    .iter()
                    .take_while(|l| !l.starts_with("BeginChars:"))
                    .find_map(|l| l.strip_prefix(key).filter(|r| r.starts_with(' ')))
                    .and_then(|r| Some(r[r.find('[')? + 1..r.find(']')?].split_whitespace().filter_map(|t| t.parse().ok()).collect()))
                    .unwrap_or_default()
            };
            let either = |a: &str, b: &str| Some(private(a)).filter(|v| !v.is_empty()).unwrap_or_else(|| private(b));
            crate::pshints::PsHints { blue_values: private("BlueValues"), other_blues: private("OtherBlues"), stem_snap_h: either("StemSnapH", "StdHW"), stem_snap_v: either("StemSnapV", "StdVW") }
        },
    };

    // Layers past the foreground: `Layer: index quadratic "name" background`.
    let layer_names: BTreeMap<i64, String> = lines
        .iter()
        .take_while(|l| !l.starts_with("BeginChars:"))
        .filter_map(|l| l.strip_prefix("Layer: "))
        .filter_map(|l| {
            let idx: i64 = l.split_whitespace().next()?.parse().ok()?;
            let name = l.split('"').nth(1)?.to_string();
            (idx >= 2).then_some((idx, name))
        })
        .collect();
    // Glyph blocks: StartChar … EndChar.
    let mut raws: Vec<Raw> = Vec::new();
    let mut math_lines: Vec<(String, String, String)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(name) = lines[i].strip_prefix("StartChar: ") else {
            i += 1;
            continue;
        };
        let end = (i..lines.len()).find(|&j| lines[j] == "EndChar").unwrap_or(lines.len());
        let block = &lines[i + 1..end];
        let mut raw = Raw { glyph: Glyph { name: name.trim().to_string(), ..Default::default() }, enc: -1, ..Default::default() };
        // Glyph instructions: base 85 bytes up to EndTtf, or text up to EndTTInstrs.
        if let Some(at) = block.iter().position(|l| l.starts_with("TtfInstrs:")) {
            let n: usize = block[at][10..].trim().parse().unwrap_or(0);
            let data: String = block[at + 1..].iter().take_while(|l| !l.starts_with("EndTtf")).map(|l| l.trim()).collect();
            let mut code = decode85(&data);
            code.truncate(n);
            raw.glyph.instructions = Some(code);
        } else if let Some(at) = block.iter().position(|l| l.starts_with("TtInstrs:")) {
            let text: Vec<&str> = block[at + 1..].iter().take_while(|l| !l.starts_with("EndTTInstrs")).copied().collect();
            raw.glyph.instructions = crate::hinting::ff_parse(&text.join("\n"), &[]).ok();
        }
        // FontForge's widthset: a "Flags:" line with W. Glyphs without it
        // are not output unless they draw something.
        let flags = block.iter().find_map(|l| l.strip_prefix("Flags:")).unwrap_or("");
        if !flags.contains('W') {
            raw.glyph.lib.insert(format!("{}widthset", crate::ufo::ATTR_PREFIX), plist::Value::Boolean(false));
        }
        // The other Flags letters: H changed since last hinted, M manual
        // hints, O open in an editor, I instructions out of date.
        [('H', "changedsincelasthinted"), ('M', "manualHints"), ('O', "wasopen"), ('I', "instructions_out_of_date")].iter().filter(|(c, _)| flags.contains(*c)).for_each(|(_, k)| {
            raw.glyph.lib.insert(format!("{}{k}", crate::ufo::ATTR_PREFIX), plist::Value::Boolean(true));
        });
        if let Some(v) = block.iter().find_map(|l| l.strip_prefix("UnlinkRmOvrlpSave:")).and_then(|v| v.trim().parse::<i64>().ok()).filter(|v| *v != 0) {
            raw.glyph.lib.insert(format!("{}unlinkRmOvrlpSave", crate::ufo::ATTR_PREFIX), plist::Value::Boolean(true));
            let _ = v;
        }
        if let Some(d) = pickle_in(&block.join("\n")) {
            raw.glyph.lib.insert(format!("{}persistent", crate::ufo::ATTR_PREFIX), plist::Value::Data(d));
        }
        // The foreground: old files put splines right after `Fore`; newer
        // ones wrap them in SplineSet … EndSplineSet, possibly under `Layer: 1`.
        let mut fore: Vec<&str> = Vec::new();
        let mut others: BTreeMap<i64, Vec<&str>> = BTreeMap::new();
        let mut in_fore = false;
        let mut layer = 1;
        // Where the carets sat among the glyph's PST lines (FontForge keeps
        // its PST list, carets included, in file order).
        const PSTS: [&str; 12] = ["Position2:", "PairPos2:", "Substitution2:", "AlternateSubs2:", "MultipleSubs2:", "Ligature2:", "Position:", "PairPos:", "Substitution:", "AlternateSubs:", "MultipleSubs:", "Ligature:"];
        if let Some(at) = block.iter().position(|l| l.starts_with("LCarets")) {
            let before = block[..at].iter().filter(|l| PSTS.iter().any(|k| l.starts_with(k))).count();
            raw.glyph.lib.insert(format!("{}caretpos", crate::ufo::ATTR_PREFIX), plist::Value::Integer((before as i64).into()));
        }
        block.iter().for_each(|l| {
            let key = l.split(':').next().unwrap_or("");
            if crate::sfd_lookups::is_glyph_line(key) && l.contains(':') {
                raw.ot.push(l.to_string());
            }
            match key {
                "ItalicCorrection" | "TopAccentHorizontal" | "IsExtendedShape" | "GlyphVariantsVertical" | "GlyphVariantsHorizontal" | "GlyphCompositionVertical" | "GlyphCompositionHorizontal" | "GlyphCompositionVerticalIC" | "GlyphCompositionHorizontalIC" => {
                    math_lines.push((raw.glyph.name.clone(), key.to_string(), l[key.len() + 1..].trim().to_string()));
                }
                "Comment" => {
                    let c = utf7_unquote(l[8..].trim());
                    raw.glyph.lib.insert(format!("{}comment", crate::ufo::ATTR_PREFIX), plist::Value::String(c));
                }
                "Encoding" => {
                    let v = nums(&l[9..]);
                    raw.enc = v.first().map_or(-1, |e| *e as i64);
                    raw.glyph.lib.insert(format!("{}slot", crate::ufo::ATTR_PREFIX), plist::Value::Integer(raw.enc.into()));
                    if let Some(u) = v.get(1).filter(|u| **u >= 0.0).and_then(|u| char::from_u32(*u as u32)) {
                        raw.glyph.unicodes.push(u);
                    }
                    raw.orig = v.get(2).map(|o| *o as usize);
                }
                "AltUni2" | "AltUni" => {
                    // Triples: unicode, variation selector, flags.
                    // Hex triples unicode.selector.fid; FontForge lists them
                    // newest first, so they are kept in reverse file order.
                    let old_form = key == "AltUni";
                    let alts: Vec<char> = l[key.len() + 1..]
                        .split_whitespace()
                        .filter_map(|t| {
                            // The old form lists decimal code points.
                            if old_form {
                                return t.parse::<u32>().ok().and_then(char::from_u32);
                            }
                            let p: Vec<&str> = t.split('.').collect();
                            let u = u32::from_str_radix(p.first()?, 16).ok()?;
                            let vs = p.get(1).map_or(Some(u32::MAX), |v| u32::from_str_radix(v, 16).ok())?;
                            (vs == u32::MAX).then(|| char::from_u32(u)).flatten()
                        })
                        .collect();
                    // A glyph with alternates but no code point of its own
                    // keeps them all as alternates (unicodeenc -1).
                    if raw.glyph.unicodes.is_empty() && !alts.is_empty() {
                        raw.glyph.lib.insert(format!("{}noprimary", crate::ufo::ATTR_PREFIX), plist::Value::Boolean(true));
                    }
                    let at = raw.glyph.unicodes.len().min(1);
                    alts.into_iter().for_each(|u| raw.glyph.unicodes.insert(at, u));
                }
                "AnchorPoint" => {
                    // AnchorPoint: "name" x y basechar|mark|basemark|ligature|entry|exit index
                    let rest = l.split_once(':').map_or("", |(_, r)| r).trim();
                    if let Some((name, tail)) = rest.strip_prefix('"').and_then(|r| r.split_once('"')) {
                        let t: Vec<&str> = tail.split_whitespace().collect();
                        if let (Some(x), Some(y)) = (t.first().and_then(|v| v.parse::<f64>().ok()), t.get(1).and_then(|v| v.parse::<f64>().ok())) {
                            raw.anchor_types.push((name.to_string(), t.get(2).unwrap_or(&"").to_string()));
                            let mark = t.get(2).is_some_and(|k| *k == "mark");
                            let mut kinds = crate::font::anchor_kinds(&raw.glyph);
                            raw.glyph.anchors.push(crate::font::Anchor { name: if mark { format!("_{name}") } else { name.to_string() }, x, y });
                            let kind = match t.get(2).copied().unwrap_or("") {
                                "mark" => "mark",
                                "baselig" => "ligature",
                                "basemark" => "basemark",
                                "entry" => "entry",
                                "exit" => "exit",
                                _ => "base",
                            };
                            let index = if kind == "ligature" { t.get(3).and_then(|v| v.parse().ok()).unwrap_or(0) } else { -1 };
                            kinds.push((kind.to_string(), index));
                            crate::font::set_anchor_kinds(&mut raw.glyph, &kinds);
                        }
                    }
                }
                // Diagonal stems: DStem2 holds left, right and unit; the
                // old DStem holds four points, kept when they make a
                // diagonal (SFDReadDHints).
                "DStem2" | "DStem" => {
                    let v: Vec<f64> = l[key.len() + 1..].split(|c: char| c.is_whitespace() || c == '<' || c == '>').filter_map(|t| t.parse().ok()).collect();
                    let mut stems: Vec<DStem> = Vec::new();
                    if key == "DStem2" {
                        // Six numbers per stem, then its instances in <...>.
                        let text = &l[key.len() + 1..];
                        let mut rest = text;
                        while !rest.trim().is_empty() {
                            let (head, tail) = match rest.find('<') {
                                Some(a) => (&rest[..a], &rest[rest[a..].find('>').map_or(rest.len(), |e| a + e + 1)..]),
                                None => (rest, ""),
                            };
                            let n: Vec<f64> = head.split_whitespace().filter_map(|t| t.parse().ok()).collect();
                            if n.len() < 6 {
                                break;
                            }
                            // The instances: begin end pairs inside <...>.
                            let inst: Vec<f64> = rest.find('<').filter(|&a| a < rest.len() - tail.len()).map_or(Vec::new(), |a| rest[a + 1..rest.len() - tail.len()].split(|c: char| c.is_whitespace() || c == '>').filter_map(|t| t.parse().ok()).collect());
                            let r#where = inst.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect();
                            stems.push(DStem { left: (n[0], n[1]), right: (n[2], n[3]), unit: (n[4], n[5]), r#where });
                            rest = tail;
                        }
                    } else {
                        // The C reads each stem's points into the same four
                        // slots through pointers PointsDiagonalable reorders,
                        // and never resets them: a stem's points are taken
                        // in the order the stem before it left.
                        let mut bp = [0, 1, 2, 3];
                        v.chunks(8).filter(|c| c.len() == 8).for_each(|c| {
                            let pts = [(c[0], c[1]), (c[2], c[3]), (c[4], c[5]), (c[6], c[7])];
                            if let Some(unit) = points_diagonalable(upm as f64, &pts, &mut bp) {
                                let mut cur = DStem { left: pts[bp[0]], right: pts[bp[1]], unit, r#where: Vec::new() };
                                let off = |p: (f64, f64)| (p.0 - cur.left.0).mul_add(unit.0, (p.1 - cur.left.1) * unit.1);
                                let (rs, re, le) = (off(cur.right), off(pts[bp[2]]), off(pts[bp[3]]));
                                cur.r#where = vec![(if rs > 0.0 { rs } else { 0.0 }, if re > le { le } else { re })];
                                merge_dstem(upm as f64, &mut stems, cur);
                            }
                        });
                    }
                    if !stems.is_empty() {
                        let p = |a: (f64, f64)| plist::Value::Array(vec![plist::Value::Real(a.0), plist::Value::Real(a.1)]);
                        let list = stems.iter().map(|d| plist::Value::Array(vec![p(d.left), p(d.right), p(d.unit)])).collect();
                        raw.glyph.lib.insert(format!("{}dhints", crate::ufo::ATTR_PREFIX), plist::Value::Array(list));
                        // Their instances, one list per stem (glyph.dhints
                        // in Python has none).
                        if stems.iter().any(|d| !d.r#where.is_empty()) {
                            let w = stems.iter().map(|d| plist::Value::Array(d.r#where.iter().flat_map(|w| [plist::Value::Real(w.0), plist::Value::Real(w.1)]).collect())).collect();
                            raw.glyph.lib.insert(format!("{}{DHINT_WHERE}", crate::ufo::ATTR_PREFIX), plist::Value::Array(w));
                        }
                    }
                }
                "HStem" | "VStem" => {
                    // `start width[G][<mask overlaps>]`: angle brackets list
                    // where the stem is active, G marks a ghost hint, kept as
                    // a negative width the way Type 2 writes it.
                    let mut text = String::new();
                    let mut depth = 0;
                    l[6..].chars().for_each(|c| match c {
                        '<' => depth += 1,
                        '>' => {
                            depth -= 1;
                            text.push(' ');
                        }
                        _ if depth == 0 => text.push(c),
                        _ => {}
                    });
                    let tokens: Vec<&str> = text.split_whitespace().collect();
                    tokens.chunks(2).filter(|c| c.len() == 2).for_each(|c| {
                        let ghost = c[1].ends_with('G');
                        if let (Ok(at), Ok(w)) = (c[0].parse::<f64>(), c[1].trim_end_matches('G').parse::<f64>()) {
                            raw.glyph.stems.add(key == "HStem", at, if ghost { -w } else { w });
                        }
                    });
                }
                "Width" => raw.glyph.advance = nums(&l[6..]).first().copied().unwrap_or(0.0),
                "VWidth" => raw.glyph.height = nums(&l[7..]).first().copied(),
                // TeX: height depth, with two obsolete values after them
                // in old files, where 0 0 meant unset.
                "TeX" => {
                    let v = nums(&l[4..]);
                    let unset = v.len() > 2 && v[0] == 0.0 && v[1] == 0.0;
                    if !unset {
                        ["texheight", "texdepth"].iter().zip(&v).for_each(|(k, n)| {
                            raw.glyph.lib.insert(format!("{}{k}", crate::ufo::ATTR_PREFIX), plist::Value::Integer((*n as i64).into()));
                        });
                    }
                }
                // Ligature carets: a count, then each caret's position; the
                // old LCarets puts flags, a script index and a tag first.
                "LCarets2" | "LCarets" => {
                    let body = if key == "LCarets" { l.rsplit_once('\'').map_or("", |(_, r)| r) } else { &l[9..] };
                    let v = nums(body);
                    let n = v.first().copied().unwrap_or(0.0) as usize;
                    v.iter().skip(1).take(n).enumerate().for_each(|(k, x)| raw.glyph.anchors.push(crate::font::Anchor { name: format!("caret_{}", k + 1), x: *x, y: 0.0 }));
                }
                "Colour" => {
                    if let Ok(c) = u32::from_str_radix(l[7..].trim(), 16) {
                        raw.glyph.lib.insert(format!("{}color", crate::ufo::ATTR_PREFIX), plist::Value::Integer(i64::from(c).into()));
                        raw.glyph.mark = Some(format!("{},{},{},1", ((c >> 16) & 255) as f64 / 255.0, ((c >> 8) & 255) as f64 / 255.0, (c & 255) as f64 / 255.0));
                    }
                }
                "GlyphClass" => {
                    if let Ok(c) = l[11..].trim().parse::<i64>() {
                        raw.glyph.lib.insert(format!("{}glyphclass", crate::ufo::ATTR_PREFIX), plist::Value::Integer(c.into()));
                    }
                }
                "Refer" | "Ref" => {
                    let rest = l.split_once(':').map_or("", |(_, r)| r);
                    let toks: Vec<&str> = rest.split_whitespace().collect();
                    let target = toks.first().and_then(|t| t.parse::<usize>().ok());
                    // Refer: index unicode N|S a b c d e f [flags]; Ref: index unicode a b c d e f
                    // The S/N selection flag may follow the index or the
                    // unicode (SFD 1.0 "Ref: enc unicode S matrix").
                    let flag_at = (1..3).find(|k| matches!(toks.get(*k), Some(&"S") | Some(&"N")));
                    let matrix_at = flag_at.map_or(if key == "Refer" { 3 } else { 2 }, |k| k + 1);
                    let m: Vec<f64> = toks.iter().skip(matrix_at).take(6).filter_map(|t| t.parse().ok()).collect();
                    if let (Some(t), 6) = (target, m.len()) {
                        raw.refs.push((t, key == "Refer", [m[0], m[1], m[2], m[3], m[4], m[5]]));
                        // Whether the reference is selected (S), in reference order.
                        // Then the TrueType flags: 1 use my metrics, 2 round
                        // to the grid, 4 point matching with its two points.
                        let flags: Vec<i64> = toks.iter().skip(matrix_at + 6).take(3).filter_map(|t| t.parse().ok()).collect();
                        let fattr = format!("{}refflags", crate::ufo::ATTR_PREFIX);
                        if let plist::Value::Array(a) = raw.glyph.lib.entry(fattr).or_insert_with(|| plist::Value::Array(Vec::new())) {
                            a.push(plist::Value::Array(flags.iter().map(|f| plist::Value::Integer((*f).into())).collect()));
                        }
                        let selected = flag_at.and_then(|k| toks.get(k)) == Some(&"S");
                        let attr = format!("{}refselected", crate::ufo::ATTR_PREFIX);
                        if let plist::Value::Array(a) = raw.glyph.lib.entry(attr).or_insert_with(|| plist::Value::Array(Vec::new())) {
                            a.push(plist::Value::Boolean(selected));
                        }
                    }
                }
                "Kerns2" | "Kerns" | "KernsSLI" | "KernsSLIF" | "KernsSLIFO" | "VKerns2" | "VKerns" | "VKernsSLI" | "VKernsSLIF" | "VKernsSLIFO" => {
                    let vertical = key.starts_with('V');
                    let key = key.trim_start_matches('V');
                    let rest = l.split_once(':').map_or("", |(_, r)| r);
                    // Drop device tables and subtable names, keep the numbers.
                    let mut cleaned = String::new();
                    let mut depth = 0;
                    let mut quoted = false;
                    rest.chars().for_each(|c| match c {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        '"' => {
                            quoted = !quoted;
                            cleaned.push(' ');
                        }
                        _ if depth == 0 && !quoted => cleaned.push(c),
                        _ => {}
                    });
                    let v: Vec<f64> = nums(&cleaned);
                    let step = match key {
                        "Kerns2" | "Kerns" => 2,
                        "KernsSLI" => 3,
                        _ => 4,
                    };
                    let by_orig = key == "Kerns2" || key == "KernsSLIFO";
                    let list = if vertical { &mut raw.vkerns } else { &mut raw.kerns };
                    v.chunks(step).filter(|c| c.len() == step).for_each(|c| list.push((c[0] as usize, by_orig, c[1])));
                }
                _ => {}
            }
            // Spline lines start with a coordinate; keyword lines such as
            // `Ligature2: … f l` can also contain a lone m, l or c.
            let spline = l.split_whitespace().next().is_some_and(|t| t.parse::<f64>().is_ok()) && l.split_whitespace().any(|t| t == "m" || t == "l" || t == "c");
            if l.starts_with("Layer: ") {
                layer = l[7..].trim().parse().unwrap_or(1);
                in_fore = layer == 1;
            } else if *l == "Fore" {
                in_fore = true;
                layer = 1;
            } else if *l == "Back" {
                in_fore = false;
                layer = 0;
            } else if in_fore && layer == 1 && spline {
                fore.push(l);
            } else if layer != 1 && spline {
                others.entry(layer).or_default().push(l);
            }
        });
        let (contours, implied, flat, mut dont) = splines_marked(&fore, quadratic);
        // SFDGetMinimumDistances: both points of each old minimum distance
        // become never-interpolate (numbered over the foreground's points in
        // set order; one before the outline finds no points).
        let md_at = block.iter().position(|l| l.starts_with("MinimumDistance:"));
        let fore_at = block.iter().position(|l| l.trim() == "Fore");
        if let Some(md) = md_at.filter(|&m| fore_at.is_some_and(|f| f < m)).and_then(|m| block[m].strip_prefix("MinimumDistance:")) {
            let on: Vec<(usize, usize)> = contours.iter().enumerate().flat_map(|(ci, c)| c.points.iter().enumerate().filter(|(_, p)| p.on_curve()).map(move |(pi, _)| (ci, pi))).collect();
            for e in md.split_whitespace() {
                for v in e.trim_start_matches('x').split(',').filter_map(|v| v.parse::<i64>().ok()) {
                    if let Some(&(ci, pi)) = usize::try_from(v).ok().and_then(|v| on.get(v)) {
                        if !dont[ci].contains(&pi) {
                            dont[ci].push(pi);
                        }
                    }
                }
            }
        }
        raw.glyph.contours = contours;
        if quadratic {
            // The file's TrueType point numbers, kept for an unedited glyph.
            let nums: Vec<String> = fore
                .iter()
                .filter_map(|l| {
                    let parts: Vec<&str> = l.split_whitespace().collect();
                    let at = parts.iter().position(|t| *t == "m" || *t == "l" || *t == "c")?;
                    let f = parts.get(at + 1).copied().unwrap_or("");
                    Some(f.find(',').map_or(String::new(), |i| f[i..].to_string()))
                })
                .collect();
            if nums.iter().any(|n| !n.is_empty()) {
                raw.glyph.lib.insert(crate::splineutil::TTF_NUMS.to_string(), plist::Value::Array(nums.into_iter().map(plist::Value::String).collect()));
            }
        }
        let bits = point_bits(&fore);
        if bits.iter().flatten().any(|b| *b != 0) {
            raw.glyph.lib.insert(format!("{}ptbits", crate::ufo::ATTR_PREFIX), plist::Value::Array(bits.iter().map(|c| plist::Value::Array(c.iter().map(|b| plist::Value::Integer((*b).into())).collect())).collect()));
        }
        crate::splinesave::stash_sfd(&mut raw.glyph, block, &fore);
        let (types, selected) = point_types(&fore, quadratic);
        if let Some(v) = types {
            raw.glyph.lib.insert(crate::splineutil::POINT_TYPES.to_string(), v);
        }
        if let Some(v) = selected {
            raw.glyph.lib.insert(crate::splineutil::POINT_SELECTED.to_string(), v);
        }
        if let Some(v) = index_lists(&implied) {
            raw.glyph.lib.insert(crate::order2::IMPLIED.to_string(), v);
        }
        if let Some(v) = index_lists(&flat) {
            raw.glyph.lib.insert(crate::order2::FLAT.to_string(), v);
        }
        if quadratic && !raw.glyph.contours.is_empty() {
            let v = crate::splineutil::sfd_dont_marks(&raw.glyph, &dont);
            raw.glyph.lib.insert(crate::splineutil::DONT.to_string(), v);
        } else if let Some(v) = index_lists(&dont) {
            raw.glyph.lib.insert(crate::splineutil::DONT.to_string(), v);
        }
        let guessed = !raw.glyph.contours.is_empty() && renumbered_on_load(text, block);
        if guessed {
            crate::splineutil::splineoverlap::remove_null_splines(&mut raw.glyph, quadratic);
        }
        if !quadratic && guessed {
            raw.glyph.lib.insert(crate::order2::RENUMBERED.to_string(), plist::Value::Boolean(true));
        }
        others.iter().for_each(|(li, ls)| {
            let c = splines(ls, quadratic);
            if *li == 0 {
                // The background's point flags in full (the model keeps no
                // types or selection there), written back while they fit.
                let flags = point_flags_full(ls);
                if !c.is_empty() {
                    raw.glyph.lib.insert(format!("{}ptflagsback", crate::ufo::ATTR_PREFIX), plist::Value::Array(flags.iter().map(|c| plist::Value::Array(c.iter().map(|b| plist::Value::Integer((*b).into())).collect())).collect()));
                }
                raw.glyph.background = c;
            } else if let Some(name) = layer_names.get(li) {
                raw.glyph.layers.insert(name.clone(), c);
            }
        });
        raws.push(raw);
        i = end + 1;
    }

    // Index maps for resolving references and kerning.
    // Glyph positions as SFDGetChar assigns them: the file's orig_pos, a
    // running count when it is missing or 65535 ("don't know"), and the
    // end of the font when the position is already taken.
    {
        // glyphcnt starts at BeginChars' second number plus one (the
        // highest glyph saved), else its first.
        let begin: Vec<i64> = lines.iter().find_map(|l| l.strip_prefix("BeginChars:")).map_or(Vec::new(), |r| r.split_whitespace().filter_map(|t| t.parse().ok()).collect());
        let realcnt = match begin.as_slice() {
            [_, n, ..] if *n != -1 => (*n + 1).max(0) as usize,
            [c, ..] => (*c).max(0) as usize,
            _ => 0,
        };
        let (mut counter, mut count) = (0usize, realcnt);
        let mut taken: std::collections::HashSet<usize> = std::collections::HashSet::new();
        raws.iter_mut().for_each(|r| {
            let mut p = match r.orig {
                Some(65535) | None => {
                    counter += 1;
                    counter - 1
                }
                Some(p) => p,
            };
            if p < count && taken.contains(&p) {
                p = count;
            }
            count = count.max(p + 1);
            counter = counter.max(p + 1);
            taken.insert(p);
            r.orig = Some(p);
        });
    }
    let by_orig: HashMap<usize, String> = raws.iter().enumerate().map(|(i, r)| (r.orig.unwrap_or(i), r.glyph.name.clone())).collect();
    let by_enc: HashMap<i64, String> = raws.iter().map(|r| (r.enc, r.glyph.name.clone())).collect();
    let resolve = |t: usize, orig: bool, has_orig: bool| -> Option<String> {
        if orig || has_orig { by_orig.get(&t).cloned() } else { by_enc.get(&(t as i64)).cloned() }
    };
    // OpenType lookups, from the glyphs in file order.
    let glyph_ins: Vec<crate::sfd_lookups::GlyphIn> = raws
        .iter()
        .enumerate()
        .map(|(i, r)| crate::sfd_lookups::GlyphIn { name: r.glyph.name.clone(), unicode: r.glyph.unicode().map(|c| c as u32), lines: r.ot.iter().map(String::as_str).collect(), anchors: r.anchor_types.clone(), orig: r.orig.unwrap_or(i) })
        .collect();
    let head: Vec<&str> = lines.iter().take_while(|l| !l.starts_with("BeginChars:")).copied().collect();
    let ot = crate::sfd_lookups::read(&head, &glyph_ins, &|t, orig| resolve(t, orig, false)).map_err(|e| LoadError::Io(std::io::Error::other(e)))?;
    drop(glyph_ins);
    let mut pairs: BTreeMap<(String, String), f64> = BTreeMap::new();
    let mut vpairs: BTreeMap<(String, String), f64> = BTreeMap::new();
    raws.iter_mut().for_each(|r| {
        r.glyph.components = r
            .refs
            .iter()
            .filter_map(|(t, orig, m)| Some(Component { base: resolve(*t, *orig, false)?, transform: *m }))
            .collect();
        // Kern targets are encoding slots unless the keyword says otherwise
        // (Kerns2, KernsSLIFO), whatever the references use.
        r.kerns.iter().filter(|k| k.2 != 0.0).for_each(|(t, orig, v)| {
            if let Some(right) = resolve(*t, *orig, false) {
                pairs.insert((r.glyph.name.clone(), right), *v);
            }
        });
        r.vkerns.iter().filter(|k| k.2 != 0.0).for_each(|(t, orig, v)| {
            if let Some(right) = resolve(*t, *orig, false) {
                vpairs.insert((r.glyph.name.clone(), right), *v);
            }
        });
    });
    let raw_types: HashMap<String, Vec<(String, String)>> = raws.iter().filter(|r| r.anchor_types.iter().any(|(_, t)| t == "baselig")).map(|r| (r.glyph.name.clone(), r.anchor_types.clone())).collect();
    raws.sort_by_key(|r| r.orig.unwrap_or(usize::MAX));
    // The glyph's place in FontForge's glyph array, which may have holes.
    raws.iter_mut().for_each(|r| {
        if let Some(o) = r.orig {
            r.glyph.lib.insert(format!("{}orig", crate::ufo::ATTR_PREFIX), plist::Value::Integer((o as i64).into()));
        }
    });
    let glyphs: Vec<Glyph> = raws.into_iter().map(|r| r.glyph).collect();
    // Class kerning (KernClass, KernClass2, VKernClass…) as kerning groups.
    let (mut groups, mut vgroups) = (BTreeMap::new(), BTreeMap::new());
    let mut pairs = pairs;
    let mut vpairs = vpairs;
    kern_classes(&ot.kern_tables, &mut pairs, &mut groups, &mut vpairs, &mut vgroups);
    let mut font = Font::new(info, String::new(), glyphs, path.to_path_buf(), Format::Sfd, Source::Imported, Kerning::new(pairs, groups));
    font.vkerning = Kerning::new(vpairs, vgroups);
    font.layers = layer_names.values().cloned().collect();
    // Anchor classes FontForge splits for ligatures: ligature anchors move
    // to the twin, marks are copied into it.
    ot.ligature_classes.iter().for_each(|(class, twin)| {
        font.glyphs.iter_mut().for_each(|g| {
            let marks: Vec<crate::font::Anchor> = g.anchors.iter().filter(|a| a.name == format!("_{class}")).map(|a| crate::font::Anchor { name: format!("_{twin}"), ..a.clone() }).collect();
            let ligature = raw_types.get(&g.name).is_some_and(|t| t.iter().any(|(c, ty)| c == class && ty == "baselig"));
            g.anchors.iter_mut().filter(|a| ligature && a.name == *class).for_each(|a| a.name = twin.clone());
            g.anchors.extend(marks);
        })
    });
    font.lookups = ot.lookups;
    // Each glyph's PSTs in the file's order, for the writer.
    font.glyphs.iter_mut().for_each(|g| {
        if let Some(order) = ot.pst_order.get(&g.name) {
            g.lib.insert(format!("{}pstorder", crate::ufo::ATTR_PREFIX), plist::Value::Array(order.iter().map(|n| plist::Value::String(n.clone())).collect()));
        }
    });
    if !ot.anchor_order.is_empty() {
        font.extra.lib.insert(format!("{}anchorclassorder", crate::ufo::ATTR_PREFIX), plist::Value::Array(ot.anchor_order.iter().map(|n| plist::Value::String(n.clone())).collect()));
    }
    // A "MarkAttachClasses: 1" header (class 0 only) is kept as an empty
    // list: FontForge's feature file writer tells it from no header.
    let empty_classes = head.iter().any(|l| l.trim_start() == "MarkAttachClasses: 1");
    for (key, list) in [("markClasses", &ot.mark_classes), ("markSets", &ot.mark_sets)] {
        if !list.is_empty() || (key == "markClasses" && empty_classes) {
            let v = list.iter().map(|(n, g)| plist::Value::Array(vec![plist::Value::String(n.clone()), plist::Value::Array(g.iter().cloned().map(plist::Value::String).collect())])).collect();
            font.extra.lib.insert(format!("{}{key}", crate::ufo::ATTR_PREFIX), plist::Value::Array(v));
        }
    }
    lines.iter().take_while(|l| !l.starts_with("BeginChars:")).filter_map(|l| l.strip_prefix("Layer: ")).for_each(|l| {
        let t: Vec<&str> = l.split_whitespace().collect();
        if let (Some(idx), Some(name)) = (t.first().and_then(|v| v.parse::<i64>().ok()), l.split('"').nth(1)) {
            let q = t.get(1) == Some(&"1");
            let bg = l.rsplit('"').next().and_then(|r| r.split_whitespace().next()) == Some("1");
            if idx >= 2 {
                font.extra.lib.insert(format!("{}layer.{name}", crate::ufo::ATTR_PREFIX), plist::Value::Array(vec![plist::Value::Boolean(q), plist::Value::Boolean(bg)]));
            }
        }
    });
    // Bitmap strikes: BitmapFont sections of BDFChar entries, each a
    // base-85 run of rows, top row first, a bit a pixel.
    read_strikes(&lines, &mut font);
    // MATH: constants in the header, glyph data from the glyph blocks.
    let consts: Vec<(String, i32)> = lines.iter().take_while(|l| !l.starts_with("BeginChars:")).filter_map(|l| l.strip_prefix("MATH:")).filter_map(|l| {
        let (n, v) = l.split_once(':')?;
        Some((n.trim().to_string(), v.split_whitespace().next()?.parse().ok()?))
    }).collect();
    if !consts.is_empty() || !math_lines.is_empty() {
        let mut m = crate::tables::blank_math();
        consts.iter().for_each(|(n, v)| {
            if n == "MinConnectorOverlap" {
                m.min_connector_overlap = *v;
            } else if let Some(c) = m.constants.iter_mut().find(|(k, _)| *k == ot_math_name(n)) {
                c.1 = *v;
            }
        });
        math_lines.into_iter().for_each(|(g, k, v)| {
            let first = v.split_whitespace().next().and_then(|x| x.parse::<i32>().ok()).unwrap_or(0);
            match k.as_str() {
                "ItalicCorrection" => drop(m.italics.insert(g, first)),
                "TopAccentHorizontal" => drop(m.accents.insert(g, first)),
                "IsExtendedShape" if first != 0 => drop(m.extended.insert(g)),
                _ => {
                    let map = if k.contains("Vertical") { &mut m.vertical } else { &mut m.horizontal };
                    let c = map.entry(g).or_default();
                    if k.starts_with("GlyphVariants") {
                        c.variants = v.split_whitespace().map(str::to_string).collect();
                    } else if k.ends_with("IC") {
                        c.italic = first;
                    } else {
                        c.assembly = v.split_whitespace().skip(1).filter_map(|p| {
                            let (name, nums) = p.split_once('%')?;
                            let n: Vec<i32> = nums.split(',').filter_map(|x| x.parse().ok()).collect();
                            Some(crate::tables::Part { glyph: name.to_string(), extender: n.first() == Some(&1), start: *n.get(1)?, end: *n.get(2)? })
                        }).collect();
                    }
                }
            }
        });
        font.math = Some(m);
    }
    // The encoding, the font comment and the font's pickled data.
    let attr = |k: &str| format!("{}{k}", crate::ufo::ATTR_PREFIX);
    // LangName records: English designer and license go to the font info.
    let mut records = Vec::new();
    lines.iter().take_while(|l| !l.starts_with("BeginChars:")).filter_map(|l| l.strip_prefix("LangName: ")).for_each(|l| {
        let (lang, rest) = l.split_once(' ').unwrap_or((l, ""));
        let lang: i64 = lang.trim().parse().unwrap_or(0x409);
        quoted_strings(rest).into_iter().enumerate().filter(|(_, t)| !t.is_empty()).for_each(|(id, t)| {
            let mut info = font.info.clone();
            match (lang, id) {
                (0x409, 9) => info.designer = t,
                (0x409, 13) => info.license = t,
                _ => {
                    let mut d = plist::Dictionary::new();
                    [("nameID", id as i64), ("platformID", 3), ("encodingID", 1), ("languageID", lang)].iter().for_each(|(k, v)| drop(d.insert((*k).into(), plist::Value::Integer((*v).into()))));
                    d.insert("string".into(), plist::Value::String(t));
                    records.push(plist::Value::Dictionary(d));
                }
            }
            font.set_info(info);
        });
    });
    if !records.is_empty() {
        crate::fontinfo::set(&mut font, "openTypeNameRecords", Some(plist::Value::Array(records)));
    }
    if let Some(r) = header.get("sfntRevision").and_then(|v| u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok()) {
        font.extra.lib.insert(attr("sfntRevision"), plist::Value::Real(r as f64 / 65536.0));
    }
    if let Some(e) = header.get("Encoding") {
        font.extra.lib.insert(attr("encoding"), plist::Value::String(e.trim().to_string()));
    }
    if let Some(c) = header.get("UComments") {
        crate::fontinfo::set(&mut font, "note", Some(plist::Value::String(utf7_unquote(c.trim()))));
    } else if let Some(c) = header.get("Comments") {
        // Old files' comments, read as Latin-1 (latin1_2_utf8_copy).
        let text: String = quoted_eol(c.trim()).bytes().map(char::from).collect();
        crate::fontinfo::set(&mut font, "note", Some(plist::Value::String(text)));
    }
    let head_end = text.find("\nBeginChars:").unwrap_or(text.len());
    // The font's guideline layer (sf->grid), kept as its spline lines.
    if let Some(g0) = text[..head_end].find("\nGrid\n") {
        let body = &text[g0 + 6..head_end];
        let end = body.find("EndSplineSet").unwrap_or(0);
        font.extra.lib.insert(attr("grid"), plist::Value::String(body[..end].to_string()));
    }
    // The encoding map's size as the file had it (map->enccount).
    if let Some(n) = text[head_end..].lines().nth(1).and_then(|l| l.strip_prefix("BeginChars:")).and_then(|r| r.split_whitespace().next()).and_then(|t| t.parse::<i64>().ok()) {
        font.extra.lib.insert(attr("enccount"), plist::Value::Integer(n.into()));
    }
    if let Some(d) = pickle_in(&text[..head_end]) {
        font.extra.lib.insert(attr("persistent"), plist::Value::Data(d));
    }
    // Vertical metrics: glyphs without a VWidth take the em, and every
    // glyph's vertical origin is the font's VerticalOrigin (else the ascent).
    if num("HasVMetrics") == Some(1.0) || num("VerticalOrigin").is_some() || !font.vkerning.is_empty() {
        let origin = num("VerticalOrigin").unwrap_or(ascent);
        font.glyphs.iter_mut().for_each(|g| {
            g.height = Some(g.height.unwrap_or(upm));
            g.vertical_origin = Some(origin);
        });
        let mut info = font.info.clone();
        info.vhea = Some([upm / 2.0, -upm / 2.0, 0.0]);
        font.set_info(info);
    }
    // Fill x-height and cap height from the outlines, as FontForge does.
    let top = |c: char| font.index_of_char(c).and_then(|i| font.bounds(i)).map(|b| b.3);
    let (x, h) = (top('x'), top('H'));
    let mut info = font.info.clone();
    info.x_height = x.unwrap_or(info.x_height);
    info.cap_height = h.unwrap_or(info.cap_height);
    font.set_info(info);
    // A reference that uses its glyph's metrics binds the width to it
    // (SFDFixupRefs), in glyph order.
    let fattr = format!("{}refflags", crate::ufo::ATTR_PREFIX);
    for i in 0..font.glyphs.len() {
        let flags = font.glyphs[i].lib.get(&fattr).and_then(plist::Value::as_array).cloned().unwrap_or_default();
        let bound = font.glyphs[i].components.iter().zip(&flags).find(|(_, f)| f.as_array().and_then(|a| a.first()).and_then(plist::Value::as_signed_integer).is_some_and(|v| v & 1 != 0)).and_then(|(c, _)| font.index_of(&c.base));
        if let Some(b) = bound {
            let (w, bw) = (font.glyphs[i].advance, font.glyphs[b].advance);
            if w != bw {
                eprintln!("Bad sfd file. Glyph {} has width {} even though it should be\n  bound to the width of {} which is {}.", font.glyphs[i].name, w, font.glyphs[b].name, bw);
                font.glyphs[i].advance = bw;
            }
        }
    }
    // A glyph that is only an unmoved reference to a glyph of its own name
    // is another encoding of that glyph (SCDuplicate): FontForge drops it
    // and gives the glyph its code point as an alternate.
    if font.cid.is_none() {
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let mut k = 0;
        while k < font.glyphs.len() {
            let g = &font.glyphs[k];
            let dup = g.contours.is_empty() && g.layers.is_empty() && g.components.len() == 1 && g.components[0].base == g.name && g.components[0].transform == identity;
            let base = dup.then(|| font.glyphs.iter().position(|o| o.name == g.name)).flatten().filter(|b| *b != k);
            match base {
                Some(b) => {
                    let gone = font.glyphs.remove(k);
                    let b = if b > k { b - 1 } else { b };
                    let target = &mut font.glyphs[b].unicodes;
                    gone.unicodes.into_iter().for_each(|u| {
                        if !target.contains(&u) {
                            target.push(u);
                        }
                    });
                }
                None => k += 1,
            }
        }
        font.reindex();
    }
    crate::splinesave::stash_dupenc(&mut font, &lines);
    // TrueType tables kept in the file (SFDGetTtfTable, SFDGetShortTable,
    // SFDGetTtTable): fpgm, prep, cvt and maxp are the font's programs;
    // any other is a table saved to be written out as it is.
    {
        let head: Vec<&str> = lines.iter().take_while(|l| !l.starts_with("BeginChars:")).copied().collect();
        let mut tables: Vec<(String, Vec<u8>)> = Vec::new();
        let mut k = 0;
        while k < head.len() {
            let l = head[k];
            let tag_of = |r: &str| -> String { r.chars().take(4).collect() };
            if let Some(r) = l.strip_prefix("TtTable: ") {
                let tag = tag_of(r);
                let body: Vec<&str> = head[k + 1..].iter().take_while(|x| !x.starts_with("EndTTInstrs")).copied().collect();
                k += body.len() + 1;
                if let Ok(code) = crate::hinting::ff_parse(&body.join("\n"), &[]) {
                    tables.push((tag, code));
                }
            } else if let Some(r) = l.strip_prefix("ShortTable: ") {
                let tag = tag_of(r);
                let body: Vec<&str> = head[k + 1..].iter().take_while(|x| !x.starts_with("EndShort")).copied().collect();
                k += body.len() + 1;
                let words: Vec<u8> = body.iter().filter_map(|x| x.split_whitespace().next()?.parse::<i32>().ok()).flat_map(|n| (n as i16).to_be_bytes()).collect();
                tables.push((tag, words));
            } else if let Some(r) = l.strip_prefix("TtfTable: ") {
                let tag = tag_of(r);
                let len: usize = r[4.min(r.len())..].trim().parse().unwrap_or(0);
                let body: Vec<&str> = head[k + 1..].iter().take_while(|x| !x.starts_with("EndTtf")).copied().collect();
                k += body.len() + 1;
                let mut data = decode85(&body.iter().map(|x| x.trim()).collect::<String>());
                data.truncate(len);
                tables.push((tag, data));
            }
            k += 1;
        }
        let get = |t: &str| tables.iter().find(|(n, _)| n == t).map(|(_, d)| d.clone());
        if get("fpgm").is_some() || get("prep").is_some() || get("cvt ").is_some() {
            let maxp = get("maxp").unwrap_or_default();
            let word = |at: usize| maxp.get(at..at + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
            font.programs = Some(crate::hinting::Programs {
                fpgm: get("fpgm").unwrap_or_default(),
                prep: get("prep").unwrap_or_default(),
                cvt: get("cvt ").unwrap_or_default().chunks(2).filter(|c| c.len() == 2).map(|c| i16::from_be_bytes([c[0], c[1]])).collect(),
                limits: [word(14), word(16), word(18), word(20), word(22), word(24)],
            });
        }
        // ttf_tables keep file order; prep before fpgm is remembered.
        let at = |t: &str| tables.iter().position(|(n, _)| n == t);
        if let (Some(f), Some(p)) = (at("fpgm"), at("prep")) {
            if p < f {
                font.extra.lib.insert(format!("{}ttf.prepfirst", crate::ufo::ATTR_PREFIX), plist::Value::Boolean(true));
            }
        }
        if let Some(m) = get("maxp") {
            font.extra.lib.insert(format!("{}ttf.maxp", crate::ufo::ATTR_PREFIX), plist::Value::Data(m));
        }
        tables.into_iter().filter(|(t, _)| !["fpgm", "prep", "cvt ", "maxp"].contains(&t.as_str())).for_each(|(t, d)| drop(font.extra.tables.insert(t, d)));
    }
    // The Private dictionary in file order: `Key length value` lines.
    // SFDGetPrivate: a count, then `name length` and exactly that many
    // bytes after one space, which may run over lines.
    let head_end = text.find("\nBeginChars:").unwrap_or(text.len());
    if let Some(at) = text[..head_end].find("BeginPrivate:").filter(|&p| p == 0 || text.as_bytes()[p - 1] == b'\n') {
        let b = text.as_bytes();
        let mut i = at + "BeginPrivate:".len();
        let skip_ws = |i: &mut usize| {
            while *i < b.len() && b[*i].is_ascii_whitespace() {
                *i += 1;
            }
        };
        let word = |i: &mut usize| -> String {
            let s = *i;
            while *i < b.len() && !b[*i].is_ascii_whitespace() {
                *i += 1;
            }
            String::from_utf8_lossy(&b[s..*i]).into_owned()
        };
        skip_ws(&mut i);
        let cnt: usize = word(&mut i).parse().unwrap_or(0);
        let mut list: Vec<(String, String)> = Vec::new();
        for _ in 0..cnt {
            skip_ws(&mut i);
            let key = word(&mut i);
            skip_ws(&mut i);
            let n: usize = word(&mut i).parse().unwrap_or(0);
            i += 1;
            let end = (i + n).min(b.len());
            list.push((key, String::from_utf8_lossy(&b[i.min(end)..end]).into_owned()));
            i = end;
        }
        let v = list.iter().map(|(k, v)| plist::Value::Array(vec![plist::Value::String(k.clone()), plist::Value::String(v.clone())])).collect();
        font.extra.lib.insert(format!("{}privatedict", crate::ufo::ATTR_PREFIX), plist::Value::Array(v));
    }
    // GlyphClass (0 automatic, 1 no class, 2 base, 3 ligature, 4 mark,
    // 5 component) becomes the glyph's OpenType category.
    let class_attr = format!("{}glyphclass", crate::ufo::ATTR_PREFIX);
    let classes: Vec<(String, &str)> = font
        .glyphs
        .iter_mut()
        .filter_map(|g| {
            let c = g.lib.remove(&class_attr)?.as_signed_integer()?;
            Some((g.name.clone(), ["", "unassigned", "base", "ligature", "mark", "component"].get(c as usize).copied().filter(|c| !c.is_empty())?))
        })
        .collect();
    if !classes.is_empty() {
        let mut cats = font.extra.lib.get("public.openTypeCategories").and_then(|v| v.as_dictionary().cloned()).unwrap_or_default();
        classes.into_iter().for_each(|(n, c)| drop(cats.insert(n, plist::Value::String(c.into()))));
        font.extra.lib.insert("public.openTypeCategories".into(), plist::Value::Dictionary(cats));
    }
    read_header(&lines, &mut font);
    crate::lookups::sync(&mut font);
    // A version 1 file's stems may lack their instances: FontForge guesses
    // them as it reads each glyph (SCGuessHintInstancesList).
    let old = lines.first().and_then(|l| l.strip_prefix("SplineFontDB:")).and_then(|v| v.trim().parse::<f64>().ok()).is_some_and(|v| v < 2.0);
    if old {
        for i in 0..font.glyphs.len() {
            let (mut h, mut v) = crate::splinesave::glyph_stem_lists(&font.glyphs[i]);
            if h.iter().chain(&v).any(|s| s.r#where.is_empty()) {
                crate::splineutil::stemdb::guess_hint_instances(&font, i, &mut h, &mut v);
                crate::splinesave::edit_stem_lists(&mut font.glyphs[i], |hh, vv| {
                    *hh = h;
                    *vv = v;
                });
            }
        }
    }
    // The font's times, else the file's (SFTimesFromFile gives both its
    // modification time).
    let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    let head: Vec<&str> = text.lines().take_while(|l| !l.starts_with("BeginChars:")).collect();
    // Editor state SFD_Dump writes back (SaveEditorState): display size,
    // anti-aliasing and fit-to-em.
    for (key, field) in [("displaysize", "DisplaySize:"), ("antialias", "AntiAlias:"), ("fittoem", "FitToEm:")] {
        if let Some(v) = head.iter().find_map(|l| l.strip_prefix(field)).and_then(|v| v.trim().parse::<i64>().ok()) {
            font.extra.lib.insert(format!("{}{key}", crate::ufo::ATTR_PREFIX), plist::Value::Integer(v.into()));
        }
    }
    for (key, field) in [("creationtime", "CreationTime:"), ("modificationtime", "ModificationTime:")] {
        let v = head.iter().find_map(|l| l.strip_prefix(field)).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(mtime);
        font.extra.lib.insert(format!("{}{key}", crate::ufo::ATTR_PREFIX), plist::Value::Integer(v.into()));
    }
    Ok(font)
}

/// getquotedeol: `\n` is a newline, a backslash keeps the next character.
fn quoted_eol(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some(x) => out.push(x),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// The header values FontForge keeps beside the outlines: its pfminfo
/// (see [`crate::pfminfo`]), the em split, PostScript names and numbers,
/// TeX parameters and the OS/2 switches.
fn read_header(lines: &[&str], font: &mut Font) {
    let head: Vec<&str> = lines.iter().take_while(|l| !l.starts_with("BeginChars:")).copied().collect();
    let field = |k: &str| head.iter().find_map(|l| l.strip_prefix(k)).map(str::trim);
    let attr = |k: &str| format!("{}{k}", crate::ufo::ATTR_PREFIX);
    let real = |k: &str| field(k).and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok());
    // Ascent and descent stay as written; a file without them has none.
    for k in ["ascent", "descent"] {
        let v = real(if k == "ascent" { "Ascent:" } else { "Descent:" }).unwrap_or(0.0);
        font.extra.lib.insert(attr(k), plist::Value::Integer((v as i64).into()));
    }
    if let Some(v) = field("FullName:") {
        crate::fontinfo::set(font, "postscriptFullName", Some(plist::Value::String(v.to_string())));
    }
    if let Some(v) = field("Weight:") {
        crate::fontinfo::set(font, "postscriptWeightName", Some(plist::Value::String(v.to_string())));
    }
    if let Some(v) = real("UnderlinePosition:") {
        crate::fontinfo::set(font, "postscriptUnderlinePosition", Some(plist::Value::Real(v)));
    }
    if let Some(v) = real("UnderlineWidth:") {
        crate::fontinfo::set(font, "postscriptUnderlineThickness", Some(plist::Value::Real(v)));
    }
    if let Some(v) = real("UniqueID:").filter(|v| *v != 0.0) {
        crate::fontinfo::set(font, "postscriptUniqueID", Some(plist::Value::Integer((v as i64).into())));
    }
    if let Some(v) = field("XUID:") {
        font.extra.lib.insert(attr("xuid"), plist::Value::String(v.to_string()));
    }
    if let Some(v) = real("MacStyle:") {
        font.extra.lib.insert(attr("macstyle"), plist::Value::Integer((v as i64).into()));
    }
    if let Some(v) = real("OS2Version:") {
        font.extra.lib.insert(attr("os2_version"), plist::Value::Integer((v as i64).into()));
    }
    let mut info = font.info.clone();
    info.use_typo_metrics = real("OS2_UseTypoMetrics:").is_some_and(|v| v != 0.0);
    font.set_info(info);
    if let Some(v) = real("DesignSize:").filter(|v| *v != 0.0) {
        font.extra.lib.insert(attr("design_size"), plist::Value::Real(v / 10.0));
    }
    // TeXData: kind, design size (a fix_word of decipoints) and 22 fix_words,
    // kept in Python's form: the kind's name and values in font units.
    if let Some(v) = field("TeXData:") {
        let n: Vec<i64> = v.split_whitespace().filter_map(|t| t.parse().ok()).collect();
        let em = real("Ascent:").unwrap_or(0.0) + real("Descent:").unwrap_or(0.0);
        if let Some(kind) = ["unset", "text", "mathsym", "mathext"].get(n.first().copied().unwrap_or(0) as usize).filter(|k| **k != "unset") {
            let mut t = vec![plist::Value::String(kind.to_string())];
            t.extend((0..22).map(|i| plist::Value::Real((n.get(i + 2).copied().unwrap_or(0) as f64 * em / (1 << 20) as f64).round_ties_even())));
            font.extra.lib.insert(attr("texparameters"), plist::Value::Array(t));
        }
        if !font.extra.lib.contains_key(&attr("design_size")) && let Some(d) = n.get(1) {
            let size = (5 * d + (1 << 18)) >> 19;
            if size != 0 {
                font.extra.lib.insert(attr("design_size"), plist::Value::Real(size as f64 / 10.0));
            }
        }
    }
    // Strikes by pixel size, a greymap's depth in the high word, as
    // Python lists them; kept only when a strike is grey, since the model
    // holds one strike per size.
    let strikes: Vec<i64> = lines.iter().filter_map(|l| l.strip_prefix("BitmapFont: ")).filter_map(|l| {
        let v: Vec<i64> = l.split_whitespace().filter_map(|t| t.parse().ok()).collect();
        let depth = v.get(4).copied().unwrap_or(1);
        Some(if depth == 1 { *v.first()? } else { v.first()? | depth << 16 })
    }).collect();
    if strikes.iter().any(|s| *s >> 16 != 0) {
        font.extra.lib.insert(attr("bitmapSizes"), plist::Value::Array(strikes.into_iter().map(|s| plist::Value::Integer(s.into())).collect()));
    }
    // The encoding by FontForge's name for it (_FindOrMakeEncoding).
    if let Some(e) = field("Encoding:") {
        font.extra.lib.insert(attr("encoding"), plist::Value::String(encoding_name(e)));
    }
    // SFD_Read: a font of nothing but bitmaps is a bitmap font.
    match real("OnlyBitmaps:") {
        Some(v) if v != 0.0 => drop(font.extra.lib.insert(attr("onlybitmaps"), plist::Value::Integer(1.into()))),
        None if font.layers.is_empty() && font.glyphs.iter().all(|g| g.contours.is_empty() && g.components.is_empty()) => {
            font.extra.lib.insert(attr("onlybitmaps"), plist::Value::Integer(1.into()));
        }
        _ => {}
    }
    let p = crate::pfminfo::from_sfd(&head);
    crate::pfminfo::store(font, &p);
}

/// An encoding name as FontForge's encoding list spells it: old ISO 8859
/// spellings fixed, built-in encodings by their own names.
fn encoding_name(name: &str) -> String {
    let low = name.to_ascii_lowercase();
    let fixed = if let Some(n) = low.strip_prefix("iso8859_").or_else(|| low.strip_prefix("iso-8859-")).or_else(|| low.strip_prefix("iso8859-")) { format!("iso8859-{n}") } else { name.to_string() };
    match fixed.to_ascii_lowercase().as_str() {
        // The default encoding, made at start-up under this name.
        "iso8859-1" | "isolatin1" => "ISO8859-1".into(),
        "custom" => "Custom".into(),
        "original" => "Original".into(),
        "unicodebmp" | "unicode" | "iso10646" | "iso10646-1" => "UnicodeBmp".into(),
        "unicodefull" | "unicode4" | "ucs4" => "UnicodeFull".into(),
        "adobestandard" | "adobestandardencoding" | "adobe" => "AdobeStandard".into(),
        "symbol" => "Symbol".into(),
        "tex-base-encoding" => "TeX-Base-Encoding".into(),
        _ => fixed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lookups::Rule;

    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/");

    #[test]
    fn sfd_written_reads_back() {
        for src in [format!("{DIR}Caliban.sfd"), "/System/Library/Fonts/Supplemental/Times New Roman.ttf".to_string()] {
            let font = crate::open(&src).unwrap();
            let dir = std::env::temp_dir().join(format!("fontworks-test-{}-sfdw", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("W.sfd");
            std::fs::write(&file, write(&font)).unwrap();
            let back = load(&file).unwrap();
            assert_eq!(back.glyphs.len(), sfd_new_gids(&font).iter().flatten().count(), "{src}");
            let segs = |f: &Font, n: &str| -> Vec<String> {
                let mut v: Vec<String> = f.outline(f.index_of(n).unwrap()).iter().filter(|e| !matches!(e, PathEl::MoveTo(..) | PathEl::Close)).map(|e| format!("{e:?}")).collect();
                v.sort();
                v
            };
            ["A", "a", "Aacute"].iter().filter(|n| font.index_of(n).is_some()).for_each(|n| {
                assert_eq!(segs(&back, n), segs(&font, n), "{src} {n}");
                assert_eq!(back.glyph(n).unwrap().advance, font.glyph(n).unwrap().advance);
            });
            assert_eq!(back.kerning.value("A", "V"), font.kerning.value("A", "V"), "{src}");
            assert_eq!(back.info.family, font.info.family);
            // FontForge's OS/2 state, offsets and all, survives the trip,
            // and the font info's metrics resolve the same.
            // (SFDs do not keep hheadset and vheadset; FontForge's lose them too.)
            let flags = |mut p: crate::pfminfo::PfmInfo| {
                (p.hheadset, p.vheadset) = (false, false);
                p
            };
            assert_eq!(flags(crate::pfminfo::state(&back)), flags(crate::pfminfo::output_state(&font)), "{src}");
            let m = |f: &Font| (f.info.typo_ascender, f.info.typo_descender, f.info.hhea_ascender, f.info.win_descent, crate::pfminfo::ascent(f));
            assert_eq!(m(&back), m(&font), "{src}");
            let _ = std::fs::remove_dir_all(&dir);
        }
        // Caliban sets PfmFamily but no ascents, which stay offsets of zero
        // from the bounds; an edit on the screen makes one absolute.
        let mut font = crate::open(&format!("{DIR}Caliban.sfd")).unwrap();
        let p = crate::pfminfo::state(&font);
        assert!(p.pfmset && p.hheadascent_add && p.hhead_ascent == 0 && &p.os2_vendor == b"PfEd" && p.linegap == 90);
        let mut info = font.info.clone();
        info.hhea_ascender = 1234.0;
        font.set_info(info);
        let p = crate::pfminfo::state(&font);
        assert!(!p.hheadascent_add && p.hhead_ascent == 1234 && p.typoascent_add);
    }

    #[test]
    fn cid_sfd_subfonts_merge_in_cid_order_with_their_font_dicts() {
        let font = load(Path::new(&format!("{DIR}CidSample.sfd"))).unwrap();
        let cid = font.cid.as_ref().unwrap();
        assert_eq!((cid.to_string().as_str(), cid.fds.len()), ("Adobe-Identity-0", 2));
        assert_eq!(cid.fds[1], "FontworksCIDSample-Regular-Ideographs");
        let names: Vec<&str> = font.glyphs.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, [".notdef", "cid00001", "cid00002", "cid00003", "cid00007"]);
        let fd: Vec<Option<u16>> = font.glyphs.iter().map(|g| g.fd).collect();
        assert_eq!(fd, [Some(0), Some(0), Some(1), Some(0), Some(1)]);
        assert_eq!(font.glyph("cid00002").unwrap().unicode(), Some('\u{4E00}'));
        assert!(!font.glyph("cid00007").unwrap().contours.is_empty() && !font.glyph("cid00007").unwrap().stems.is_empty());
        assert_eq!(font.info.postscript_name, "FontworksCIDSample-Regular");
        // Kept through a UFO.
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-cidsfd", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::save_ufo(&font, dir.join("C.ufo")).unwrap();
        let back = crate::open(dir.join("C.ufo")).unwrap();
        assert_eq!((back.cid.as_ref(), back.glyphs.iter().map(|g| g.fd).collect::<Vec<_>>()), (Some(cid), fd));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn imports_old_and_new_sfd_with_references_and_kerning() {
        // Version 1, cubic, old `Fore` splines, `Kerns:` by encoding slot.
        let amb = load(&Path::new(DIR).join("Ambrosia.sfd")).unwrap();
        assert_eq!(amb.info.family, "Ambrosia");
        assert_eq!(amb.glyphs.len(), 246);
        let a = amb.glyph("A").unwrap();
        assert_eq!((a.advance, a.unicode()), (465.0, Some('A')));
        assert!(a.contours.iter().all(|c| c.is_closed()) && !a.contours.is_empty());
        assert!(a.contours.iter().flat_map(|c| &c.points).any(|p| p.typ == PointType::Curve));

        assert_eq!(amb.info.ps.blue_values, vec![-19.0, 0.0, 502.0, 517.0, 750.0, 768.0]);
        // `Kerns:` lines point at encoding slots: A kerns T (slot 84) by −80.
        let cal = load(&Path::new(DIR).join("Caliban.sfd")).unwrap();
        assert_eq!(cal.kerning.value("A", "T"), -80.0);
        assert_eq!(cal.kerning.value("A", "P"), -20.0);

        // Quadratic (Order2) with references.
        let dv = load(&Path::new(DIR).join("DejaVuSerif.sfd")).unwrap();
        assert!(dv.glyphs.len() > 100);
        assert!(dv.glyphs.iter().flat_map(|g| g.contours.iter().flat_map(|c| &c.points)).any(|p| p.typ == PointType::QCurve));
        let composite = dv.glyphs.iter().find(|g| !g.components.is_empty()).expect("DejaVu has composites");
        assert!(composite.components.iter().all(|c| dv.index_of(&c.base).is_some()));
        // `fl` carries a `Ligature2: … f l` line that must not read as a point.
        assert!(dv.glyph("fl").unwrap().contours.iter().all(|c| c.is_closed()));
        // Every outline survives the trip to a UFO and back.
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-sfd", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::save_ufo(&cal, dir.join("Caliban.ufo")).unwrap();
        let back = crate::open(dir.join("Caliban.ufo")).unwrap();
        assert_eq!(back.glyph("A").unwrap().contours, cal.glyph("A").unwrap().contours);
        assert_eq!(back.kerning.pairs().len(), cal.kerning.pairs().len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn modern_sfd_lookups_round_trip() {
        // Flags: W, as FontForge writes them: an empty glyph without a set
        // width is left out of a save (SFDOmit).
        let glyph = |name: &str, gid: usize, uni: i64, extra: &str| format!("StartChar: {name}\nEncoding: {gid} {uni} {gid}\nWidth: 500\nFlags: W\n{extra}EndChar\n");
        let text = [
            "SplineFontDB: 3.0\nFontName: T\nFamilyName: T\nAscent: 800\nDescent: 200\n".to_string(),
            "Lookup: 4 0 1 \"ligs\" { \"ligs-1\" } ['liga' ('latn' <'dflt' > ) ]\n".into(),
            "Lookup: 1 0 0 \"smcp\" { \"smcp-1\" } ['smcp' ('DFLT' <'dflt' > 'latn' <'dflt' 'TRK ' > ) ]\n".into(),
            "Lookup: 6 8 0 \"ctx\" { \"ctx-1\" } ['calt' ('latn' <'dflt' > ) ]\n".into(),
            "Lookup: 258 0 0 \"kern\" { \"kern-pairs\" \"kern-classes\" } ['kern' ('latn' <'dflt' > ) ]\n".into(),
            "Lookup: 260 256 0 \"marks\" { \"marks-1\" } ['mark' ('latn' <'dflt' > ) ]\n".into(),
            "MarkAttachClasses: 2\n\"top\" 5 acute\n".into(),
            "KernClass2: 2 2 \"kern-classes\"\n 1 A\n 3 V W\n 0 {} 0 {} 0 {} -80 {}\n".into(),
            "ChainSub2: glyph \"ctx-1\" 0 0 0 1\n String: 1 b\n BString: 1 a\n FString: 1 c\n 1\n  SeqLookup: 0 \"smcp\"\nEndFPST\n".into(),
            "AnchorClass2: \"top\" \"marks-1\" \n".into(),
            "BeginChars: 9 9\n".into(),
            glyph("A", 0, 65, "AnchorPoint: \"top\" 250 700 basechar 0\nKerns2: 1 -40 \"kern-pairs\" \n"),
            glyph("V", 1, 86, ""),
            glyph("W", 2, 87, ""),
            glyph("a", 3, 97, "Substitution2: \"smcp-1\" a.sc\n"),
            glyph("b", 4, 98, ""),
            glyph("c", 5, 99, ""),
            glyph("f_i", 6, -1, "Ligature2: \"ligs-1\" f i\n"),
            glyph("f", 7, 102, ""),
            glyph("i", 8, 105, ""),
            glyph("a.sc", 9, -1, ""),
            glyph("acute", 10, 180, "AnchorPoint: \"top\" 0 500 mark 0\n"),
            "EndChars\nEndSplineFont\n".into(),
        ]
        .concat();
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-sfdlk", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("L.sfd");
        std::fs::write(&file, &text).unwrap();
        let font = load(&file).unwrap();
        let names: Vec<&str> = font.lookups.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["ligs", "smcp", "ctx", "kern", "marks"]);
        let ctx = &font.lookups[2];
        assert_eq!((ctx.kind.as_str(), ctx.flags.clone()), ("gsub_contextchain", vec!["ignore_marks".to_string()]));
        assert_eq!(ctx.subtables[0].context.as_ref().unwrap().rule, "a | b @<smcp> | c");
        assert_eq!(font.lookups[1].features[0].1[1], ("latn".to_string(), vec!["dflt".to_string(), "TRK ".to_string()]));
        assert_eq!(font.lookups[0].subtables[0].rules, vec![Rule::Ligature { glyph: "f_i".into(), parts: vec!["f".into(), "i".into()] }]);
        assert!(font.lookups[0].store_in_afm);
        assert_eq!((font.lookups[4].flags.clone(), font.lookups[4].subtables[0].anchor_classes.clone()), (vec!["top".to_string()], vec!["top".to_string()]));
        // Kerning stays in the font's kerning; its subtables say so and
        // stay out of the feature code.
        let kern = &font.lookups[3];
        assert!(kern.subtables.iter().all(|s| s.kerning));
        assert_eq!(font.kerning.value("A", "V"), -40.0);
        assert_eq!(font.kerning.value("A", "W"), -80.0);
        assert_eq!(crate::lookups::kerning_class(&font, 3, 1).unwrap().offsets, vec![0, 0, 0, -80]);
        assert!(font.features.contains("sub \\a' lookup smcp \\b") || font.features.contains("sub \\a \\b' lookup smcp \\c;"), "{}", font.features);
        assert!(!font.features.contains("lookup kern {"), "{}", font.features);
        let compiled = crate::layout::compile(&font);
        assert!(compiled.problems.iter().all(|p| !p.error), "{:?}\n{}", compiled.problems, font.features);
        // Written and read back, the lookups are the same.
        let again = dir.join("L2.sfd");
        std::fs::write(&again, write(&font)).unwrap();
        let back = load(&again).unwrap();
        assert_eq!(back.lookups, font.lookups);
        assert_eq!(back.kerning.value("A", "V"), -40.0);
        assert_eq!(back.kerning.value("A", "W"), -80.0);
        assert_eq!(crate::lookups::mark_classes(&back), crate::lookups::mark_classes(&font));
        // Old files get FontForge's lookup names.
        let cal = load(&Path::new(DIR).join("Caliban.sfd")).unwrap();
        assert!(cal.lookups.iter().any(|l| l.name == "'kern' Horizontal Kerning in Latin lookup 1" && l.subtables[0].kerning), "{:?}", cal.lookups.iter().map(|l| &l.name).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multiple_master_files_open_as_a_family() {
        let path = Path::new(DIR).join("CaslonMM.sfd");
        let (family, fonts, apple, _, _) = load_mm(&path).unwrap().expect("CaslonMM is a Multiple Master");
        assert!(!apple);
        assert_eq!(fonts.len(), 2);
        assert_eq!(family.axes[0].tag, "wght");
        assert_eq!((family.axes[0].minimum, family.axes[0].maximum), (0.0, 1.0));
        assert_eq!(family.axes[0].design_to_user(1.0), 1000.0);
        assert_eq!(family.default_master(), Some(0));
        assert_eq!(family.instances[0].location["Weight"], 0.375);
        assert!(crate::family::check_compatibility(&family, &fonts.iter().collect::<Vec<_>>()).len() < fonts[0].glyphs.len() / 10);
        // The blended instance interpolates to the file's own CaslonMM glyphs.
        let blended = load(&path).unwrap();
        let model = family.model();
        let refs: Vec<&Font> = fonts.iter().collect();
        let a = family.interpolate_glyph(&model, &refs, "a", &family.instances[0].location).unwrap();
        let want = blended.glyph("a").unwrap();
        assert!((a.advance - want.advance).abs() <= 1.0, "{} vs {}", a.advance, want.advance);
        let (p, q) = (a.contours[0].points[0], want.contours[0].points[0]);
        assert!((p.x - q.x).abs() <= 1.0 && (p.y - q.y).abs() <= 1.0, "{p:?} vs {q:?}");
        // Saved masters and the written designspace open as the same family.
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-mm", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut family = family;
        family.path = dir.join("CaslonMM.designspace");
        family.masters.iter_mut().for_each(|m| m.path = dir.join(m.path.file_name().unwrap()));
        fonts.iter().zip(&family.masters).for_each(|(f, m)| crate::save_ufo(f, &m.path).unwrap());
        crate::family::save_designspace(&family).unwrap();
        let (again, masters) = crate::family::open_family(&family.path).unwrap();
        assert_eq!((again.masters.len(), masters.len(), again.instances.len()), (2, 2, 1));
        assert_eq!(again.axes[0].map, family.axes[0].map);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vertical_kerning_reaches_the_ufo_and_the_binary() {
        let vk = load(&Path::new(DIR).join("VKern.sfd")).unwrap();
        let compiled = crate::layout::compile(&vk);
        assert!(compiled.problems.iter().all(|p| !p.error), "{:?}\n{}", compiled.problems, vk.features);
        assert_eq!(vk.kerning.value("A", "V"), -246.0);
        assert_eq!(vk.vkerning.value("A.vert", "V.vert"), -246.0);
        assert!(vk.vkerning.pairs().values().all(|v| *v < 0.0));
        // No VLineGap: FontForge's default, 9% of the em.
        assert_eq!(vk.info.vhea, Some([500.0, -500.0, 90.0]));
        assert!(vk.glyphs.iter().all(|g| g.height.is_some() && g.vertical_origin == Some(800.0)));
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-vkern", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ufo = dir.join("VKern.ufo");
        crate::save_ufo(&vk, &ufo).unwrap();
        let back = crate::open(&ufo).unwrap();
        assert_eq!(back.vkerning.pairs(), vk.vkerning.pairs());
        // The generated block is stripped on load, so it never doubles.
        assert!(!back.features.contains("vkrn"));
        crate::save_ufo(&back, &ufo).unwrap();
        assert_eq!(std::fs::read_to_string(ufo.join("features.fea")).unwrap().matches("feature vkrn").count(), 1);
        use read_fonts::TableProvider;
        let bytes = crate::export::compile(&ufo).unwrap();
        let font = read_fonts::FontRef::new(&bytes).unwrap();
        let gpos = font.gpos().unwrap();
        assert!(gpos.feature_list().unwrap().feature_records().iter().any(|f| f.feature_tag() == read_fonts::types::Tag::new(b"vkrn")));
        assert!(font.vmtx().is_ok());
        // Reading the binary back recovers the vertical pairs from GPOS.
        let bin = crate::open_bytes(&bytes).unwrap();
        assert_eq!(bin.vkerning.value("A.vert", "V.vert"), -246.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

use crate::outline::PathEl;

/// Whether FontForge numbers a cubic glyph's points as it reads it: an
/// old file's stems without their active zones, or old diagonal stems,
/// send it through `SCGuessHintInstancesList` and `GlyphDataInit`, whose
/// `SCNumberPoints` leaves no control point numbered.
fn renumbered_on_load(text: &str, block: &[&str]) -> bool {
    let version: f64 = text.lines().next().and_then(|l| l.strip_prefix("SplineFontDB:")).and_then(|v| v.trim().parse().ok()).unwrap_or(3.0);
    // Stems on a line, by the numbers outside angle brackets, and their zone lists.
    let counts = |l: &str, per: usize| {
        let (mut depth, mut outside, mut zones) = (0, String::new(), 0);
        l.chars().for_each(|c| match c {
            '<' => {
                depth += 1;
                zones += 1;
            }
            '>' => {
                depth -= 1;
                outside.push(' ');
            }
            _ if depth == 0 => outside.push(c),
            _ => {}
        });
        (outside.split_whitespace().count() / per, zones)
    };
    let lacking = |key: &str, per: usize| {
        block.iter().filter_map(|l| l.strip_prefix(key)).any(|l| {
            let (stems, zones) = counts(l, per);
            stems > zones
        })
    };
    // SFDReadDHints gives old DStem lines a temporary instance, so only
    // newer files (which force new instances for them) rebuild the data.
    let old_dstems = block.iter().any(|l| l.starts_with("DStem:"));
    if version < 2.0 { lacking("HStem:", 2) || lacking("VStem:", 2) || lacking("DStem2:", 6) } else { old_dstems }
}

/// Writes a FontForge `.sfd` (version 3): font names and metrics, every
/// glyph with its outline (`m l c` splines, Order2 for quadratic fonts),
/// references, stem hints, anchors and background layer, and the
/// OpenType lookups with their glyph entries, kerning pairs (`Kerns2`) and
/// kerning classes (`KernClass2`). The reader above reads it back.
pub fn write(font: &Font) -> String {
    match &font.mm {
        Some(mm) => write_mm(font, mm),
        None => write_single(font),
    }
}

/// `%g`, as FontForge prints reals.
fn real_g(v: f64) -> String {
    if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") }
}

/// `SFDDump`/`SFD_MMDump`: the MM header (`MMCounts` through the named
/// instances' Mac names), `BeginMMFonts: N max`, each master's body (its
/// own `SFD_Dump`, without a repeated `SplineFontDB:` line) and the
/// blended default (`mm->normal`) last, then `EndMMFonts`.
fn write_mm(font: &Font, mm: &crate::mm::Mm) -> String {
    let axis_count = mm.family.axes.len();
    let mut o = String::from("SplineFontDB: 3.2\n");
    o += &format!("MMCounts: {} {axis_count} {} {}\n", mm.masters.len(), mm.apple as u8, mm.named_instances.len());
    o += "MMAxis:";
    mm.family.axes.iter().for_each(|a| o += &format!(" {}", a.name));
    o += "\n";
    o += "MMPositions:";
    mm.family.masters.iter().for_each(|m| mm.family.axes.iter().for_each(|a| o += &format!(" {}", real_g(m.location.get(&a.name).copied().unwrap_or(0.0)))));
    o += "\n";
    let weights = mm.weights(&mm.blend);
    o += "MMWeights:";
    (0..mm.masters.len()).for_each(|i| o += &format!(" {}", real_g(if mm.apple { 0.0 } else { weights.get(i).copied().unwrap_or(0.0) })));
    o += "\n";
    mm.family.axes.iter().enumerate().for_each(|(i, a)| {
        o += &format!("MMAxisMap: {i} {}", a.map.len());
        a.map.iter().for_each(|(design, blend)| o += &format!(" {}=>{}", real_g(*blend), real_g(*design)));
        o += "\n";
        mm.axis_names.get(i).into_iter().flatten().for_each(|n| o += &dump_mac_name(n));
    });
    mm.named_instances.iter().enumerate().for_each(|(i, ni)| {
        o += &format!("MMNamedInstance: {i} ");
        ni.coords.iter().for_each(|c| o += &format!(" {}", real_g(*c)));
        o += "\n";
        ni.names.iter().for_each(|n| o += &dump_mac_name(n));
    });
    let max = mm.masters.iter().map(|f| f.glyphs.len()).max().unwrap_or(0);
    o += &format!("BeginMMFonts: {} {max}\n", mm.masters.len() + 1);
    mm.masters.iter().chain(std::iter::once(font)).for_each(|f| {
        let body = write_single(f);
        o += body.strip_prefix("SplineFontDB: 3.2\n").unwrap_or(&body);
    });
    o += "EndMMFonts\n";
    o
}

/// `SFDDumpMacName`.
fn dump_mac_name(n: &crate::mm::MacName) -> String {
    let bytes = crate::aat::mac_encode(&n.name, n.enc);
    format!("MacName: {} {} {} \"{}\"\n", n.enc, n.lang, bytes.len(), octal_quote(&bytes))
}

fn write_single(font: &Font) -> String {
    let i = &font.info;
    let quadratic = font.glyphs.iter().any(crate::edit::is_quadratic);
    // The shortest decimal that reads back to the same value.
    // %g, which keeps the sign of a negative zero.
    let fmt = |v: f64| if v == 0.0 && v.is_sign_negative() { "-0".to_string() } else if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") };
    let ps = if i.postscript_name.is_empty() { format!("{}-{}", i.family, i.style).replace(' ', "") } else { i.postscript_name.clone() };
    let mut o = String::from("SplineFontDB: 3.2\n");
    let text = |k: &str| crate::fontinfo::get(font, k).and_then(|v| v.as_string().map(str::to_string));
    let number = |k: &str| crate::fontinfo::get(font, k).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)));
    let full = text("postscriptFullName").or_else(|| font.extra.lib.get(&format!("{}fullname", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_string().map(str::to_string))).unwrap_or_else(|| format!("{} {}", i.family, i.style));
    let weight = crate::pfminfo::weight_name(font).unwrap_or_else(|| i.style.clone());
    o += &format!("FontName: {ps}\nFullName: {full}\nFamilyName: {}\nWeight: {weight}\n", i.family);
    if !i.copyright.is_empty() {
        o += &format!("Copyright: {}\n", i.copyright.replace('\\', "\\\\").replace('\n', "\\n"));
    }
    let (ascent, descent) = (crate::pfminfo::ascent(font), crate::pfminfo::descent(font));
    // %g, as FontForge prints reals.
    let g = |v: f64| if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") };
    let em = i.units_per_em as f64;
    let (upos, uwidth) = (number("postscriptUnderlinePosition").unwrap_or(-em / 10.0), number("postscriptUnderlineThickness").unwrap_or(em / 20.0));
    o += &format!("Version: {}\nItalicAngle: {}\nUnderlinePosition: {}\nUnderlineWidth: {}\nAscent: {ascent}\nDescent: {descent}\n", i.version, fmt(i.italic_angle), g(upos), g(uwidth));
    // The order lives in the Layer lines; InvalidEm is FontForge's flag for
    // an em it could not use (never set here).
    o += &format!("InvalidEm: 0\nLayerCount: 2\nLayer: 0 {} \"Back\" 1\nLayer: 1 {} \"Fore\" 0\n", quadratic as u8, quadratic as u8);
    if let Some(v) = number("postscriptUniqueID").filter(|v| *v != 0.0) {
        o += &format!("UniqueID: {}\n", v as i64);
    }
    let lib_int = |k: &str| font.extra.lib.get(&format!("{}{k}", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_signed_integer);
    let wwso = crate::fontinfo::get(font, "openTypeOS2Selection").and_then(|v| v.as_array().map(|a| a.iter().any(|b| b.as_signed_integer() == Some(8)))).unwrap_or(false);
    // CreationTime, and ModificationTime as SaveEditorState is on.
    let times = format!("CreationTime: {}\nModificationTime: {}\n", lib_int("creationtime").unwrap_or(0), lib_int("modificationtime").unwrap_or(0));
    o += &crate::pfminfo::sfd_lines(&crate::pfminfo::output_state(font), (lib_int("os2_version").unwrap_or(0) as i32, wwso, i.use_typo_metrics), &times);
    if let Some(v) = lib_int("macstyle").filter(|v| *v != -1) {
        o += &format!("MacStyle: {v}\n");
    }
    // Lookups, mark classes, DEI, kerning classes and contextual rules
    // (SFD_DumpSplineFontHeader writes them before the tables).
    let ot = crate::sfd_lookups::write(font);
    o += &ot.header;
    // The font's TrueType programs and saved tables (SFDDumpTtfTable).
    if let Some(p) = &font.programs {
        let prep_first = matches!(font.extra.lib.get(&format!("{}ttf.prepfirst", crate::ufo::ATTR_PREFIX)), Some(plist::Value::Boolean(true)));
        let order = if prep_first { [("prep", &p.prep), ("fpgm", &p.fpgm)] } else { [("fpgm", &p.fpgm), ("prep", &p.prep)] };
        order.iter().filter(|(_, c)| !c.is_empty()).for_each(|(t, c)| {
            let text = crate::hinting::ff_unparse(c);
            o += &format!("TtTable: {t}\n{text}{}EndTTInstrs\n", if text.ends_with('\n') { "" } else { "\n" });
        });
        if !p.cvt.is_empty() {
            o += &format!("ShortTable: cvt  {}\n", p.cvt.len());
            p.cvt.iter().for_each(|v| o += &format!("  {v}\n"));
            o += "EndShort\n";
        }
        let raw = font.extra.lib.get(&format!("{}ttf.maxp", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_data);
        if raw.is_some() || p.limits.iter().any(|v| *v != 0) {
            // maxp as it was read, else version 1.0 with the limits at their places.
            let words: Vec<i16> = match raw {
                Some(d) => d.chunks(2).filter(|c| c.len() == 2).map(|c| i16::from_be_bytes([c[0], c[1]])).collect(),
                None => {
                    let mut w = vec![1i16, 0, 0, 0, 0, 0, 0];
                    w.extend(p.limits.iter().map(|v| *v as i16));
                    w.extend([0, 0, 0]);
                    w
                }
            };
            o += &format!("ShortTable: maxp {}\n", words.len());
            words.iter().for_each(|v| o += &format!("  {v}\n"));
            o += "EndShort\n";
        }
    }
    font.extra.tables.iter().for_each(|(t, d)| {
        o += &format!("TtfTable: {t:<4} {}\n{}\nEndTtf\n", d.len(), encode85(d));
    });

    if let Some(c) = &font.cid {
        o += &format!("CIDRegistry: {}\nCIDOrdering: {}\nCIDSupplement: {}\n", c.registry, c.ordering, c.supplement);
    }
    let attr = |k: &str| font.extra.lib.get(&format!("{}{k}", crate::ufo::ATTR_PREFIX));
    if let Some(plist::Value::String(c)) = crate::fontinfo::get(font, "note") {
        o += &format!("UComments: {}\n", utf7_quoted(&c));
    }
    if let Some(d) = attr("persistent").and_then(plist::Value::as_data) {
        o += &pickled(d);
    }
    // Name records by language, a string per name ID (FontForge's LangName).
    let mut langs: BTreeMap<i64, BTreeMap<usize, String>> = BTreeMap::new();
    [(9usize, &i.designer), (13, &i.license)].iter().filter(|(_, v)| !v.is_empty()).for_each(|(id, v)| drop(langs.entry(0x409).or_default().insert(*id, v.to_string())));
    if let Some(plist::Value::Array(records)) = crate::fontinfo::get(font, "openTypeNameRecords") {
        records.iter().filter_map(plist::Value::as_dictionary).for_each(|d| {
            let n = |k: &str| d.get(k).and_then(plist::Value::as_signed_integer);
            if let (Some(id), Some(lang), Some(t)) = (n("nameID"), n("languageID"), d.get("string").and_then(plist::Value::as_string)) {
                langs.entry(lang).or_default().insert(id as usize, t.to_string());
            }
        });
    }
    langs.iter().for_each(|(lang, ids)| {
        let last = ids.keys().max().copied().unwrap_or(0);
        o += &format!("LangName: {lang}");
        (0..=last).for_each(|id| o += &format!(" {}", utf7_quoted(ids.get(&id).map_or("", String::as_str))));
        o.push('\n');
    });
    if let Some(r) = attr("sfntRevision").and_then(|v| v.as_real()) {
        o += &format!("sfntRevision: 0x{:08x}\n", (r * 65536.0).floor() as u32);
    }
    if let Some(m) = &font.math {
        m.constants.iter().for_each(|(n, v)| o += &format!("MATH:{}: {v}\n", ff_math_name(n)));
        o += &format!("MATH:MinConnectorOverlap: {}\n", m.min_connector_overlap);
    }
    let encoding = attr("encoding").and_then(plist::Value::as_string).unwrap_or("Original");
    o += &format!("Encoding: {encoding}\nUnicodeInterp: none\nNameList: AGL For New Fonts\n");
    // A display size of 0 is not written; the defaults are FontForge's.
    let display = lib_int("displaysize").unwrap_or(-48);
    if display != 0 {
        o += &format!("DisplaySize: {display}\n");
    }
    o += &format!("AntiAlias: {}\nFitToEm: {}\n", lib_int("antialias").unwrap_or(1), lib_int("fittoem").unwrap_or(0));
    // The Private dictionary, every entry in order (SFDDumpPrivate, after the editor state).
    let private = crate::psdict::entries(font);
    if !private.is_empty() {
        o += &format!("BeginPrivate: {}\n", private.len());
        private.iter().for_each(|(k, v)| o += &format!("{k} {} {v}\n", v.len()));
        o += "EndPrivate\n";
    }
    // SFDDumpSplineSet in a double build: "%.12g".
    let pt = |v: f64| crate::ffscript::format_g_prec(v, 12);
    let spline = |els: &[PathEl]| -> String {
        let mut s = String::new();
        els.iter().for_each(|e| match *e {
            PathEl::MoveTo(x, y) => s += &format!("{} {} m 1\n", pt(x), pt(y)),
            PathEl::LineTo(x, y) => s += &format!(" {} {} l 1\n", pt(x), pt(y)),
            // Order2 splines repeat the one control point.
            PathEl::QuadTo(a, b, x, y) => s += &format!(" {} {} {} {} {} {} c 0\n", pt(a), pt(b), pt(a), pt(b), pt(x), pt(y)),
            PathEl::CubicTo(a, b, c, d, x, y) => s += &format!(" {} {} {} {} {} {} c 0\n", pt(a), pt(b), pt(c), pt(d), pt(x), pt(y)),
            PathEl::Close => {}
        });
        s
    };
    // Lookups, kerning classes, contextual and anchor classes; each glyph's
    // entries and kerning pairs go in its block.
    // SFDDumpSplineSet on the guideline layer (cubic unless GridOrder2).
    if let Some(grid) = attr("grid").and_then(plist::Value::as_string) {
        let lines: Vec<&str> = grid.lines().collect();
        let holder = Glyph { contours: splines(&lines, false), ..Default::default() };
        o += "Grid\n";
        o += &crate::splineutil::sfd_spline_text(&holder, false, false);
        o += "EndSplineSet\n";
    }
    o += &ot.anchor_header;
    let newgids = sfd_new_gids(font);
    let slots = crate::encoding::encoding_slots(font);
    // The map's size: past every slot, and at least the encoding's own.
    let stored = attr("enccount").and_then(plist::Value::as_signed_integer).unwrap_or(0);
    let enccount = crate::encoding::enc_count(font).max(font.glyphs.len() as i64).max(stored);
    o += &format!("BeginChars: {enccount} {}\n", newgids.iter().flatten().count());
    font.glyphs.iter().enumerate().filter(|(gid, _)| newgids[*gid].is_some()).for_each(|(old_gid, g)| {
        let gid = newgids[old_gid].unwrap_or(old_gid);
        let uni = g.unicode().map_or(-1, |c| c as i64);
        let gattr = |k: &str| g.lib.get(&format!("{}{k}", crate::ufo::ATTR_PREFIX));
        // The glyph's slot in the font's encoding (EncMap), as written.
        let slot = slots.get(old_gid).copied().unwrap_or(old_gid as i64);
        let noprimary = gattr("noprimary").and_then(plist::Value::as_boolean) == Some(true);
        let uni = if noprimary { -1 } else { uni };
        o += &format!("\nStartChar: {}\nEncoding: {slot} {uni} {gid}\n", g.name);
        // Alternate code points in FontForge's list order (SFD AltUni2).
        let alts = if noprimary { &g.unicodes[..] } else { g.unicodes.get(1..).unwrap_or(&[]) };
        if !alts.is_empty() {
            o += &format!("AltUni2:{}\n", alts.iter().map(|u| format!(" {:06x}.{:06x}.0", *u as u32, u32::MAX)).collect::<String>());
        }
        o += &format!("Width: {}\n", fmt(g.advance));
        if let Some(h) = g.height {
            o += &format!("VWidth: {}\n", fmt(h));
        }
        let class = font.extra.lib.get("public.openTypeCategories").and_then(|v| v.as_dictionary()).and_then(|d| d.get(&g.name)).and_then(plist::Value::as_string);
        if let Some(c) = class.and_then(|c| ["", "unassigned", "base", "ligature", "mark", "component"].iter().position(|k| *k == c)) {
            o += &format!("GlyphClass: {c}\n");
        }
        if gattr("unlinkRmOvrlpSave").and_then(plist::Value::as_boolean) == Some(true) {
            o += "UnlinkRmOvrlpSave: 1\n";
        }
        let on = |k: &str| gattr(k).and_then(plist::Value::as_boolean) == Some(true);
        let flags: String = [(on("changedsincelasthinted"), 'H'), (on("manualHints"), 'M'), (gattr("widthset").and_then(plist::Value::as_boolean) != Some(false), 'W'), (on("instructions_out_of_date"), 'I')]
            .iter()
            .filter(|(b, _)| *b)
            .map(|(_, c)| *c)
            .collect();
        if !flags.is_empty() {
            o += &format!("Flags: {flags}\n");
        }
        let tex = |k: &str| gattr(k).and_then(plist::Value::as_signed_integer);
        if tex("texheight").is_some() || tex("texdepth").is_some() {
            o += &format!("TeX: {} {}\n", tex("texheight").unwrap_or(0x7fff), tex("texdepth").unwrap_or(0x7fff));
        }
        if let Some(m) = &font.math {
            if let Some(v) = m.italics.get(&g.name) {
                o += &format!("ItalicCorrection: {v}\n");
            }
            if let Some(v) = m.accents.get(&g.name) {
                o += &format!("TopAccentHorizontal: {v}\n");
            }
            if m.extended.contains(&g.name) {
                o += "IsExtendedShape: 1\n";
            }
            for (dir, map) in [("Vertical", &m.vertical), ("Horizontal", &m.horizontal)] {
                let Some(c) = map.get(&g.name) else { continue };
                if !c.variants.is_empty() {
                    o += &format!("GlyphVariants{dir}: {}\n", c.variants.join(" "));
                }
                if !c.assembly.is_empty() {
                    if c.italic != 0 {
                        o += &format!("GlyphComposition{dir}IC: {}\n", c.italic);
                    }
                    o += &format!("GlyphComposition{dir}: {} ", c.assembly.len());
                    c.assembly.iter().for_each(|p| o += &format!(" {}%{},{},{},{}", p.glyph, p.extender as u8, p.start, p.end, font.glyph(&p.glyph).map_or(0, |g| g.advance as i32)));
                    o.push('\n');
                }
            }
        }
        // SFDDumpHintList: start, width, G for a ghost, <instances>.
        let hints = |kind: &str, l: &[crate::splinesave::Stem]| {
            if l.is_empty() {
                return String::new();
            }
            let g = crate::ffscript::format_g;
            let one = |h: &crate::splinesave::Stem| {
                let mut t = format!("{} {}", g(h.start), g(h.width));
                if h.ghost {
                    t.push('G');
                }
                if !h.r#where.is_empty() {
                    t += &format!("<{}>", h.r#where.iter().map(|(b, e)| format!("{} {}", g(*b), g(*e))).collect::<Vec<_>>().join(" "));
                }
                t
            };
            format!("{kind}: {}\n", l.iter().map(one).collect::<Vec<_>>().join(" "))
        };
        let (hs, vs) = crate::splinesave::glyph_stem_lists(g);
        o += &hints("HStem", &hs);
        o += &hints("VStem", &vs);
        // Diagonal stems: left, right and unit per stem (SFDDumpDHintList).
        if let Some(d) = gattr("dhints").and_then(plist::Value::as_array).filter(|d| !d.is_empty()) {
            let n = |v: &plist::Value| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)).unwrap_or(0.0);
            let g6 = crate::ffscript::format_g;
            let wh = gattr(DHINT_WHERE).and_then(plist::Value::as_array);
            let stems: Vec<String> = d
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    let p: Vec<f64> = s.as_array()?.iter().flat_map(|pt| pt.as_array().map(|a| a.iter().map(n).collect::<Vec<_>>()).unwrap_or_default()).collect();
                    if p.len() != 6 {
                        return None;
                    }
                    let mut t = p.iter().map(|v| g6(*v)).collect::<Vec<_>>().join(" ");
                    let inst: Vec<f64> = wh.and_then(|w| w.get(i)).and_then(plist::Value::as_array).map_or(Vec::new(), |a| a.iter().map(n).collect());
                    if inst.len() >= 2 {
                        t += &format!("<{}>", inst.chunks(2).filter(|c| c.len() == 2).map(|c| format!("{} {}", g6(c[0]), g6(c[1]))).collect::<Vec<_>>().join(" "));
                    }
                    Some(t)
                })
                .collect();
            o += &format!("DStem2: {}\n", stems.join(" "));
        }
        let counters = crate::splinesave::glyph_counter_masks(g);
        if !counters.is_empty() {
            o += &format!("CounterMasks: {} {}\n", counters.len(), counters.join(" "));
        }
        // SFDDumpTtfInstrs comes after the hints and counter masks.
        if let Some(code) = g.instructions.as_ref().filter(|c| !c.is_empty()) {
            // SFDDumpTtfInstrs: the instructions as text, one per line.
            let text = crate::hinting::ff_unparse(code);
            o += "TtInstrs:\n";
            o += &text;
            if !text.ends_with('\n') {
                o.push('\n');
            }
            o += "EndTTInstrs\n";
        }
        let kinds = crate::font::anchor_kinds(g);
        // Ligature carets are kept as caret_N anchors.
        let mut carets: Vec<(usize, f64)> = g.anchors.iter().filter_map(|a| Some((a.name.strip_prefix("caret_")?.parse().ok()?, a.x))).collect();
        carets.sort_by_key(|c| c.0);
        let caret_line = (!carets.is_empty()).then(|| format!("LCarets2: {} {}\n", carets.len(), carets.iter().map(|c| format!("{}", c.1.round() as i64)).collect::<Vec<_>>().join(" ")));
        g.anchors.iter().zip(&kinds).filter(|(a, _)| !a.name.starts_with("caret_")).for_each(|(a, (kind, index))| {
            let name = a.name.strip_prefix('_').unwrap_or(&a.name);
            let kind = match kind.as_str() {
                "mark" => "mark",
                "ligature" => "baselig",
                "basemark" => "basemark",
                "entry" => "entry",
                "exit" => "exit",
                _ => "basechar",
            };
            o += &format!("AnchorPoint: \"{name}\" {} {} {kind} {}\n", fmt(a.x), fmt(a.y), (*index).max(0));
        });
        o += "LayerCount: 2\n";
        if !g.background.is_empty() {
            o += "Back\nSplineSet\n";
            o += &crate::splineutil::sfd_spline_text(g, quadratic, true);
            o += "EndSplineSet\n";
        }
        // SFDDumpChar names a layer only when it holds something.
        if !g.contours.is_empty() || !g.components.is_empty() {
            o += "Fore\n";
        }
        if !g.contours.is_empty() {
            o += "SplineSet\n";
            o += &crate::splineutil::sfd_spline_text(g, quadratic, false);
            o += "EndSplineSet\n";
        }
        let selected = gattr("refselected").and_then(plist::Value::as_array).cloned().unwrap_or_default();
        g.components.iter().enumerate().for_each(|(k, c)| {
            if let Some(t) = font.index_of(&c.base).and_then(|t| newgids[t]) {
                let [a, b, cc, d, e, f] = c.transform;
                let s = if selected.get(k).and_then(plist::Value::as_boolean) == Some(true) { "S" } else { "N" };
                let flags = gattr("refflags").and_then(plist::Value::as_array).and_then(|a| a.get(k)).and_then(plist::Value::as_array).map(|a| a.iter().filter_map(plist::Value::as_signed_integer).map(|v| v.to_string()).collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty()).unwrap_or_else(|| "2".into());
                // SFDDumpRefs writes the matrix with %g.
                let g6 = crate::ffscript::format_g;
                o += &format!("Refer: {t} {} {s} {} {} {} {} {} {} {flags}\n", font.glyph(&c.base).and_then(|b| b.unicode()).map_or(-1, |u| u as i64), g6(a), g6(b), g6(cc), g6(d), g6(e), g6(f));
            }
        });
        if let Some(d) = gattr("persistent").and_then(plist::Value::as_data) {
            o += &pickled(d);
        }
        // Kerning pairs, then the PST list with the carets where they were.
        let mut lines: Vec<&str> = ot.glyph_lines.get(&g.name).map_or(Vec::new(), |t| t.split_inclusive('\n').collect());
        // PSTs in the glyph's own order (sc->possub) where the file gave one.
        if let Some(order) = gattr("pstorder").and_then(plist::Value::as_array) {
            let order: Vec<&str> = order.iter().filter_map(plist::Value::as_string).collect();
            let sub_of = |l: &str| l.split_once(": \"").and_then(|(_, r)| r.split_once('"')).map(|(n, _)| n.to_string());
            let kerns = lines.iter().take_while(|l| l.starts_with("Kerns2:") || l.starts_with("VKerns2:")).count();
            lines[kerns..].sort_by_key(|l| sub_of(l).and_then(|n| order.iter().position(|o| *o == n)).unwrap_or(usize::MAX));
        }
        let mut caret_at = gattr("caretpos").and_then(plist::Value::as_signed_integer).map_or(usize::MAX, |v| v as usize);
        let mut psts_seen = 0;
        for l in lines {
            let is_pst = !l.starts_with("Kerns2:") && !l.starts_with("VKerns2:");
            if is_pst && psts_seen == caret_at {
                if let Some(c) = &caret_line {
                    o += c;
                }
                caret_at = usize::MAX - 1;
            }
            psts_seen += usize::from(is_pst);
            o += l;
        }
        if caret_at != usize::MAX - 1 {
            if let Some(c) = &caret_line {
                o += c;
            }
        }
        // Comment and colour close the glyph (SFDDumpChar).
        if let Some(c) = gattr("comment").and_then(plist::Value::as_string) {
            o += &format!("Comment: {}\n", utf7_quoted(c));
        }
        if let Some(c) = gattr("color").and_then(plist::Value::as_signed_integer).filter(|c| *c >= 0) {
            o += &format!("Colour: {c:x}\n");
        }
        o += "EndChar\n";
    });
    o += "EndChars\nEndSplineFont\n";
    o
}

/// An SFD's text: UTF-8, or Latin-1 for files older FontForges wrote.
fn read_text(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => e.into_bytes().iter().map(|b| *b as char).collect(),
    })
}

/// A string as FontForge's SFD writes it: quoted, with characters past
/// ASCII (and +) in UTF-7 runs of base64 UTF-16.
pub(crate) fn utf7_quoted(text: &str) -> String {
    // utf8toutf7_copy: UTF-16 units, base 64 in 24-bit groups, the last
    // group padded to four characters, and no closing '-' at the end.
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let enc = |out: &mut String, v: u32| [18, 12, 6, 0].iter().for_each(|s| out.push(B64[(v >> s & 63) as usize] as char));
    let in_base64 = |c: u16| c < 128 && ((c as u8).is_ascii_alphanumeric() || c == u16::from(b'+') || c == u16::from(b'/'));
    let mut out = String::from("\"");
    let (mut prev_cnt, mut prev, mut inb) = (0u8, 0u32, false);
    for ch in text.encode_utf16() {
        if ch == 0 {
            break;
        }
        if ch < 127 && !b"\n\r\\~+=\"".contains(&(ch as u8)) {
            if prev_cnt != 0 {
                prev <<= if prev_cnt == 1 { 16 } else { 8 };
                enc(&mut out, prev);
                prev_cnt = 0;
                prev = 0;
            }
            if inb {
                if in_base64(ch) || ch == u16::from(b'-') {
                    out.push('-');
                }
                inb = false;
            }
            out.push(ch as u8 as char);
        } else if ch == u16::from(b'+') && !inb {
            out.push_str("+-");
        } else if prev_cnt == 0 {
            if !inb {
                out.push('+');
                inb = true;
            }
            prev = u32::from(ch);
            prev_cnt = 2;
        } else if prev_cnt == 2 {
            prev <<= 8;
            prev += u32::from(ch >> 8) & 0xff;
            enc(&mut out, prev);
            prev = u32::from(ch) & 0xff;
            prev_cnt = 1;
        } else {
            prev <<= 16;
            prev |= u32::from(ch);
            enc(&mut out, prev);
            prev_cnt = 0;
            prev = 0;
        }
    }
    if prev_cnt == 2 {
        prev <<= 8;
        enc(&mut out, prev);
    } else if prev_cnt == 1 {
        prev <<= 16;
        enc(&mut out, prev);
    }
    out.push('"');
    out
}

/// Reads [`utf7_quoted`]'s form back (and plain quoted text).
pub(crate) fn utf7_unquote(text: &str) -> String {
    let inner = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(text);
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let b = inner.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'+' {
            let start = i + 1;
            let mut j = start;
            while j < b.len() && val(b[j]).is_some() {
                j += 1;
            }
            if j == start {
                out.push('+');
            } else {
                let bits: Vec<u32> = b[start..j].iter().filter_map(|c| val(*c)).collect();
                let mut bytes = Vec::new();
                let (mut acc, mut n) = (0u32, 0);
                bits.iter().for_each(|v| {
                    acc = acc << 6 | v;
                    n += 6;
                    if n >= 8 {
                        n -= 8;
                        bytes.push((acc >> n & 255) as u8);
                    }
                });
                // A zero unit ends FontForge's C string, so it is dropped.
                let units: Vec<u16> = bytes.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_be_bytes([c[0], c[1]])).filter(|u| *u != 0).collect();
                out.push_str(&String::from_utf16_lossy(&units));
            }
            i = if b.get(j) == Some(&b'-') { j + 1 } else { j };
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

/// A `PickledData: "…"` line for pickle bytes (protocol 0, ASCII).
fn pickled(data: &[u8]) -> String {
    let mut out = String::from("PickledData: \"");
    data.iter().for_each(|b| {
        if *b == b'\\' || *b == b'"' {
            out.push('\\');
        }
        out.push(*b as char);
    });
    out + "\"\n"
}

/// The pickle bytes in a `PickledData:` value.
/// The pickle bytes of the first `PickledData: "…"` in `text`; the value
/// runs to the closing unescaped quote, across lines.
fn pickle_in(text: &str) -> Option<Vec<u8>> {
    let at = text.lines().scan(0, |pos, l| {
        let start = *pos;
        *pos += l.len() + 1;
        Some((start, l))
    }).find(|(_, l)| l.starts_with("PickledData:") || l.starts_with("PickledDataWithLists:"))?.0;
    let open = text[at..].find('"')? + at + 1;
    let mut out = Vec::new();
    let mut esc = false;
    for c in text[open..].chars() {
        if esc {
            out.push(c as u8);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == '"' {
            return Some(out);
        } else {
            out.push(c as u8);
        }
    }
    Some(out)
}

/// A font as FontForge's SFD directory (`.sfdir`): `font.props` with the
/// font-wide part, one `.glyph` file per glyph.
pub fn write_dir(font: &Font, dir: &Path) -> std::io::Result<()> {
    let text = write(font);
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    let (head, rest) = text.split_once("BeginChars:").unwrap_or((&text, ""));
    std::fs::write(dir.join("font.props"), head.trim_end().to_string() + "\nEndSplineFont\n")?;
    rest.split("\nStartChar: ").skip(1).try_for_each(|block| {
        let body = block.split("\nEndChar").next().unwrap_or("");
        let name = body.lines().next().unwrap_or("glyph").trim();
        let file: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' { c } else { '_' }).collect();
        std::fs::write(dir.join(format!("{file}.glyph")), format!("StartChar: {body}\nEndChar\n"))
    })
}

/// Reads an SFD directory back as one SFD.
pub fn load_dir(dir: &Path) -> Result<Font, LoadError> {
    let props = read_text(&dir.join("font.props"))?;
    let head = props.trim_end().trim_end_matches("EndSplineFont").trim_end().to_string();
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "glyph")).collect();
    files.sort();
    let glyphs = files.iter().map(|p| read_text(p)).collect::<std::io::Result<Vec<_>>>()?;
    let text = format!("{head}\nBeginChars: {n} {n}\n\n{}\nEndChars\nEndSplineFont\n", glyphs.join("\n"), n = glyphs.len());
    parse(&text, dir)
}

/// Glyph lib key: the diagonal hints' instances, a list per `dhints` entry.
pub(crate) const DHINT_WHERE: &str = "dhintwhere";

fn read_strikes(lines: &[&str], font: &mut Font) {
    let slot_key = format!("{}slot", crate::ufo::ATTR_PREFIX);
    let by_slot: HashMap<i64, String> = font.glyphs.iter().filter_map(|g| Some((g.lib.get(&slot_key)?.as_signed_integer()?, g.name.clone()))).collect();
    let mut k = 0;
    while k < lines.len() {
        let Some(head) = lines[k].strip_prefix("BitmapFont: ") else {
            k += 1;
            continue;
        };
        let ppem = head.split_whitespace().next().and_then(|v| v.parse::<u16>().ok()).unwrap_or(0);
        let mut strike = BTreeMap::new();
        k += 1;
        while k < lines.len() && !lines[k].starts_with("EndBitmapFont") {
            let Some(rest) = lines[k].strip_prefix("BDFChar: ") else {
                k += 1;
                continue;
            };
            let v: Vec<i64> = rest.split_whitespace().filter_map(|t| t.parse().ok()).collect();
            // New form: orig enc width xmin xmax ymin ymax [vwidth]; old: enc width xmin xmax ymin ymax.
            let (name, width, xmin, xmax, ymin, ymax) = if v.len() >= 7 {
                (font.glyphs.get(v[0] as usize).map(|g| g.name.clone()), v[2], v[3], v[4], v[5], v[6])
            } else if v.len() == 6 {
                (by_slot.get(&v[0]).cloned().or_else(|| font.glyphs.get(v[0] as usize).map(|g| g.name.clone())), v[1], v[2], v[3], v[4], v[5])
            } else {
                k += 1;
                continue;
            };
            // The data runs until the next keyword line.
            let mut data = String::new();
            k += 1;
            while k < lines.len() && !lines[k].starts_with("BDFChar:") && !lines[k].starts_with("EndBitmapFont") && !lines[k].starts_with("BDFRefChar") {
                data.push_str(lines[k].trim());
                k += 1;
            }
            let bytes = decode85(&data);
            let (w, h) = ((xmax - xmin + 1).max(0) as usize, (ymax - ymin + 1).max(0) as usize);
            // bytes_per_line = ((xmax-xmin)>>3)+1, as SFDGetBitmapChar sets it.
            let per_line = (((xmax - xmin) >> 3) + 1).max(1) as usize;
            let rows = (0..h).map(|r| (0..w).map(|c| bytes.get(r * per_line + c / 8).is_some_and(|b| b >> (7 - c % 8) & 1 == 1)).collect()).collect();
            if let Some(n) = name {
                // SFDGetBitmapChar: a bitmap glyph whose outline glyph is not
                // em-wide gets widthset (an old winfonts fix FontForge keeps).
                let em = font.info.units_per_em as i64;
                if let Some(g) = font.glyphs.iter_mut().find(|g| g.name == n) {
                    if g.advance as i64 != em {
                        g.lib.remove(&format!("{}widthset", crate::ufo::ATTR_PREFIX));
                    }
                }
                strike.insert(n, crate::bitmaps::Bitmap { left: xmin as i32, top: ymax as i32 + 1, advance: width.max(0) as u32, rows });
            }
        }
        if ppem > 0 {
            font.strikes.insert(ppem, strike);
        }
        k += 1;
    }
}

/// FontForge's SFD base 85: `z` is four zero bytes, else five characters
/// from `!` make four bytes, high byte first.
fn decode85(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let chars: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == b'z' {
            out.extend([0; 4]);
            i += 1;
            continue;
        }
        let v = chars[i..(i + 5).min(chars.len())].iter().fold(0u64, |acc, c| acc * 85 + c.saturating_sub(b'!') as u64);
        let v = (0..5usize.saturating_sub(chars.len() - i)).fold(v, |acc, _| acc * 85) as u32;
        out.extend(v.to_be_bytes());
        i += 5;
    }
    out
}

/// MATH constant names as FontForge writes them in an SFD.
fn ff_math_name(n: &str) -> &str {
    match n {
        "FractionNumDisplayStyleGapMin" => "FractionNumeratorDisplayStyleGapMin",
        "FractionDenomDisplayStyleGapMin" => "FractionDenominatorDisplayStyleGapMin",
        n => n,
    }
}

fn ot_math_name(n: &str) -> &str {
    match n {
        "FractionNumeratorDisplayStyleGapMin" => "FractionNumDisplayStyleGapMin",
        "FractionDenominatorDisplayStyleGapMin" => "FractionDenomDisplayStyleGapMin",
        n => n,
    }
}

/// Bytes in FontForge's SFD base 85, 72 characters a line.
fn encode85(data: &[u8]) -> String {
    let mut out = String::new();
    data.chunks(4).for_each(|c| {
        let mut b = [0u8; 4];
        b[..c.len()].copy_from_slice(c);
        let v = u32::from_be_bytes(b);
        if v == 0 && c.len() == 4 {
            out.push('z');
        } else {
            let mut digits = [0u8; 5];
            let mut x = v;
            (0..5).rev().for_each(|i| {
                digits[i] = (x % 85) as u8 + b'!';
                x /= 85;
            });
            digits.iter().for_each(|d| out.push(*d as char));
        }
    });
    out.as_bytes().chunks(72).map(|l| String::from_utf8_lossy(l).into_owned()).collect::<Vec<_>>().join("\n")
}

/// The quoted strings on a line, each UTF-7 decoded.
fn quoted_strings(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    let mut esc = false;
    for c in text.chars() {
        match (&mut cur, c) {
            (None, '"') => cur = Some(String::new()),
            (None, _) => {}
            (Some(t), _) if esc => {
                t.push(c);
                esc = false;
            }
            (Some(_), '\\') => esc = true,
            (Some(t), '"') => {
                out.push(utf7_unquote(t));
                cur = None;
            }
            (Some(t), _) => t.push(c),
        }
    }
    out
}

type Pairs = BTreeMap<(String, String), f64>;
type Groups = BTreeMap<String, Vec<String>>;

/// Kerning class tables (`KernClass2:`, old `KernClass:`, vertical too)
/// as kerning groups named after their subtables
/// ([`crate::lookups::kern_group`]), with their nonzero offsets as group
/// pairs. A UFO puts a glyph in one group a side, so a glyph a later table
/// classes again stays in the group of the first.
fn kern_classes(tables: &[crate::sfd_lookups::KernTable], pairs: &mut Pairs, groups: &mut Groups, vpairs: &mut Pairs, vgroups: &mut Groups) {
    let mut taken: [std::collections::HashSet<String>; 4] = Default::default();
    for t in tables {
        let (p, g) = if t.vertical { (&mut *vpairs, &mut *vgroups) } else { (&mut *pairs, &mut *groups) };
        let base = if t.vertical { 2 } else { 0 };
        for (side, classes) in [(1u8, &t.first), (2, &t.second)] {
            let taken = &mut taken[base + side as usize - 1];
            classes.iter().enumerate().skip(1).for_each(|(i, m)| {
                let kept: Vec<String> = m.iter().filter(|x| taken.insert((*x).clone())).cloned().collect();
                if !kept.is_empty() {
                    g.insert(crate::lookups::kern_group(side, &t.subtable, i), kept);
                }
            });
        }
        let cols = t.second.len().max(1);
        t.offsets.iter().enumerate().filter(|(_, v)| **v != 0.0).for_each(|(at, v)| {
            let (g1, g2) = (crate::lookups::kern_group(1, &t.subtable, at / cols), crate::lookups::kern_group(2, &t.subtable, at % cols));
            if at / cols > 0 && at % cols > 0 && g.contains_key(&g1) && g.contains_key(&g2) {
                p.entry((g1, g2)).or_insert(*v);
            }
        });
    }
}

/// FontForge's PointsDiagonalable: whether four points make two parallel
/// diagonal edges. `bp` are the C's point pointers, indices into `pts`,
/// reordered to left start, right start, left end, right end; returns the
/// edges' unit vector.
fn points_diagonalable(em: f64, pts: &[(f64, f64); 4], bp: &mut [usize; 4]) -> Option<(f64, f64)> {
    let dist_error_diag = 0.0065 * em;
    let base = bp[0];
    for i in 1..4 {
        let mut line1 = [base, bp[i]];
        let others: Vec<usize> = (1..4).filter(|j| *j != i).map(|j| bp[j]).collect();
        let mut line2 = [others[0], others[1]];
        let p = |k: usize| pts[k];
        let mut u1 = (p(line1[1]).0 - p(line1[0]).0, p(line1[1]).1 - p(line1[0]).1);
        let mut u2 = (p(line2[1]).0 - p(line2[0]).0, p(line2[1]).1 - p(line2[0]).1);
        if u1.0 == 0.0 || u1.1 == 0.0 || u2.0 == 0.0 || u2.1 == 0.0 {
            continue;
        }
        // pow(x, 2) is x*x; the sum of two pow calls is not fused.
        let len1 = (u1.0 * u1.0 + u1.1 * u1.1).sqrt();
        let len2 = (u2.0 * u2.0 + u2.1 * u2.1).sqrt();
        u1 = (u1.0 / len1, u1.1 / len1);
        u2 = (u2.0 / len2, u2.1 / len2);
        let dot = u1.0.mul_add(u2.1, -(u1.1 * u2.0));
        if dot <= -0.05 || dot >= 0.05 {
            continue;
        }
        if u1.0 < 0.0 {
            line1.swap(0, 1);
            u1 = (-u1.0, -u1.1);
        }
        if u2.0 < 0.0 {
            line2.swap(0, 1);
            u2 = (-u2.0, -u2.1);
        }
        let off1 = (p(line1[1]).0 - p(line1[0]).0).mul_add(u2.1, -((p(line1[1]).1 - p(line1[0]).1) * u2.0));
        let off2 = (p(line2[1]).0 - p(line2[0]).0).mul_add(u1.1, -((p(line2[1]).1 - p(line2[0]).1) * u1.0));
        let unit = if len1 > len2 && off2.abs() < 2.0 * dist_error_diag {
            u1
        } else if off1.abs() < 2.0 * dist_error_diag {
            u2
        } else {
            continue;
        };
        let width = (p(line2[0]).0 - p(line1[0]).0).mul_add(unit.1, -((p(line2[0]).1 - p(line1[0]).1) * unit.0));
        if width.abs() > len1 || width.abs() > len2 {
            continue;
        }
        if width < 0.0 {
            std::mem::swap(&mut line1[0], &mut line2[0]);
            std::mem::swap(&mut line1[1], &mut line2[1]);
        }
        *bp = [line1[0], line2[0], line1[1], line2[1]];
        return Some(unit);
    }
    None
}


/// SFDOmit: a glyph with nothing in it and no width of its own is left out
/// of a saved SFD (not in a CID-keyed font).
fn sfd_omit(g: &Glyph) -> bool {
    let a = |k: &str| g.lib.get(&format!("{}{k}", crate::ufo::ATTR_PREFIX));
    if a("comment").is_some() || a("color").and_then(plist::Value::as_signed_integer).is_some_and(|c| c != -2) {
        return false;
    }
    if !g.contours.is_empty() || !g.components.is_empty() || !g.background.is_empty() || g.layers.values().any(|l| !l.is_empty()) || g.image.is_some() {
        return false;
    }
    a("widthset").and_then(plist::Value::as_boolean) == Some(false)
}

/// The glyph numbers an SFD save gives (SFDWrite's `newgids`): omitted
/// glyphs get none and the rest close up.
pub(crate) fn sfd_new_gids(font: &Font) -> Vec<Option<usize>> {
    if font.cid.is_some() {
        return (0..font.glyphs.len()).map(Some).collect();
    }
    let mut n = 0;
    font.glyphs
        .iter()
        .map(|g| {
            if sfd_omit(g) {
                None
            } else {
                n += 1;
                Some(n - 1)
            }
        })
        .collect()
}
