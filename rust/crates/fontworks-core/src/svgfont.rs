//! SVG fonts (the `<font>` element of SVG 1.1), read and written as
//! FontForge's svg.cpp does: font-face metrics, one `<glyph>` per glyph
//! with its outline as path data in font units (y up), `<missing-glyph>`
//! for `.notdef`, and `<hkern>` and `<vkern>` pairs. Imported fonts save as UFO.

use std::collections::BTreeMap;
use std::path::Path;

use crate::font::{Font, Format, Glyph, Source};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::outline::PathEl;
use crate::LoadError;

fn err(m: impl Into<String>) -> LoadError {
    LoadError::Io(std::io::Error::other(m.into()))
}

/// Contours from SVG path data; arcs become curves (kurbo).
fn contours(d: &str) -> Result<Vec<crate::outline::Contour>, LoadError> {
    let path = kurbo::BezPath::from_svg(d).map_err(|e| err(format!("bad path data: {e}")))?;
    let quadratic = path.elements().iter().any(|e| matches!(e, kurbo::PathEl::QuadTo(..))) && !path.elements().iter().any(|e| matches!(e, kurbo::PathEl::CurveTo(..)));
    Ok(crate::ops::from_kurbo(&path, quadratic))
}

/// The shapes of an SVG drawing as contours in font units: the drawing's
/// height (its viewBox, else its height attribute) maps to the em, and its
/// top to the ascent, as FontForge imports SVG into a glyph.
pub fn import_outlines(text: &str, ascent: f32, em: f32) -> Result<Vec<crate::outline::Contour>, LoadError> {
    let doc = roxmltree::Document::parse_with_options(text, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).map_err(|e| err(e.to_string()))?;
    let root = doc.root_element();
    let num = |n: roxmltree::Node, a: &str| n.attribute(a).and_then(|v| v.trim().trim_end_matches("px").parse::<f64>().ok());
    let view: Vec<f64> = root.attribute("viewBox").map_or(Vec::new(), |v| v.split([' ', ',']).filter_map(|x| x.parse().ok()).collect());
    let (vx, vy, vh) = match view.as_slice() {
        [x, y, _, h] => (*x, *y, *h),
        _ => (0.0, 0.0, num(root, "height").unwrap_or(em as f64)),
    };
    let scale = if vh > 0.0 { em as f64 / vh } else { 1.0 };
    let to_font = kurbo::Affine::new([scale, 0.0, 0.0, -scale, -vx * scale, ascent as f64 + vy * scale]);
    // An element's transform attribute, composed with its ancestors'.
    let transform = |n: roxmltree::Node| -> kurbo::Affine {
        n.ancestors().filter_map(|a| a.attribute("transform")).fold(kurbo::Affine::IDENTITY, |acc, t| {
            let mut m = kurbo::Affine::IDENTITY;
            for part in t.split(')').filter(|p| p.contains('(')) {
                let (name, args) = part.split_once('(').unwrap();
                let v: Vec<f64> = args.split([' ', ',']).filter_map(|x| x.trim().parse().ok()).collect();
                let one = match (name.trim(), v.as_slice()) {
                    ("matrix", [a, b, c, d, e, f]) => kurbo::Affine::new([*a, *b, *c, *d, *e, *f]),
                    ("translate", [x]) => kurbo::Affine::translate((*x, 0.0)),
                    ("translate", [x, y]) => kurbo::Affine::translate((*x, *y)),
                    ("scale", [x]) => kurbo::Affine::scale(*x),
                    ("scale", [x, y]) => kurbo::Affine::scale_non_uniform(*x, *y),
                    ("rotate", [a]) => kurbo::Affine::rotate(a.to_radians()),
                    ("skewX", [a]) => kurbo::Affine::skew(a.to_radians().tan(), 0.0),
                    ("skewY", [a]) => kurbo::Affine::skew(0.0, a.to_radians().tan()),
                    _ => kurbo::Affine::IDENTITY,
                };
                m *= one;
            }
            m * acc
        })
    };
    let mut path = kurbo::BezPath::new();
    for n in doc.descendants().filter(|n| n.is_element()) {
        let d = match n.tag_name().name() {
            "path" => n.attribute("d").map(str::to_string),
            "rect" => {
                let (x, y, w, h) = (num(n, "x").unwrap_or(0.0), num(n, "y").unwrap_or(0.0), num(n, "width").unwrap_or(0.0), num(n, "height").unwrap_or(0.0));
                Some(format!("M{x} {y}H{}V{}H{x}Z", x + w, y + h))
            }
            "circle" | "ellipse" => {
                let (cx, cy) = (num(n, "cx").unwrap_or(0.0), num(n, "cy").unwrap_or(0.0));
                let (rx, ry) = match n.tag_name().name() {
                    "circle" => (num(n, "r").unwrap_or(0.0), num(n, "r").unwrap_or(0.0)),
                    _ => (num(n, "rx").unwrap_or(0.0), num(n, "ry").unwrap_or(0.0)),
                };
                Some(format!("M{} {cy}A{rx} {ry} 0 1 0 {} {cy}A{rx} {ry} 0 1 0 {} {cy}Z", cx - rx, cx + rx, cx - rx))
            }
            "polygon" | "polyline" => n.attribute("points").map(|p| format!("M{}{}", p, if n.tag_name().name() == "polygon" { "Z" } else { "" })),
            _ => None,
        };
        let Some(d) = d else { continue };
        let shape = kurbo::BezPath::from_svg(&d).map_err(|e| err(format!("bad path data: {e}")))?;
        path.extend((to_font * transform(n) * shape).elements().iter().copied());
    }
    let mut out = crate::ops::from_kurbo(&path, false);
    // y is flipped, so SVG's clockwise outer contours come out counterclockwise.
    let mut g = crate::font::Glyph { contours: std::mem::take(&mut out), ..Default::default() };
    crate::ops::correct_direction(&mut g, false);
    Ok(g.contours)
}

pub fn load(path: &Path) -> Result<Font, LoadError> {
    let text = std::fs::read_to_string(path)?;
    let doc = roxmltree::Document::parse_with_options(&text, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).map_err(|e| err(e.to_string()))?;
    let font_el = doc.descendants().find(|n| n.has_tag_name("font")).ok_or_else(|| err("no <font> element: not an SVG font"))?;
    let num = |n: roxmltree::Node, a: &str| n.attribute(a).and_then(|v| v.trim().parse::<f32>().ok());
    let face = font_el.children().find(|n| n.has_tag_name("font-face"));
    let upm = face.and_then(|f| num(f, "units-per-em")).unwrap_or(1000.0);
    let ascent = face.and_then(|f| num(f, "ascent")).unwrap_or(upm * 0.8);
    let descent = face.and_then(|f| num(f, "descent")).map(|d| -d.abs()).unwrap_or(-upm * 0.2);
    let default_adv = num(font_el, "horiz-adv-x").unwrap_or(upm / 2.0);
    let weight = face.and_then(|f| f.attribute("font-weight")).unwrap_or("normal");
    let italic = face.and_then(|f| f.attribute("font-style")).is_some_and(|s| s.contains("italic") || s.contains("oblique"));
    let style = match (weight, italic) {
        ("bold" | "700", false) => "Bold",
        ("bold" | "700", true) => "Bold Italic",
        (_, true) => "Italic",
        _ => "Regular",
    };
    let info = Info {
        family: face.and_then(|f| f.attribute("font-family")).unwrap_or_else(|| font_el.attribute("id").unwrap_or("SVG Font")).trim_matches(|c| c == '\'' || c == '"').to_string(),
        style: style.into(),
        version: "1.000".into(),
        postscript_name: font_el.attribute("id").unwrap_or_default().to_string(),
        weight_class: weight.parse().unwrap_or(if weight == "bold" { 700.0 } else { 400.0 }),
        units_per_em: upm,
        typo_ascender: ascent,
        typo_descender: descent,
        hhea_ascender: ascent,
        hhea_descender: descent,
        win_ascent: ascent,
        win_descent: -descent,
        x_height: face.and_then(|f| num(f, "x-height")).unwrap_or(upm * 0.5),
        cap_height: face.and_then(|f| num(f, "cap-height")).unwrap_or(upm * 0.7),
        italic_angle: face.and_then(|f| num(f, "slope")).unwrap_or(0.0),
        ..Default::default()
    };
    // A glyph's outline is its d attribute plus any child <path> elements.
    let outline = |n: roxmltree::Node| -> Result<Vec<crate::outline::Contour>, LoadError> {
        let mut all = n.attribute("d").map(contours).transpose()?.unwrap_or_default();
        n.descendants().filter(|c| c.has_tag_name("path")).filter_map(|c| c.attribute("d")).try_for_each(|d| {
            all.extend(contours(d)?);
            Ok::<_, LoadError>(())
        })?;
        Ok(all)
    };
    let mut glyphs: Vec<Glyph> = Vec::new();
    let mut by_char: BTreeMap<String, String> = BTreeMap::new();
    if let Some(m) = font_el.children().find(|n| n.has_tag_name("missing-glyph")) {
        glyphs.push(Glyph { name: ".notdef".into(), advance: num(m, "horiz-adv-x").unwrap_or(default_adv), contours: outline(m)?, ..Default::default() });
    }
    font_el.children().filter(|n| n.has_tag_name("glyph")).try_for_each(|n| {
        let chars: Vec<char> = n.attribute("unicode").map_or(Vec::new(), |u| u.chars().collect());
        let base = n.attribute("glyph-name").map(str::to_string).filter(|s| !s.is_empty()).unwrap_or_else(|| match chars[..] {
            [c] => crate::agl::name(c).map_or_else(|| format!("uni{:04X}", c as u32), str::to_string),
            [] => format!("glyph{}", glyphs.len()),
            // A ligature: its components' names joined, as FontForge names them.
            _ => chars.iter().map(|c| crate::agl::name(*c).map_or_else(|| format!("uni{:04X}", *c as u32), str::to_string)).collect::<Vec<_>>().join("_"),
        });
        // SVG fonts may list several glyphs for one name (arabic forms).
        let name = (0..).map(|k| if k == 0 { base.clone() } else { format!("{base}.{k}") }).find(|c| glyphs.iter().all(|g| &g.name != c)).unwrap();
        if let Some(u) = n.attribute("unicode") {
            by_char.entry(u.to_string()).or_insert_with(|| name.clone());
        }
        glyphs.push(Glyph {
            name,
            unicodes: if chars.len() == 1 && n.attribute("arabic-form").is_none_or(|f| f == "isolated") { chars } else { Vec::new() },
            advance: num(n, "horiz-adv-x").unwrap_or(default_adv),
            height: num(n, "vert-adv-y"),
            contours: outline(n)?,
            ..Default::default()
        });
        Ok::<_, LoadError>(())
    })?;
    // hkern: u1/u2 list characters (or ranges), g1/g2 glyph names; k is
    // subtracted from the advance.
    let mut pairs = BTreeMap::new();
    let side = |n: roxmltree::Node, u: &str, g: &str| -> Vec<String> {
        let mut out: Vec<String> = n.attribute(g).map_or(Vec::new(), |v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect());
        if let Some(us) = n.attribute(u) {
            us.split(',').map(str::trim).for_each(|s| match by_char.get(s) {
                Some(name) => out.push(name.clone()),
                None => {
                    if let Some(r) = s.strip_prefix("U+").or_else(|| s.strip_prefix("u+")) {
                        let (a, b) = r.split_once('-').unwrap_or((r, r));
                        if let (Ok(a), Ok(b)) = (u32::from_str_radix(a, 16), u32::from_str_radix(b, 16)) {
                            (a..=b).filter_map(char::from_u32).filter_map(|c| by_char.get(&c.to_string())).for_each(|n| out.push(n.clone()));
                        }
                    }
                }
            });
        }
        out
    };
    let mut vpairs = BTreeMap::new();
    font_el.children().filter(|n| n.has_tag_name("hkern") || n.has_tag_name("vkern")).for_each(|n| {
        let k = num(n, "k").unwrap_or(0.0);
        let into = if n.has_tag_name("vkern") { &mut vpairs } else { &mut pairs };
        side(n, "u1", "g1").iter().for_each(|l| side(n, "u2", "g2").iter().for_each(|r| {
            into.insert((l.clone(), r.clone()), -k);
        }));
    });
    let mut font = Font::new(info, String::new(), glyphs, path.to_path_buf(), Format::Sfd, Source::Imported, Kerning::new(pairs, BTreeMap::new()));
    font.vkerning = Kerning::new(vpairs, BTreeMap::new());
    Ok(font)
}

fn fmt(v: f32) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r.fract() == 0.0 { format!("{}", r as i64) } else { format!("{r}") }
}

/// Path data for an outline, components resolved.
fn path_data(els: &[PathEl]) -> String {
    els.iter()
        .map(|e| match *e {
            PathEl::MoveTo(x, y) => format!("M{} {}", fmt(x), fmt(y)),
            PathEl::LineTo(x, y) => format!("L{} {}", fmt(x), fmt(y)),
            PathEl::QuadTo(a, b, x, y) => format!("Q{} {} {} {}", fmt(a), fmt(b), fmt(x), fmt(y)),
            PathEl::CubicTo(a, b, c, d, x, y) => format!("C{} {} {} {} {} {}", fmt(a), fmt(b), fmt(c), fmt(d), fmt(x), fmt(y)),
            PathEl::Close => "Z".into(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn esc(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => format!("&#x{:x};", c as u32),
            c => c.to_string(),
        })
        .collect()
}

/// The font as an SVG font document.
pub fn save(font: &Font) -> String {
    let info = &font.info;
    let id = if info.postscript_name.is_empty() { format!("{}-{}", info.family, info.style).replace(' ', "") } else { info.postscript_name.clone() };
    let mut out = String::from("<?xml version=\"1.0\" standalone=\"no\"?>\n<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\" >\n<svg xmlns=\"http://www.w3.org/2000/svg\" version=\"1.1\">\n<defs>\n");
    out += &format!("<font id=\"{}\" horiz-adv-x=\"{}\">\n", esc(&id), fmt(info.units_per_em / 2.0));
    let bold = info.weight_class >= 600.0;
    out += &format!(
        "  <font-face font-family=\"{}\" font-weight=\"{}\" font-style=\"{}\" units-per-em=\"{}\" ascent=\"{}\" descent=\"{}\" x-height=\"{}\" cap-height=\"{}\" slope=\"{}\" />\n",
        esc(&info.family),
        if bold { "bold" } else { "normal" },
        if info.italic_angle != 0.0 || info.style.contains("Italic") { "italic" } else { "normal" },
        fmt(info.units_per_em),
        fmt(info.typo_ascender),
        fmt(info.typo_descender),
        fmt(info.x_height),
        fmt(info.cap_height),
        fmt(info.italic_angle),
    );
    if let Some(i) = font.index_of(".notdef") {
        out += &format!("  <missing-glyph horiz-adv-x=\"{}\" d=\"{}\" />\n", fmt(font.glyphs[i].advance), path_data(&font.outline(i)));
    }
    font.glyphs.iter().enumerate().filter(|(_, g)| g.name != ".notdef").for_each(|(i, g)| {
        let unicode = g.unicode().map_or(String::new(), |c| format!(" unicode=\"{}\"", esc(&c.to_string())));
        let d = path_data(&font.outline(i));
        out += &format!("  <glyph glyph-name=\"{}\"{unicode} horiz-adv-x=\"{}\"{} />\n", esc(&g.name), fmt(g.advance), if d.is_empty() { String::new() } else { format!(" d=\"{d}\"") });
    });
    // Kerning, horizontal and vertical, with groups expanded to their glyphs.
    for (tag, k) in [("hkern", &font.kerning), ("vkern", &font.vkerning)] {
        let groups = k.groups();
        let members = |n: &str| groups.get(n).cloned().unwrap_or_else(|| vec![n.to_string()]);
        k.pairs().iter().for_each(|((l, r), v)| {
            out += &format!("  <{tag} g1=\"{}\" g2=\"{}\" k=\"{}\" />\n", esc(&members(l).join(",")), esc(&members(r).join(",")), fmt(-v));
        });
    }
    out += "</font>\n</defs>\n</svg>\n";
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn svg_fonts_write_and_read_back() {
        let times = crate::open("/System/Library/Fonts/Supplemental/Times New Roman.ttf").unwrap();
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-svg", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("T.svg");
        std::fs::write(&file, super::save(&times)).unwrap();
        let back = crate::open(&file).unwrap();
        assert_eq!((back.info.family.as_str(), back.info.units_per_em), (times.info.family.as_str(), times.info.units_per_em));
        assert_eq!(back.glyphs.len(), times.glyphs.len());
        // Outlines come back with components resolved, point for point.
        let (a, b) = (times.index_of("Aacute").unwrap(), back.index_of("Aacute").unwrap());
        // The same segments; a contour may start at a different point.
        let segments = |els: Vec<crate::outline::PathEl>| {
            let mut v: Vec<String> = els.iter().filter(|e| !matches!(e, crate::outline::PathEl::MoveTo(..) | crate::outline::PathEl::Close)).map(|e| format!("{e:?}")).collect();
            v.sort();
            v
        };
        assert_eq!(segments(times.outline(a)), segments(back.outline(b)));
        assert_eq!(back.glyph("Aacute").unwrap().unicode(), Some('Á'));
        assert_eq!(back.kerning.value("A", "V"), times.kerning.value("A", "V"));
        assert!(times.kerning.value("A", "V") != 0.0);
        // Hand-written SVG font: u1/u2 kerning, arcs and a ligature.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><defs><font id="Hand" horiz-adv-x="500">
            <font-face font-family="Hand" units-per-em="1000" ascent="800" descent="-200"/>
            <missing-glyph d="M0 0 L500 0 L500 700 Z"/>
            <glyph unicode="o" horiz-adv-x="600" d="M100 300 A200 200 0 1 0 500 300 A200 200 0 1 0 100 300 Z"/>
            <glyph unicode="fi" d="M0 0 H400 V700 H0 Z"/>
            <glyph unicode="v" d="M0 500 L250 0 L500 500 Z"/>
            <hkern u1="v" u2="o" k="40"/></font></defs></svg>"#;
        std::fs::write(dir.join("H.svg"), svg).unwrap();
        let h = crate::open(dir.join("H.svg")).unwrap();
        assert_eq!(h.glyph("o").unwrap().contours.len(), 1);
        assert!(h.glyph("f_i").is_some_and(|g| g.unicodes.is_empty()));
        assert_eq!(h.kerning.value("v", "o"), -40.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
