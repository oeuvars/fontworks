//! Background images and tracing, after FontForge's autotrace.c: an image
//! (PNG, JPEG, BMP, GIF, TIFF) is imported into a glyph's background,
//! scaled to the em; Autotrace turns its dark pixels into outlines. Like
//! FontForge it runs `potrace` (or `autotrace`) when one is installed;
//! without either, a built-in tracer follows the pixel boundaries and fits
//! curves to them.

use std::path::Path;

use crate::font::{Font, GlyphImage};
use crate::outline::Contour;

/// An image file as a glyph background, its height spanning the font's
/// ascender to descender and its bottom on the descender.
pub fn import(font: &Font, path: &Path) -> Result<GlyphImage, String> {
    let img = image::open(path).map_err(|e| e.to_string())?;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    let scale = (font.metrics.ascender - font.metrics.descender) / img.height().max(1) as f64;
    Ok(GlyphImage { png, transform: [scale, 0.0, 0.0, scale, 0.0, font.metrics.descender] })
}

/// The image as rows of ink (dark pixels), top row first.
pub fn ink(img: &GlyphImage) -> Result<Vec<Vec<bool>>, String> {
    let luma = image::load_from_memory(&img.png).map_err(|e| e.to_string())?.to_luma_alpha8();
    Ok((0..luma.height()).map(|y| (0..luma.width()).map(|x| {
        let p = luma.get_pixel(x, y);
        p[1] >= 128 && p[0] < 128
    }).collect()).collect())
}

fn find(program: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(program.to_uppercase()).map(std::path::PathBuf::from).filter(|p| p.exists()).or_else(|| {
        std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(program)).find(|p| p.is_file()))
    })
}

/// Which tracer will run: `potrace`, `autotrace`, or the built-in one.
pub fn tracer() -> &'static str {
    if find("potrace").is_some() {
        "potrace"
    } else if find("autotrace").is_some() {
        "autotrace"
    } else {
        "built-in"
    }
}

/// Traces the image's ink into contours in font units.
pub fn trace(img: &GlyphImage, quadratic: bool) -> Result<Vec<Contour>, String> {
    trace_rows(&ink(img)?, img.transform, quadratic)
}

/// Traces rows of ink (top row first); `transform` maps pixels (bottom
/// left origin, y up) to font units.
pub fn trace_rows(rows: &[Vec<bool>], transform: [f64; 6], quadratic: bool) -> Result<Vec<Contour>, String> {
    let img = GlyphImage { png: Vec::new(), transform };
    let (w, h) = (rows.first().map_or(0, Vec::len), rows.len());
    if w == 0 || h == 0 || rows.iter().all(|r| r.iter().all(|p| !p)) {
        return Ok(Vec::new());
    }
    // Pixel space: y up from the bottom, then the image transform.
    let [a, b, c, d, e, f] = img.transform.map(|v| v as f64);
    let to_font = kurbo::Affine::new([a, b, c, d, e, f]);
    let path = match tracer() {
        "built-in" => builtin(rows),
        name => external(name, rows, w, h)?,
    };
    Ok(crate::ops::from_kurbo(&(to_font * path), quadratic))
}

/// Runs potrace or autotrace on a PBM of the ink and reads its SVG.
fn external(name: &str, rows: &[Vec<bool>], w: usize, h: usize) -> Result<kurbo::BezPath, String> {
    let dir = std::env::temp_dir().join(format!("fontworks-trace-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let (pbm, svg) = (dir.join("in.pbm"), dir.join("out.svg"));
    let mut data = format!("P4\n{w} {h}\n").into_bytes();
    rows.iter().for_each(|r| data.extend((0..w.div_ceil(8)).map(|k| (0..8).fold(0u8, |acc, bit| acc | if r.get(k * 8 + bit).copied().unwrap_or(false) { 0x80 >> bit } else { 0 }))));
    std::fs::write(&pbm, data).map_err(|e| e.to_string())?;
    let program = find(name).ok_or("tracer not found")?;
    let status = if name == "potrace" {
        std::process::Command::new(program).args(["-b", "svg", "--flat", "-o"]).arg(&svg).arg(&pbm).status()
    } else {
        std::process::Command::new(program).args(["-output-format", "svg", "-output-file"]).arg(&svg).arg(&pbm).status()
    }
    .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("{name} failed ({status})"));
    }
    let text = std::fs::read_to_string(&svg).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&dir);
    let doc = roxmltree::Document::parse_with_options(&text, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).map_err(|e| e.to_string())?;
    // Each path through its ancestors' transforms, into pixel space with y
    // flipped to point up.
    let flip = kurbo::Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, h as f64]);
    let mut out = kurbo::BezPath::new();
    doc.descendants().filter(|n| n.has_tag_name("path")).try_for_each(|n| {
        let p = kurbo::BezPath::from_svg(n.attribute("d").unwrap_or("")).map_err(|e| e.to_string())?;
        let t = n.ancestors().filter_map(|a| a.attribute("transform")).map(transform).fold(kurbo::Affine::IDENTITY, |acc, t| t * acc);
        out.extend((flip * t * p).elements().iter().copied());
        Ok::<_, String>(())
    })?;
    Ok(out)
}

/// An SVG transform attribute (translate, scale and matrix, as tracers
/// write them).
fn transform(s: &str) -> kurbo::Affine {
    s.split(')').filter(|p| p.contains('(')).fold(kurbo::Affine::IDENTITY, |acc, part| {
        let (name, args) = part.split_once('(').unwrap();
        let v: Vec<f64> = args.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|t| t.parse().ok()).collect();
        let t = match (name.trim(), v.as_slice()) {
            ("translate", [x]) => kurbo::Affine::translate((*x, 0.0)),
            ("translate", [x, y, ..]) => kurbo::Affine::translate((*x, *y)),
            ("scale", [s]) => kurbo::Affine::scale(*s),
            ("scale", [x, y, ..]) => kurbo::Affine::scale_non_uniform(*x, *y),
            ("matrix", [a, b, c, d, e, f]) => kurbo::Affine::new([*a, *b, *c, *d, *e, *f]),
            _ => kurbo::Affine::IDENTITY,
        };
        acc * t
    })
}

/// Follows the boundary between ink and paper along pixel edges into
/// closed polygons (ink on the left), then fits curves to them.
fn builtin(rows: &[Vec<bool>]) -> kurbo::BezPath {
    let (w, h) = (rows.first().map_or(0, Vec::len) as i32, rows.len() as i32);
    // Ink at pixel (x, y) with y up from the bottom.
    let at = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && rows[(h - 1 - y) as usize][x as usize];
    // Directed unit edges, keyed by start corner.
    let mut edges: std::collections::BTreeMap<(i32, i32), Vec<(i32, i32)>> = std::collections::BTreeMap::new();
    (0..h).for_each(|y| {
        (0..w).for_each(|x| {
            if !at(x, y) {
                return;
            }
            if !at(x, y - 1) {
                edges.entry((x, y)).or_default().push((x + 1, y));
            }
            if !at(x + 1, y) {
                edges.entry((x + 1, y)).or_default().push((x + 1, y + 1));
            }
            if !at(x, y + 1) {
                edges.entry((x + 1, y + 1)).or_default().push((x, y + 1));
            }
            if !at(x - 1, y) {
                edges.entry((x, y + 1)).or_default().push((x, y));
            }
        })
    });
    let mut out = kurbo::BezPath::new();
    while let Some((&start, _)) = edges.iter().find(|(_, v)| !v.is_empty()) {
        let mut poly = vec![start];
        let mut cur = start;
        loop {
            let Some(next) = edges.get_mut(&cur).and_then(|v| v.pop()) else { break };
            cur = next;
            if cur == start {
                break;
            }
            poly.push(cur);
        }
        // Corners where the direction does not change are dropped; the
        // rest become a polygon that the curve fitter smooths.
        let n = poly.len();
        let keep: Vec<(f64, f64)> = (0..n)
            .filter(|&i| {
                let (p, q, r) = (poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]);
                (q.0 - p.0, q.1 - p.1) != (r.0 - q.0, r.1 - q.1)
            })
            .map(|i| (poly[i].0 as f64, poly[i].1 as f64))
            .collect();
        if keep.len() >= 3 {
            let mut p = kurbo::BezPath::new();
            p.move_to(keep[0]);
            keep[1..].iter().for_each(|q| p.line_to(*q));
            p.close_path();
            let fitted = kurbo::simplify::simplify_bezpath(p.elements().iter().copied(), 0.6, &kurbo::simplify::SimplifyOptions::default());
            out.extend(fitted.elements().iter().copied());
        }
        edges.retain(|_, v| !v.is_empty());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_import_save_and_trace() {
        let georgia = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        // An image of Georgia's o, 100 px high: a ring.
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-trace", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ring = image::GrayImage::from_fn(100, 100, |x, y| {
            let d = ((x as f64 - 50.0).powi(2) + (y as f64 - 50.0).powi(2)).sqrt();
            image::Luma([if (25.0..45.0).contains(&d) { 0 } else { 255 }])
        });
        ring.save(dir.join("ring.png")).unwrap();
        let img = import(&georgia, &dir.join("ring.png")).unwrap();
        let em = georgia.metrics.ascender - georgia.metrics.descender;
        assert!((img.transform[0] * 100.0 - em).abs() < 0.01);
        // Traced: an outer and an inner contour around the ring's middle.
        let contours = trace(&img, false).unwrap();
        assert_eq!(contours.len(), 2, "{} contours ({} tracer)", contours.len(), tracer());
        let mut g = crate::Glyph { contours, ..Default::default() };
        g.image = Some(img.clone());
        let bounds = |c: &Contour| c.points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.x), hi.max(p.x)));
        let outer = g.contours.iter().map(|c| bounds(c).1 - bounds(c).0).fold(0.0, f64::max);
        assert!((outer - 90.0 * img.transform[0]).abs() < 4.0 * img.transform[0], "outer width {outer}");
        // The built-in tracer gives the same two contours.
        let rows = ink(&img).unwrap();
        assert_eq!(crate::ops::from_kurbo(&builtin(&rows), false).len(), 2);
        // The image survives a UFO round trip.
        let mut font = georgia.clone();
        let i = font.index_of("o").unwrap();
        font.glyphs[i].image = Some(img.clone());
        font.glyphs[i].mark_changed();
        crate::save_ufo(&font, dir.join("I.ufo")).unwrap();
        assert_eq!(crate::open(dir.join("I.ufo")).unwrap().glyph("o").unwrap().image.as_ref(), Some(&img));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
