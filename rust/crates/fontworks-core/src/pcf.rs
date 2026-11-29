//! X11 PCF bitmap fonts. Written as FontForge writes them (MSB byte and
//! bit order, rows padded to 4 bytes, uncompressed metrics, glyph names,
//! Unicode encodings); read in any byte order, bit order, padding, scan
//! unit and with compressed metrics.

use std::path::Path;

use crate::bitfonts::Strike;
use crate::bitmaps::Bitmap;
use crate::LoadError;

const PROPERTIES: u32 = 1;
const ACCELERATORS: u32 = 2;
const METRICS: u32 = 4;
const BITMAPS: u32 = 8;
const BDF_ENCODINGS: u32 = 32;
const SWIDTHS: u32 = 64;
const GLYPH_NAMES: u32 = 128;
const BDF_ACCELERATORS: u32 = 256;
/// MSB first bytes and bits, rows padded to 4 bytes.
const FORMAT: u32 = 0x0c | 2;

fn be32(v: i32) -> [u8; 4] {
    v.to_be_bytes()
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// Per glyph: left and right bearing, width, ascent, descent.
fn metrics(b: &Bitmap) -> [i16; 5] {
    [b.left as i16, (b.left + b.width() as i32) as i16, b.advance as i16, b.top as i16, (b.height() as i32 - b.top) as i16]
}

pub fn write(s: &Strike, font_name: &str) -> Vec<u8> {
    let glyphs: Vec<&(String, Option<char>, Bitmap)> = s.glyphs.iter().filter(|g| g.1.is_some_and(|c| (c as u32) < 0x10000)).collect();
    let m: Vec<[i16; 5]> = glyphs.iter().map(|g| metrics(&g.2)).collect();
    let bound = |f: fn(i16, i16) -> i16, k: usize| m.iter().map(|x| x[k]).reduce(f).unwrap_or(0);
    let (minb, maxb) = ([0, 1, 2, 3, 4].map(|k| bound(i16::min, k)), [0, 1, 2, 3, 4].map(|k| bound(i16::max, k)));
    let metric_bytes = |x: &[i16; 5]| x.iter().chain([&0i16]).flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();

    let mut props: Vec<(&str, Result<String, i32>)> = vec![
        ("FONT", Ok(font_name.to_string())),
        ("FAMILY_NAME", Ok(s.family.clone())),
        ("FONT_VERSION", Ok(s.version.clone())),
        ("PIXEL_SIZE", Err(s.ppem as i32)),
        ("POINT_SIZE", Err(s.ppem as i32 * 10)),
        ("RESOLUTION_X", Err(75)),
        ("RESOLUTION_Y", Err(75)),
        ("FONT_ASCENT", Err(s.ascent)),
        ("FONT_DESCENT", Err(s.descent)),
        ("CHARSET_REGISTRY", Ok("ISO10646".into())),
        ("CHARSET_ENCODING", Ok("1".into())),
    ];
    props.sort_by_key(|p| p.0);
    let mut strings: Vec<u8> = Vec::new();
    let mut prop_table = FORMAT.to_le_bytes().to_vec();
    prop_table.extend(be32(props.len() as i32));
    props.iter().for_each(|(name, value)| {
        prop_table.extend(be32(strings.len() as i32));
        strings.extend(name.as_bytes());
        strings.push(0);
        match value {
            Ok(text) => {
                prop_table.push(1);
                prop_table.extend(be32(strings.len() as i32));
                strings.extend(text.as_bytes());
                strings.push(0);
            }
            Err(n) => {
                prop_table.push(0);
                prop_table.extend(be32(*n));
            }
        }
    });
    pad4(&mut prop_table);
    prop_table.extend(be32(strings.len() as i32));
    prop_table.extend(strings);

    let accel = |format: u32| {
        let mut t = format.to_le_bytes().to_vec();
        let same_width = m.windows(2).all(|w| w[0][2] == w[1][2]);
        t.extend([0, 0, 0, same_width as u8, 0, 0, 0, 0]);
        t.extend(be32(s.ascent));
        t.extend(be32(s.descent));
        t.extend(be32((maxb[1] - minb[2]).max(0) as i32));
        t.extend(metric_bytes(&minb));
        t.extend(metric_bytes(&maxb));
        t
    };
    let mut metrics_t = FORMAT.to_le_bytes().to_vec();
    metrics_t.extend(be32(m.len() as i32));
    m.iter().for_each(|x| metrics_t.extend(metric_bytes(x)));

    let mut bitmaps_t = FORMAT.to_le_bytes().to_vec();
    bitmaps_t.extend(be32(glyphs.len() as i32));
    let data: Vec<Vec<u8>> = glyphs.iter().map(|g| Strike::pack(&g.2, 4)).collect();
    let mut at = 0;
    data.iter().for_each(|d| {
        bitmaps_t.extend(be32(at));
        at += d.len() as i32;
    });
    // Sizes for each padding; only the 4-byte one is used.
    [1, 2, 4, 8].iter().for_each(|p| bitmaps_t.extend(be32(glyphs.iter().map(|g| (g.2.width().div_ceil(8).div_ceil(*p) * p * g.2.height()) as i32).sum())));
    data.iter().for_each(|d| bitmaps_t.extend(d));

    let codes: Vec<u32> = glyphs.iter().map(|g| g.1.unwrap() as u32).collect();
    let (min1, max1) = (codes.iter().map(|c| c >> 8).min().unwrap_or(0), codes.iter().map(|c| c >> 8).max().unwrap_or(0));
    let (min2, max2) = (codes.iter().map(|c| c & 0xff).min().unwrap_or(0), codes.iter().map(|c| c & 0xff).max().unwrap_or(0));
    let mut enc_t = FORMAT.to_le_bytes().to_vec();
    [min2, max2, min1, max1, 0].iter().for_each(|v| enc_t.extend((*v as u16).to_be_bytes()));
    (min1..=max1).for_each(|b1| {
        (min2..=max2).for_each(|b2| {
            let idx = codes.iter().position(|c| *c == (b1 << 8 | b2)).map_or(0xffff, |i| i as u16);
            enc_t.extend(idx.to_be_bytes());
        })
    });
    let mut sw_t = FORMAT.to_le_bytes().to_vec();
    sw_t.extend(be32(glyphs.len() as i32));
    glyphs.iter().for_each(|g| sw_t.extend(be32((g.2.advance as f64 * 1000.0 / s.ppem.max(1) as f64).round() as i32)));
    let mut names_t = FORMAT.to_le_bytes().to_vec();
    names_t.extend(be32(glyphs.len() as i32));
    let mut name_bytes = Vec::new();
    glyphs.iter().for_each(|g| {
        names_t.extend(be32(name_bytes.len() as i32));
        name_bytes.extend(g.0.as_bytes());
        name_bytes.push(0);
    });
    names_t.extend(be32(name_bytes.len() as i32));
    names_t.extend(name_bytes);

    let tables: Vec<(u32, Vec<u8>)> = vec![(PROPERTIES, prop_table), (ACCELERATORS, accel(FORMAT)), (METRICS, metrics_t), (BITMAPS, bitmaps_t), (BDF_ENCODINGS, enc_t), (SWIDTHS, sw_t), (GLYPH_NAMES, names_t), (BDF_ACCELERATORS, accel(FORMAT))];
    let mut out = b"\x01fcp".to_vec();
    out.extend((tables.len() as u32).to_le_bytes());
    let mut offset = 8 + 16 * tables.len();
    tables.iter().for_each(|(kind, t)| {
        out.extend(kind.to_le_bytes());
        out.extend(FORMAT.to_le_bytes());
        out.extend((t.len() as u32).to_le_bytes());
        out.extend((offset as u32).to_le_bytes());
        offset += t.len().div_ceil(4) * 4;
    });
    tables.iter().for_each(|(_, t)| {
        out.extend(t);
        pad4(&mut out);
    });
    out
}

/// A reader in the table's own byte order.
struct R<'a> {
    b: &'a [u8],
    msb: bool,
}

impl R<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let s = self.b.get(at..at + 2)?;
        Some(if self.msb { u16::from_be_bytes([s[0], s[1]]) } else { u16::from_le_bytes([s[0], s[1]]) })
    }
    fn i32(&self, at: usize) -> Option<i32> {
        let s = self.b.get(at..at + 4)?;
        Some(if self.msb { i32::from_be_bytes([s[0], s[1], s[2], s[3]]) } else { i32::from_le_bytes([s[0], s[1], s[2], s[3]]) })
    }
}

pub fn read(b: &[u8]) -> Option<Strike> {
    if !b.starts_with(b"\x01fcp") {
        return None;
    }
    let n = u32::from_le_bytes(b[4..8].try_into().ok()?) as usize;
    let toc: Vec<(u32, u32, usize)> = (0..n).filter_map(|i| {
        let e = 8 + 16 * i;
        Some((u32::from_le_bytes(b.get(e..e + 4)?.try_into().ok()?), u32::from_le_bytes(b.get(e + 4..e + 8)?.try_into().ok()?), u32::from_le_bytes(b.get(e + 12..e + 16)?.try_into().ok()?) as usize))
    }).collect();
    let table = |kind: u32| toc.iter().find(|t| t.0 == kind).map(|t| (t.2, u32::from_le_bytes(b[t.2..t.2 + 4].try_into().unwrap())));
    let reader = |format: u32| R { b, msb: format & 4 != 0 };
    // Properties: names and values.
    let (mut ascent, mut descent, mut ppem, mut family, mut version) = (0, 0, 0, String::new(), String::new());
    if let Some((at, f)) = table(PROPERTIES) {
        let r = reader(f);
        let count = r.i32(at + 4)? as usize;
        let strings_at = at + 8 + (count * 9).div_ceil(4) * 4 + 4;
        let text = |off: i32| -> String { b.get(strings_at + off as usize..).map_or_else(String::new, |s| String::from_utf8_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]).into_owned()) };
        (0..count).for_each(|i| {
            let e = at + 8 + 9 * i;
            let (name, is_str, value) = (text(r.i32(e).unwrap_or(0)), b.get(e + 4).copied().unwrap_or(0), r.i32(e + 5).unwrap_or(0));
            match (name.as_str(), is_str) {
                ("FONT_ASCENT", 0) => ascent = value,
                ("FONT_DESCENT", 0) => descent = value,
                ("PIXEL_SIZE", 0) => ppem = value,
                ("FAMILY_NAME", 1) => family = text(value),
                ("FONT_VERSION", 1) => version = text(value).chars().take_while(|_| true).collect::<String>(),
                _ => {}
            }
        });
    }
    let (mat, mf) = table(METRICS)?;
    let mr = reader(mf);
    let compressed = mf & 0x100 != 0;
    let count = if compressed { mr.u16(mat + 4)? as usize } else { mr.i32(mat + 4)? as usize };
    let metric = |i: usize| -> Option<[i32; 5]> {
        if compressed {
            let e = mat + 6 + 5 * i;
            Some([0, 1, 2, 3, 4].map(|k| b[e + k] as i32 - 0x80))
        } else {
            let e = mat + 8 + 12 * i;
            Some([0, 1, 2, 3, 4].map(|k| mr.u16(e + 2 * k).unwrap_or(0) as i16 as i32))
        }
    };
    let (bat, bf) = table(BITMAPS)?;
    let br = reader(bf);
    let pad = 1usize << (bf & 3);
    let unit = 1usize << ((bf >> 4) & 3);
    let msb_bits = bf & 8 != 0;
    let glyph_count = br.i32(bat + 4)? as usize;
    let data_at = bat + 8 + 4 * glyph_count + 16;
    let names: Vec<String> = table(GLYPH_NAMES).map_or_else(Vec::new, |(at, f)| {
        let r = reader(f);
        let n = r.i32(at + 4).unwrap_or(0) as usize;
        let strings = at + 8 + 4 * n + 4;
        (0..n).map(|i| {
            let off = strings + r.i32(at + 8 + 4 * i).unwrap_or(0) as usize;
            b.get(off..).map_or_else(String::new, |s| String::from_utf8_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]).into_owned())
        }).collect()
    });
    // Character codes per glyph from the encodings.
    let mut chars: Vec<Option<char>> = vec![None; count];
    if let Some((at, f)) = table(BDF_ENCODINGS) {
        let r = reader(f);
        let (min2, max2, min1, max1) = (r.u16(at + 4)? as u32, r.u16(at + 6)? as u32, r.u16(at + 8)? as u32, r.u16(at + 10)? as u32);
        let mut k = 0;
        (min1..=max1).for_each(|b1| {
            (min2..=max2).for_each(|b2| {
                if let Some(idx) = r.u16(at + 14 + 2 * k).filter(|v| *v != 0xffff)
                    && let Some(slot) = chars.get_mut(idx as usize)
                {
                    *slot = char::from_u32(b1 << 8 | b2);
                }
                k += 1;
            })
        });
    }
    let glyphs = (0..count.min(glyph_count))
        .filter_map(|i| {
            let [lsb, rsb, width, asc, desc] = metric(i)?;
            let (w, h) = ((rsb - lsb).max(0) as usize, (asc + desc).max(0) as usize);
            let stride = w.div_ceil(8).div_ceil(pad) * pad;
            let off = data_at + br.i32(bat + 8 + 4 * i)? as usize;
            let mut raw = b.get(off..off + stride * h)?.to_vec();
            // Bytes within a scan unit come in the file's byte order.
            if unit > 1 && !br.msb {
                raw.chunks_mut(unit).for_each(|c| c.reverse());
            }
            if !msb_bits {
                raw.iter_mut().for_each(|v| *v = v.reverse_bits());
            }
            let rows = Strike::unpack(&raw, w, h, stride);
            let ch = chars[i];
            let name = names.get(i).cloned().filter(|n| !n.is_empty()).unwrap_or_else(|| ch.map_or(format!("glyph{i}"), |c| crate::agl::name(c).map_or_else(|| format!("uni{:04X}", c as u32), str::to_string)));
            Some((name, ch, Bitmap { left: lsb, top: asc, advance: width.max(0) as u32, rows }))
        })
        .collect();
    // A version spanning lines is not one FontForge keeps.
    if version.contains(['\r', '\n']) {
        version.clear();
    }
    Some(Strike { ppem: if ppem > 0 { ppem as u16 } else { (ascent + descent).max(1) as u16 }, ascent, descent, family, glyphs, version })
}

pub fn load(path: &Path) -> Result<crate::Font, LoadError> {
    let data = std::fs::read(path)?;
    // .pcf.gz is common on X11 systems.
    let data = if data.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&data[..]), &mut out)?;
        out
    } else {
        data
    };
    let s = read(&data).ok_or_else(|| LoadError::Io(std::io::Error::other("not a PCF font")))?;
    crate::bitfonts::to_font(vec![s], path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcf_round_trips_every_pixel_and_name() {
        let georgia = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let s = Strike::from_font(&georgia, 16);
        let back = read(&write(&s, "-fontworks-Georgia-medium-r-normal--16-160-75-75-p-0-iso10646-1")).unwrap();
        assert_eq!((back.ppem, back.ascent, back.descent, back.family.as_str()), (16, s.ascent, s.descent, "Georgia"));
        let bmp: Vec<_> = s.glyphs.iter().filter(|g| g.1.is_some_and(|c| (c as u32) < 0x10000)).collect();
        assert_eq!(back.glyphs.len(), bmp.len());
        bmp.iter().zip(&back.glyphs).for_each(|(a, b)| assert_eq!(*a, b));
    }
}
