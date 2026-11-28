//! Bitmap strikes inside sfnt files: EBDT/EBLC (Microsoft and OpenType)
//! and Apple's `bdat`/`bloc`, which share the layout. Written with byte-
//! aligned images and small metrics (image format 1) in index subtables of
//! format 1, one per run of consecutive glyph ids; read through skrifa.
//! Also OTB: an OpenType font with bitmaps and no outlines.

use read_fonts::types::Tag;
use read_fonts::{FontRef, TableProvider};

use crate::bitfonts::Strike;
use crate::bitmaps::Bitmap;

/// EBLC and EBDT for `strikes`, glyph ids from `gid`.
pub fn tables(strikes: &[Strike], gid: &dyn Fn(&str) -> Option<u16>) -> (Vec<u8>, Vec<u8>) {
    let mut data = vec![0, 2, 0, 0];
    let mut sizes = Vec::new();
    let mut subtables_per_size = Vec::new();
    strikes.iter().for_each(|s| {
        let mut glyphs: Vec<(u16, &Bitmap)> = s.glyphs.iter().filter_map(|(n, _, b)| Some((gid(n)?, b))).collect();
        glyphs.sort_by_key(|g| g.0);
        glyphs.dedup_by_key(|g| g.0);
        // Runs of consecutive glyph ids.
        let mut runs: Vec<Vec<(u16, &Bitmap)>> = Vec::new();
        glyphs.into_iter().for_each(|g| match runs.last_mut() {
            Some(r) if r.last().is_some_and(|l| l.0 + 1 == g.0) => r.push(g),
            _ => runs.push(vec![g]),
        });
        let subtables: Vec<(u16, u16, Vec<u8>)> = runs
            .iter()
            .map(|run| {
                let image_at = data.len() as u32;
                let mut offsets = vec![0u32];
                run.iter().for_each(|(_, b)| {
                    let (w, h) = (b.width().min(255), b.height().min(255));
                    data.extend([h as u8, w as u8, b.left.clamp(-128, 127) as i8 as u8, b.top.clamp(-128, 127) as i8 as u8, b.advance.min(255) as u8]);
                    data.extend(Strike::pack(b, 1));
                    offsets.push(data.len() as u32 - image_at);
                });
                let mut t = Vec::new();
                t.extend(1u16.to_be_bytes());
                t.extend(1u16.to_be_bytes());
                t.extend(image_at.to_be_bytes());
                offsets.iter().for_each(|o| t.extend(o.to_be_bytes()));
                (run[0].0, run[run.len() - 1].0, t)
            })
            .collect();
        let all: Vec<&Bitmap> = runs.iter().flatten().map(|g| g.1).collect();
        let width_max = all.iter().map(|b| b.advance).max().unwrap_or(0).min(255) as u8;
        let before = all.iter().map(|b| b.top).max().unwrap_or(0).clamp(-128, 127) as i8 as u8;
        let after = all.iter().map(|b| b.top - b.height() as i32).min().unwrap_or(0).clamp(-128, 127) as i8 as u8;
        let line = |asc: i32, desc: i32| -> Vec<u8> { vec![asc.clamp(-128, 127) as i8 as u8, (-desc).clamp(-128, 127) as i8 as u8, width_max, 1, 0, 0, 0, 0, before, after, 0, 0] };
        sizes.push((s.ppem, line(s.ascent, s.descent), runs.first().map_or(0, |r| r[0].0), runs.last().map_or(0, |r| r[r.len() - 1].0)));
        subtables_per_size.push(subtables);
    });
    // EBLC: header, BitmapSize records, then each size's index subtable
    // array and subtables.
    let mut loc = vec![0, 2, 0, 0];
    loc.extend((strikes.len() as u32).to_be_bytes());
    let mut arrays: Vec<u8> = Vec::new();
    let arrays_start = 8 + 48 * strikes.len();
    let records: Vec<Vec<u8>> = sizes
        .iter()
        .zip(&subtables_per_size)
        .map(|((ppem, line, first, last), subs)| {
            let array_at = arrays_start + arrays.len();
            let header_len = 8 * subs.len();
            let mut body = Vec::new();
            let mut heads = Vec::new();
            subs.iter().for_each(|(f, l, t)| {
                heads.extend(f.to_be_bytes());
                heads.extend(l.to_be_bytes());
                heads.extend(((header_len + body.len()) as u32).to_be_bytes());
                body.extend(t);
                while body.len() % 4 != 0 {
                    body.push(0);
                }
            });
            arrays.extend(&heads);
            arrays.extend(&body);
            let mut r = Vec::new();
            r.extend((array_at as u32).to_be_bytes());
            r.extend(((heads.len() + body.len()) as u32).to_be_bytes());
            r.extend((subs.len() as u32).to_be_bytes());
            r.extend(0u32.to_be_bytes());
            r.extend(line);
            r.extend(line);
            r.extend(first.to_be_bytes());
            r.extend(last.to_be_bytes());
            r.extend([*ppem as u8, *ppem as u8, 1, 1]);
            r
        })
        .collect();
    records.iter().for_each(|r| loc.extend(r));
    loc.extend(arrays);
    (loc, data)
}

/// Strikes from an sfnt's EBDT/EBLC or bdat/bloc, glyphs named by `names`.
pub fn read(font: &FontRef, names: &[String], chars: &[Option<char>]) -> Vec<Strike> {
    // skrifa reads EBDT/EBLC; Apple's tables are renamed to match.
    let renamed;
    let font = if font.table_data(Tag::new(b"EBLC")).is_none() && font.table_data(Tag::new(b"bloc")).is_some() {
        let mut b = write_fonts::FontBuilder::new();
        font.table_directory().table_records().iter().for_each(|r| {
            let tag = match &r.tag().to_be_bytes() {
                b"bloc" => Tag::new(b"EBLC"),
                b"bdat" => Tag::new(b"EBDT"),
                _ => r.tag(),
            };
            if let Some(d) = font.table_data(r.tag()) {
                b.add_raw(tag, d);
            }
        });
        renamed = b.build();
        match FontRef::new(&renamed) {
            Ok(f) => f,
            Err(_) => return Vec::new(),
        }
    } else {
        font.clone()
    };
    let strikes = skrifa::bitmap::BitmapStrikes::with_format(&font, skrifa::bitmap::BitmapFormat::Ebdt);
    let Some(strikes) = strikes else { return Vec::new() };
    let family = String::new();
    strikes
        .iter()
        .map(|st| {
            let ppem = st.ppem().round() as u16;
            let glyphs: Vec<(String, Option<char>, Bitmap)> = (0..names.len())
                .filter_map(|g| {
                    let glyph = st.get(read_fonts::types::GlyphId::new(g as u32))?;
                    let skrifa::bitmap::BitmapData::Mask(mask) = &glyph.data else { return None };
                    let pixels = mask.decode(glyph.width, glyph.height).ok()?;
                    let rows = (0..glyph.height as usize).map(|r| (0..glyph.width as usize).map(|c| pixels[r * glyph.width as usize + c] >= 128).collect()).collect();
                    Some((names[g].clone(), chars.get(g).copied().flatten(), Bitmap { left: glyph.inner_bearing_x.round() as i32, top: glyph.inner_bearing_y.round() as i32, advance: glyph.advance.unwrap_or(0.0).round() as u32, rows }))
                })
                .collect();
            let tops = glyphs.iter().map(|g| g.2.top).max().unwrap_or(ppem as i32);
            let bottoms = glyphs.iter().map(|g| g.2.top - g.2.height() as i32).min().unwrap_or(0);
            Strike { ppem, ascent: tops, descent: -bottoms, family: family.clone(), glyphs, version: String::new() }
        })
        .collect()
}

/// A compiled font with strikes added (`apple` writes bdat/bloc, as in a
/// Mac dfont); with `bitmap_only` the outlines go too (OTB).
pub fn embed(sfnt: &[u8], strikes: &[Strike], apple: bool, bitmap_only: bool) -> Result<Vec<u8>, String> {
    let src = FontRef::new(sfnt).map_err(|e| e.to_string())?;
    let compiled = crate::open_bytes(sfnt).map_err(|e| e.to_string())?;
    let (loc, data) = tables(strikes, &|n| compiled.index_of(n).map(|i| i as u16));
    let (loc_tag, data_tag) = if apple { (Tag::new(b"bloc"), Tag::new(b"bdat")) } else { (Tag::new(b"EBLC"), Tag::new(b"EBDT")) };
    let mut b = write_fonts::FontBuilder::new();
    b.add_raw(loc_tag, loc);
    b.add_raw(data_tag, data);
    let outline_tables: [&[u8; 4]; 9] = [b"glyf", b"loca", b"CFF ", b"CFF2", b"gvar", b"fpgm", b"prep", b"cvt ", b"gasp"];
    if bitmap_only {
        let mut maxp = vec![0, 0, 0x50, 0];
        maxp.extend(src.maxp().map_err(|e| e.to_string())?.num_glyphs().to_be_bytes());
        b.add_raw(Tag::new(b"maxp"), maxp);
    }
    let mut added = vec![loc_tag, data_tag];
    if bitmap_only {
        added.push(Tag::new(b"maxp"));
    }
    src.table_directory().table_records().iter().map(|r| r.tag()).filter(|t| !added.contains(t) && !(bitmap_only && outline_tables.iter().any(|o| Tag::new(o) == *t))).for_each(|t| {
        if let Some(d) = src.data_for_tag(t) {
            b.add_raw(t, d);
        }
    });
    Ok(b.build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_strikes_and_otb_round_trip() {
        let path = "/System/Library/Fonts/Supplemental/Georgia.ttf";
        let ttf = std::fs::read(path).unwrap();
        let georgia = crate::open(path).unwrap();
        let strikes = [Strike::from_font(&georgia, 12), Strike::from_font(&georgia, 16)];
        for (apple, bitmap_only) in [(false, false), (true, false), (false, true)] {
            let out = embed(&ttf, &strikes, apple, bitmap_only).unwrap();
            let f = crate::open_bytes(&out).unwrap();
            let a = f.index_of_char('a').unwrap();
            let want = strikes[1].glyph('a').unwrap();
            assert_eq!(f.strikes.get(&16).and_then(|s| s.get(&f.glyphs[a].name)), Some(want), "apple {apple}, otb {bitmap_only}");
            assert_eq!(f.strikes.len(), 2);
            if bitmap_only {
                assert!(FontRef::new(&out).unwrap().glyf().is_err());
                // Outlines are rebuilt from the largest strike's pixels.
                assert!(!f.glyphs[a].contours.is_empty());
            }
        }
    }
}
