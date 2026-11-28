//! Palm OS bitmap fonts, after FontForge's palmfonts.c: a PDB database
//! (type `Font`, creator `FtFg`) whose records are Mac FONT-style bitmap
//! records, single density (type 0x9000) and, given strikes at 2, 3 or 4
//! times the smallest size, a multi-density record (0x9200) as well, as
//! FontForge writes without a UI. Every glyph's image is its advance wide.

use std::path::Path;

use crate::bitfonts::Strike;
use crate::bitmaps::Bitmap;
use crate::LoadError;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// Palm OS Latin, which follows Windows-1252.
fn palm_char(code: u8) -> Option<char> {
    let byte = [code];
    let (s, _, bad) = encoding_rs::WINDOWS_1252.decode(&byte);
    (!bad).then(|| s.chars().next()).flatten()
}

/// The strike image: every glyph's advance-wide cell side by side, ink
/// clipped to the cell and to the strike's height.
fn image(s: &Strike, codes: &[(u8, &Bitmap)], scale: i32, row_words: usize, height: usize, ascent: i32) -> Vec<u16> {
    let mut img = vec![0u16; row_words * height];
    let mut x = 0i32;
    codes.iter().for_each(|(_, b)| {
        let w = b.advance as i32;
        b.rows.iter().enumerate().for_each(|(r, row)| {
            let y = ascent - b.top + r as i32;
            row.iter().enumerate().filter(|(_, ink)| **ink).for_each(|(c, _)| {
                let col = b.left + c as i32;
                if (0..w).contains(&col) && (0..height as i32).contains(&y) {
                    let px = (x + col) as usize;
                    img[y as usize * row_words + px / 16] |= 0x8000 >> (px % 16);
                }
            });
        });
        x += w;
    });
    let _ = (s, scale);
    img
}

/// A Palm font database for `strikes` (sizes in pixels).
pub fn write(name: &str, strikes: &[Strike]) -> Result<Vec<u8>, String> {
    let mut strikes: Vec<&Strike> = strikes.iter().collect();
    strikes.sort_by_key(|s| s.ppem);
    let base = *strikes.first().ok_or("no strikes")?;
    let mut densities: Vec<(i32, &Strike)> = Vec::new();
    strikes.iter().try_for_each(|s| {
        let d = (s.ppem / base.ppem.max(1)) as i32;
        if s.ppem != base.ppem * d as u16 || d > 4 {
            return Err(format!("{} px is not 1 to 4 times the smallest size, {} px", s.ppem, base.ppem));
        }
        densities.push((d, s));
        Ok(())
    })?;
    // Every density must keep the base widths times the density, as
    // FontForge's ValidMetrics demands.
    densities.iter().filter(|d| d.0 > 1).try_for_each(|(d, s)| {
        base.glyphs.iter().try_for_each(|(n, c, b)| match c.and_then(|c| s.glyph(c)) {
            Some(g) if g.advance != b.advance * *d as u32 => Err(format!("{n} is {} px wide at {} px; it must be {} ({d} times its {} px width at {} px)", g.advance, s.ppem, b.advance * *d as u32, b.advance, base.ppem)),
            _ => Ok(()),
        })
    })?;
    // Base-density glyphs decide the codes and widths.
    let codes: Vec<(u8, &Bitmap)> = (0..=255u8).filter_map(|c| Some((c, base.glyph(palm_char(c)?)?))).filter(|(c, _)| *c != 0).collect();
    let (first, last) = (codes.first().map_or(0, |c| c.0), codes.last().map_or(0, |c| c.0));
    let slots: Vec<Option<&Bitmap>> = (first..=last).map(|c| codes.iter().find(|g| g.0 == c).map(|g| g.1)).collect();
    let present: Vec<(u8, &Bitmap)> = slots.iter().zip(first..=last).filter_map(|(b, c)| Some((c, (*b)?))).collect();
    let height = base.ppem as usize;
    let notdef_w = (height as i32 / 2) + 1;
    let total: i32 = present.iter().map(|g| g.1.advance as i32).sum::<i32>() + notdef_w;
    let row_words = (total as usize).div_ceil(16);
    let mut loc = Vec::new();
    let mut x = 0u16;
    slots.iter().for_each(|b| {
        loc.push(x);
        x += b.map_or(0, |b| b.advance as u16);
    });
    loc.push(x);
    loc.push(x + notdef_w as u16);
    let ow: Vec<[u8; 2]> = slots.iter().map(|b| b.map_or([0xff, 0xff], |b| [0, b.advance.min(255) as u8])).chain([[0, notdef_w as u8]]).collect();
    let max_width = present.iter().map(|g| g.1.advance).max().unwrap_or(0) as u16;
    let header = |kind: u16, extra: usize| -> Vec<u8> {
        let mut h = Vec::new();
        [kind, first as u16, last as u16, max_width, 0, 0, max_width, height as u16].iter().for_each(|v| h.extend(v.to_be_bytes()));
        // owTLoc: words from this field to the offset/width table.
        let ow_t_loc = 5 + extra / 2 + if kind == 0x9000 { row_words * height } else { 0 } + loc.len();
        [ow_t_loc as u16, base.ascent as u16, base.descent as u16, 0, row_words as u16].iter().for_each(|v| h.extend(v.to_be_bytes()));
        h
    };
    let tables = |r: &mut Vec<u8>| {
        loc.iter().for_each(|v| r.extend(v.to_be_bytes()));
        ow.iter().for_each(|v| r.extend(v));
    };
    let mut records = Vec::new();
    let mut single = header(0x9000, 0);
    image(base, &present, 1, row_words, height, base.ascent).iter().for_each(|w| single.extend(w.to_be_bytes()));
    tables(&mut single);
    records.push(single);
    let high: Vec<&(i32, &Strike)> = densities.iter().filter(|d| d.0 > 1).collect();
    if !high.is_empty() {
        let extra = 4 + 6 * high.len();
        let mut multi = header(0x9200, extra);
        multi.extend(1u16.to_be_bytes());
        multi.extend((high.len() as u16).to_be_bytes());
        let density_at = multi.len();
        high.iter().for_each(|(d, _)| {
            multi.extend(((*d * 72) as u16).to_be_bytes());
            multi.extend(0u32.to_be_bytes());
        });
        tables(&mut multi);
        high.iter().enumerate().for_each(|(k, (d, s))| {
            let here = multi.len() as u32;
            multi[density_at + 6 * k + 2..density_at + 6 * k + 6].copy_from_slice(&here.to_be_bytes());
            let glyphs: Vec<(u8, &Bitmap)> = present.iter().filter_map(|(c, _)| Some((*c, s.glyph(palm_char(*c)?)?))).collect();
            let w = *d as usize * row_words;
            image(s, &glyphs, *d, w, height * *d as usize, s.ascent).iter().for_each(|v| multi.extend(v.to_be_bytes()));
        });
        records.push(multi);
    }
    // The PDB: header, record list, two pad bytes, records.
    let mut pdb = Vec::new();
    let mut n: Vec<u8> = name.bytes().take(31).collect();
    n.resize(32, 0);
    pdb.extend(n);
    pdb.extend([0u8; 4]);
    let now = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) + 2_082_844_800) as u32;
    [now, now, now, 0, 0, 0].iter().for_each(|v| pdb.extend(v.to_be_bytes()));
    pdb.extend(b"FontFtFg");
    pdb.extend([0u8; 8]);
    pdb.extend((records.len() as u16).to_be_bytes());
    let mut at = pdb.len() + 8 * records.len() + 2;
    records.iter().enumerate().for_each(|(i, r)| {
        pdb.extend((at as u32).to_be_bytes());
        pdb.extend([0, 0, 0, i as u8]);
        at += r.len();
    });
    pdb.extend([0, 0]);
    records.iter().for_each(|r| pdb.extend(r));
    Ok(pdb)
}

/// The strikes of a Palm font database: single-density records through
/// the FONT reader, multi-density records image by image.
pub fn read(b: &[u8], family: &str) -> Vec<Strike> {
    let Some(count) = u16_at(b, 76) else { return Vec::new() };
    let offsets: Vec<usize> = (0..count as usize).filter_map(|i| u32_at(b, 78 + 8 * i).map(|v| v as usize)).chain([b.len()]).collect();
    offsets
        .windows(2)
        .flat_map(|w| {
            let r = &b[w[0].min(b.len())..w[1].min(b.len())];
            match u16_at(r, 0) {
                Some(0x9000) => crate::mac::read_font_record(r, family, u16_at(r, 14), palm_char).into_iter().collect::<Vec<_>>(),
                Some(0x9200) => read_multi(r, family),
                _ => Vec::new(),
            }
        })
        .collect()
}

fn read_multi(r: &[u8], family: &str) -> Vec<Strike> {
    let v = |i: usize| u16_at(r, 2 * i);
    let (Some(first), Some(last), Some(height), Some(ascent), Some(row_words), Some(n)) = (v(1), v(2), v(7), v(9), v(12), v(14)) else { return Vec::new() };
    let (first, last, height, row_words) = (first as usize, last as usize, height as usize, row_words as usize);
    let entries: Vec<(usize, usize)> = (0..n as usize).filter_map(|k| Some((u16_at(r, 30 + 6 * k)? as usize, u32_at(r, 32 + 6 * k)? as usize))).collect();
    let loc_at = 30 + 6 * n as usize;
    let ow_at = loc_at + 2 * (last - first + 3);
    entries
        .iter()
        .map(|&(density, at)| {
            let d = density / 72;
            let stride = 2 * row_words * d;
            let glyphs = (first..=last)
                .filter_map(|c| {
                    let k = c - first;
                    if u16_at(r, ow_at + 2 * k)? == 0xffff {
                        return None;
                    }
                    let (x0, x1) = (u16_at(r, loc_at + 2 * k)? as usize * d, u16_at(r, loc_at + 2 * k + 2)? as usize * d);
                    let rows = (0..height * d).map(|row| (x0..x1).map(|px| r.get(at + row * stride + px / 8).is_some_and(|byte| byte & (0x80 >> (px % 8)) != 0)).collect()).collect();
                    let ch = palm_char(c as u8)?;
                    let name = crate::agl::name(ch).map_or_else(|| format!("uni{:04X}", ch as u32), str::to_string);
                    Some((name, Some(ch), Bitmap { left: 0, top: ascent as i32 * d as i32, advance: (x1 - x0) as u32, rows }))
                })
                .collect();
            Strike { ppem: (height * d) as u16, ascent: ascent as i32 * d as i32, descent: (height as i32 - ascent as i32) * d as i32, family: family.to_string(), glyphs, version: String::new() }
        })
        .collect()
}

pub fn load(path: &Path) -> Result<crate::Font, LoadError> {
    let data = std::fs::read(path)?;
    let family = data.get(..32).map(|n| String::from_utf8_lossy(&n[..n.iter().position(|c| *c == 0).unwrap_or(32)]).into_owned()).unwrap_or_default();
    let strikes: Vec<Strike> = read(&data, &family).into_iter().filter(|s| !s.glyphs.is_empty()).collect();
    crate::bitfonts::to_font(strikes, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palm_single_and_multi_density_round_trip() {
        let georgia = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let s12 = Strike::from_font(&georgia, 12);
        // A double-density strike: every pixel of the 12 px strike doubled.
        let double = |b: &Bitmap| Bitmap { left: b.left * 2, top: b.top * 2, advance: b.advance * 2, rows: b.rows.iter().flat_map(|r| { let row: Vec<bool> = r.iter().flat_map(|p| [*p, *p]).collect(); [row.clone(), row] }).collect() };
        let s24 = Strike { ppem: 24, ascent: s12.ascent * 2, descent: s12.descent * 2, family: s12.family.clone(), version: String::new(), glyphs: s12.glyphs.iter().map(|(n, c, b)| (n.clone(), *c, double(b))).collect() };
        let strikes = read(&write("Georgia", &[s12.clone(), s24.clone()]).unwrap(), "Georgia");
        assert_eq!(strikes.iter().map(|s| s.ppem).collect::<Vec<_>>(), [12, 24]);
        // Ink inside each advance, rows within the strike, survives.
        let ink = |b: &Bitmap, asc: i32, h: i32| -> std::collections::BTreeSet<(i32, i32)> {
            b.rows.iter().enumerate().flat_map(|(r, row)| row.iter().enumerate().filter(|(_, i)| **i).map(move |(c, _)| (b.left + c as i32, b.top - r as i32))).filter(|(x, y)| *x >= 0 && *x < b.advance as i32 && *y <= asc && *y > asc - h).collect()
        };
        for (want, got) in [(&s12, &strikes[0]), (&s24, &strikes[1])] {
            ['a', 'g', 'H'].iter().for_each(|c| {
                let (w, g) = (want.glyph(*c).unwrap(), got.glyph(*c).unwrap());
                assert_eq!((w.advance, ink(w, want.ascent, want.ppem as i32)), (g.advance, ink(g, want.ascent, want.ppem as i32)), "{c} at {}", want.ppem);
            });
        }
        assert!(write("G", &[s12, Strike::from_font(&georgia, 17)]).is_err());
    }
}
