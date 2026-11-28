//! Printing, after FontForge's print.cpp: four kinds of proof sheet on US
//! Letter pages, written as PDF or PostScript, and sent to a printer with
//! `lpr` or `lp`.
//!
//! - Font display: every glyph in rows of 32, 16, 8, 4 or 2 at one size,
//!   each row labelled with its first glyph's code.
//! - Glyph pages: one glyph per page, filling it, with the baseline and
//!   advance drawn and the glyph's name, code and width.
//! - Multi-size: each glyph at FontForge's 24 sizes from 72 to 4 points.
//! - Sample text: lines of text at each size, laid out with advances and
//!   kerning.
//!
//! Glyphs are drawn as filled paths; labels use Helvetica.

use crate::font::Font;
use crate::outline::PathEl;

const PAGE: (f32, f32) = (612.0, 792.0);
/// FontForge's multi-size point sizes.
pub const POINT_SIZES: [f32; 24] = [72.0, 48.0, 36.0, 24.0, 20.0, 18.0, 16.0, 15.0, 14.0, 13.0, 12.0, 11.0, 10.0, 9.0, 8.0, 7.5, 7.0, 6.5, 6.0, 5.5, 5.0, 4.5, 4.2, 4.0];

/// What to print.
#[derive(Clone, Debug, PartialEq)]
pub enum Sheet {
    FontDisplay { size: f32 },
    Glyphs(Vec<String>),
    MultiSize(Vec<String>),
    Sample { text: String, sizes: Vec<f32> },
}

/// One drawing operation on a page, in points from the bottom left.
#[derive(Clone, Debug, PartialEq)]
enum Op {
    /// A glyph outline at (x, y) scaled by `scale` points per unit.
    Glyph { index: usize, x: f32, y: f32, scale: f32 },
    Text { text: String, x: f32, y: f32, size: f32 },
    Line { from: (f32, f32), to: (f32, f32) },
}

/// Lays a sheet out into pages of operations.
fn pages(font: &Font, sheet: &Sheet) -> Vec<Vec<Op>> {
    let upm = font.metrics.units_per_em;
    let full = format!("{} {}", font.info.family, font.info.style);
    let title = |t: String| Op::Text { text: t, x: 80.0, y: PAGE.1 - 84.0, size: 12.0 };
    let mut pages: Vec<Vec<Op>> = Vec::new();
    match sheet {
        Sheet::FontDisplay { size } => {
            let (vspace, hspace) = (size / 6.0, size / 3.0);
            let fit = ((PAGE.0 - 100.0) / (hspace + size)) as usize;
            let per_line = [32, 16, 8, 4, 2].into_iter().find(|n| *n <= fit).unwrap_or(1);
            let lines = font.glyphs.len().div_ceil(per_line);
            let line_h = size + vspace;
            let per_page = ((PAGE.1 - 150.0) / line_h).max(1.0) as usize;
            (0..lines).collect::<Vec<_>>().chunks(per_page).for_each(|chunk| {
                let mut ops = vec![title(format!("Font Display for {full}"))];
                chunk.iter().enumerate().for_each(|(row, &line)| {
                    let y = PAGE.1 - 120.0 - (row as f32 + 1.0) * line_h;
                    let start = line * per_line;
                    let code = font.glyphs[start].unicode().map_or(format!("{start}"), |c| format!("{:04X}", c as u32));
                    ops.push(Op::Text { text: code, x: 40.0, y, size: 8.0 });
                    (start..(start + per_line).min(font.glyphs.len())).enumerate().for_each(|(k, i)| {
                        ops.push(Op::Glyph { index: i, x: 80.0 + k as f32 * (size + hspace), y, scale: size / upm });
                    });
                });
                pages.push(ops);
            });
        }
        Sheet::Glyphs(names) => names.iter().filter_map(|n| font.index_of(n)).for_each(|i| {
            let g = &font.glyphs[i];
            let (x0, y0, x1, y1) = font.bounds(i).unwrap_or((0.0, font.metrics.descender, g.advance, font.metrics.ascender));
            let (left, right) = (x0.min(0.0), x1.max(g.advance));
            let (bottom, top) = (y0.min(font.metrics.descender), y1.max(font.metrics.ascender));
            let scale = ((PAGE.0 - 100.0) / (right - left)).min((PAGE.1 - 200.0) / (top - bottom));
            let (ox, oy) = (50.0 - left * scale, 100.0 - bottom * scale);
            let code = g.unicode().map_or("unencoded".to_string(), |c| format!("U+{:04X}", c as u32));
            pages.push(vec![
                Op::Text { text: format!("{} {code} width {}", g.name, g.advance.round()), x: 50.0, y: PAGE.1 - 50.0, size: 12.0 },
                Op::Line { from: (20.0, oy), to: (PAGE.0 - 20.0, oy) },
                Op::Line { from: (ox, 60.0), to: (ox, PAGE.1 - 80.0) },
                Op::Line { from: (ox + g.advance * scale, 60.0), to: (ox + g.advance * scale, PAGE.1 - 80.0) },
                Op::Glyph { index: i, x: ox, y: oy, scale },
            ]);
        }),
        Sheet::MultiSize(names) => {
            let mut ops = vec![title(format!("Sample Sizes of {full}"))];
            let mut y = PAGE.1 - 120.0;
            names.iter().filter_map(|n| font.index_of(n)).for_each(|i| {
                let mut x = 40.0;
                let row_h = POINT_SIZES[0] * 1.2;
                if y - row_h < 40.0 {
                    pages.push(std::mem::replace(&mut ops, vec![title(format!("Sample Sizes of {full}"))]));
                    y = PAGE.1 - 120.0;
                }
                y -= row_h;
                POINT_SIZES.iter().for_each(|s| {
                    let w = font.glyphs[i].advance * s / upm;
                    if x + w > PAGE.0 - 40.0 {
                        x = 40.0;
                        y -= s * 1.3;
                    }
                    ops.push(Op::Glyph { index: i, x, y, scale: s / upm });
                    x += w + 4.0;
                });
            });
            pages.push(ops);
        }
        Sheet::Sample { text, sizes } => {
            let mut ops = vec![title(format!("Sample Text from {full}"))];
            let mut y = PAGE.1 - 110.0;
            sizes.iter().for_each(|&size| {
                ops.push(Op::Text { text: format!("{size} pt"), x: 20.0, y: y - size, size: 7.0 });
                text.lines().for_each(|line| {
                    y -= size * 1.2;
                    if y < 40.0 {
                        pages.push(std::mem::replace(&mut ops, vec![title(format!("Sample Text from {full}"))]));
                        y = PAGE.1 - 110.0 - size * 1.2;
                    }
                    let mut x = 60.0;
                    let mut prev: Option<&str> = None;
                    line.chars().filter_map(|c| font.index_of_char(c)).for_each(|i| {
                        let name = font.glyphs[i].name.as_str();
                        x += prev.map_or(0.0, |p| font.kerning.value(p, name)) * size / upm;
                        let w = font.glyphs[i].advance * size / upm;
                        if x + w > PAGE.0 - 40.0 {
                            x = 60.0;
                            y -= size * 1.2;
                        }
                        ops.push(Op::Glyph { index: i, x, y, scale: size / upm });
                        x += w;
                        prev = Some(name);
                    });
                });
                y -= size * 0.6;
            });
            pages.push(ops);
        }
    }
    pages
}

fn n(v: f32) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r.fract() == 0.0 { format!("{}", r as i64) } else { format!("{r}") }
}

/// Path operators for a glyph in PDF (`m l c h`) or PostScript
/// (`moveto lineto curveto closepath`) form.
fn glyph_path(font: &Font, index: usize, x: f32, y: f32, s: f32, pdf: bool) -> String {
    let p = |a: f32, b: f32| format!("{} {}", n(x + a * s), n(y + b * s));
    let (m, l, c, h) = if pdf { ("m", "l", "c", "h") } else { ("moveto", "lineto", "curveto", "closepath") };
    let mut cur = (0.0, 0.0);
    let mut out = String::new();
    font.outline(index).iter().for_each(|e| {
        out += &match *e {
            PathEl::MoveTo(a, b) => {
                cur = (a, b);
                format!("{} {m}\n", p(a, b))
            }
            PathEl::LineTo(a, b) => {
                cur = (a, b);
                format!("{} {l}\n", p(a, b))
            }
            PathEl::QuadTo(qa, qb, a, b) => {
                let c1 = (cur.0 + (qa - cur.0) * 2.0 / 3.0, cur.1 + (qb - cur.1) * 2.0 / 3.0);
                let c2 = (a + (qa - a) * 2.0 / 3.0, b + (qb - b) * 2.0 / 3.0);
                cur = (a, b);
                format!("{} {} {} {c}\n", p(c1.0, c1.1), p(c2.0, c2.1), p(a, b))
            }
            PathEl::CubicTo(a, b, cc, d, e, f) => {
                cur = (e, f);
                format!("{} {} {} {c}\n", p(a, b), p(cc, d), p(e, f))
            }
            PathEl::Close => format!("{h}\n"),
        };
    });
    out
}

fn ps_text(t: &str) -> String {
    t.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).map(|c| if matches!(c, '(' | ')' | '\\') { format!("\\{c}") } else { c.to_string() }).collect()
}

/// The sheet as a PDF.
pub fn pdf(font: &Font, sheet: &Sheet) -> Vec<u8> {
    let pages = pages(font, sheet);
    let mut objects: Vec<String> = Vec::new();
    // 1 catalog, 2 pages, 3 Helvetica, then a page and its content each.
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    let kids: Vec<String> = (0..pages.len()).map(|k| format!("{} 0 R", 4 + 2 * k)).collect();
    objects.push(format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()));
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    pages.iter().enumerate().for_each(|(k, ops)| {
        let mut content = String::new();
        ops.iter().for_each(|op| match op {
            Op::Glyph { index, x, y, scale } => content += &format!("{}f\n", glyph_path(font, *index, *x, *y, *scale, true)),
            Op::Text { text, x, y, size } => content += &format!("BT /F1 {} Tf {} {} Td ({}) Tj ET\n", n(*size), n(*x), n(*y), ps_text(text)),
            Op::Line { from, to } => content += &format!("0.5 w {} {} m {} {} l S\n", n(from.0), n(from.1), n(to.0), n(to.1)),
        });
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>", PAGE.0, PAGE.1, 5 + 2 * k));
        objects.push(format!("<< /Length {} >>\nstream\n{content}endstream", content.len()));
    });
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    objects.iter().enumerate().for_each(|(i, o)| {
        offsets.push(out.len());
        out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
    });
    let xref = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    offsets.iter().for_each(|o| out += &format!("{o:010} 00000 n \n"));
    out += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1);
    out.into_bytes()
}

/// The sheet as PostScript (DSC-conforming pages).
pub fn postscript(font: &Font, sheet: &Sheet) -> Vec<u8> {
    let pages = pages(font, sheet);
    let mut out = format!("%!PS-Adobe-3.0\n%%BoundingBox: 0 0 {} {}\n%%Creator: Fontworks\n%%Title: {} {}\n%%Pages: {}\n%%DocumentNeededResources: font Helvetica\n%%EndComments\n", PAGE.0, PAGE.1, ps_text(&font.info.family), ps_text(&font.info.style), pages.len());
    pages.iter().enumerate().for_each(|(k, ops)| {
        out += &format!("%%Page: {} {}\nsave\n", k + 1, k + 1);
        ops.iter().for_each(|op| match op {
            Op::Glyph { index, x, y, scale } => out += &format!("newpath\n{}fill\n", glyph_path(font, *index, *x, *y, *scale, false)),
            Op::Text { text, x, y, size } => out += &format!("/Helvetica findfont {} scalefont setfont {} {} moveto ({}) show\n", n(*size), n(*x), n(*y), ps_text(text)),
            Op::Line { from, to } => out += &format!("0.5 setlinewidth newpath {} {} moveto {} {} lineto stroke\n", n(from.0), n(from.1), n(to.0), n(to.1)),
        });
        out += "restore showpage\n";
    });
    out += "%%EOF\n";
    out.into_bytes()
}

/// Sends a PDF or PostScript file to the default printer (or `printer`)
/// with `lpr`, else `lp`, as FontForge's print queue does.
pub fn send(file: &std::path::Path, printer: Option<&str>) -> Result<(), String> {
    let run = |cmd: &str, flag: &str| {
        let mut c = std::process::Command::new(cmd);
        if let Some(p) = printer {
            c.arg(flag).arg(p);
        }
        c.arg(file).status()
    };
    match run("lpr", "-P").or_else(|_| run("lp", "-d")) {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("the print command failed ({s})")),
        Err(e) => Err(format!("no lpr or lp: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sheet_lays_out_and_writes() {
        let georgia = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let display = pages(&georgia, &Sheet::FontDisplay { size: 18.0 });
        // 18 pt fits 16 glyphs a line on a Letter page; every glyph appears once.
        let glyphs: Vec<usize> = display.iter().flatten().filter_map(|o| if let Op::Glyph { index, .. } = o { Some(*index) } else { None }).collect();
        assert_eq!(glyphs, (0..georgia.glyphs.len()).collect::<Vec<_>>());
        assert_eq!(pages(&georgia, &Sheet::Glyphs(vec!["a".into(), "g".into()])).len(), 2);
        let multi = pages(&georgia, &Sheet::MultiSize(vec!["a".into()]));
        assert_eq!(multi.iter().flatten().filter(|o| matches!(o, Op::Glyph { .. })).count(), POINT_SIZES.len());
        // Kerning moves the V of "AV" left (Times New Roman kerns it).
        let times = crate::open("/System/Library/Fonts/Supplemental/Times New Roman.ttf").unwrap();
        let sample = pages(&times, &Sheet::Sample { text: "AV".into(), sizes: vec![72.0] });
        let xs: Vec<f32> = sample[0].iter().filter_map(|o| if let Op::Glyph { x, .. } = o { Some(*x) } else { None }).collect();
        let a = times.glyph("A").unwrap();
        assert!(xs[1] - xs[0] < a.advance * 72.0 / times.metrics.units_per_em, "kerned");
        let p = pdf(&georgia, &Sheet::FontDisplay { size: 18.0 });
        assert!(p.starts_with(b"%PDF-1.4") && p.ends_with(b"%%EOF\n"));
        let ps = String::from_utf8(postscript(&georgia, &Sheet::Glyphs(vec!["a".into()]))).unwrap();
        assert!(ps.contains("%%Page: 1 1") && ps.contains("curveto"));
    }
}
