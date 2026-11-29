//! Legacy and foreign sources: BDF bitmap fonts and Glyphs files.
//!
//! A BDF font becomes outlines built from its pixels (each run of ink in a
//! row is a rectangle, merged) plus the bitmaps themselves as a strike, the
//! way FontForge imports a BDF into an outline font. A `.glyphs` file is
//! compiled with fontc's Glyphs reader and opened as the resulting font,
//! so its outlines, metrics and kerning come in, while Glyphs-only data
//! (smart components, master structure) does not.

use std::collections::BTreeMap;
use std::path::Path;

use crate::bitmaps::Bitmap;
use crate::font::{Font, Format, Glyph, Source};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::LoadError;

fn err(msg: impl Into<String>) -> LoadError {
    LoadError::Io(std::io::Error::other(msg.into()))
}

/// Reads a BDF font at its pixel size into outlines and a strike.
pub fn load_bdf(path: &Path) -> Result<Font, LoadError> {
    // BDF properties may hold Latin-1 text.
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect());
    parse_bdf(&text.replace("\r\n", "\n"), path)
}

/// [`load_bdf`] from BDF text; the other bitmap formats are read through it.
pub fn parse_bdf(text: &str, path: &Path) -> Result<Font, LoadError> {
    if !text.starts_with("STARTFONT") {
        return Err(err("not a BDF file"));
    }
    let header = |key: &str| text.lines().find_map(|l| l.strip_prefix(key).map(|v| v.trim().to_string()));
    let ints = |s: &str| s.split_whitespace().filter_map(|t| t.parse::<i32>().ok()).collect::<Vec<_>>();
    let ppem = header("SIZE ").and_then(|s| ints(&s).first().copied()).unwrap_or(16).max(1);
    let ascent = header("FONT_ASCENT ").and_then(|s| ints(&s).first().copied()).unwrap_or(ppem * 4 / 5);
    let descent = header("FONT_DESCENT ").and_then(|s| ints(&s).first().copied()).unwrap_or(ppem / 5);
    // One pixel becomes this many font units and the em is SIZE pixels, so
    // the outline renders back to the same bitmap at that size.
    let unit = ((1000.0 / ppem as f64).round()).max(1.0);
    let upm = unit * ppem as f64;
    let family = header("FAMILY_NAME ").map(|s| s.trim_matches('"').to_string()).unwrap_or_else(|| path.file_stem().map_or("Bitmap".into(), |s| s.to_string_lossy().into_owned()));

    let mut glyphs: Vec<Glyph> = Vec::new();
    let mut strike: BTreeMap<String, Bitmap> = BTreeMap::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let Some(name) = lines[i].strip_prefix("STARTCHAR ") else {
            i += 1;
            continue;
        };
        let end = (i..lines.len()).find(|&j| lines[j] == "ENDCHAR").unwrap_or(lines.len());
        let block = &lines[i + 1..end];
        let field = |k: &str| block.iter().find_map(|l| l.strip_prefix(k)).map(ints).unwrap_or_default();
        let enc = field("ENCODING ").first().copied().unwrap_or(-1);
        let dwidth = field("DWIDTH ").first().copied().unwrap_or(0);
        let bbx = field("BBX ");
        let (w, h, xoff, yoff) = (bbx.first().copied().unwrap_or(0), bbx.get(1).copied().unwrap_or(0), bbx.get(2).copied().unwrap_or(0), bbx.get(3).copied().unwrap_or(0));
        let rows: Vec<Vec<bool>> = block
            .iter()
            .skip_while(|l| **l != "BITMAP")
            .skip(1)
            .take(h.max(0) as usize)
            .map(|hex| {
                let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|k| u8::from_str_radix(&hex[k * 2..k * 2 + 2], 16).ok()).collect();
                (0..w.max(0) as usize).map(|x| bytes.get(x / 8).is_some_and(|b| b & (0x80 >> (x % 8)) != 0)).collect()
            })
            .collect();
        let top = yoff + h;
        let mut g = Glyph {
            name: name.trim().to_string(),
            unicodes: (enc >= 0).then(|| char::from_u32(enc as u32)).flatten().into_iter().collect(),
            advance: dwidth as f64 * unit,
            ..Default::default()
        };
        // Runs of ink per row become rectangles, merged afterwards.
        rows.iter().enumerate().for_each(|(r, row)| {
            let y = (top - r as i32 - 1) as f64 * unit;
            let mut x = 0;
            while x < row.len() {
                if !row[x] {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < row.len() && row[x] {
                    x += 1;
                }
                let (x0, x1) = ((xoff + start as i32) as f64 * unit, (xoff + x as i32) as f64 * unit);
                crate::edit::add_rectangle(&mut g, (x0, y), (x1, y + unit), true);
            }
        });
        if g.contours.len() > 1 {
            let _ = crate::ops::remove_overlap(&mut g, true);
        }
        strike.insert(g.name.clone(), Bitmap { left: xoff, top, advance: dwidth.max(0) as u32, rows });
        glyphs.push(g);
        i = end + 1;
    }
    if glyphs.is_empty() {
        return Err(err("the BDF file has no characters"));
    }
    let a = ascent as f64 * unit;
    let d = -(descent as f64) * unit;
    // FONT_VERSION, quoted or a bare atom; FontForge's default otherwise.
    let font_version = text.lines().find_map(|l| l.strip_prefix("FONT_VERSION")).map(|v| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty() && !v.contains(['\r', '\n']));
    let info = Info {
        family,
        style: "Regular".into(),
        version: font_version.unwrap_or_else(|| "001.000".into()),
        weight_class: 400.0,
        units_per_em: upm,
        typo_ascender: a,
        typo_descender: d,
        hhea_ascender: a,
        hhea_descender: d,
        win_ascent: a,
        win_descent: -d,
        cap_height: a * 0.9,
        x_height: a * 0.65,
        ..Default::default()
    };
    let mut font = Font::new(info, String::new(), glyphs, path.to_path_buf(), Format::Sfd, Source::Imported, Kerning::default());
    font.strikes.insert(ppem as u16, strike);
    // A version whose number does not fit 16.16 pins the revision to 1.0.
    if crate::fontinfo::version_number(&font.info.version).is_none() {
        font.extra.lib.insert(format!("{}sfntRevision", crate::ufo::ATTR_PREFIX), plist::Value::Real(1.0));
    }
    Ok(font)
}

/// Compiles a `.glyphs` or `.glyphspackage` source with fontc and opens the
/// result, so it can be edited and saved as a UFO.
pub fn load_glyphs(path: &Path) -> Result<Font, LoadError> {
    let bytes = crate::export::compile(path).map_err(err)?;
    let mut font = crate::open_bytes(&bytes)?;
    font.path = path.to_path_buf();
    font.format = Format::Sfd;
    font.source = Source::Imported;
    Ok(font)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bdf_pixels_become_outlines_and_a_strike() {
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-bdf", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Export a strike from Georgia, then read it back as a font.
        let georgia = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let bdf = dir.join("g.bdf");
        std::fs::write(&bdf, crate::bitmaps::bdf(&georgia, 16)).unwrap();
        let font = load_bdf(&bdf).unwrap();
        let o = font.index_of_char('o').unwrap();
        // At 16 px an o's pixels can touch only at corners, which pinches
        // the merged outline into pieces; the counter is one of them.
        assert!(font.glyphs[o].contours.len() >= 2, "an o keeps its counter");
        let strike = &font.strikes[&16];
        assert_eq!(strike[&font.glyphs[o].name], crate::bitmaps::rasterize(&georgia, georgia.index_of_char('o').unwrap(), 16));
        // The outline renders back to the same pixels at the strike size.
        // Compare inked positions: the BDF box can carry empty margins.
        let ink = |b: &Bitmap| -> std::collections::BTreeSet<(i32, i32)> {
            b.rows.iter().enumerate().flat_map(|(r, row)| row.iter().enumerate().filter(|(_, on)| **on).map(move |(c, _)| (b.left + c as i32, b.top - r as i32))).collect()
        };
        let again = crate::bitmaps::rasterize(&font, o, 16);
        assert_eq!(ink(&again), ink(&strike[&font.glyphs[o].name]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn glyphs_sources_compile_and_open() {
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-glyphs", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Mini.glyphs");
        std::fs::write(
            &path,
            r#"{
.appVersion = "3260";
.formatVersion = 3;
familyName = "Mini";
fontMaster = (
{
id = m01;
metricValues = ({pos = 800;},{pos = 700;},{pos = 500;},{},{pos = -200;});
name = Regular;
}
);
glyphs = (
{
glyphname = A;
layers = (
{
layerId = m01;
shapes = (
{
closed = 1;
nodes = ((0,0,l),(300,700,l),(600,0,l));
}
);
width = 600;
}
);
unicode = 65;
}
);
metrics = ({type = ascender;},{type = "cap height";},{type = "x-height";},{type = baseline;},{type = descender;});
unitsPerEm = 1000;
versionMajor = 1;
versionMinor = 0;
}
"#,
        )
        .unwrap();
        let font = crate::open(&path).unwrap();
        assert_eq!(font.info.family, "Mini");
        let a = font.glyph("A").unwrap();
        assert_eq!((a.advance, a.unicode(), a.point_count()), (600.0, Some('A'), 3));
        let _ = std::fs::remove_dir_all(&dir);
    }
}