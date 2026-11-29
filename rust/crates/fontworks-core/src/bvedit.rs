//! Bitmap glyph scaling and growing, ported from bvedit.c: `BCScale`,
//! `BCScaleGrey`, `BCExpandBitmap` and `BCExpandBitmapToEmBox`.

use crate::autowidth::rint;
use crate::splinefill::BdfChar;

/// The outline glyph's width, vertical width and em, which a scaled
/// bitmap takes its advances from unless they equal the em.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub width: i32,
    pub vwidth: i32,
    pub em: i32,
}

fn scaled_box(old: &BdfChar, from: i32, to: i32, sc: Option<Metrics>) -> BdfChar {
    let dto = to as f64;
    let from_f = from as f64;
    let xmin = rint(old.xmin as f64 * dto / from_f) as i32;
    let ymin = rint(old.ymin as f64 * dto / from_f) as i32;
    let adv = |own: Option<i32>, old_v: i32, em: i32| match own {
        Some(w) if w != em => rint(w as f64 * dto / em as f64 + 0.5) as i32,
        _ => rint(old_v as f64 * dto / from_f + 0.5) as i32,
    };
    BdfChar {
        xmin,
        ymin,
        xmax: xmin + ((old.xmax - old.xmin + 1) as f64 * dto / from_f - 1.0).ceil() as i32,
        ymax: ymin + ((old.ymax - old.ymin + 1) as f64 * dto / from_f - 1.0).ceil() as i32,
        width: adv(sc.map(|m| m.width), old.width, sc.map_or(0, |m| m.em)),
        vwidth: adv(sc.map(|m| m.vwidth), old.vwidth, sc.map_or(0, |m| m.em)),
        ..Default::default()
    }
}

/// How much of old pixel `o` (from `os` to `oend`) new pixel `n` covers.
fn cover(o: i32, os: i32, oend: i32, n: i32, from: i32, dto: f64) -> f64 {
    let lo = (n * from) as f64 / dto;
    let hi = ((n + 1) * from) as f64 / dto;
    if o == os && o == oend - 1 {
        1.0 - (oend as f64 - hi) - (lo - os as f64)
    } else if o == os {
        1.0 - (lo - os as f64)
    } else if o == oend - 1 {
        1.0 - (oend as f64 - hi)
    } else {
        1.0
    }
}

/// `BCScale`: a 1-bit glyph from `from` pixels to `to`.
pub fn scale(old: &BdfChar, from: i32, to: i32, sc: Option<Metrics>) -> Option<BdfChar> {
    if old.byte_data {
        return None;
    }
    let dto = to as f64;
    let mut new = scaled_box(old, from, to, sc);
    new.bytes_per_line = ((new.xmax - new.xmin) / 8 + 1) as usize;
    new.bitmap = vec![0; new.rows() * new.bytes_per_line];
    new.depth = 1;
    let mut thresh = from as f64 / dto;
    thresh *= thresh;
    thresh /= 2.0;
    for y in 0..=new.ymax - new.ymin {
        for x in 0..=new.xmax - new.xmin {
            let mut tot = 0.0f64;
            let oys = ((y * from) as f64 / dto).floor() as i32;
            let oyend = (((y + 1) * from) as f64 / dto).ceil() as i32;
            let oxs = ((x * from) as f64 / dto).floor() as i32;
            let oxend = (((x + 1) * from) as f64 / dto).ceil() as i32;
            let mut oy = oys;
            while oy < oyend && oy <= old.ymax - old.ymin {
                let yscale = cover(oy, oys, oyend, y, from, dto);
                let mut ox = oxs;
                while ox < oxend && ox <= old.xmax - old.xmin {
                    if old.bitmap.get(oy as usize * old.bytes_per_line + (ox >> 3) as usize).is_some_and(|b| b & (1 << (7 - (ox & 7))) != 0) {
                        let xscale = cover(ox, oxs, oxend, x, from, dto);
                        tot = yscale.mul_add(xscale, tot);
                    }
                    ox += 1;
                }
                oy += 1;
            }
            if tot >= thresh {
                new.bitmap[y as usize * new.bytes_per_line + (x >> 3) as usize] |= 1 << (7 - (x & 7));
            }
        }
    }
    Some(new)
}

/// `BCScaleGrey`: a greymap glyph to another size and depth.
pub fn scale_grey(old: &BdfChar, from: i32, from_depth: u8, to: i32, to_depth: u8, sc: Option<Metrics>) -> Option<BdfChar> {
    if !old.byte_data {
        return None;
    }
    let dto = to as f64;
    let max = (1u32 << to_depth) as f64;
    let mut new = scaled_box(old, from, to, sc);
    if to_depth == 1 {
        new.bytes_per_line = ((new.xmax - new.xmin) / 8 + 1) as usize;
    } else {
        new.bytes_per_line = (new.xmax - new.xmin + 1) as usize;
        new.byte_data = true;
    }
    new.depth = to_depth;
    new.bitmap = vec![0; new.rows() * new.bytes_per_line];
    let mut scale = from as f64 / dto;
    scale *= scale;
    scale *= (1u32 << from_depth) as f64;
    let bscale = scale / 2.0;
    for y in 0..=new.ymax - new.ymin {
        for x in 0..=new.xmax - new.xmin {
            let mut tot = 0.0f64;
            let oys = ((y * from) as f64 / dto).floor() as i32;
            let oyend = (((y + 1) * from) as f64 / dto).ceil() as i32;
            let oxs = ((x * from) as f64 / dto).floor() as i32;
            let oxend = (((x + 1) * from) as f64 / dto).ceil() as i32;
            let mut oy = oys;
            while oy < oyend && oy <= old.ymax - old.ymin {
                let yscale = cover(oy, oys, oyend, y, from, dto);
                let mut ox = oxs;
                while ox < oxend && ox <= old.xmax - old.xmin {
                    let xscale = cover(ox, oxs, oxend, x, from, dto);
                    let v = old.bitmap.get(oy as usize * old.bytes_per_line + ox as usize).copied().unwrap_or(0) as f64;
                    tot = (yscale * xscale).mul_add(v, tot);
                    ox += 1;
                }
                oy += 1;
            }
            if to_depth != 1 {
                let mut temp = tot * max / scale;
                if temp >= max {
                    temp = max - 1.0;
                }
                new.bitmap[y as usize * new.bytes_per_line + x as usize] = rint(temp) as i32 as u8;
            } else if tot >= bscale {
                new.bitmap[y as usize * new.bytes_per_line + (x >> 3) as usize] |= 1 << (7 - (x & 7));
            }
        }
    }
    Some(new)
}

/// `BCExpandBitmap`: grows the bitmap to include pixel (`x`, `y`).
fn expand(bc: &mut BdfChar, x: i32, y: i32) {
    if !(x < bc.xmin || x > bc.xmax || y < bc.ymin || y > bc.ymax) {
        return;
    }
    let xmin = x.min(bc.xmin);
    let xmax = x.max(bc.xmax);
    let ymin = y.min(bc.ymin);
    let ymax = y.max(bc.ymax);
    let rows = (ymax - ymin + 1) as usize;
    let (bpl, bitmap) = if !bc.byte_data {
        let bpl = (((xmax - xmin) >> 3) + 1) as usize;
        let mut bitmap = vec![0u8; rows * bpl];
        for i in 0..=bc.ymax - bc.ymin {
            let pt = i as usize * bc.bytes_per_line;
            let npt = (i + ymax - bc.ymax) as usize * bpl;
            for j in 0..=bc.xmax - bc.xmin {
                if bc.bitmap.get(pt + (j >> 3) as usize).is_some_and(|b| b & (1 << (7 - (j & 7))) != 0) {
                    let nj = j + bc.xmin - xmin;
                    bitmap[npt + (nj >> 3) as usize] |= 1 << (7 - (nj & 7));
                }
            }
        }
        (bpl, bitmap)
    } else {
        let bpl = (xmax - xmin + 1) as usize;
        let mut bitmap = vec![0u8; rows * bpl];
        for i in 0..=bc.ymax - bc.ymin {
            let pt = i as usize * bc.bytes_per_line;
            let npt = (i + ymax - bc.ymax) as usize * bpl + (bc.xmin - xmin) as usize;
            let n = bc.bytes_per_line.min(bitmap.len().saturating_sub(npt));
            bitmap[npt..npt + n].copy_from_slice(&bc.bitmap[pt..pt + n]);
        }
        (bpl, bitmap)
    };
    bc.bitmap = bitmap;
    (bc.xmin, bc.xmax, bc.bytes_per_line, bc.ymin, bc.ymax) = (xmin, xmax, bpl, ymin, ymax);
}

/// `BCExpandBitmapToEmBox`: the bitmap always spans 0..width and
/// descent..ascent; an empty one becomes a blank of that box.
pub fn expand_to_em_box(bc: &mut BdfChar, xmin: i32, ymin: i32, xmax: i32, ymax: i32) {
    let n = bc.bytes_per_line * bc.rows();
    if !bc.bitmap.iter().take(n).any(|&b| b != 0) {
        bc.bytes_per_line = (xmax - xmin + 1) as usize;
        (bc.xmin, bc.xmax, bc.ymin, bc.ymax) = (xmin, xmax, ymin, ymax);
        bc.bitmap = vec![0; bc.rows() * bc.bytes_per_line];
    } else {
        expand(bc, xmin, ymin);
        expand(bc, xmax, ymax);
    }
}
