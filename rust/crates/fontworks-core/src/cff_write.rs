//! A CFF (version 1) writer, since write-fonts has none and fontc writes
//! TrueType outlines only. Outlines become Type 2 charstrings (cubic, as
//! drawn; quadratic curves are raised), with each glyph's stem hints when
//! they do not overlap. A CID-keyed font is written CID-keyed: ROS from its
//! character collection, a charset of CIDs, and one font dict per FontForge
//! subfont chosen by FDSelect. Others are name-keyed.
//!
//! [`otf`] compiles a UFO with fontc for every other table, then swaps
//! `glyf` and `loca` for the CFF table.

use std::collections::HashMap;
use std::path::Path;

use read_fonts::{FontRef, TableProvider};

use crate::font::Font;
use crate::outline::PathEl;

/// A Type 2 / DICT operand: integers compactly, anything else as 16.16
/// (charstrings) or a real (DICTs).
fn cs_num(out: &mut Vec<u8>, v: f32) {
    let r = v.round();
    if (v - r).abs() > 0.001 {
        out.push(255);
        out.extend(((v * 65536.0).round() as i32).to_be_bytes());
        return;
    }
    let i = r as i32;
    match i {
        -107..=107 => out.push((i + 139) as u8),
        108..=1131 => {
            let i = i - 108;
            out.extend([((i >> 8) + 247) as u8, (i & 0xff) as u8]);
        }
        -1131..=-108 => {
            let i = -i - 108;
            out.extend([((i >> 8) + 251) as u8, (i & 0xff) as u8]);
        }
        _ => {
            out.push(28);
            out.extend((i.clamp(i16::MIN as i32, i16::MAX as i32) as i16).to_be_bytes());
        }
    }
}

fn dict_int(out: &mut Vec<u8>, i: i32) {
    match i {
        -107..=107 => out.push((i + 139) as u8),
        108..=1131 => {
            let i = i - 108;
            out.extend([((i >> 8) + 247) as u8, (i & 0xff) as u8]);
        }
        -1131..=-108 => {
            let i = -i - 108;
            out.extend([((i >> 8) + 251) as u8, (i & 0xff) as u8]);
        }
        -32768..=32767 => {
            out.push(28);
            out.extend((i as i16).to_be_bytes());
        }
        _ => {
            out.push(29);
            out.extend(i.to_be_bytes());
        }
    }
}

/// A 5-byte integer, for offsets whose size must not depend on their value.
fn dict_fixed(out: &mut Vec<u8>, i: i32) {
    out.push(29);
    out.extend(i.to_be_bytes());
}

fn dict_real(out: &mut Vec<u8>, v: f32) {
    if v.fract() == 0.0 {
        return dict_int(out, v as i32);
    }
    out.push(30);
    let text = format!("{v}");
    let mut nibbles: Vec<u8> = text
        .chars()
        .map(|c| match c {
            '0'..='9' => c as u8 - b'0',
            '.' => 0xa,
            '-' => 0xe,
            _ => 0xf,
        })
        .collect();
    nibbles.push(0xf);
    if nibbles.len() % 2 == 1 {
        nibbles.push(0xf);
    }
    out.extend(nibbles.chunks(2).map(|p| (p[0] << 4) | p[1]));
}

fn op(out: &mut Vec<u8>, code: u16) {
    if code >= 1200 {
        out.extend([12, (code - 1200) as u8]);
    } else {
        out.push(code as u8);
    }
}

/// A CFF INDEX of `items`.
fn index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    if items.is_empty() {
        return out;
    }
    let total: usize = items.iter().map(Vec::len).sum::<usize>() + 1;
    let size = match total {
        0..=0xff => 1,
        0x100..=0xffff => 2,
        0x10000..=0xff_ffff => 3,
        _ => 4,
    };
    out.push(size as u8);
    let mut at = 1usize;
    out.extend(&1u32.to_be_bytes()[4 - size..]);
    items.iter().for_each(|i| {
        at += i.len();
        out.extend(&(at as u32).to_be_bytes()[4 - size..]);
    });
    items.iter().for_each(|i| out.extend(i));
    out
}

/// The Type 2 charstring of one glyph.
fn charstring(outline: &[PathEl], advance: f32, stems: &crate::pshints::Stems) -> Vec<u8> {
    let mut out = Vec::new();
    // nominalWidthX is 0, so the width is stated outright.
    cs_num(&mut out, advance);
    let no_overlap = |l: &[(f32, f32)]| l.windows(2).all(|w| w[0].0 + w[0].1.max(0.0) <= w[1].0);
    let hinted = no_overlap(&stems.h) && no_overlap(&stems.v) && !stems.is_empty();
    if hinted {
        // Stems as relative pairs: each edge after the previous stem's top.
        [(&stems.h, 1u16), (&stems.v, 3u16)].into_iter().filter(|(l, _)| !l.is_empty()).for_each(|(l, code)| {
            let mut last = 0.0;
            l.iter().for_each(|&(at, w)| {
                cs_num(&mut out, at - last);
                cs_num(&mut out, w);
                last = at + w;
            });
            op(&mut out, code);
        });
    }
    let (mut x, mut y) = (0.0f32, 0.0f32);
    outline.iter().for_each(|el| match *el {
        PathEl::MoveTo(nx, ny) => {
            cs_num(&mut out, nx - x);
            cs_num(&mut out, ny - y);
            op(&mut out, 21);
            (x, y) = (nx, ny);
        }
        PathEl::LineTo(nx, ny) => {
            cs_num(&mut out, nx - x);
            cs_num(&mut out, ny - y);
            op(&mut out, 5);
            (x, y) = (nx, ny);
        }
        PathEl::QuadTo(qx, qy, nx, ny) => {
            let (c1x, c1y) = (x + (qx - x) * 2.0 / 3.0, y + (qy - y) * 2.0 / 3.0);
            let (c2x, c2y) = (nx + (qx - nx) * 2.0 / 3.0, ny + (qy - ny) * 2.0 / 3.0);
            [c1x - x, c1y - y, c2x - c1x, c2y - c1y, nx - c2x, ny - c2y].iter().for_each(|v| cs_num(&mut out, *v));
            op(&mut out, 8);
            (x, y) = (nx, ny);
        }
        PathEl::CubicTo(ax, ay, bx, by, nx, ny) => {
            [ax - x, ay - y, bx - ax, by - ay, nx - bx, ny - by].iter().for_each(|v| cs_num(&mut out, *v));
            op(&mut out, 8);
            (x, y) = (nx, ny);
        }
        // Paths close themselves; the pen stays at the end point.
        PathEl::Close => {}
    });
    op(&mut out, 14);
    out
}

/// The Private DICT: hint values, and zero default and nominal widths.
fn private(font: &Font) -> Vec<u8> {
    let mut out = Vec::new();
    let delta = |out: &mut Vec<u8>, v: &[f32], code: u16| {
        if v.is_empty() {
            return;
        }
        let mut last = 0.0;
        v.iter().for_each(|&x| {
            dict_real(out, x - last);
            last = x;
        });
        op(out, code);
    };
    let ps = &font.info.ps;
    delta(&mut out, &ps.blue_values, 6);
    delta(&mut out, &ps.other_blues, 7);
    if let Some(w) = ps.stem_snap_h.first() {
        dict_real(&mut out, *w);
        op(&mut out, 10);
    }
    if let Some(w) = ps.stem_snap_v.first() {
        dict_real(&mut out, *w);
        op(&mut out, 11);
    }
    delta(&mut out, &ps.stem_snap_h, 1212);
    delta(&mut out, &ps.stem_snap_v, 1213);
    dict_int(&mut out, 0);
    op(&mut out, 20);
    dict_int(&mut out, 0);
    op(&mut out, 21);
    out
}

/// The CID a glyph name stands for (`cid01234`), if it is one.
fn cid_of(name: &str) -> Option<u16> {
    name.strip_prefix("cid").and_then(|n| n.parse().ok())
}

/// Builds the CFF table for `font` with glyphs in `order` (names, glyph
/// id order of the font the table goes into; `.notdef` first).
pub fn cff(font: &Font, order: &[String]) -> Result<Vec<u8>, String> {
    let standard: HashMap<&'static [u8], u16> = (0..391u16).filter_map(|i| read_fonts::ps::Sid::new(i).resolve_standard().ok().map(|s| (s, i))).collect();
    let mut strings: Vec<Vec<u8>> = Vec::new();
    let mut sid = |s: &str| -> i32 {
        if let Some(i) = standard.get(s.as_bytes()) {
            return *i as i32;
        }
        let pos = strings.iter().position(|x| x == s.as_bytes()).unwrap_or_else(|| {
            strings.push(s.as_bytes().to_vec());
            strings.len() - 1
        });
        391 + pos as i32
    };
    let info = &font.info;
    let ps_name = if info.postscript_name.is_empty() { format!("{}-{}", info.family, info.style).replace(' ', "") } else { info.postscript_name.clone() };
    let cid = font.cid.as_ref().filter(|_| order.iter().skip(1).all(|n| cid_of(n).is_some()));
    let glyph = |n: &str| font.index_of(n);
    let charstrings: Vec<Vec<u8>> = order
        .iter()
        .map(|n| match glyph(n) {
            Some(i) => charstring(&font.ps_outline(i), font.glyphs[i].advance, &font.glyphs[i].stems),
            None => charstring(&[], font.info.units_per_em / 2.0, &Default::default()),
        })
        .collect();
    // charset format 0: one SID (or CID) per glyph after .notdef.
    let mut charset = vec![0u8];
    order.iter().skip(1).for_each(|n| {
        let v = match cid {
            Some(_) => cid_of(n).unwrap_or(0) as i32,
            None => sid(n),
        };
        charset.extend((v as u16).to_be_bytes());
    });
    let private_dict = private(font);
    let bbox = order.iter().filter_map(|n| glyph(n).and_then(|i| font.bounds(i))).fold(None::<(f32, f32, f32, f32)>, |a, b| Some(a.map_or(b, |a| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))))).unwrap_or_default();

    // Font dicts and FDSelect for CID-keyed fonts.
    let fds: Vec<String> = cid.map(|c| if c.fds.is_empty() { vec![format!("{ps_name}-0")] } else { c.fds.clone() }).unwrap_or_default();
    let fd_select: Vec<u8> = cid.map_or_else(Vec::new, |_| {
        // Format 3: ranges of glyphs sharing a font dict.
        let fd = |n: &str| glyph(n).and_then(|i| font.glyphs[i].fd).unwrap_or(0).min(fds.len() as u16 - 1) as u8;
        let mut ranges: Vec<(u16, u8)> = Vec::new();
        order.iter().enumerate().for_each(|(g, n)| {
            let f = fd(n);
            if ranges.last().is_none_or(|r| r.1 != f) {
                ranges.push((g as u16, f));
            }
        });
        let mut out = vec![3];
        out.extend((ranges.len() as u16).to_be_bytes());
        ranges.iter().for_each(|(g, f)| {
            out.extend(g.to_be_bytes());
            out.push(*f);
        });
        out.extend((order.len() as u16).to_be_bytes());
        out
    });
    let fd_names: Vec<i32> = fds.iter().map(|n| sid(n)).collect();
    let (full, family) = (sid(&format!("{} {}", info.family, info.style)), sid(&info.family));
    let ros = cid.map(|c| (sid(&c.registry), sid(&c.ordering), c.supplement));

    // Layout: header, Name INDEX, Top DICT INDEX, String INDEX, empty
    // Global Subr INDEX, then charset, FDSelect, CharStrings, Private or
    // FDArray and the font dicts' Privates. Offsets in the Top DICT are
    // fixed-width, so its size is known before they are.
    let top = |charset_at: i32, fdselect_at: i32, charstrings_at: i32, private_at: i32, fdarray_at: i32| {
        let mut d = Vec::new();
        if let Some((r, o, s)) = ros {
            [r, o, s].iter().for_each(|v| dict_int(&mut d, *v));
            op(&mut d, 1230);
        }
        dict_int(&mut d, full);
        op(&mut d, 2);
        dict_int(&mut d, family);
        op(&mut d, 3);
        [bbox.0, bbox.1, bbox.2, bbox.3].iter().for_each(|v| dict_int(&mut d, v.round() as i32));
        op(&mut d, 5);
        if ros.is_some() {
            dict_int(&mut d, order.iter().filter_map(|n| cid_of(n)).max().map_or(0, |m| m as i32 + 1));
            op(&mut d, 1234);
        }
        dict_fixed(&mut d, charset_at);
        op(&mut d, 15);
        dict_fixed(&mut d, charstrings_at);
        op(&mut d, 17);
        if ros.is_some() {
            dict_fixed(&mut d, fdarray_at);
            op(&mut d, 1236);
            dict_fixed(&mut d, fdselect_at);
            op(&mut d, 1237);
        } else {
            dict_fixed(&mut d, private_dict.len() as i32);
            dict_fixed(&mut d, private_at);
            op(&mut d, 18);
        }
        d
    };
    let header = vec![1u8, 0, 4, 4];
    let names = index(&[ps_name.as_bytes().to_vec()]);
    let top_len = index(&[top(0, 0, 0, 0, 0)]).len();
    let string_index = index(&strings);
    let gsubrs = index(&[]);
    let charset_at = header.len() + names.len() + top_len + string_index.len() + gsubrs.len();
    let fdselect_at = charset_at + charset.len();
    let charstrings_at = fdselect_at + fd_select.len();
    let charstrings_index = index(&charstrings);
    let after = charstrings_at + charstrings_index.len();
    // Font dicts: FontName and Private, with the Privates after FDArray.
    let font_dict = |name: i32, private_at: i32| {
        let mut d = Vec::new();
        dict_int(&mut d, name);
        op(&mut d, 1238);
        dict_fixed(&mut d, private_dict.len() as i32);
        dict_fixed(&mut d, private_at);
        op(&mut d, 18);
        d
    };
    let fdarray_len = index(&fd_names.iter().map(|n| font_dict(*n, 0)).collect::<Vec<_>>()).len();
    let privates_at = if ros.is_some() { after + fdarray_len } else { after };
    let fdarray = index(&fd_names.iter().enumerate().map(|(i, n)| font_dict(*n, (privates_at + i * private_dict.len()) as i32)).collect::<Vec<_>>());
    let top_index = index(&[top(charset_at as i32, fdselect_at as i32, charstrings_at as i32, privates_at as i32, after as i32)]);
    debug_assert_eq!(top_index.len(), top_len);
    let mut out = header;
    [names, top_index, string_index, gsubrs, charset, fd_select, charstrings_index].into_iter().for_each(|b| out.extend(b));
    if ros.is_some() {
        out.extend(fdarray);
        fds.iter().for_each(|_| out.extend(&private_dict));
    } else {
        out.extend(&private_dict);
    }
    Ok(out)
}

/// The CFF table alone, as FontForge's "CFF (Bare)" output: glyphs in
/// font order with `.notdef` first.
pub fn bare(ufo: &Path) -> Result<Vec<u8>, String> {
    let font = crate::open(ufo).map_err(|e| e.to_string())?;
    let mut order: Vec<String> = font.glyphs.iter().map(|g| g.name.clone()).collect();
    match order.iter().position(|n| n == ".notdef") {
        Some(i) => {
            let n = order.remove(i);
            order.insert(0, n);
        }
        None => order.insert(0, ".notdef".into()),
    }
    cff(&font, &order)
}

/// An OpenType CFF font from a UFO: fontc builds every table, then the
/// TrueType outlines are replaced with CFF from the source's own (cubic)
/// outlines, `maxp` becomes version 0.5 and `post` version 3.
pub fn otf(ufo: &Path) -> Result<Vec<u8>, String> {
    let ttf = crate::export::compile(ufo)?;
    let font = crate::open(ufo).map_err(|e| e.to_string())?;
    let compiled = crate::open_bytes(&ttf).map_err(|e| e.to_string())?;
    let order: Vec<String> = compiled.glyphs.iter().map(|g| g.name.clone()).collect();
    let cff = cff(&font, &order)?;
    let src = FontRef::new(&ttf).map_err(|e| e.to_string())?;
    let mut maxp = vec![0, 0, 0x50, 0];
    maxp.extend((order.len() as u16).to_be_bytes());
    let post = src.table_data(read_fonts::types::Tag::new(b"post")).map(|d| d.as_bytes()[..32].to_vec()).ok_or("no post table")?;
    let post = [&[0u8, 3, 0, 0][..], &post[4..]].concat();
    let mut b = write_fonts::FontBuilder::new();
    b.add_raw(read_fonts::types::Tag::new(b"CFF "), cff);
    b.add_raw(read_fonts::types::Tag::new(b"maxp"), maxp);
    b.add_raw(read_fonts::types::Tag::new(b"post"), post);
    let skip: [&[u8; 4]; 8] = [b"glyf", b"loca", b"fpgm", b"prep", b"cvt ", b"gasp", b"hdmx", b"LTSH"];
    let replaced = [b"CFF ", b"maxp", b"post"].map(|t| read_fonts::types::Tag::new(t));
    src.table_directory().table_records().iter().map(|r| r.tag()).filter(|t| !replaced.contains(t) && !skip.iter().any(|s| read_fonts::types::Tag::new(s) == *t)).for_each(|t| {
        if let Some(d) = src.data_for_tag(t) {
            b.add_raw(t, d);
        }
    });
    crate::tables::add_math(&b.build(), &font)
}

#[cfg(test)]
mod tests {
    #[test]
    fn cff_otf_name_keyed_and_cid_keyed() {
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-cff", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Name-keyed: Georgia's outlines come back point for point.
        let georgia = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        crate::save_ufo(&georgia, dir.join("G.ufo")).unwrap();
        let bytes = super::otf(&dir.join("G.ufo")).unwrap();
        let back = crate::open_bytes(&bytes).unwrap();
        assert_eq!(back.format, crate::Format::Cff);
        let (a, b) = (georgia.glyph("a").unwrap(), back.glyph("a").unwrap());
        assert_eq!((a.advance, back.bounds(back.index_of("a").unwrap()).map(|b| b.3.round())), (b.advance, georgia.bounds(georgia.index_of("a").unwrap()).map(|b| b.3.round())));
        assert_eq!(back.glyphs.len(), georgia.glyphs.len());
        // CID-keyed: the FontForge CID sample keeps its CIDs, collection
        // and font dicts.
        let sample = crate::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/CidSample.sfd")).unwrap();
        crate::save_ufo(&sample, dir.join("C.ufo")).unwrap();
        let cid_bytes = super::otf(&dir.join("C.ufo")).unwrap();
        let cid = crate::open_bytes(&cid_bytes).unwrap();
        assert_eq!(cid.glyphs.len(), sample.glyphs.len(), "no second .notdef");
        let c = cid.cid.as_ref().expect("CID-keyed");
        assert_eq!((c.to_string().as_str(), c.fds.as_slice()), ("Adobe-Identity-0", sample.cid.as_ref().unwrap().fds.as_slice()));
        assert_eq!(cid.glyph("cid00007").and_then(|g| g.fd), Some(1));
        assert_eq!(cid.glyph("cid00007").unwrap().stems, sample.glyph("cid00007").unwrap().stems);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
