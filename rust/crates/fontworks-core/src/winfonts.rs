//! Windows bitmap fonts, after FontForge's winfonts.c: `.fnt` (version 2
//! written, 2 and 3 read) and `.fon` (a 16-bit NE executable holding a
//! FONTDIR and one FONT resource per strike). Codes are Windows-1252.

use std::path::Path;

use crate::bitfonts::Strike;
use crate::bitmaps::Bitmap;
use crate::LoadError;

fn err(m: impl Into<String>) -> LoadError {
    LoadError::Io(std::io::Error::other(m.into()))
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn cp1252(code: u8) -> Option<char> {
    let byte = [code];
    let (s, _, bad) = encoding_rs::WINDOWS_1252.decode(&byte);
    (!bad).then(|| s.chars().next()).flatten()
}


/// A version 2 FNT for a strike. `res` is the resolution in dpi (96 or
/// 120, picked from the size when `None`, as FontForge does).
pub fn fnt(s: &Strike, copyright: &str, weight: u16, italic: bool, res: Option<u16>) -> Vec<u8> {
    let by_code: Vec<(u8, &Bitmap)> = (0..=255u8).filter_map(|c| Some((c, s.glyph(cp1252(c)?)?))).filter(|(_, b)| b.advance > 0).collect();
    let (first, last) = (by_code.first().map_or(32, |g| g.0), by_code.last().map_or(32, |g| g.0));
    let maxy = by_code.iter().map(|(_, b)| b.top - 1).max().unwrap_or(s.ascent - 1).max(s.ascent - 1);
    let miny = by_code.iter().map(|(_, b)| b.top - b.height() as i32).min().unwrap_or(-s.descent).min(-s.descent);
    let height = (maxy - miny + 1) as usize;
    let res = res.unwrap_or(match s.ppem {
        13 | 16 | 32 => 96,
        _ => 120,
    });
    let space = (s.ppem as u32 / 4).max(1);
    let widths: Vec<u32> = by_code.iter().map(|g| g.1.advance).collect();
    let avg = s.glyph('X').map_or_else(|| if widths.is_empty() { 0 } else { (widths.iter().sum::<u32>() as f64 / widths.len() as f64).round() as u32 }, |b| b.advance);
    let max = widths.iter().copied().max().unwrap_or(0);
    let same = widths.windows(2).all(|w| w[0] == w[1]);
    let def = by_code.iter().map(|g| g.0).filter(|c| *c != b' ').next_back().unwrap_or(first);
    let n = (last - first) as usize + 1;
    let data_pos = 118 + (n + 2) * 4;
    let mut h = Vec::new();
    h.extend(0x200u16.to_le_bytes());
    h.extend(0u32.to_le_bytes());
    let mut c: Vec<u8> = copyright.bytes().take(59).collect();
    c.resize(60, 0);
    h.extend(c);
    [0, (s.ppem as f64 * 72.0 / res as f64).round() as u16, res, res, (maxy + 1) as u16, 0, 0].iter().for_each(|v| h.extend(v.to_le_bytes()));
    h.extend([italic as u8, 0, 0]);
    h.extend(weight.to_le_bytes());
    h.push(0);
    h.extend((if same { max as u16 } else { 0 }).to_le_bytes());
    h.extend((height as u16).to_le_bytes());
    h.push(if same { 0x30 } else { 0x21 });
    h.extend((avg as u16).to_le_bytes());
    h.extend((max as u16).to_le_bytes());
    h.extend([first, last, def - first, b' '.wrapping_sub(first)]);
    h.extend(((widths.iter().sum::<u32>() + space) as u16).to_le_bytes());
    h.extend(0u32.to_le_bytes());
    let face_at = h.len();
    h.extend(0u32.to_le_bytes());
    h.extend(0u32.to_le_bytes());
    h.extend((data_pos as u32).to_le_bytes());
    h.push(0);
    debug_assert_eq!(h.len(), 118);
    // Character table, then a space slot and an end marker.
    let mut data = Vec::new();
    (first..=last).for_each(|code| {
        let g = by_code.iter().find(|g| g.0 == code).map(|g| g.1);
        h.extend((g.map_or(0, |b| b.advance) as u16).to_le_bytes());
        h.extend(((data_pos + data.len()) as u16).to_le_bytes());
        if let Some(b) = g {
            // Column bands of 8 pixels across the advance, rows top down.
            (0..b.advance as i32).step_by(8).for_each(|k| {
                (miny..=maxy).rev().for_each(|j| {
                    let byte = (0..8).fold(0u8, |acc, l| {
                        let (col, row) = (k + l - b.left, b.top - 1 - j);
                        let ink = col >= 0 && row >= 0 && b.rows.get(row as usize).and_then(|r| r.get(col as usize)).copied().unwrap_or(false);
                        acc | if ink { 0x80 >> l } else { 0 }
                    });
                    data.push(byte);
                });
            });
        }
    });
    h.extend((space as u16).to_le_bytes());
    h.extend(((data_pos + data.len()) as u16).to_le_bytes());
    data.extend(vec![0u8; space.div_ceil(8) as usize * height]);
    h.extend(0u16.to_le_bytes());
    h.extend(((data_pos + data.len()) as u16).to_le_bytes());
    let mut out = h;
    out.extend(data);
    let name_at = out.len() as u32;
    out.extend(s.family.as_bytes());
    out.push(0);
    let len = out.len() as u32;
    out[2..6].copy_from_slice(&len.to_le_bytes());
    out[face_at..face_at + 4].copy_from_slice(&name_at.to_le_bytes());
    out
}

/// A strike from FNT bytes (version 2 or 3, raster only).
pub fn read_fnt(b: &[u8]) -> Option<Strike> {
    let version = le16(b, 0)?;
    if (version != 0x200 && version != 0x300) || le16(b, 66)? & 1 != 0 {
        return None;
    }
    let ascent = le16(b, 74)? as i32;
    let height = le16(b, 88)? as usize;
    let (first, last) = (*b.get(95)?, *b.get(96)?);
    let face = le32(b, 105)? as usize;
    let family = b.get(face..).map(|f| String::from_utf8_lossy(&f[..f.iter().position(|c| *c == 0).unwrap_or(f.len())]).into_owned()).unwrap_or_default();
    let table = if version == 0x200 { 118 } else { 148 };
    let entry = if version == 0x200 { 4 } else { 6 };
    // Pixel size from the point size at the font's resolution.
    let pixel_size = ((le16(b, 68)? as f64 * le16(b, 70)?.max(1) as f64 / 72.0).round() as u16).max(1);
    let glyphs = (first..=last)
        .filter_map(|code| {
            let e = table + entry * (code - first) as usize;
            let width = le16(b, e)? as usize;
            let off = if version == 0x200 { le16(b, e + 2)? as usize } else { le32(b, e + 2)? as usize };
            if width == 0 {
                return None;
            }
            let rows = (0..height).map(|r| (0..width).map(|x| b.get(off + (x / 8) * height + r).is_some_and(|byte| byte & (0x80 >> (x % 8)) != 0)).collect()).collect();
            let ch = cp1252(code)?;
            let name = crate::agl::name(ch).map_or_else(|| format!("uni{:04X}", ch as u32), str::to_string);
            Some((name, Some(ch), Bitmap { left: 0, top: ascent, advance: width as u32, rows }))
        })
        .collect();
    Some(Strike { ppem: pixel_size, ascent, descent: height as i32 - ascent, family, glyphs, version: String::new() })
}

const MZ_HDR: [u8; 128] = [
    b'M', b'Z', 0x0d, 0x01, 0x01, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0xb8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0x00, 0x00, 0x00, 0x0e,
    0x1f, 0xba, 0x0e, 0x00, 0xb4, 0x09, 0xcd, 0x21, 0xb8, 0x01, 0x4c, 0xcd, 0x21, b'T', b'h', b'i', b's', b' ', b'P', b'r', b'o', b'g', b'r', b'a', b'm', b' ', b'c', b'a', b'n', b'n', b'o', b't',
    b' ', b'b', b'e', b' ', b'r', b'u', b'n', b' ', b'i', b'n', b' ', b'D', b'O', b'S', b' ', b'm', b'o', b'd', b'e', 0x0d, 0x0a, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// A FON: the FNTs of each strike as FONT resources of an NE executable,
/// with the sections FontForge's FONFontDump writes (FONTDIR, resident
/// and non-resident names). Sections are laid out first and their offsets
/// patched in after.
pub fn fon(fnts: &[Vec<u8>]) -> Vec<u8> {
    let name = |f: &[u8]| -> String {
        let at = le32(f, 105).unwrap_or(0) as usize;
        f.get(at..).map_or_else(String::new, |s| String::from_utf8_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]).into_owned())
    };
    let put16 = |out: &mut Vec<u8>, at: usize, v: usize| out[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes());
    let pad16 = |out: &mut Vec<u8>| out.resize(out.len().div_ceil(16) * 16, 0);
    let points: Vec<u16> = fnts.iter().map(|f| le16(f, 0x44).unwrap_or(0)).collect();
    let dpi = fnts.first().map_or((96, 96), |f| (le16(f, 0x46).unwrap_or(96), le16(f, 0x48).unwrap_or(96)));
    let face = fnts.first().map(|f| name(f)).unwrap_or_default();
    let mut non_resident = format!("FONTRES 100,{},{} : {} {}", dpi.0, dpi.1, face, points.first().copied().unwrap_or(0));
    points.iter().skip(1).for_each(|p| non_resident += &format!(",{p}"));
    non_resident += if dpi.0 <= 108 { " (VGA res)" } else { " (8514 res)" };
    let ne = 128;
    let mut out = MZ_HDR.to_vec();
    out.extend([0u8; 64]);
    out[ne..ne + 2].copy_from_slice(b"NE");
    out[ne + 2] = 5;
    out[ne + 3] = 1;
    put16(&mut out, ne + 12, 0x8000 | 0x0300);
    put16(&mut out, ne + 0x30, 4);
    out[ne + 0x36] = 2;
    put16(&mut out, ne + 0x3e, 0x400);
    // Resource table: alignment shift 4, FONTDIR, the FONTs, an end mark.
    let rsrc = out.len();
    out.extend(4u16.to_le_bytes());
    out.extend(0x8007u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    let fontdir_entry = out.len();
    out.extend([0u8; 12]);
    out.extend(0x8008u16.to_le_bytes());
    out.extend((fnts.len() as u16).to_le_bytes());
    out.extend(0u32.to_le_bytes());
    let font_entries = out.len();
    out.extend(vec![0u8; 12 * fnts.len()]);
    out.extend([0u8; 8]);
    let fontdir_name = out.len() - rsrc;
    out.push(7);
    out.extend(b"FONTDIR");
    // Resident names, then the empty module and import tables.
    let restab = out.len() - ne;
    out.push(face.len() as u8);
    out.extend(face.as_bytes());
    out.extend([0u8; 3]);
    let modtab = out.len() - ne;
    out.extend([0u8; 2]);
    let nrestab = out.len();
    out.push(non_resident.len() as u8);
    out.extend(non_resident.as_bytes());
    out.extend([0u8; 3]);
    let nres_len = out.len() - nrestab;
    [(4, modtab), (32, nres_len), (34, rsrc - ne), (36, rsrc - ne), (38, restab), (40, modtab), (42, modtab)].iter().for_each(|&(at, v)| put16(&mut out, ne + at, v));
    out[ne + 44..ne + 48].copy_from_slice(&(nrestab as u32).to_le_bytes());
    pad16(&mut out);
    // FONTDIR: each font's first 0x6D header bytes, reserved, device and face.
    let fontdir = out.len();
    out.extend((fnts.len() as u16).to_le_bytes());
    fnts.iter().enumerate().for_each(|(i, f)| {
        out.extend((0x50 + i as u16).to_le_bytes());
        out.extend(&f[..0x6d.min(f.len())]);
        out.extend(0u32.to_le_bytes());
        out.push(0);
        out.extend(name(f).as_bytes());
        out.push(0);
    });
    let fontdir_len = out.len() - fontdir;
    pad16(&mut out);
    [fontdir >> 4, fontdir_len.div_ceil(16), 0x0050, fontdir_name, 0, 0].iter().enumerate().for_each(|(k, v)| put16(&mut out, fontdir_entry + 2 * k, *v));
    fnts.iter().enumerate().for_each(|(i, f)| {
        let at = out.len();
        out.extend(f);
        pad16(&mut out);
        [at >> 4, f.len().div_ceil(16), 0x1030, 0x8050 + i, 0, 0].iter().enumerate().for_each(|(k, v)| put16(&mut out, font_entries + 12 * i + 2 * k, *v));
    });
    out
}

/// The FNTs inside a FON (NE resource type 0x8008).
pub fn read_fon(b: &[u8]) -> Option<Vec<Strike>> {
    if !b.starts_with(b"MZ") {
        return None;
    }
    let ne = le32(b, 0x3c)? as usize;
    if b.get(ne..ne + 2)? != b"NE" {
        return None;
    }
    let rt = ne + le16(b, ne + 0x24)? as usize;
    let shift = le16(b, rt)? as u32;
    let mut at = rt + 2;
    let mut out = Vec::new();
    loop {
        let kind = le16(b, at)?;
        if kind == 0 {
            break;
        }
        let count = le16(b, at + 2)? as usize;
        (0..count).for_each(|i| {
            let e = at + 8 + 12 * i;
            if kind == 0x8008
                && let (Some(off), Some(len)) = (le16(b, e), le16(b, e + 2))
            {
                let (start, size) = ((off as usize) << shift, (len as usize) << shift);
                if let Some(s) = b.get(start..(start + size).min(b.len())).and_then(read_fnt) {
                    out.push(s);
                }
            }
        });
        at += 8 + 12 * count;
    }
    Some(out)
}

pub fn load(path: &Path) -> Result<crate::Font, LoadError> {
    let data = std::fs::read(path)?;
    let strikes = if data.starts_with(b"MZ") { read_fon(&data).ok_or_else(|| err("not a Windows FON"))? } else { vec![read_fnt(&data).ok_or_else(|| err("not a Windows FNT"))?] };
    crate::bitfonts::to_font(strikes, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnt_and_fon_round_trip_every_pixel() {
        let georgia = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let s16 = Strike::from_font(&georgia, 16);
        let f16 = fnt(&s16, "c", 400, false, None);
        let back = read_fnt(&f16).unwrap();
        // Ink within each advance survives (FNT clips to the advance).
        let ink = |b: &Bitmap| -> std::collections::BTreeSet<(i32, i32)> {
            b.rows.iter().enumerate().flat_map(|(r, row)| row.iter().enumerate().filter(|(_, i)| **i).map(move |(c, _)| (b.left + c as i32, b.top - r as i32))).filter(|(x, _)| *x >= 0 && *x < b.advance as i32).collect()
        };
        ['a', 'g', 'W', 'é'].iter().for_each(|c| {
            let (w, g) = (s16.glyph(*c).unwrap(), back.glyph(*c).unwrap());
            assert_eq!((w.advance, ink(w)), (g.advance, ink(g)), "{c}");
        });
        let fon_bytes = fon(&[f16, fnt(&Strike::from_font(&georgia, 24), "c", 400, false, None)]);
        let strikes = read_fon(&fon_bytes).unwrap();
        assert_eq!(strikes.len(), 2);
        assert_eq!(strikes[0].glyph('a').map(|b| b.advance), s16.glyph('a').map(|b| b.advance));
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-fon", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("G.fon"), &fon_bytes).unwrap();
        let f = crate::open(dir.join("G.fon")).unwrap();
        assert!(f.index_of_char('a').is_some() && f.strikes.len() == 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
