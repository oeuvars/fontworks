//! Classic Mac font files, after FontForge's macbinary.c: resource forks
//! holding `sfnt` (TrueType/OpenType), `POST` (Type 1), `NFNT` (bitmap)
//! and `FOND` (family) resources, stored as a `.dfont` (the fork in the
//! data fork) or MacBinary II (`.bin`: a 128-byte header, the data fork,
//! then the resource fork). On macOS a file's real resource fork is read
//! too.

use std::path::Path;

use crate::bitfonts::Strike;
use crate::bitmaps::Bitmap;
use crate::font::Font;
use crate::LoadError;

fn err(m: impl Into<String>) -> LoadError {
    LoadError::Io(std::io::Error::other(m.into()))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// One resource: type, id, optional name, data.
#[derive(Clone, Debug, PartialEq)]
pub struct Resource {
    pub kind: [u8; 4],
    pub id: i16,
    pub name: Option<String>,
    pub data: Vec<u8>,
}

/// A resource fork from resources (grouped by type in the map).
pub fn write_fork(resources: &[Resource]) -> Vec<u8> {
    let mut data = Vec::new();
    let offsets: Vec<usize> = resources
        .iter()
        .map(|r| {
            let at = data.len();
            data.extend((r.data.len() as u32).to_be_bytes());
            data.extend(&r.data);
            at
        })
        .collect();
    let mut kinds: Vec<[u8; 4]> = resources.iter().map(|r| r.kind).collect();
    kinds.sort();
    kinds.dedup();
    let type_list_len = 2 + 8 * kinds.len();
    let mut refs = Vec::new();
    let mut names = Vec::new();
    let mut type_list = ((kinds.len() as u16).wrapping_sub(1)).to_be_bytes().to_vec();
    kinds.iter().for_each(|k| {
        let of: Vec<usize> = (0..resources.len()).filter(|&i| resources[i].kind == *k).collect();
        type_list.extend(k);
        type_list.extend(((of.len() as u16) - 1).to_be_bytes());
        type_list.extend(((type_list_len + refs.len()) as u16).to_be_bytes());
        of.iter().for_each(|&i| {
            let r = &resources[i];
            refs.extend(r.id.to_be_bytes());
            match &r.name {
                Some(n) => {
                    refs.extend((names.len() as i16).to_be_bytes());
                    let bytes: Vec<u8> = n.bytes().take(255).collect();
                    names.push(bytes.len() as u8);
                    names.extend(bytes);
                }
                None => refs.extend((-1i16).to_be_bytes()),
            }
            refs.push(0);
            refs.extend(&(offsets[i] as u32).to_be_bytes()[1..]);
            refs.extend([0u8; 4]);
        });
    });
    let map_start = 256 + data.len();
    let name_list_offset = 28 + type_list.len() + refs.len();
    let map_len = name_list_offset + names.len();
    let header = [256u32, map_start as u32, data.len() as u32, map_len as u32].iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
    let mut out = header.clone();
    out.resize(256, 0);
    out.extend(&data);
    out.extend(&header);
    out.extend([0u8; 8]);
    out.extend(28u16.to_be_bytes());
    out.extend((name_list_offset as u16).to_be_bytes());
    out.extend(type_list);
    out.extend(refs);
    out.extend(names);
    out
}

/// The resources of a resource fork.
pub fn read_fork(b: &[u8]) -> Option<Vec<Resource>> {
    let (data_at, map_at) = (u32_at(b, 0)? as usize, u32_at(b, 4)? as usize);
    let type_list = map_at + u16_at(b, map_at + 24)? as usize;
    let name_list = map_at + u16_at(b, map_at + 26)? as usize;
    let kinds = u16_at(b, type_list)?.wrapping_add(1) as usize;
    let mut out = Vec::new();
    for t in 0..kinds.min(512) {
        let e = type_list + 2 + 8 * t;
        let kind: [u8; 4] = b.get(e..e + 4)?.try_into().ok()?;
        let count = u16_at(b, e + 4)? as usize + 1;
        let list = type_list + u16_at(b, e + 6)? as usize;
        for k in 0..count {
            let r = list + 12 * k;
            let id = u16_at(b, r)? as i16;
            let name_off = u16_at(b, r + 2)? as i16;
            let off = u32_at(b, r + 4)? as usize & 0xff_ffff;
            let at = data_at + off;
            let len = u32_at(b, at)? as usize;
            let data = b.get(at + 4..at + 4 + len)?.to_vec();
            let name = (name_off >= 0).then(|| {
                let p = name_list + name_off as usize;
                let n = *b.get(p)? as usize;
                b.get(p + 1..p + 1 + n).map(|s| String::from_utf8_lossy(s).into_owned())
            }).flatten();
            out.push(Resource { kind, id, name, data });
        }
    }
    Some(out)
}

/// CRC-16/XMODEM, as MacBinary II stores over its header.
fn crc(b: &[u8]) -> u16 {
    b.iter().fold(0u16, |mut c, &byte| {
        c ^= (byte as u16) << 8;
        (0..8).for_each(|_| c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 });
        c
    })
}

/// A MacBinary II file with an empty data fork.
pub fn macbinary(name: &str, kind: &[u8; 4], creator: &[u8; 4], fork: &[u8]) -> Vec<u8> {
    let mut h = vec![0u8; 128];
    let n: Vec<u8> = name.bytes().filter(|b| *b != b':').take(63).collect();
    h[1] = n.len() as u8;
    h[2..2 + n.len()].copy_from_slice(&n);
    h[65..69].copy_from_slice(kind);
    h[69..73].copy_from_slice(creator);
    h[87..91].copy_from_slice(&(fork.len() as u32).to_be_bytes());
    // Seconds since 1904.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) + 2_082_844_800;
    h[91..95].copy_from_slice(&(now as u32).to_be_bytes());
    h[95..99].copy_from_slice(&(now as u32).to_be_bytes());
    h[122] = 129;
    h[123] = 129;
    let c = crc(&h[..124]);
    h[124..126].copy_from_slice(&c.to_be_bytes());
    let mut out = h;
    out.extend(fork);
    out.resize(out.len().div_ceil(128) * 128, 0);
    out
}

/// The resource fork inside a MacBinary file, if it is one.
fn from_macbinary(b: &[u8]) -> Option<&[u8]> {
    if b.len() < 128 || b[0] != 0 || b[1] == 0 || b[1] > 63 || b[74] != 0 {
        return None;
    }
    if b[122] >= 129 && crc(&b[..124]) != u16_at(b, 124)? {
        return None;
    }
    let (data, rsrc) = (u32_at(b, 83)? as usize, u32_at(b, 87)? as usize);
    let at = 128 + data.div_ceil(128) * 128;
    b.get(at..at + rsrc)
}

/// A `FOND` family record for `entries` (point size, style, resource id;
/// size 0 for an outline font), with a kerning table when given pairs.
fn fond(id: i16, font: &Font, entries: &[(u16, u16, i16)], ppem: Option<u16>) -> Vec<u8> {
    let upm = font.metrics.units_per_em;
    let fixed = |v: f32| ((v / upm * 4096.0).round() as i32).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    let mut out = Vec::new();
    out.extend(0u16.to_be_bytes());
    out.extend(id.to_be_bytes());
    out.extend([0u16, 255].iter().flat_map(|v| v.to_be_bytes()));
    let wid_max = font.glyphs.iter().map(|g| g.advance).fold(0.0, f32::max);
    [fixed(font.metrics.ascender), fixed(font.metrics.descender), 0, fixed(wid_max)].iter().for_each(|v| out.extend(v.to_be_bytes()));
    out.extend(0u32.to_be_bytes());
    // Kerning: pairs of MacRoman codes, distances in 4.12 em units.
    let pairs: Vec<(u8, u8, i16)> = ppem.map_or_else(Vec::new, |_| {
        font.kerning
            .pairs()
            .iter()
            .filter_map(|((l, r), v)| Some((mac_code(font.glyph(l)?.unicode()?)?, mac_code(font.glyph(r)?.unicode()?)?, fixed(*v))))
            .collect()
    });
    let assoc_len = 2 + 6 * entries.len();
    out.extend((if pairs.is_empty() { 0 } else { 52 + assoc_len as u32 }).to_be_bytes());
    out.extend(0u32.to_be_bytes());
    out.extend([0u8; 18]);
    out.extend([0u8; 4]);
    out.extend(2u16.to_be_bytes());
    out.extend(((entries.len() as u16).wrapping_sub(1)).to_be_bytes());
    entries.iter().for_each(|(size, style, rid)| {
        out.extend(size.to_be_bytes());
        out.extend(style.to_be_bytes());
        out.extend(rid.to_be_bytes());
    });
    if !pairs.is_empty() {
        out.extend(0u16.to_be_bytes());
        out.extend(0u16.to_be_bytes());
        out.extend((pairs.len() as u16).to_be_bytes());
        pairs.iter().for_each(|(l, r, d)| {
            out.extend([*l, *r]);
            out.extend(d.to_be_bytes());
        });
    }
    out
}

/// A character's MacRoman code.
fn mac_code(c: char) -> Option<u8> {
    let text = c.to_string();
    let (bytes, _, bad) = encoding_rs::MACINTOSH.encode(&text);
    (!bad && bytes.len() == 1).then(|| bytes[0])
}

fn mac_char(code: u8) -> Option<char> {
    let byte = [code];
    let (s, _, bad) = encoding_rs::MACINTOSH.decode(&byte);
    (!bad).then(|| s.chars().next()).flatten()
}

/// An `NFNT` (Mac bitmap font record) for a strike, MacRoman codes 0-255.
pub fn nfnt(s: &Strike) -> Vec<u8> {
    let codes: Vec<(u8, &Bitmap)> = (0..=255u8).filter_map(|c| Some((c, s.glyph(mac_char(c)?)?))).collect();
    let (first, last) = (codes.first().map_or(0, |c| c.0), codes.last().map_or(0, |c| c.0));
    let height = (s.ascent + s.descent).max(1) as usize;
    let kern_max = codes.iter().map(|(_, b)| b.left).min().unwrap_or(0).min(0);
    // Every glyph side by side in one strike image, top at the ascent.
    let mut loc = Vec::new();
    let mut x = 0usize;
    let slots: Vec<Option<&Bitmap>> = (first..=last).map(|c| codes.iter().find(|g| g.0 == c).map(|g| g.1)).collect();
    // The missing-glyph slot after the last character is a hollow box.
    let missing = Bitmap { left: 0, top: s.ascent, advance: (s.ppem as u32 / 2).max(1), rows: (0..height).map(|r| (0..(s.ppem as usize / 2).max(1)).map(|c| r == 0 || r + 1 == height || c == 0 || c + 1 == (s.ppem as usize / 2).max(1)).collect()).collect() };
    let all: Vec<Option<&Bitmap>> = slots.iter().copied().chain([Some(&missing)]).collect();
    all.iter().for_each(|g| {
        loc.push(x as u16);
        x += g.map_or(0, |b| b.width());
    });
    loc.push(x as u16);
    let row_words = x.div_ceil(16).max(1);
    let mut image = vec![0u8; row_words * 2 * height];
    let mut at = 0usize;
    all.iter().for_each(|g| {
        if let Some(b) = g {
            b.rows.iter().enumerate().for_each(|(r, row)| {
                let y = s.ascent - b.top + r as i32;
                if (0..height as i32).contains(&y) {
                    row.iter().enumerate().filter(|(_, ink)| **ink).for_each(|(c, _)| {
                        let px = at + c;
                        image[y as usize * row_words * 2 + px / 8] |= 0x80 >> (px % 8);
                    });
                }
            });
            at += b.width();
        }
    });
    let ow: Vec<u16> = all.iter().map(|g| g.map_or(0xffff, |b| (((b.left - kern_max) as u16) << 8) | (b.advance.min(255) as u16))).chain([0xffff]).collect();
    let wid_max = all.iter().flatten().map(|b| b.advance).max().unwrap_or(0);
    let header_words = 13;
    let ow_t_loc = (header_words - 8) + image.len() / 2 + loc.len();
    let mut out = Vec::new();
    [0x9000u16, first as u16, last as u16, wid_max as u16, kern_max as i16 as u16, (-(s.descent)) as i16 as u16, all.iter().flatten().map(|b| b.width()).max().unwrap_or(0) as u16, height as u16, ow_t_loc as u16, s.ascent as u16, s.descent as u16, 0, row_words as u16]
        .iter()
        .for_each(|v| out.extend(v.to_be_bytes()));
    out.extend(&image);
    loc.iter().for_each(|v| out.extend(v.to_be_bytes()));
    ow.iter().for_each(|v| out.extend(v.to_be_bytes()));
    out
}

/// A strike from an `NFNT`/`FONT` record; `size` from its FOND entry,
/// else the record's height.
pub fn read_nfnt(b: &[u8], family: &str, size: Option<u16>) -> Option<Strike> {
    read_font_record(b, family, size, mac_char)
}

/// An NFNT-format record with codes decoded by `decode` (Palm fonts use
/// the same record with Palm's Latin codes).
pub fn read_font_record(b: &[u8], family: &str, size: Option<u16>, decode: fn(u8) -> Option<char>) -> Option<Strike> {
    let v = |i: usize| u16_at(b, 2 * i);
    let (first, last) = (v(1)? as usize, v(2)? as usize);
    let kern_max = v(4)? as i16 as i32;
    let height = v(7)? as usize;
    let (ascent, descent, row_words) = (v(9)? as i32, v(10)? as i32, v(12)? as usize);
    let image_at = 26;
    let stride = row_words * 2;
    let loc_at = image_at + stride * height;
    let ow_at = loc_at + 2 * (last - first + 3);
    let ppem = size.unwrap_or((ascent + descent).max(1) as u16);
    let glyphs = (first..=last)
        .filter_map(|c| {
            let k = c - first;
            let ow = u16_at(b, ow_at + 2 * k)?;
            if ow == 0xffff {
                return None;
            }
            let (x0, x1) = (u16_at(b, loc_at + 2 * k)? as usize, u16_at(b, loc_at + 2 * k + 2)? as usize);
            let rows = (0..height).map(|r| (x0..x1).map(|px| b.get(image_at + r * stride + px / 8).is_some_and(|byte| byte & (0x80 >> (px % 8)) != 0)).collect()).collect();
            let ch = decode(c as u8)?;
            let name = crate::agl::name(ch).map_or_else(|| format!("uni{:04X}", ch as u32), str::to_string);
            Some((name, Some(ch), Bitmap { left: kern_max + (ow >> 8) as i32, top: ascent, advance: (ow & 0xff) as u32, rows }))
        })
        .collect();
    Some(Strike { ppem, ascent, descent, family: family.to_string(), glyphs, version: String::new() })
}

/// POST resources (ids 501 on) carrying a Type 1 font: text and binary
/// chunks of up to 2046 bytes, then an end-of-font marker.
fn post_resources(pfb: &[u8]) -> Vec<Resource> {
    let mut chunks: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut at = 0;
    while at + 6 <= pfb.len() && pfb[at] == 0x80 && pfb[at + 1] != 3 {
        let kind = pfb[at + 1];
        let len = u32::from_le_bytes(pfb[at + 2..at + 6].try_into().unwrap()) as usize;
        let body = &pfb[at + 6..(at + 6 + len).min(pfb.len())];
        // Mac text uses CR line ends.
        let body: Vec<u8> = if kind == 1 { body.iter().map(|&b| if b == b'\n' { b'\r' } else { b }).collect() } else { body.to_vec() };
        body.chunks(2046).for_each(|c| chunks.push((kind, c.to_vec())));
        at += 6 + len;
    }
    chunks.push((5, Vec::new()));
    chunks.into_iter().enumerate().map(|(i, (kind, c))| Resource { kind: *b"POST", id: 501 + i as i16, name: None, data: [&[kind, 0][..], &c].concat() }).collect()
}

/// A PFB from POST resources, in id order.
fn pfb_from_post(res: &[Resource]) -> Vec<u8> {
    let mut posts: Vec<&Resource> = res.iter().filter(|r| &r.kind == b"POST").collect();
    posts.sort_by_key(|r| r.id);
    let mut out = Vec::new();
    posts.iter().take_while(|r| r.data.first().is_some_and(|k| *k == 1 || *k == 2)).for_each(|r| {
        let body: Vec<u8> = if r.data[0] == 1 { r.data[2..].iter().map(|&b| if b == b'\r' { b'\n' } else { b }).collect() } else { r.data[2..].to_vec() };
        out.extend([0x80, r.data[0]]);
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
    });
    out.extend([0x80, 3]);
    out
}

/// Which Mac container to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacOutput {
    /// TrueType or OpenType in a `.dfont`.
    SfntDfont,
    /// TrueType in a MacBinary suitcase.
    SfntMacBinary,
    /// Type 1 in a MacBinary LWFN (POST resources).
    PostScriptMacBinary,
    /// NFNT bitmap strikes in a MacBinary suitcase.
    NfntMacBinary,
    /// NFNT bitmap strikes in a `.dfont`.
    NfntDfont,
}

/// Writes a font: `sfnt` is the compiled TrueType/OpenType (for the sfnt
/// outputs), `strikes` the pixel sizes for NFNT.
pub fn write(font: &Font, out: MacOutput, sfnt: Option<&[u8]>, strikes: &[u16]) -> Result<Vec<u8>, String> {
    let family = font.info.family.clone();
    let id: i16 = 128 + (family.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) % 16000) as i16;
    let nfnts: Vec<Resource> = strikes.iter().enumerate().map(|(k, &p)| Resource { kind: *b"NFNT", id: id + 1 + k as i16, name: None, data: nfnt(&Strike::from_font(font, p)) }).collect();
    let bitmap_entries: Vec<(u16, u16, i16)> = strikes.iter().zip(&nfnts).map(|(p, r)| (*p, 0, r.id)).collect();
    let fork = match out {
        MacOutput::SfntDfont | MacOutput::SfntMacBinary => {
            let data = sfnt.ok_or("no compiled font")?.to_vec();
            let fond = fond(id, font, &[(0, 0, id)], None);
            write_fork(&[Resource { kind: *b"sfnt", id, name: Some(family.clone()), data }, Resource { kind: *b"FOND", id, name: Some(family.clone()), data: fond }])
        }
        MacOutput::PostScriptMacBinary => write_fork(&post_resources(&crate::ps_write::type1(font, true))),
        MacOutput::NfntMacBinary | MacOutput::NfntDfont => {
            let fond = fond(id, font, &bitmap_entries, strikes.first().copied());
            write_fork(&nfnts.into_iter().chain([Resource { kind: *b"FOND", id, name: Some(family.clone()), data: fond }]).collect::<Vec<_>>())
        }
    };
    let ps = if font.info.postscript_name.is_empty() { family.replace(' ', "") } else { font.info.postscript_name.clone() };
    Ok(match out {
        MacOutput::SfntDfont | MacOutput::NfntDfont => fork,
        MacOutput::SfntMacBinary | MacOutput::NfntMacBinary => macbinary(&family, b"FFIL", b"DMOV", &fork),
        MacOutput::PostScriptMacBinary => macbinary(&ps, b"LWFN", b"ASPF", &fork),
    })
}

/// The resource fork of a BinHex 4.0 (`.hqx`) file: 6-bit text between
/// colons, 0x90 run-length coding, then name, type, lengths and forks.
fn from_binhex(text: &[u8]) -> Option<Vec<u8>> {
    const ALPHABET: &[u8] = b"!\"#$%&'()*+,-012345689@ABCDEFGHIJKLMNPQRSTUVXYZ[`abcdefhijklmpqr";
    let start = text.windows(40).position(|w| w.starts_with(b"(This file must be converted with BinHex"))?;
    let body = &text[start..];
    let open = body.iter().position(|c| *c == b':')? + 1;
    let close = open + body[open..].iter().position(|c| *c == b':')?;
    let sixes: Vec<u8> = body[open..close].iter().filter(|c| !c.is_ascii_whitespace()).filter_map(|c| ALPHABET.iter().position(|a| a == c).map(|v| v as u8)).collect();
    let mut packed = Vec::new();
    sixes.chunks(4).for_each(|c| {
        let v = c.iter().enumerate().fold(0u32, |acc, (i, x)| acc | (*x as u32) << (18 - 6 * i));
        packed.extend(&v.to_be_bytes()[1..1 + (c.len() * 6 / 8)]);
    });
    // 0x90 n repeats the previous byte n-1 more times; 0x90 0 is a literal 0x90.
    let mut data = Vec::new();
    let mut i = 0;
    while i < packed.len() {
        if packed[i] == 0x90 && i + 1 < packed.len() {
            let n = packed[i + 1] as usize;
            if n == 0 {
                data.push(0x90);
            } else if let Some(&last) = data.last() {
                data.extend(std::iter::repeat_n(last, n - 1));
            }
            i += 2;
        } else {
            data.push(packed[i]);
            i += 1;
        }
    }
    let name_len = *data.first()? as usize;
    let h = 1 + name_len + 1;
    let (dlen, rlen) = (u32_at(&data, h + 10)? as usize, u32_at(&data, h + 14)? as usize);
    let rsrc_at = h + 20 + dlen + 2;
    data.get(rsrc_at..rsrc_at + rlen).map(<[u8]>::to_vec)
}

/// Opens a `.dfont`, a MacBinary file, or (on macOS) a file's resource
/// fork: its first `sfnt`, else its Type 1 `POST` resources, else its
/// bitmap strikes (with FOND kerning).
pub fn load(path: &Path) -> Result<Font, LoadError> {
    let data = std::fs::read(path)?;
    let fork: Vec<u8> = if let Some(f) = from_macbinary(&data) {
        f.to_vec()
    } else if let Some(f) = from_binhex(&data) {
        f
    } else if read_fork(&data).is_some_and(|r| !r.is_empty()) {
        data.clone()
    } else {
        std::fs::read(path.join("..namedfork/rsrc")).map_err(|_| err("no resource fork with fonts"))?
    };
    let res = read_fork(&fork).ok_or_else(|| err("not a resource fork"))?;
    if let Some(s) = res.iter().find(|r| &r.kind == b"sfnt") {
        let mut font = crate::binary::load(path, crate::sfnt::unwrap(s.data.clone()).map_err(err)?)?;
        font.path = path.with_extension(if s.data.starts_with(b"OTTO") { "otf" } else { "ttf" });
        return Ok(font);
    }
    if res.iter().any(|r| &r.kind == b"POST") {
        return crate::type1::load_data(path, &pfb_from_post(&res));
    }
    let family = res.iter().find(|r| &r.kind == b"FOND").and_then(|r| r.name.clone()).unwrap_or_else(|| path.file_stem().map_or("Mac".into(), |s| s.to_string_lossy().into_owned()));
    // Point sizes by resource id, from the FOND association table.
    let sizes: std::collections::HashMap<i16, u16> = res
        .iter()
        .filter(|r| &r.kind == b"FOND")
        .flat_map(|f| {
            let n = u16_at(&f.data, 52).map_or(0, |v| v.wrapping_add(1) as usize).min(256);
            (0..n).filter_map(|k| Some((u16_at(&f.data, 54 + 6 * k + 4)? as i16, u16_at(&f.data, 54 + 6 * k)?))).collect::<Vec<_>>()
        })
        .collect();
    let strikes: Vec<Strike> = res.iter().filter(|r| &r.kind == b"NFNT" || &r.kind == b"FONT").filter_map(|r| read_nfnt(&r.data, &family, sizes.get(&r.id).copied().filter(|s| *s > 0))).filter(|s| !s.glyphs.is_empty()).collect();
    let mut font = crate::bitfonts::to_font(strikes, path)?;
    // FOND kerning, in 4.12 em units, by MacRoman code.
    if let Some(f) = res.iter().find(|r| &r.kind == b"FOND") {
        let kern_at = u32_at(&f.data, 26).unwrap_or(0) as usize;
        if kern_at > 0 && u16_at(&f.data, kern_at).is_some() {
            let pairs = u16_at(&f.data, kern_at + 4).unwrap_or(0) as usize;
            let upm = font.metrics.units_per_em;
            let mut kerning = font.kerning.pairs().clone();
            (0..pairs).for_each(|k| {
                let e = kern_at + 6 + 4 * k;
                if let (Some(&l), Some(&r), Some(d)) = (f.data.get(e), f.data.get(e + 1), u16_at(&f.data, e + 2)) {
                    let name = |c: u8| mac_char(c).and_then(|c| font.index_of_char(c)).map(|i| font.glyphs[i].name.clone());
                    if let (Some(l), Some(r)) = (name(l), name(r)) {
                        kerning.insert((l, r), (d as i16 as f32 / 4096.0 * upm).round());
                    }
                }
            });
            font.kerning = crate::kerning::Kerning::new(kerning, Default::default());
        }
    }
    Ok(font)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dfont_macbinary_post_and_nfnt_round_trip() {
        let path = "/System/Library/Fonts/Supplemental/Georgia.ttf";
        let ttf = std::fs::read(path).unwrap();
        let georgia = crate::open(path).unwrap();
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-mac", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let check = |name: &str, bytes: Vec<u8>| -> Font {
            let file = dir.join(name);
            std::fs::write(&file, bytes).unwrap();
            crate::open(&file).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        // dfont and MacBinary suitcases with the sfnt.
        let d = check("G.dfont", write(&georgia, MacOutput::SfntDfont, Some(&ttf), &[]).unwrap());
        assert_eq!((d.glyphs.len(), d.glyph("a").unwrap().contours.clone()), (georgia.glyphs.len(), georgia.glyph("a").unwrap().contours.clone()));
        let b = check("G.bin", write(&georgia, MacOutput::SfntMacBinary, Some(&ttf), &[]).unwrap());
        assert_eq!(b.glyphs.len(), georgia.glyphs.len());
        // Type 1 in POST resources.
        let p = check("GPS.bin", write(&georgia, MacOutput::PostScriptMacBinary, None, &[]).unwrap());
        assert_eq!(p.glyph("a").unwrap().advance, georgia.glyph("a").unwrap().advance);
        // BinHex 4.0 around the same suitcase.
        let fork = read_fork(&write(&georgia, MacOutput::SfntDfont, Some(&ttf), &[]).unwrap()).unwrap();
        let raw = write_fork(&fork);
        let mut plain = vec![1u8, b'G', 0];
        plain.extend(b"FFILDMOV");
        plain.extend([0, 0]);
        plain.extend(0u32.to_be_bytes());
        plain.extend((raw.len() as u32).to_be_bytes());
        plain.extend([0, 0, 0, 0]);
        plain.extend(&raw);
        plain.extend([0, 0]);
        let coded: Vec<u8> = plain.iter().flat_map(|b| if *b == 0x90 { vec![0x90, 0] } else { vec![*b] }).collect();
        const ALPHABET: &[u8] = b"!\"#$%&'()*+,-012345689@ABCDEFGHIJKLMNPQRSTUVXYZ[`abcdefhijklmpqr";
        let six: Vec<u8> = coded.chunks(3).flat_map(|c| {
            let v = c.iter().enumerate().fold(0u32, |a, (i, x)| a | (*x as u32) << (16 - 8 * i));
            (0..(c.len() * 8).div_ceil(6)).map(move |k| ALPHABET[((v >> (18 - 6 * k)) & 63) as usize]).collect::<Vec<_>>()
        }).collect();
        let hqx = [b"(This file must be converted with BinHex 4.0)\n:".to_vec(), six, b":\n".to_vec()].concat();
        let h = check("G.hqx", hqx);
        assert_eq!(h.glyphs.len(), georgia.glyphs.len());
        // NFNT strikes: the 16 px `a` comes back pixel for pixel.
        let n = check("GB.dfont", write(&georgia, MacOutput::NfntDfont, None, &[12, 16]).unwrap());
        let want = Strike::from_font(&georgia, 16);
        let got = &n.strikes[&16];
        let (wa, ga) = (want.glyph('a').unwrap(), &got[n.glyphs[n.index_of_char('a').unwrap()].name.as_str()]);
        assert_eq!(wa.advance, ga.advance);
        // Rows are clipped to the ascent and descent and padded to the
        // strike height; ink is unchanged.
        let ink = |b: &Bitmap| b.rows.iter().enumerate().flat_map(|(r, row)| row.iter().enumerate().filter(|(_, i)| **i).map(move |(c, _)| (b.left + c as i32, b.top - r as i32))).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ink(wa), ink(ga));
        assert!(n.strikes.contains_key(&12));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
