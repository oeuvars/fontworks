//! Exporting one glyph to a file, ported from cvexport.c: `ExportImage`
//! (XBM, BMP and PNG at a pixel size and bit depth), `BCExportXBM` (a
//! bitmap glyph as an image), `_ExportEPS` with its preview
//! (`EpsGeneratePreview`), `_ExportPDF`, `ExportFig`, the GLIF writer it
//! shares with UFO output (ufo.c `_GlifToXML`), and the scripting
//! `Export` naming (`MakeExportName`, `ScriptExport`). The PostScript
//! drawing of the glyph is dumppfa.c's `SC_PSDump` and `dumpsplineset`.
//! SVG export is [`crate::svgexport`].

use crate::autowidth::rint;
use crate::bvedit;
use crate::ffscript::format_g;
use crate::font::Font;
use crate::gimage::{self, GImage};
use crate::splinefill::{self, BdfChar};
use crate::splinesave::{self as ss, Sc, Ss};

/// The layer an export draws: FontForge's `ly_back` (0) or `ly_fore` (1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Back,
    Fore,
}

/// The font with glyph `index` drawn from `layer` (the background layer
/// has no references).
fn with_layer(font: &Font, index: usize, layer: Layer) -> std::borrow::Cow<'_, Font> {
    if layer == Layer::Fore {
        return std::borrow::Cow::Borrowed(font);
    }
    let mut f = font.clone();
    let g = &mut f.glyphs[index];
    g.contours = std::mem::take(&mut g.background);
    g.components.clear();
    std::borrow::Cow::Owned(f)
}

fn lib_flag(font: &Font, key: &str) -> bool {
    font.extra.lib.get(&format!("{}{key}", crate::ufo::ATTR_PREFIX)).is_some_and(|v| v.as_boolean() == Some(true) || v.as_signed_integer().is_some_and(|i| i != 0))
}

/// The image format of `ExportImage` (0 xbm, 1 bmp, 2 png).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Xbm,
    Bmp,
    Png,
}

/// `ExportImage`: the glyph rasterized at `pixelsize` in `bitsperpixel`
/// bits, padded to its advance and the font's ascent and descent, written
/// to `filename`. False when the image cannot be made or written.
pub fn export_image(filename: &str, font: &Font, index: usize, layer: Layer, format: ImageFormat, pixelsize: i32, bitsperpixel: i32) -> bool {
    let font = with_layer(font, index, layer);
    let font = font.as_ref();
    let em = splinefill::em(font);
    let emsize = em as f64;
    let g = &font.glyphs[index];
    let mut bits = bitsperpixel;
    let mut bdfc = if lib_flag(font, "onlybitmaps") {
        // The first strike holding the glyph, scaled.
        let Some((ppem, b)) = font.strikes.iter().find_map(|(p, s)| s.get(&g.name).map(|b| (*p, b))) else {
            eprintln!("Failed to retrieve bitmap character \"{}\"", g.name);
            return false;
        };
        bits = 1;
        let m = bvedit::Metrics { width: g.advance.round() as i32, vwidth: splinefill::vwidth(font, index), em };
        match bvedit::scale(&BdfChar::from_bitmap(b), ppem as i32, pixelsize, Some(m)) {
            Some(c) => c,
            None => return false,
        }
    } else {
        let glyphs = splinefill::Glyphs::new(font);
        match crate::freetype::context(font, Some(index)) {
            Some(ctx) => ctx.rasterize(font, &glyphs, index, pixelsize, 72, bits as u8),
            // The C passes pixelsize and layer to SplineCharAntiAlias the
            // wrong way round here; this draws what it means to.
            None if bits == 1 => glyphs.rasterize(font, index, pixelsize as f64),
            None => glyphs.anti_alias(font, index, pixelsize, 1 << (bits / 2)),
        }
    };
    if std::env::var("FONTWORKS_EXPORT_DEBUG").is_ok() {
        eprintln!("EXPORT {} x {}..{} y {}..{} bpl {} byte {}", g.name, bdfc.xmin, bdfc.xmax, bdfc.ymin, bdfc.ymax, bdfc.bytes_per_line, bdfc.byte_data as i32);
    }
    bdfc.regularize(if bdfc.byte_data { 8 } else { 1 });
    let asc = crate::pfminfo::ascent(font) as f64;
    let top = rint(asc * pixelsize as f64 / emsize) as i32;
    bvedit::expand_to_em_box(&mut bdfc, 0, top - pixelsize, rint(g.advance.round() as f64 * pixelsize as f64 / emsize) as i32, top);
    let clut = if bits == 1 {
        let tot = bdfc.bytes_per_line * bdfc.rows();
        bdfc.bitmap.iter_mut().take(tot).for_each(|b| *b ^= 0xff);
        None
    } else {
        let n = 1usize << bits;
        let scale = 255 / (n as u32 - 1);
        let mut c = vec![0u32; n];
        (0..n).for_each(|i| {
            let v = i as u32 * scale;
            c[n - 1 - i] = (v << 16) | (v << 8) | v;
        });
        Some(c)
    };
    let img = GImage { width: (bdfc.xmax - bdfc.xmin + 1).max(0) as usize, height: bdfc.rows(), bytes_per_line: bdfc.bytes_per_line, data: bdfc.bitmap, clut };
    write_image(&img, filename, format)
}

fn write_image(img: &GImage, filename: &str, format: ImageFormat) -> bool {
    let bytes = match format {
        ImageFormat::Xbm => match gimage::xbm(img, filename) {
            Some(t) => t.into_bytes(),
            None => return false,
        },
        ImageFormat::Png => gimage::png(img),
        ImageFormat::Bmp => gimage::bmp(img),
    };
    std::fs::write(filename, bytes).is_ok()
}

/// `BCExportXBM`: a bitmap glyph as an image, 1-bit as is, greymaps of
/// `depth` bits through a grey clut (as PNG, or BMP for any other format).
pub fn export_bitmap(filename: &str, bdfc: &BdfChar, depth: u8, format: ImageFormat) -> bool {
    let mut c = bdfc.clone();
    if !c.byte_data {
        c.regularize(1);
        let tot = c.bytes_per_line * c.rows();
        c.bitmap.iter_mut().take(tot).for_each(|b| *b ^= 0xff);
        let img = GImage { width: (c.xmax - c.xmin + 1).max(0) as usize, height: c.rows(), bytes_per_line: c.bytes_per_line, data: c.bitmap, clut: None };
        write_image(&img, filename, format)
    } else {
        c.regularize(8);
        let n = 1usize << depth;
        let scale = 255 / (n as u32 - 1);
        let mut clut = vec![0u32; n];
        (0..n).for_each(|i| {
            let v = i as u32 * scale;
            clut[n - 1 - i] = (v << 16) | (v << 8) | v;
        });
        let img = GImage { width: (c.xmax - c.xmin + 1).max(0) as usize, height: c.rows(), bytes_per_line: c.bytes_per_line, data: c.bitmap, clut: Some(clut) };
        write_image(&img, filename, if format == ImageFormat::Png { ImageFormat::Png } else { ImageFormat::Bmp })
    }
}

// ------------------------------------------------------------ PostScript drawing

/// `ImproveB3CPForQuadratic`.
fn improve_b3(from: f64, ncp: &mut f64, pcp: &mut f64, to: f64) {
    let (mut n, mut p) = (*ncp, *pcp);
    let mut noff = (n / 32768.0).abs().max(1.0 / 32768.0);
    let mut poff = (p / 32768.0).abs().max(1.0 / 32768.0);
    let off = |n: f64, p: f64| {
        let c = 3.0 * (n - from);
        let b = 3.0f64.mul_add(p - n, -c);
        to - from - c - b
    };
    let mut best = off(n, p);
    if best == 0.0 {
        return;
    }
    for _ in 0..10 {
        let mut offs = [0.0; 9];
        for (i, o) in offs.iter_mut().enumerate() {
            *o = if i == 4 { best } else { off(n + [-noff, 0.0, noff][i / 3], p + [-poff, 0.0, poff][i % 3]) };
        }
        let mut besti = 4;
        for (i, o) in offs.iter_mut().enumerate() {
            *o = o.abs();
            if *o < best {
                besti = i;
                best = *o;
            }
        }
        if besti != 4 {
            n += [-noff, 0.0, noff][besti / 3];
            p += [-poff, 0.0, poff][besti % 3];
            if best == 0.0 {
                break;
            }
        }
        noff /= 2.0;
        poff /= 2.0;
    }
    *ncp = n;
    *pcp = p;
}

/// `SSPSApprox`: an order 2 contour as cubic splines.
fn ps_approx(s: &Ss) -> Ss {
    if !s.order2 {
        return s.clone();
    }
    let mut out = s.clone();
    out.order2 = false;
    let n = s.pts.len();
    let nspl = if s.closed { n } else { n.saturating_sub(1) };
    (0..nspl).for_each(|i| {
        if s.lin.get(i).copied().unwrap_or(true) {
            return;
        }
        let (f, t) = (i, (i + 1) % n);
        let (fm, tm) = (s.pts[f].me, s.pts[t].me);
        let (mut nc, mut pc) = (s.pts[f].nextcp, s.pts[t].prevcp);
        (0..2).for_each(|k| {
            nc[k] = fm[k] + 2.0 * (nc[k] - fm[k]) / 3.0;
            pc[k] = tm[k] + 2.0 * (pc[k] - tm[k]) / 3.0;
            improve_b3(fm[k], &mut nc[k], &mut pc[k], tm[k]);
        });
        out.pts[f].nextcp = nc;
        out.pts[t].prevcp = pc;
    });
    out
}

/// `dumpsplineset`.
fn dump_sets(out: &mut String, sets: &[Ss], pdf: bool, forceclose: bool) {
    let g = |v: f64| format_g(v);
    sets.iter().filter(|s| !s.pts.is_empty()).for_each(|s| {
        let s = ps_approx(s);
        let n = s.pts.len();
        out.push_str(&format!("\t{} {} {}\n", g(s.pts[0].me[0]), g(s.pts[0].me[1]), if pdf { "m" } else { "moveto" }));
        let nspl = if s.closed { n } else { n - 1 };
        (0..nspl).for_each(|i| {
            let (f, t) = (&s.pts[i], &s.pts[(i + 1) % n]);
            if s.lin.get(i).copied().unwrap_or(true) {
                out.push_str(&format!("\t {} {} {}\n", g(t.me[0]), g(t.me[1]), if pdf { "l" } else { "lineto" }));
            } else {
                out.push_str(&format!("\t {} {} {} {} {} {} {}\n", g(f.nextcp[0]), g(f.nextcp[1]), g(t.prevcp[0]), g(t.prevcp[1]), g(t.me[0]), g(t.me[1]), if pdf { "c" } else { "curveto" }));
            }
        });
        if forceclose || s.closed {
            out.push_str(if pdf { "\th\n" } else { "\tclosepath\n" });
        }
    });
}

/// `SC_PSDump` with references drawn as their glyphs under their
/// transformation.
fn ps_dump(out: &mut String, scs: &[Sc], i: usize, pdf: bool, stroked: bool, depth: usize) {
    if depth > 16 {
        return;
    }
    let sc = &scs[i];
    dump_sets(out, &sc.splines, pdf, !stroked);
    sc.refs.iter().for_each(|r| {
        out.push_str(if pdf { "q " } else { "gsave " });
        let t = r.transform;
        if t != [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] {
            let v: Vec<String> = t.iter().map(|v| format_g(*v)).collect();
            if pdf {
                out.push_str(&format!("{} cm ", v.join(" ")));
            } else {
                out.push_str(&format!("[{}] concat ", v.join(" ")));
            }
        }
        ps_dump(out, scs, r.sc, pdf, stroked, depth + 1);
        out.push_str(if pdf { "Q\n" } else { "grestore\n" });
    });
}

fn stroke_width(font: &Font) -> Option<f64> {
    if !lib_flag(font, "strokedfont") {
        return None;
    }
    let w = font.extra.lib.get(&format!("{}strokewidth", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)));
    Some(w.unwrap_or(0.0))
}

fn fontname(font: &Font) -> String {
    if font.info.postscript_name.is_empty() { font.info.family.replace(' ', "") } else { font.info.postscript_name.clone() }
}

/// A broken-down time (`struct tm`) and its offset from UTC in seconds.
#[derive(Clone, Copy, Debug, Default)]
struct Tm {
    sec: i32,
    min: i32,
    hour: i32,
    mday: i32,
    mon: i32,
    year: i32,
    gmtoff: i64,
}

#[repr(C)]
struct CTm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    tm_gmtoff: std::ffi::c_long,
    tm_zone: *const std::ffi::c_char,
}

unsafe extern "C" {
    fn localtime_r(t: *const i64, out: *mut CTm) -> *mut CTm;
    fn gmtime_r(t: *const i64, out: *mut CTm) -> *mut CTm;
}

/// The local time's offset from UTC at `t`, in seconds (localtime).
pub(crate) fn local_offset(t: i64) -> i64 {
    let mut c = CTm { tm_sec: 0, tm_min: 0, tm_hour: 0, tm_mday: 0, tm_mon: 0, tm_year: 0, tm_wday: 0, tm_yday: 0, tm_isdst: 0, tm_gmtoff: 0, tm_zone: std::ptr::null() };
    unsafe {
        localtime_r(&t, &mut c);
    }
    c.tm_gmtoff as i64
}

/// GetTime broken down as FontForge does: in UTC when SOURCE_DATE_EPOCH
/// is set, local time otherwise.
fn now_tm() -> Tm {
    let now = crate::font::get_time();
    let mut c = CTm { tm_sec: 0, tm_min: 0, tm_hour: 0, tm_mday: 0, tm_mon: 0, tm_year: 0, tm_wday: 0, tm_yday: 0, tm_isdst: 0, tm_gmtoff: 0, tm_zone: std::ptr::null() };
    unsafe {
        if std::env::var_os("SOURCE_DATE_EPOCH").is_none() {
            localtime_r(&now, &mut c);
        } else {
            gmtime_r(&now, &mut c);
            c.tm_gmtoff = 0;
        }
    }
    Tm { sec: c.tm_sec, min: c.tm_min, hour: c.tm_hour, mday: c.tm_mday, mon: c.tm_mon, year: c.tm_year, gmtoff: c.tm_gmtoff as i64 }
}

/// `EpsGeneratePreview`: a 4-bit preview that fits a 72 point box.
fn eps_preview(out: &mut String, font: &Font, index: usize, b: &ss::Bounds) {
    if b.maxx == b.minx || b.maxy == b.miny {
        return;
    }
    let em = splinefill::em(font) as f64;
    let mut scale = 72.0 / (b.maxx - b.minx);
    let temp = 72.0 / (b.maxy - b.miny);
    if temp < scale {
        scale = temp;
    }
    let pixelsize = rint(em * scale) as i32;
    let c = crate::freetype::rasterize_no_hints(font, index, pixelsize, 72, 4).unwrap_or_else(|| splinefill::anti_alias(font, index, pixelsize, 4));
    let (w, h) = (c.xmax - c.xmin + 1, c.ymax - c.ymin + 1);
    out.push_str(&format!("%%BeginPreview: {w} {h} 4 {h}\n"));
    (0..h as usize).for_each(|i| {
        out.push('%');
        (0..w as usize).for_each(|j| out.push_str(&format!("{:X}", c.bitmap.get(i * c.bytes_per_line + j).copied().unwrap_or(0))));
        if (c.xmax - c.xmin) & 1 == 0 {
            out.push('0');
        }
        out.push('\n');
    });
    out.push_str("%%EndPreview\n");
}

/// `_ExportEPS`.
pub fn eps(font: &Font, index: usize, layer: Layer, preview: bool) -> String {
    let font = with_layer(font, index, layer);
    let font = font.as_ref();
    let scs = ss::build(font);
    let sc = &scs[index];
    let b = ss::char_bounds(sc);
    let mut o = String::from("%!PS-Adobe-3.0 EPSF-3.0\n");
    o += &format!("%%BoundingBox: {} {} {} {}\n", format_g(b.minx), format_g(b.miny), format_g(b.maxx), format_g(b.maxy));
    o += "%%Pages: 0\n";
    o += &format!("%%Title: {} from {}\n", sc.name, fontname(font));
    o += "%%Creator: FontForge\n";
    if let Some(a) = crate::font::author() {
        o += &format!("%%Author: {a}\n");
    }
    let tm = now_tm();
    o += &format!("%%CreationDate: {}:{:02} {}-{}-{}\n", tm.hour, tm.min, tm.mday, tm.mon + 1, 1900 + tm.year);
    o += "%%EndComments\n";
    if preview {
        eps_preview(&mut o, font, index, &b);
    }
    o += "%%EndProlog\n";
    o += &format!("%%Page \"{}\" 1\n", sc.name);
    o += "gsave newpath\n";
    let stroke = stroke_width(font);
    ps_dump(&mut o, &scs, index, false, stroke.is_some(), 0);
    match stroke {
        Some(w) => o += &format!("{} setlinewidth stroke grestore\n", format_g(w)),
        None => o += "fill grestore\n",
    }
    o += "%%EOF\n";
    o
}

/// `_ExportPDF`.
pub fn pdf(font: &Font, index: usize, layer: Layer) -> Vec<u8> {
    let font = with_layer(font, index, layer);
    let font = font.as_ref();
    let scs = ss::build(font);
    let sc = &scs[index];
    let mut o: Vec<u8> = b"%PDF-1.4\n%\x81\xe2\x82\x83\n".to_vec();
    let mut objlocs = [0usize; 8];
    objlocs[1] = o.len();
    o.extend(b"1 0 obj\n << /Type /Catalog\n    /Pages 2 0 R\n    /PageMode /UseNone\n >>\nendobj\n");
    objlocs[2] = o.len();
    o.extend(b"2 0 obj\n << /Type /Pages\n    /Kids [ 3 0 R ]\n    /Count 1\n >>\nendobj\n");
    objlocs[3] = o.len();
    let b = ss::char_bounds(sc);
    o.extend(format!("3 0 obj\n << /Type /Page\n    /Parent 2 0 R\n    /Resources << >>\n    /MediaBox [{} {} {} {}]\n    /Contents 4 0 R\n >>\nendobj\n", format_g(b.minx), format_g(b.miny), format_g(b.maxx), format_g(b.maxy)).bytes());
    objlocs[4] = o.len();
    o.extend(b"4 0 obj\n << /Length 5 0 R >> \n stream \n");
    let start = o.len();
    let mut body = String::new();
    let stroke = stroke_width(font);
    ps_dump(&mut body, &scs, index, true, stroke.is_some(), 0);
    match stroke {
        Some(w) => body += &format!("{} w S\n", format_g(w)),
        None => body += "f\n",
    }
    o.extend(body.bytes());
    let len = o.len() - start;
    o.extend(b" endstream\nendobj\n");
    objlocs[5] = o.len();
    o.extend(format!("5 0 obj\n {len}\nendobj\n").bytes());
    objlocs[6] = o.len();
    let tm = now_tm();
    let mut info = format!("6 0 obj\n <<\n    /Creator (FontForge)\n    /CreationDate (D:{:04}{:02}{:02}{:02}{:02}{:02}", tm.year + 1900, tm.mon + 1, tm.mday, tm.hour, tm.min, tm.sec);
    let z = tm.gmtoff;
    if z == 0 || std::env::var_os("SOURCE_DATE_EPOCH").is_some() {
        info += "Z)\n";
    } else {
        let (sign, z) = if z < 0 { ('-', -z) } else { ('+', z) };
        info += &format!("{sign}{:02}'{:02}')\n", z / 3600, z / 60 - (z / 3600) * 60);
    }
    info += &format!("    /Title ({} from {})\n", sc.name, fontname(font));
    if let Some(a) = crate::font::author() {
        info += &format!("    /Author ({a})\n");
    }
    info += " >>\n";
    o.extend(info.bytes());
    let xref = o.len();
    let mut t = String::from("xref\n 0 7\n0000000000 65535 f \n");
    (1..7).for_each(|i| t += &format!("{:010} {:05} n \n", objlocs[i], 0));
    t += &format!("trailer\n <<\n    /Size 7\n    /Root 1 0 R\n    /Info 6 0 R\n >>\nstartxref\n{xref}\n%%EOF\n");
    o.extend(t.bytes());
    o
}

/// `ExportFig`: the outline as an xfig drawing (references by their
/// outlines).
pub fn fig(font: &Font, index: usize) -> String {
    let scs = ss::build(font);
    let sc = &scs[index];
    let spmax = splinefill::em(font) as f64;
    let asc = crate::pfminfo::ascent(font) as f64;
    let scale = 7.0 * 1200.0 / spmax;
    let ascent = 11.0 * 1200.0 * asc / spmax;
    let mut o = String::from("#FIG 3.2\nPortrait\nCenter\nInches\nLetter\n100.00\nSingle\n-2\n1200 2\n");
    let pt = |p: [f64; 2]| format!("{} {} ", rint(p[0] * scale) as i32, rint(ascent - p[1] * scale) as i32);
    let sets: Vec<&Ss> = sc.splines.iter().chain(sc.refs.iter().flat_map(|r| r.splines.iter())).collect();
    sets.iter().filter(|s| !s.pts.is_empty()).for_each(|s| {
        let n = s.pts.len();
        let has_prev = |i: usize| s.closed || i > 0;
        let has_next = |i: usize| s.closed || i + 1 < n;
        let noprevcp = |i: usize| s.pts[i].prevcp == s.pts[i].me;
        let nonextcp = |i: usize| s.pts[i].nextcp == s.pts[i].me;
        let mut cnt = 0;
        (0..n).for_each(|i| {
            cnt += 1;
            if !noprevcp(i) && has_prev(i) {
                cnt += 1;
            }
            if !nonextcp(i) && has_next(i) {
                cnt += 1;
            }
        });
        if s.closed {
            cnt += 1;
        }
        o += &format!("3 {} 0 1 0 0 0 0 -1 0.0 0 0 0 {cnt}\n\t", if s.closed { 5 } else { 4 });
        (0..n).for_each(|i| {
            if !noprevcp(i) && has_prev(i) && i != 0 {
                o += &pt(s.pts[i].prevcp);
            }
            o += &pt(s.pts[i].me);
            if !nonextcp(i) && has_next(i) {
                o += &pt(s.pts[i].nextcp);
            }
        });
        if s.closed {
            if !noprevcp(0) {
                o += &pt(s.pts[0].prevcp);
            }
            o += &pt(s.pts[0].me);
        }
        o += "\n\t";
        // Point types are not kept beside the splines: a point without
        // control points is a corner.
        let corner = |i: usize| noprevcp(i) && nonextcp(i);
        (0..n).for_each(|i| {
            if !noprevcp(i) && has_prev(i) && i != 0 {
                o += "1 ";
            }
            o += if corner(i) { "0 " } else { "-1 " };
            if !nonextcp(i) && has_next(i) {
                o += "1 ";
            }
        });
        if s.closed {
            if !noprevcp(0) {
                o += "1 ";
            }
            o += if corner(0) { "0 " } else { "-1 " };
        }
        o += "\n";
    });
    o
}

// ------------------------------------------------------------ GLIF

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `_ExportGlif`: `_GlifToXML` dumped by libxml2 without an encoding.
/// `version` 3 writes format 2 with anchors as elements.
pub fn glif(font: &Font, index: usize, layer: Layer, version: i32) -> String {
    let g = &font.glyphs[index];
    let scs = ss::build(font);
    let sc = &scs[index];
    let isquad = crate::order2::is_quadratic_font(font);
    let mut o = String::from("<?xml version=\"1.0\"?>\n");
    o += &format!("<glyph name=\"{}\" format=\"{}\">\n", xml_escape(&g.name), if version >= 3 { "2" } else { "1" });
    let width = g.advance.round() as i32;
    if font.info.vhea.is_some() {
        o += &format!("  <advance width=\"{width}\" height=\"{width}\"/>\n");
    } else {
        o += &format!("  <advance width=\"{width}\"/>\n");
    }
    g.unicodes.iter().for_each(|u| o += &format!("  <unicode hex=\"{:04X}\"/>\n", *u as u32));
    let kinds = crate::font::anchor_kinds(g);
    let is_mark = |k: usize, a: &crate::font::Anchor| kinds.get(k).map_or(a.name.starts_with('_'), |(t, _)| t == "mark" || t == "entry");
    let anchor_name = |k: usize, a: &crate::font::Anchor| {
        let base = a.name.trim_start_matches('_');
        format!("{}{}", if is_mark(k, a) { "_" } else { "" }, xml_escape(base))
    };
    if version >= 3 && layer == Layer::Fore {
        g.anchors.iter().enumerate().for_each(|(k, a)| o += &format!("  <anchor x=\"{}\" y=\"{}\" name=\"{}\"/>\n", format_g(a.x), format_g(a.y), anchor_name(k, a)));
    }
    if let Some(note) = g.lib.get(&format!("{}comment", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_string()) {
        o += &format!("  <note>{}</note>\n", xml_escape(note));
    }
    let (contours, comps) = match layer {
        Layer::Fore => (&g.contours, g.components.as_slice()),
        Layer::Back => (&g.background, &[][..]),
    };
    if !contours.is_empty() || !comps.is_empty() {
        o += "  <outline>\n";
        if version < 3 && layer == Layer::Fore {
            g.anchors.iter().enumerate().for_each(|(k, a)| {
                o += &format!("    <contour>\n      <point x=\"{}\" y=\"{}\" type=\"move\" name=\"{}\"/>\n    </contour>\n", format_g(a.x), format_g(a.y), anchor_name(k, a));
            });
        }
        contours.iter().for_each(|c| {
            o += "    <contour>\n";
            let pts = &c.points;
            let n = pts.len();
            let closed = c.is_closed();
            let start = pts.iter().position(|p| p.on_curve()).unwrap_or(0);
            let order: Vec<usize> = if closed { (0..n).map(|k| (start + k) % n).collect() } else { (0..n).collect() };
            let w = |v: f64| format_g(v);
            order.iter().enumerate().for_each(|(k, &i)| {
                let p = &pts[i];
                if p.on_curve() {
                    let prev = if k > 0 { Some(order[k - 1]) } else if closed { order.last().copied() } else { None };
                    let typ = match prev {
                        None => "move",
                        Some(q) if pts[q].on_curve() => "line",
                        Some(_) if isquad => "qcurve",
                        Some(_) => "curve",
                    };
                    o += &format!("      <point x=\"{}\" y=\"{}\" type=\"{typ}\"{}/>\n", w(p.x), w(p.y), if p.smooth { " smooth=\"yes\"" } else { "" });
                } else {
                    o += &format!("      <point x=\"{}\" y=\"{}\"/>\n", w(p.x), w(p.y));
                }
            });
            o += "    </contour>\n";
        });
        comps.iter().filter(|c| font.index_of(&c.base).is_some()).for_each(|c| {
            let t = c.transform;
            let mut attrs = format!("base=\"{}\"", xml_escape(&c.base));
            [(0, 1.0, "xScale"), (3, 1.0, "yScale"), (1, 0.0, "xyScale"), (2, 0.0, "yxScale"), (4, 0.0, "xOffset"), (5, 0.0, "yOffset")].iter().for_each(|(k, def, name)| {
                if t[*k] != *def {
                    attrs += &format!(" {name}=\"{}\"", format_g(t[*k]));
                }
            });
            o += &format!("    <component {attrs}/>\n");
        });
        o += "  </outline>\n";
    }
    if layer == Layer::Fore && (!sc.hstem.is_empty() || !sc.vstem.is_empty()) {
        o += "  <lib>\n    <dict>\n      <key>com.fontlab.hintData</key>\n      <dict>\n";
        [("hhints", &sc.hstem), ("vhints", &sc.vstem)].iter().filter(|(_, s)| !s.is_empty()).for_each(|(k, stems)| {
            o += &format!("        <key>{k}</key>\n        <array>\n");
            stems.iter().for_each(|h| {
                o += &format!("          <dict>\n            <key>position</key>\n            <integer>{}</integer>\n            <key>width</key>\n            <integer>{}</integer>\n          </dict>\n", rint(h.start) as i32, rint(h.width) as i32);
            });
            o += "        </array>\n";
        });
        o += "      </dict>\n    </dict>\n  </lib>\n";
    }
    o += "</glyph>\n";
    o
}

// ------------------------------------------------------------ scripting Export

/// `MakeExportName`: `%n` glyph name, `%f` font name, `%u`/`%U` code
/// point in hex (`xxxx` when unencoded), `%e` encoding slot, `%%` and any
/// other escaped character as itself. The result stops short of 97
/// characters as the C's buffer does.
pub fn export_name(spec: &str, font: &Font, index: usize, slot: i64) -> String {
    let g = &font.glyphs[index];
    let mut out = String::new();
    let mut chars = spec.chars();
    let limit = 97;
    while out.len() < limit {
        let Some(c) = chars.next() else { break };
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(ch) = chars.next() else { break };
        let bend = (out.len() + 40).min(limit);
        let piece = match ch {
            // macOS file systems ignore case: capitals are marked with `$`.
            'n' if cfg!(target_os = "macos") => g.name.chars().flat_map(|c| if c.is_ascii_uppercase() { vec!['$', c] } else { vec![c] }).collect(),
            'n' => g.name.clone(),
            'f' => fontname(font),
            'u' | 'U' => match g.unicode() {
                None => "xxxx".into(),
                Some(u) if ch == 'u' => format!("{:04x}", u as u32),
                Some(u) => format!("{:04X}", u as u32),
            },
            'e' => slot.to_string(),
            other => other.to_string(),
        };
        piece.chars().for_each(|c| {
            if out.len() < bend {
                out.push(c);
            }
        });
    }
    out
}
