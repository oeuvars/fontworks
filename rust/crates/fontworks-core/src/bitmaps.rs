//! Bitmap strikes: glyphs rasterized at a pixel size, with hand edits kept
//! as overrides. Unedited bitmaps are rendered from the outline on demand;
//! edited ones live in the UFO lib under `com.fontworks.bitmaps` and export
//! as BDF.

use std::collections::BTreeMap;

use crate::font::Font;
use crate::outline::PathEl;

pub const LIB_KEY: &str = "com.fontworks.bitmaps";
pub const STRIKES: [u16; 3] = [12, 16, 24];

#[derive(Clone, Debug, PartialEq)]
pub struct Bitmap {
    /// Pixel column of the grid's left edge, relative to the origin.
    pub left: i32,
    /// Pixel row of the grid's top edge above the baseline.
    pub top: i32,
    pub advance: u32,
    /// Rows from the top; `true` is ink.
    pub rows: Vec<Vec<bool>>,
}

impl Bitmap {
    pub fn width(&self) -> usize {
        self.rows.first().map_or(0, Vec::len)
    }

    pub fn height(&self) -> usize {
        self.rows.len()
    }
}

/// Edited bitmaps by pixel size and glyph name.
pub type Strikes = BTreeMap<u16, BTreeMap<String, Bitmap>>;

/// Flattens an outline into closed polygons in font units.
fn polygons(els: &[PathEl]) -> Vec<Vec<(f32, f32)>> {
    let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut cur = (0.0, 0.0);
    const STEPS: usize = 8;
    els.iter().for_each(|el| match *el {
        PathEl::MoveTo(x, y) => {
            out.push(vec![(x, y)]);
            cur = (x, y);
        }
        PathEl::LineTo(x, y) => {
            if let Some(p) = out.last_mut() {
                p.push((x, y));
            }
            cur = (x, y);
        }
        PathEl::QuadTo(a, b, x, y) => {
            if let Some(p) = out.last_mut() {
                (1..=STEPS).for_each(|k| {
                    let t = k as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    p.push((u * u * cur.0 + 2.0 * u * t * a + t * t * x, u * u * cur.1 + 2.0 * u * t * b + t * t * y));
                });
            }
            cur = (x, y);
        }
        PathEl::CubicTo(a, b, c, d, x, y) => {
            if let Some(p) = out.last_mut() {
                (1..=STEPS).for_each(|k| {
                    let t = k as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    let f = |p0: f32, p1: f32, p2: f32, p3: f32| u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
                    p.push((f(cur.0, a, c, x), f(cur.1, b, d, y)));
                });
            }
            cur = (x, y);
        }
        PathEl::Close => {}
    });
    out
}

/// Nonzero winding number of a point against closed polygons.
fn winding(polys: &[Vec<(f32, f32)>], x: f32, y: f32) -> i32 {
    polys
        .iter()
        .map(|p| {
            (0..p.len())
                .map(|i| {
                    let (a, b) = (p[i], p[(i + 1) % p.len()]);
                    let crosses_up = a.1 <= y && b.1 > y;
                    let crosses_down = a.1 > y && b.1 <= y;
                    if !(crosses_up || crosses_down) {
                        return 0;
                    }
                    let xi = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
                    if xi > x { if crosses_up { 1 } else { -1 } } else { 0 }
                })
                .sum::<i32>()
        })
        .sum()
}

/// Renders a glyph at `ppem` pixels per em by sampling pixel centres.
pub fn rasterize(font: &Font, index: usize, ppem: u16) -> Bitmap {
    let scale = ppem as f32 / font.metrics.units_per_em;
    let advance = (font.glyphs[index].advance * scale).round().max(0.0) as u32;
    let Some((x0, y0, x1, y1)) = font.bounds(index) else {
        return Bitmap { left: 0, top: 0, advance, rows: Vec::new() };
    };
    let polys = polygons(&font.outline(index));
    let (left, right) = ((x0 * scale).floor() as i32, (x1 * scale).ceil() as i32);
    let (top, bottom) = ((y1 * scale).ceil() as i32, (y0 * scale).floor() as i32);
    let rows = (bottom..top)
        .rev()
        .map(|row| {
            (left..right)
                .map(|col| winding(&polys, (col as f32 + 0.5) / scale, (row as f32 + 0.5) / scale) != 0)
                .collect()
        })
        .collect();
    Bitmap { left, top, advance, rows }
}

/// The bitmap shown for a glyph: the edited one if any, else a fresh render.
pub fn bitmap(font: &Font, index: usize, ppem: u16) -> (Bitmap, bool) {
    match font.strikes.get(&ppem).and_then(|s| s.get(&font.glyphs[index].name)) {
        Some(b) => (b.clone(), true),
        None => (rasterize(font, index, ppem), false),
    }
}

/// Pixels that differ from the outline's render.
pub fn edited_pixels(font: &Font, index: usize, ppem: u16) -> usize {
    let Some(edited) = font.strikes.get(&ppem).and_then(|s| s.get(&font.glyphs[index].name)) else { return 0 };
    let fresh = rasterize(font, index, ppem);
    let at = |b: &Bitmap, col: i32, row: i32| {
        let (c, r) = (col - b.left, b.top - 1 - row);
        (c >= 0 && r >= 0).then(|| b.rows.get(r as usize).and_then(|line| line.get(c as usize)).copied()).flatten().unwrap_or(false)
    };
    let (l, r) = (edited.left.min(fresh.left), (edited.left + edited.width() as i32).max(fresh.left + fresh.width() as i32));
    let (t, b) = (edited.top.max(fresh.top), (edited.top - edited.height() as i32).min(fresh.top - fresh.height() as i32));
    (b..t).flat_map(|row| (l..r).map(move |col| (col, row))).filter(|&(c, r)| at(edited, c, r) != at(&fresh, c, r)).count()
}

/// Strikes as UFO lib data: ppem → glyph → {left, top, advance, rows}.
pub fn to_plist(strikes: &Strikes) -> plist::Value {
    plist::Value::Dictionary(
        strikes
            .iter()
            .map(|(ppem, glyphs)| {
                let g: plist::Dictionary = glyphs
                    .iter()
                    .map(|(name, b)| {
                        let mut d = plist::Dictionary::new();
                        d.insert("left".into(), (b.left as i64).into());
                        d.insert("top".into(), (b.top as i64).into());
                        d.insert("advance".into(), (b.advance as i64).into());
                        let rows = b.rows.iter().map(|r| plist::Value::String(r.iter().map(|on| if *on { '#' } else { '.' }).collect())).collect();
                        d.insert("rows".into(), plist::Value::Array(rows));
                        (name.clone(), plist::Value::Dictionary(d))
                    })
                    .collect();
                (ppem.to_string(), plist::Value::Dictionary(g))
            })
            .collect(),
    )
}

pub fn from_plist(v: &plist::Value) -> Strikes {
    let Some(d) = v.as_dictionary() else { return Strikes::new() };
    d.iter()
        .filter_map(|(ppem, glyphs)| {
            let glyphs = glyphs.as_dictionary()?;
            let map = glyphs
                .iter()
                .filter_map(|(name, b)| {
                    let b = b.as_dictionary()?;
                    let int = |k: &str| b.get(k).and_then(|v| v.as_signed_integer()).unwrap_or(0);
                    let rows = b.get("rows")?.as_array()?.iter().filter_map(|r| r.as_string().map(|s| s.chars().map(|c| c == '#').collect())).collect();
                    Some((name.clone(), Bitmap { left: int("left") as i32, top: int("top") as i32, advance: int("advance") as u32, rows }))
                })
                .collect();
            Some((ppem.parse().ok()?, map))
        })
        .collect()
}

/// A BDF font of every encoded glyph at `ppem`, edited bitmaps included.
pub fn bdf(font: &Font, ppem: u16) -> String {
    let encoded: Vec<usize> = (0..font.glyphs.len()).filter(|&i| font.glyphs[i].unicode().is_some()).collect();
    let scale = ppem as f32 / font.metrics.units_per_em;
    let ascent = (font.metrics.ascender * scale).round() as i32;
    let descent = (-font.metrics.descender * scale).round() as i32;
    let mut out = format!(
        "STARTFONT 2.1\nFONT -fontworks-{}-medium-r-normal--{ppem}-{}-75-75-p-0-iso10646-1\nSIZE {ppem} 75 75\nFONTBOUNDINGBOX {ppem} {} 0 {}\nSTARTPROPERTIES 2\nFONT_ASCENT {ascent}\nFONT_DESCENT {descent}\nENDPROPERTIES\nCHARS {}\n",
        font.info.family.replace(' ', ""),
        ppem as u32 * 10,
        ascent + descent,
        -descent,
        encoded.len()
    );
    encoded.iter().for_each(|&i| {
        let (b, _) = bitmap(font, i, ppem);
        let g = &font.glyphs[i];
        let (w, h) = (b.width(), b.height());
        out.push_str(&format!(
            "STARTCHAR {}\nENCODING {}\nSWIDTH {} 0\nDWIDTH {} 0\nBBX {w} {h} {} {}\nBITMAP\n",
            g.name,
            g.unicode().map_or(-1, |c| c as i64),
            (g.advance / font.metrics.units_per_em * 1000.0).round() as i32,
            b.advance,
            b.left,
            b.top - h as i32
        ));
        b.rows.iter().for_each(|row| {
            let bytes = row.len().div_ceil(8);
            let hex: String = (0..bytes)
                .map(|k| {
                    let byte = (0..8).fold(0u8, |acc, bit| acc | (u8::from(row.get(k * 8 + bit).copied().unwrap_or(false)) << (7 - bit)));
                    format!("{byte:02X}")
                })
                .collect();
            out.push_str(&hex);
            out.push('\n');
        });
        out.push_str("ENDCHAR\n");
    });
    out.push_str("ENDFONT\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_counters_and_round_trips_edits() {
        let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let o = font.index_of("o").unwrap();
        let b = rasterize(&font, o, 24);
        // The middle row of an o is ink, counter, ink.
        let mid = &b.rows[b.height() / 2];
        let runs = mid.windows(2).filter(|w| w[0] != w[1]).count();
        assert!(runs >= 3, "{mid:?}");
        assert!(mid[0] || mid[1]);
        assert!(!mid[mid.len() / 2], "counter is open");

        let strikes = Strikes::from([(24, BTreeMap::from([("o".to_string(), b.clone())]))]);
        assert_eq!(from_plist(&to_plist(&strikes)), strikes);
        let text = bdf(&font, 12);
        assert!(text.starts_with("STARTFONT 2.1") && text.contains("STARTCHAR o\nENCODING 111"));
    }
}
