//! sfnt containers FontForge reads and writes beside plain TrueType and
//! OpenType: WOFF 1 (zlib per table), WOFF 2 (read; with the glyf, loca and
//! hmtx transforms undone), TrueType collections, and the symbol-encoded
//! cmap of FontForge's "TrueType (Symbol)" output.

use std::io::{Read, Write};

use read_fonts::types::Tag;
use read_fonts::FontRef;

fn be16(b: &[u8], at: usize) -> Result<u16, String> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]])).ok_or_else(|| "truncated font".to_string())
}

fn be32(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| "truncated font".to_string())
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, c| {
        let mut w = [0u8; 4];
        w[..c.len()].copy_from_slice(c);
        sum.wrapping_add(u32::from_be_bytes(w))
    })
}

/// An sfnt from tables, in tag order, with `head`'s checksum adjustment set.
fn assemble(flavor: u32, mut tables: Vec<(Tag, Vec<u8>)>) -> Vec<u8> {
    tables.sort_by_key(|t| t.0);
    let n = tables.len() as u16;
    let entry = (1..=16u16).rev().find(|e| 1u32 << e <= n as u32).map_or(0, |e| e);
    let range = 16u16 << entry;
    let mut out = Vec::new();
    out.extend(flavor.to_be_bytes());
    out.extend([n.to_be_bytes(), range.to_be_bytes(), entry.to_be_bytes(), (n * 16 - range).to_be_bytes()].concat());
    let mut offset = 12 + 16 * tables.len();
    let mut head_at = None;
    tables.iter_mut().for_each(|(tag, data)| {
        if *tag == Tag::new(b"head") && data.len() >= 12 {
            data[8..12].copy_from_slice(&[0; 4]);
        }
    });
    tables.iter().for_each(|(tag, data)| {
        out.extend(tag.to_be_bytes());
        out.extend(checksum(data).to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        if *tag == Tag::new(b"head") {
            head_at = Some(offset);
        }
        offset += data.len().div_ceil(4) * 4;
    });
    tables.iter().for_each(|(_, data)| {
        out.extend(data);
        pad4(&mut out);
    });
    if let Some(h) = head_at {
        let adj = 0xB1B0AFBAu32.wrapping_sub(checksum(&out));
        out[h + 8..h + 12].copy_from_slice(&adj.to_be_bytes());
    }
    out
}

/// The tables of a font, in directory order.
fn tables_of(font: &FontRef) -> Vec<(Tag, Vec<u8>)> {
    font.table_directory().table_records().iter().filter_map(|r| Some((r.tag(), font.table_data(r.tag())?.as_bytes().to_vec()))).collect()
}

/// WOFF 1: each table zlib-compressed when that makes it smaller.
pub fn woff(sfnt: &[u8]) -> Result<Vec<u8>, String> {
    // The checksum adjustment must be the one of the sfnt WOFF readers
    // rebuild: tables sorted by tag, each padded, right after the directory.
    let canonical = assemble(be32(sfnt, 0)?, tables_of(&FontRef::new(sfnt).map_err(|e| e.to_string())?));
    let sfnt = &canonical[..];
    let font = FontRef::new(sfnt).map_err(|e| e.to_string())?;
    let mut tables = tables_of(&font);
    tables.sort_by_key(|t| t.0);
    let flavor = be32(sfnt, 0)?;
    let total_sfnt: usize = 12 + 16 * tables.len() + tables.iter().map(|t| t.1.len().div_ceil(4) * 4).sum::<usize>();
    let mut dir = Vec::new();
    let mut data = Vec::new();
    let start = 44 + 20 * tables.len();
    tables.iter().try_for_each(|(tag, raw)| {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(raw).map_err(|e| e.to_string())?;
        let packed = z.finish().map_err(|e| e.to_string())?;
        let stored = if packed.len() < raw.len() { packed } else { raw.clone() };
        dir.extend(tag.to_be_bytes());
        dir.extend(((start + data.len()) as u32).to_be_bytes());
        dir.extend((stored.len() as u32).to_be_bytes());
        dir.extend((raw.len() as u32).to_be_bytes());
        // head's checksum is taken with checkSumAdjustment zeroed.
        let sum = if *tag == Tag::new(b"head") && raw.len() >= 12 {
            let mut h = raw.clone();
            h[8..12].copy_from_slice(&[0; 4]);
            checksum(&h)
        } else {
            checksum(raw)
        };
        dir.extend(sum.to_be_bytes());
        data.extend(stored);
        pad4(&mut data);
        Ok::<_, String>(())
    })?;
    let mut out = Vec::new();
    out.extend(b"wOFF");
    out.extend(flavor.to_be_bytes());
    out.extend(((start + data.len()) as u32).to_be_bytes());
    out.extend((tables.len() as u16).to_be_bytes());
    out.extend([0, 0]);
    out.extend((total_sfnt as u32).to_be_bytes());
    out.extend([0, 1, 0, 0]);
    out.extend([0u8; 20]);
    out.extend(dir);
    out.extend(data);
    Ok(out)
}

/// WOFF 1 back to an sfnt.
pub fn unwoff(w: &[u8]) -> Result<Vec<u8>, String> {
    let flavor = be32(w, 4)?;
    let n = be16(w, 12)? as usize;
    let tables = (0..n)
        .map(|i| {
            let e = 44 + 20 * i;
            let (tag, off, comp, orig) = (be32(w, e)?, be32(w, e + 4)? as usize, be32(w, e + 8)? as usize, be32(w, e + 12)? as usize);
            let raw = w.get(off..off + comp).ok_or("truncated WOFF table")?;
            let data = if comp < orig {
                let mut out = Vec::with_capacity(orig);
                flate2::read::ZlibDecoder::new(raw).read_to_end(&mut out).map_err(|e| e.to_string())?;
                out
            } else {
                raw.to_vec()
            };
            Ok((Tag::new(&tag.to_be_bytes()), data))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(assemble(flavor, tables))
}

const WOFF2_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf", b"loca", b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH",
    b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC", b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc",
    b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar", b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat", b"Gloc", b"Feat", b"Sill",
];

/// A reader over one WOFF 2 stream.
struct Stream<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Stream<'a> {
    fn u8(&mut self) -> Result<u8, String> {
        let v = *self.b.get(self.at).ok_or("truncated WOFF 2 stream")?;
        self.at += 1;
        Ok(v)
    }
    fn u16(&mut self) -> Result<u16, String> {
        let v = be16(self.b, self.at)?;
        self.at += 2;
        Ok(v)
    }
    fn u32(&mut self) -> Result<u32, String> {
        let v = be32(self.b, self.at)?;
        self.at += 4;
        Ok(v)
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        let v = self.b.get(self.at..self.at + n).ok_or("truncated WOFF 2 stream")?;
        self.at += n;
        Ok(v)
    }
    fn base128(&mut self) -> Result<u32, String> {
        let mut v: u32 = 0;
        for _ in 0..5 {
            let b = self.u8()?;
            v = v.checked_mul(128).ok_or("bad UIntBase128")? | (b & 0x7f) as u32;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("bad UIntBase128".into())
    }
    fn u255(&mut self) -> Result<u16, String> {
        Ok(match self.u8()? {
            253 => self.u16()?,
            255 => self.u8()? as u16 + 253,
            254 => self.u8()? as u16 + 506,
            c => c as u16,
        })
    }
}

/// The transformed `glyf` back to `glyf` and `loca` (WOFF 2 spec 5.1),
/// plus each glyph's xMin for the hmtx transform.
fn untransform_glyf(t: &[u8]) -> Result<(Vec<u8>, Vec<u8>, Vec<i16>), String> {
    let mut h = Stream { b: t, at: 0 };
    let _reserved = h.u16()?;
    let options = h.u16()?;
    let num_glyphs = h.u16()? as usize;
    let index_format = h.u16()?;
    let sizes: Vec<usize> = (0..7).map(|_| h.u32().map(|v| v as usize)).collect::<Result<_, _>>()?;
    let mut at = h.at;
    let mut take = |n: usize| -> Result<&[u8], String> {
        let s = t.get(at..at + n).ok_or("truncated glyf transform")?;
        at += n;
        Ok(s)
    };
    let streams: Vec<&[u8]> = sizes.iter().map(|&n| take(n)).collect::<Result<_, _>>()?;
    let overlap = if options & 1 == 1 { Some(take(num_glyphs.div_ceil(8))?) } else { None };
    let (mut n_contour, mut n_points, mut flag_s, mut glyph_s, mut comp_s, mut bbox_s, mut instr_s) =
        (Stream { b: streams[0], at: 0 }, Stream { b: streams[1], at: 0 }, Stream { b: streams[2], at: 0 }, Stream { b: streams[3], at: 0 }, Stream { b: streams[4], at: 0 }, Stream { b: streams[5], at: 0 }, Stream { b: streams[6], at: 0 });
    let bitmap = bbox_s.bytes(num_glyphs.div_ceil(32) * 4)?.to_vec();
    let has_bbox = |i: usize| bitmap[i >> 3] & (0x80 >> (i & 7)) != 0;
    let mut glyf = Vec::new();
    let mut loca = Vec::with_capacity(num_glyphs + 1);
    let mut x_mins = Vec::with_capacity(num_glyphs);
    for i in 0..num_glyphs {
        loca.push(glyf.len() as u32);
        let contours = n_contour.u16()? as i16;
        if contours == 0 {
            x_mins.push(0);
            continue;
        }
        if contours < 0 {
            // Composite: component records are copied as they are.
            let start = comp_s.at;
            let mut instructions = false;
            loop {
                let flags = comp_s.u16()?;
                comp_s.at += 2 + if flags & 1 != 0 { 4 } else { 2 } + if flags & 8 != 0 { 2 } else if flags & 0x40 != 0 { 4 } else if flags & 0x80 != 0 { 8 } else { 0 };
                instructions |= flags & 0x100 != 0;
                if flags & 0x20 == 0 {
                    break;
                }
            }
            let records = comp_s.b.get(start..comp_s.at).ok_or("truncated composite")?.to_vec();
            let bbox = bbox_s.bytes(8)?.to_vec();
            x_mins.push(i16::from_be_bytes([bbox[0], bbox[1]]));
            glyf.extend((-1i16).to_be_bytes());
            glyf.extend(&bbox);
            glyf.extend(records);
            if instructions {
                let n = glyph_s.u255()? as usize;
                glyf.extend((n as u16).to_be_bytes());
                glyf.extend(instr_s.bytes(n)?);
            }
            pad4(&mut glyf);
            continue;
        }
        let ends: Vec<u16> = (0..contours)
            .scan(0u32, |total, _| Some(n_points.u255().map(|n| {
                *total += n as u32;
                (*total - 1) as u16
            })))
            .collect::<Result<_, _>>()?;
        let count = ends.last().map_or(0, |e| *e as usize + 1);
        let (mut x, mut y) = (0i32, 0i32);
        let mut points = Vec::with_capacity(count);
        for _ in 0..count {
            let flag = flag_s.u8()?;
            let on = flag & 0x80 == 0;
            let f = (flag & 0x7f) as i32;
            let sign = |bit: i32, v: i32| if bit & 1 != 0 { v } else { -v };
            let (dx, dy) = if f < 10 {
                (0, sign(f, ((f & 14) << 7) + glyph_s.u8()? as i32))
            } else if f < 20 {
                (sign(f, (((f - 10) & 14) << 7) + glyph_s.u8()? as i32), 0)
            } else if f < 84 {
                let (b0, b1) = (f - 20, glyph_s.u8()? as i32);
                (sign(f, 1 + (b0 & 0x30) + (b1 >> 4)), sign(f >> 1, 1 + ((b0 & 0x0c) << 2) + (b1 & 0x0f)))
            } else if f < 120 {
                let b0 = f - 84;
                let (a, b) = (glyph_s.u8()? as i32, glyph_s.u8()? as i32);
                (sign(f, 1 + ((b0 / 12) << 8) + a), sign(f >> 1, 1 + (((b0 % 12) >> 2) << 8) + b))
            } else if f < 124 {
                let (a, b, c) = (glyph_s.u8()? as i32, glyph_s.u8()? as i32, glyph_s.u8()? as i32);
                (sign(f, (a << 4) + (b >> 4)), sign(f >> 1, ((b & 0x0f) << 8) + c))
            } else {
                let (a, b) = (glyph_s.u16()? as i32, glyph_s.u16()? as i32);
                (sign(f, a), sign(f >> 1, b))
            };
            x += dx;
            y += dy;
            points.push((x, y, on));
        }
        let n_instr = glyph_s.u255()? as usize;
        let instructions = instr_s.bytes(n_instr)?;
        let bbox = if has_bbox(i) {
            let b = bbox_s.bytes(8)?;
            [0, 2, 4, 6].map(|k| i16::from_be_bytes([b[k], b[k + 1]]))
        } else {
            let (xs, ys) = (points.iter().map(|p| p.0), points.iter().map(|p| p.1));
            [xs.clone().min().unwrap_or(0) as i16, ys.clone().min().unwrap_or(0) as i16, xs.max().unwrap_or(0) as i16, ys.max().unwrap_or(0) as i16]
        };
        x_mins.push(bbox[0]);
        glyf.extend(contours.to_be_bytes());
        bbox.iter().for_each(|v| glyf.extend(v.to_be_bytes()));
        ends.iter().for_each(|e| glyf.extend(e.to_be_bytes()));
        glyf.extend((n_instr as u16).to_be_bytes());
        glyf.extend(instructions);
        let overlapping = overlap.is_some_and(|o| o[i >> 3] & (0x80 >> (i & 7)) != 0);
        // Plain encoding: every coordinate as a signed 16-bit delta.
        points.iter().enumerate().for_each(|(k, p)| glyf.push(p.2 as u8 | if k == 0 && overlapping { 0x40 } else { 0 }));
        let mut last = (0, 0);
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        points.iter().for_each(|p| {
            xs.extend(((p.0 - last.0) as i16).to_be_bytes());
            ys.extend(((p.1 - last.1) as i16).to_be_bytes());
            last = (p.0, p.1);
        });
        glyf.extend(xs);
        glyf.extend(ys);
        pad4(&mut glyf);
    }
    loca.push(glyf.len() as u32);
    let loca = if index_format == 0 { loca.iter().flat_map(|o| ((o / 2) as u16).to_be_bytes()).collect() } else { loca.iter().flat_map(|o| o.to_be_bytes()).collect() };
    Ok((glyf, loca, x_mins))
}

/// WOFF 2 back to an sfnt. Collections are not supported.
pub fn unwoff2(w: &[u8]) -> Result<Vec<u8>, String> {
    let mut s = Stream { b: w, at: 4 };
    let flavor = s.u32()?;
    if flavor == u32::from_be_bytes(*b"ttcf") {
        return Err("WOFF 2 collections are not supported".into());
    }
    let _length = s.u32()?;
    let n = s.u16()? as usize;
    s.at = 48;
    let entries = (0..n)
        .map(|_| {
            let flags = s.u8()?;
            let tag = if flags & 0x3f == 0x3f { *s.bytes(4)?.first_chunk::<4>().ok_or("bad tag")? } else { *WOFF2_TAGS[(flags & 0x3f) as usize] };
            let version = flags >> 6;
            let orig = s.base128()? as usize;
            let transformed = if &tag == b"glyf" || &tag == b"loca" { version == 0 } else { version != 0 };
            let len = if transformed { s.base128()? as usize } else { orig };
            Ok((tag, transformed, len))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let total = be32(w, 20)? as usize;
    let packed = w.get(s.at..s.at + total).ok_or("truncated WOFF 2 data")?;
    let mut data = Vec::new();
    brotli_decompressor::Decompressor::new(packed, 4096).read_to_end(&mut data).map_err(|e| e.to_string())?;
    let mut at = 0;
    let mut raw: Vec<([u8; 4], bool, Vec<u8>)> = entries
        .iter()
        .map(|&(tag, transformed, len)| {
            let d = data.get(at..at + len).ok_or("truncated WOFF 2 table")?.to_vec();
            at += len;
            Ok((tag, transformed, d))
        })
        .collect::<Result<_, String>>()?;
    let mut tables: Vec<(Tag, Vec<u8>)> = Vec::new();
    let mut x_mins = Vec::new();
    if let Some(g) = raw.iter().position(|t| &t.0 == b"glyf" && t.1) {
        let (glyf, loca, mins) = untransform_glyf(&raw[g].2)?;
        tables.push((Tag::new(b"glyf"), glyf));
        tables.push((Tag::new(b"loca"), loca));
        x_mins = mins;
        raw.retain(|t| &t.0 != b"glyf" && &t.0 != b"loca");
    }
    let hhea = raw.iter().find(|t| &t.0 == b"hhea").map(|t| t.2.clone());
    let maxp = raw.iter().find(|t| &t.0 == b"maxp").map(|t| t.2.clone());
    raw.into_iter().try_for_each(|(tag, transformed, d)| {
        let d = if &tag == b"hmtx" && transformed {
            let n_glyphs = maxp.as_ref().map_or(Ok(0), |m| be16(m, 4))? as usize;
            let n_metrics = hhea.as_ref().map_or(Ok(0), |h| be16(h, 34))? as usize;
            let mut h = Stream { b: &d, at: 0 };
            let flags = h.u8()?;
            let advances: Vec<u16> = (0..n_metrics).map(|_| h.u16()).collect::<Result<_, _>>()?;
            let lsb = |h: &mut Stream, n: usize, absent: bool, from: usize| -> Result<Vec<i16>, String> { (0..n).map(|k| if absent { Ok(x_mins.get(from + k).copied().unwrap_or(0)) } else { h.u16().map(|v| v as i16) }).collect() };
            let prop = lsb(&mut h, n_metrics, flags & 1 != 0, 0)?;
            let mono = lsb(&mut h, n_glyphs.saturating_sub(n_metrics), flags & 2 != 0, n_metrics)?;
            advances.iter().zip(&prop).flat_map(|(a, l)| [a.to_be_bytes(), l.to_be_bytes()].concat()).chain(mono.iter().flat_map(|l| l.to_be_bytes())).collect()
        } else {
            d
        };
        tables.push((Tag::new(&tag), d));
        Ok::<_, String>(())
    })?;
    Ok(assemble(flavor, tables))
}

/// A TrueType or OpenType collection of whole fonts (no shared tables).
pub fn collection(fonts: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let header = 12 + 4 * fonts.len();
    let mut out = Vec::new();
    out.extend(b"ttcf");
    out.extend([0, 1, 0, 0]);
    out.extend((fonts.len() as u32).to_be_bytes());
    // Each font's directory, then all its tables, with offsets from the
    // start of the collection.
    let mut body: Vec<u8> = Vec::new();
    let mut offsets = Vec::new();
    fonts.iter().try_for_each(|f| {
        let font = FontRef::new(f).map_err(|e| e.to_string())?;
        let tables = tables_of(&font);
        let dir_at = header + body.len();
        offsets.push(dir_at as u32);
        let sfnt = assemble(be32(f, 0)?, tables);
        // Re-point the table offsets of this sfnt into the collection.
        let n = be16(&sfnt, 4)? as usize;
        let mut chunk = sfnt.clone();
        (0..n).try_for_each(|i| {
            let e = 12 + 16 * i;
            let o = be32(&sfnt, e + 8)? as usize + dir_at;
            chunk[e + 8..e + 12].copy_from_slice(&(o as u32).to_be_bytes());
            Ok::<_, String>(())
        })?;
        body.extend(chunk);
        pad4(&mut body);
        Ok::<_, String>(())
    })?;
    offsets.iter().for_each(|o| out.extend(o.to_be_bytes()));
    out.extend(body);
    Ok(out)
}

/// FontForge's "TrueType (Symbol)": the cmap maps glyphs at U+F000 plus
/// their single-byte code (their Unicode value below 256, else their
/// place in glyph order) in a (3,0) Symbol subtable, plus (1,0).
pub fn symbol(sfnt: &[u8], font: &crate::Font) -> Result<Vec<u8>, String> {
    let src = FontRef::new(sfnt).map_err(|e| e.to_string())?;
    let compiled = crate::open_bytes(sfnt).map_err(|e| e.to_string())?;
    let mut codes: Vec<(u16, u16)> = compiled
        .glyphs
        .iter()
        .enumerate()
        .filter_map(|(gid, g)| {
            let code = font.glyph(&g.name).and_then(|s| s.unicode()).map(|c| c as u32).filter(|c| *c < 256)?;
            Some((code as u16, gid as u16))
        })
        .collect();
    codes.sort();
    codes.dedup_by_key(|c| c.0);
    // Format 4 with one segment per code, plus the final 0xFFFF segment.
    let format4 = |base: u16| -> Vec<u8> {
        let segs: Vec<(u16, u16)> = codes.iter().map(|&(c, g)| (base + c, g)).chain([(0xFFFF, 0)]).collect();
        let n = segs.len() as u16;
        let entry = (0..16u16).rev().find(|e| (1u32 << e) <= n as u32).unwrap_or(0);
        let range = 2u16 << entry;
        let mut t = Vec::new();
        t.extend(4u16.to_be_bytes());
        t.extend((16 + 8 * n).to_be_bytes());
        t.extend(0u16.to_be_bytes());
        [n * 2, range, entry, n * 2 - range].iter().for_each(|v| t.extend(v.to_be_bytes()));
        segs.iter().for_each(|s| t.extend(s.0.to_be_bytes()));
        t.extend(0u16.to_be_bytes());
        segs.iter().for_each(|s| t.extend(s.0.to_be_bytes()));
        segs.iter().for_each(|s| t.extend(if s.0 == 0xFFFF { 1u16 } else { s.1.wrapping_sub(s.0) }.to_be_bytes()));
        segs.iter().for_each(|_| t.extend(0u16.to_be_bytes()));
        t
    };
    // (1,0): a byte table of the same codes.
    let mut mac = vec![0u8, 0, 1, 6, 0, 0];
    let mut bytes = [0u8; 256];
    codes.iter().for_each(|&(c, g)| bytes[c as usize] = g.min(255) as u8);
    mac.extend(bytes);
    let (sym, mac_len) = (format4(0xF000), mac.len());
    let mut cmap = Vec::new();
    cmap.extend([0, 0, 0, 2]);
    cmap.extend([0, 1, 0, 0]);
    cmap.extend(20u32.to_be_bytes());
    cmap.extend([0, 3, 0, 0]);
    cmap.extend(((20 + mac_len) as u32).to_be_bytes());
    cmap.extend(mac);
    cmap.extend(sym);
    // OS/2: the symbol code page bit and the first and last char indices.
    let mut tables = tables_of(&src);
    tables.iter_mut().for_each(|(tag, d)| {
        if *tag == Tag::new(b"cmap") {
            *d = cmap.clone();
        } else if *tag == Tag::new(b"OS/2") && d.len() >= 86 {
            d[78..82].copy_from_slice(&0x8000_0000u32.to_be_bytes());
            d[82..86].copy_from_slice(&0u32.to_be_bytes());
            if let (Some(first), Some(last)) = (codes.first(), codes.last()) {
                d[64..66].copy_from_slice(&(0xF000 + first.0).to_be_bytes());
                d[66..68].copy_from_slice(&(0xF000 + last.0).to_be_bytes());
            }
        }
    });
    Ok(assemble(be32(sfnt, 0)?, tables))
}

/// Unwraps WOFF and WOFF 2 files; anything else is returned as it is.
pub fn unwrap(data: Vec<u8>) -> Result<Vec<u8>, String> {
    if data.starts_with(b"wOFF") {
        unwoff(&data)
    } else if data.starts_with(b"wOF2") {
        unwoff2(&data)
    } else {
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use read_fonts::TableProvider;

    #[test]
    fn woff_woff2_collections_and_symbol_round_trip() {
        let path = "/System/Library/Fonts/Supplemental/Georgia.ttf";
        let ttf = std::fs::read(path).unwrap();
        let georgia = crate::open(path).unwrap();
        let same = |bytes: &[u8]| {
            let f = crate::open_bytes(bytes).unwrap();
            assert_eq!(f.glyphs.len(), georgia.glyphs.len());
            ["a", "g", "Aacute"].iter().for_each(|n| {
                let (a, b) = (georgia.glyph(n).unwrap(), f.glyph(n).unwrap());
                assert_eq!((&a.contours, &a.components, a.advance), (&b.contours, &b.components, b.advance), "{n}");
            });
        };
        let w = woff(&ttf).unwrap();
        assert!(w.starts_with(b"wOFF") && w.len() < ttf.len());
        same(&unwoff(&w).unwrap());
        // WOFF 2 with transformed glyf, loca and hmtx.
        let w2 = ttf2woff2::encode(&ttf, ttf2woff2::BrotliQuality::default()).unwrap();
        same(&unwoff2(&w2).unwrap());
        // A collection of two fonts opens each face.
        let times = std::fs::read("/System/Library/Fonts/Supplemental/Times New Roman.ttf").unwrap();
        let ttc = collection(&[ttf.clone(), times]).unwrap();
        let second = read_fonts::FontRef::from_index(&ttc, 1).unwrap();
        assert_eq!(second.maxp().unwrap().num_glyphs(), crate::open("/System/Library/Fonts/Supplemental/Times New Roman.ttf").unwrap().glyphs.len() as u16);
        same(&write_fonts::FontBuilder::new().copy_missing_tables(read_fonts::FontRef::from_index(&ttc, 0).unwrap()).build());
        // Symbol: A sits at U+F041.
        let sym = symbol(&ttf, &georgia).unwrap();
        let f = read_fonts::FontRef::new(&sym).unwrap();
        let cmap = f.cmap().unwrap();
        let a = georgia.index_of("A").unwrap() as u32;
        assert_eq!(cmap.map_codepoint(0xF041u32).map(|g| g.to_u32()), Some(a));
        assert!(cmap.encoding_records().iter().any(|r| r.platform_id() == read_fonts::tables::cmap::PlatformId::Windows && r.encoding_id() == 0));
    }
}

/// The sfnt with `extra` tables added, replacing any of the same tag (a
/// tag shorter than four letters is padded with spaces).
pub fn with_tables(sfnt: &[u8], extra: &std::collections::BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, String> {
    let src = FontRef::new(sfnt).map_err(|e| e.to_string())?;
    let tag = |t: &str| {
        let mut b = [b' '; 4];
        t.bytes().take(4).enumerate().for_each(|(i, c)| b[i] = c);
        Tag::new(&b)
    };
    let mut tables = tables_of(&src);
    extra.iter().for_each(|(t, data)| {
        let t = tag(t);
        tables.retain(|(x, _)| *x != t);
        tables.push((t, data.clone()));
    });
    tables.sort_by_key(|(t, _)| *t);
    Ok(assemble(be32(sfnt, 0)?, tables))
}

/// The sfnt with head.fontRevision set to `fixed` (16.16).
pub fn with_revision(sfnt: &[u8], fixed: u32) -> Result<Vec<u8>, String> {
    let src = FontRef::new(sfnt).map_err(|e| e.to_string())?;
    let mut tables = tables_of(&src);
    tables.iter_mut().filter(|(t, d)| *t == Tag::new(b"head") && d.len() >= 8).for_each(|(_, d)| d[4..8].copy_from_slice(&fixed.to_be_bytes()));
    Ok(assemble(be32(sfnt, 0)?, tables))
}

/// Extracts a zip archive's files into `dir`; returns the first font file
/// (by FontForge's open extensions), else the first file.
pub fn unzip(zip: &[u8], dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let le16 = |b: &[u8], at: usize| b.get(at..at + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]]) as usize);
    let le32 = |b: &[u8], at: usize| b.get(at..at + 4).map_or(0, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]) as usize);
    // Entries from the central directory, which has the sizes.
    let eocd = (0..zip.len().saturating_sub(21)).rev().find(|&i| zip[i..].starts_with(b"PK\x05\x06")).ok_or("not a zip archive")?;
    let (count, mut at) = (le16(zip, eocd + 10), le32(zip, eocd + 16));
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for _ in 0..count {
        if !zip.get(at..).is_some_and(|b| b.starts_with(b"PK\x01\x02")) {
            break;
        }
        let (method, csize, nlen, xlen, clen, local) = (le16(zip, at + 10), le32(zip, at + 20), le16(zip, at + 28), le16(zip, at + 30), le16(zip, at + 32), le32(zip, at + 42));
        let name = String::from_utf8_lossy(&zip[at + 46..at + 46 + nlen]).into_owned();
        at += 46 + nlen + xlen + clen;
        if name.ends_with('/') || name.contains("..") {
            continue;
        }
        let start = local + 30 + le16(zip, local + 26) + le16(zip, local + 28);
        let raw = zip.get(start..start + csize).ok_or("truncated zip entry")?;
        let data = match method {
            0 => raw.to_vec(),
            8 => {
                let mut out = Vec::new();
                flate2::read::DeflateDecoder::new(raw).read_to_end(&mut out).map_err(|e| e.to_string())?;
                out
            }
            m => return Err(format!("zip compression method {m} is not supported")),
        };
        let file = dir.join(&name);
        if let Some(p) = file.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::write(&file, data).map_err(|e| e.to_string())?;
        files.push(file);
    }
    let font_ext = ["sfd", "ttf", "otf", "pfa", "pfb", "ufo", "bdf", "woff", "woff2", "svg", "dfont", "ttc", "otc", "pcf", "fon", "fnt"];
    files.iter().find(|f| f.extension().is_some_and(|e| font_ext.contains(&e.to_string_lossy().to_lowercase().as_str()))).or(files.first()).cloned().ok_or_else(|| "the zip archive is empty".to_string())
}
