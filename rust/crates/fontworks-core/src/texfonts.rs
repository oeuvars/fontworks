//! TeX bitmap fonts, after FontForge's fvimportbdf.c: PK (packed) and GF
//! (generic font) files, and METAFONT sources, which FontForge runs through
//! `mf` (mode=proof, mag=2) and then traces from the GF it makes.

use std::path::Path;

use crate::bitfonts::Strike;
use crate::bitmaps::Bitmap;
use crate::LoadError;

fn err(m: impl Into<String>) -> LoadError {
    LoadError::Io(std::io::Error::other(m.into()))
}

struct R<'a> {
    b: &'a [u8],
    at: usize,
}

impl R<'_> {
    fn u(&mut self, n: usize) -> u32 {
        let v = self.b.get(self.at..self.at + n).map_or(0, |s| s.iter().fold(0u32, |a, b| a << 8 | *b as u32));
        self.at += n;
        v
    }
    fn i(&mut self, n: usize) -> i32 {
        let v = self.u(n);
        let shift = 32 - 8 * n as u32;
        ((v << shift) as i32) >> shift
    }
}

fn char_name(code: u32) -> (String, Option<char>) {
    match char::from_u32(code).filter(|c| !c.is_control()) {
        Some(c) => (crate::agl::name(c).map_or_else(|| format!("uni{:04X}", c as u32), str::to_string), Some(c)),
        None => (format!("char{code}"), None),
    }
}

/// A PK font's glyphs.
pub fn read_pk(b: &[u8], family: &str) -> Option<Strike> {
    let mut r = R { b, at: 0 };
    if r.u(1) != 247 || r.u(1) != 89 {
        return None;
    }
    let k = r.u(1) as usize;
    r.at += k;
    let design = r.u(4) as f64 / (1 << 20) as f64;
    r.u(4);
    let hppp = r.u(4) as f64 / 65536.0;
    r.u(4);
    let ppem = (design * hppp).round() as u16;
    let mut glyphs = Vec::new();
    while r.at < b.len() {
        let flag = r.u(1);
        match flag {
            240..=243 => {
                let n = r.u((flag - 239) as usize) as usize;
                r.at += n;
                continue;
            }
            244 => {
                r.u(4);
                continue;
            }
            245 => break,
            246 => continue,
            _ => {}
        }
        let dyn_f = (flag >> 4) as i32;
        let black_first = flag & 8 != 0;
        let (pl, cc, dx, w, h, hoff, voff, header_end);
        match flag & 7 {
            0..=3 => {
                pl = ((flag & 3) << 8 | r.u(1)) as usize;
                let start = r.at;
                cc = r.u(1);
                r.u(3);
                dx = r.u(1) as i32;
                w = r.u(1) as usize;
                h = r.u(1) as usize;
                hoff = r.i(1);
                voff = r.i(1);
                header_end = r.at;
                r.at = start;
            }
            4..=6 => {
                pl = ((flag & 3) << 16 | r.u(2)) as usize;
                let start = r.at;
                cc = r.u(1);
                r.u(3);
                dx = r.u(2) as i32;
                w = r.u(2) as usize;
                h = r.u(2) as usize;
                hoff = r.i(2);
                voff = r.i(2);
                header_end = r.at;
                r.at = start;
            }
            _ => {
                pl = r.u(4) as usize;
                let start = r.at;
                cc = r.u(4);
                r.u(4);
                dx = (r.u(4) >> 16) as i32;
                r.u(4);
                w = r.u(4) as usize;
                h = r.u(4) as usize;
                hoff = r.i(4);
                voff = r.i(4);
                header_end = r.at;
                r.at = start;
            }
        }
        let end = r.at + pl;
        let raster = b.get(header_end..end.min(b.len()))?;
        let rows = pk_raster(raster, w, h, dyn_f, black_first);
        let (name, c) = char_name(cc);
        glyphs.push((name, c, Bitmap { left: -hoff, top: voff + 1, advance: dx.max(0) as u32, rows }));
        r.at = end;
    }
    let ascent = glyphs.iter().map(|g| g.2.top).max().unwrap_or(ppem as i32);
    let descent = glyphs.iter().map(|g| g.2.height() as i32 - g.2.top).max().unwrap_or(0);
    Some(Strike { ppem, ascent, descent, family: family.to_string(), glyphs, version: String::new() })
}

/// A PK character's pixels: a plain bitmap (dyn_f 14) or packed runs.
fn pk_raster(b: &[u8], w: usize, h: usize, dyn_f: i32, black_first: bool) -> Vec<Vec<bool>> {
    let total = w * h;
    let mut bits = vec![false; total];
    if dyn_f == 14 {
        (0..total).for_each(|i| bits[i] = b.get(i / 8).is_some_and(|v| v & (0x80 >> (i % 8)) != 0));
    } else {
        let mut nyb = 0usize;
        let mut next = || {
            let v = b.get(nyb / 2).map_or(0, |v| if nyb % 2 == 0 { v >> 4 } else { v & 15 });
            nyb += 1;
            v as i32
        };
        // pk_packed_num: 14 sets a repeat count read next, 15 a repeat of one.
        let mut repeat = 0;
        let mut packed = |repeat: &mut i32| -> i32 {
            loop {
                match next() {
                    14 => *repeat = number(next(), &mut next, dyn_f),
                    15 => *repeat = 1,
                    first => return number(first, &mut next, dyn_f),
                }
            }
        };
        let (mut row, mut col) = (0usize, 0usize);
        let mut black = black_first;
        let mut row_bits = vec![false; w];
        while row < h {
            let count = packed(&mut repeat).max(0) as usize;
            let mut left = count;
            while left > 0 && row < h {
                let take = left.min(w - col);
                (col..col + take).for_each(|c| row_bits[c] = black);
                col += take;
                left -= take;
                if col == w {
                    (0..=repeat as usize).for_each(|_| {
                        if row < h {
                            bits[row * w..row * w + w].copy_from_slice(&row_bits);
                            row += 1;
                        }
                    });
                    repeat = 0;
                    col = 0;
                }
            }
            black = !black;
            if count == 0 && row >= h {
                break;
            }
        }
    }
    (0..h).map(|r| bits[r * w..r * w + w].to_vec()).collect()
}

/// A packed number from its first nybble on.
fn number(first: i32, next: &mut dyn FnMut() -> i32, dyn_f: i32) -> i32 {
    if first == 0 {
        // Leading zeros count the extra nybbles of a large number.
        let mut zeros = 1;
        let mut i = next();
        while i == 0 {
            zeros += 1;
            i = next();
        }
        let mut v = i;
        (0..zeros).for_each(|_| v = v * 16 + next());
        v - 15 + (13 - dyn_f) * 16 + dyn_f
    } else if first <= dyn_f {
        first
    } else {
        (first - dyn_f - 1) * 16 + next() + dyn_f + 1
    }
}

/// A GF font's glyphs, found through its postamble's char_loc entries.
pub fn read_gf(b: &[u8], family: &str) -> Option<Strike> {
    // The postamble pointer sits before the trailing 223s and the id byte.
    let mut end = b.len();
    while end > 0 && b[end - 1] == 223 {
        end -= 1;
    }
    if end < 5 || b[end - 1] != 131 {
        return None;
    }
    let mut r = R { b, at: end - 5 };
    let post = r.u(4) as usize;
    let mut r = R { b, at: post };
    if r.u(1) != 248 {
        return None;
    }
    r.u(4);
    let design = r.u(4) as f64 / (1 << 20) as f64;
    r.u(4);
    let hppp = r.u(4) as f64 / 65536.0;
    r.at += 4 * 5;
    let ppem = (design * hppp + 0.5) as u16;
    let mut glyphs = Vec::new();
    loop {
        let (code, dx, to) = match r.u(1) {
            245 => {
                let c = r.u(1);
                let dx = r.i(4) >> 16;
                r.u(4);
                r.u(4);
                (c, dx, r.u(4) as usize)
            }
            246 => {
                let c = r.u(1);
                let dx = r.u(1) as i32;
                r.u(4);
                (c, dx, r.u(4) as usize)
            }
            _ => break,
        };
        if let Some(bitmap) = gf_char(b, to, dx) {
            let (name, c) = char_name(code);
            glyphs.push((name, c, bitmap));
        }
    }
    let ascent = glyphs.iter().map(|g| g.2.top).max().unwrap_or(ppem as i32);
    let descent = glyphs.iter().map(|g| g.2.height() as i32 - g.2.top).max().unwrap_or(0);
    Some(Strike { ppem, ascent, descent, family: family.to_string(), glyphs, version: String::new() })
}

/// One GF character: paint, skip and new_row commands from its boc.
fn gf_char(b: &[u8], at: usize, dx: i32) -> Option<Bitmap> {
    let mut r = R { b, at };
    // Specials before the character.
    loop {
        match b.get(r.at)? {
            244 => r.at += 1,
            243 => r.at += 5,
            239..=242 => {
                let n = (b[r.at] - 238) as usize;
                r.at += 1;
                let len = r.u(n) as usize;
                r.at += len;
            }
            _ => break,
        }
    }
    let (min_c, max_c, min_r, max_r) = match r.u(1) {
        67 => {
            r.u(4);
            r.u(4);
            (r.i(4), r.i(4), r.i(4), r.i(4))
        }
        68 => {
            r.u(1);
            let dm = r.u(1) as i32;
            let max_c = r.u(1) as i32;
            let dn = r.u(1) as i32;
            let max_r = r.u(1) as i32;
            (max_c - dm, max_c, max_r - dn, max_r)
        }
        _ => return None,
    };
    let (w, h) = ((max_c - min_c + 1).max(0) as usize, (max_r - min_r + 1).max(0) as usize);
    let mut rows = vec![vec![false; w]; h];
    let (mut row, mut col, mut black) = (max_r, min_c, false);
    loop {
        let cmd = r.u(1);
        let paint = |rows: &mut Vec<Vec<bool>>, row: i32, col: &mut i32, black: &mut bool, d: i32| {
            if *black && (min_r..=max_r).contains(&row) {
                (0..d).for_each(|k| {
                    let c = *col + k - min_c;
                    if (0..w as i32).contains(&c) {
                        rows[(max_r - row) as usize][c as usize] = true;
                    }
                });
            }
            *col += d;
            *black = !*black;
        };
        match cmd {
            0..=63 => paint(&mut rows, row, &mut col, &mut black, cmd as i32),
            64..=66 => {
                let d = r.u((cmd - 63) as usize) as i32;
                paint(&mut rows, row, &mut col, &mut black, d);
            }
            69 => break,
            70..=73 => {
                let k = if cmd == 70 { 0 } else { r.u((cmd - 70) as usize) as i32 };
                row -= k + 1;
                col = min_c;
                black = false;
            }
            74..=238 => {
                row -= 1;
                col = min_c + (cmd - 74) as i32;
                black = true;
            }
            239..=242 => {
                let len = r.u((cmd - 238) as usize) as usize;
                r.at += len;
            }
            243 => r.at += 4,
            244 => {}
            _ => return None,
        }
        if r.at >= b.len() {
            break;
        }
    }
    Some(Bitmap { left: min_c, top: max_r + 1, advance: dx.max(0) as u32, rows })
}

fn family_of(path: &Path) -> String {
    path.file_name().map_or_else(String::new, |n| n.to_string_lossy().chars().take_while(char::is_ascii_alphabetic).collect())
}

pub fn load_pk(path: &Path) -> Result<crate::Font, LoadError> {
    let s = read_pk(&std::fs::read(path)?, &family_of(path)).ok_or_else(|| err("not a PK font"))?;
    crate::bitfonts::to_font(vec![s], path)
}

pub fn load_gf(path: &Path) -> Result<crate::Font, LoadError> {
    let s = read_gf(&std::fs::read(path)?, &family_of(path)).ok_or_else(|| err("not a GF font"))?;
    crate::bitfonts::to_font(vec![s], path)
}

/// A METAFONT source: `mf` (from $MF or PATH) runs in a scratch folder with
/// FontForge's arguments, and each character of the GF it writes is traced
/// into outlines.
pub fn load_mf(path: &Path) -> Result<crate::Font, LoadError> {
    let mf = std::env::var_os("MF").map(std::path::PathBuf::from).or_else(|| std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join("mf")).find(|p| p.is_file())));
    let mf = mf.ok_or_else(|| err("Can't find mf, METAFONT, which is part of TeX (https://tug.org); set MF to its path"))?;
    let dir = std::env::temp_dir().join(format!("fontworks-mf-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let source = std::fs::canonicalize(path)?;
    let status = std::process::Command::new(mf).current_dir(&dir).arg(format!("\\scrollmode; mode=proof; mag=2; input {}", source.display())).stdout(std::process::Stdio::null()).status()?;
    let gf = std::fs::read_dir(&dir)?.filter_map(|e| e.ok()).map(|e| e.path()).find(|p| p.to_string_lossy().ends_with("gf"));
    let gf = gf.ok_or_else(|| err(format!("mf made no GF file ({status})")))?;
    let strike = read_gf(&std::fs::read(&gf)?, &family_of(path)).ok_or_else(|| err("mf's GF file could not be read"))?;
    let _ = std::fs::remove_dir_all(&dir);
    traced(strike, path)
}

/// A font whose outlines are traced from a strike's pixels.
fn traced(strike: Strike, path: &Path) -> Result<crate::Font, LoadError> {
    let mut font = crate::bitfonts::to_font(vec![strike.clone()], path)?;
    let unit = font.metrics.units_per_em / strike.ppem.max(1) as f32;
    strike.glyphs.iter().for_each(|(name, _, b)| {
        if let Some(i) = font.index_of(name) {
            let t = [unit, 0.0, 0.0, unit, b.left as f32 * unit, (b.top - b.height() as i32) as f32 * unit];
            if let Ok(c) = crate::autotrace::trace_rows(&b.rows, t, false) {
                font.glyphs[i].contours = c;
            }
        }
    });
    Ok(font)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pk_and_gf_characters_decode() {
        // GF: one character, code 65, a 3x2 block (rows 1..0, columns 0..2):
        // paint 0 switches to black, then a run of 3, a new row, a run of 3.
        let mut gf = vec![247, 131, 0];
        let boc = gf.len();
        gf.extend([68, 65, 2, 2, 1, 1]);
        gf.extend([0, 3, 74, 3, 69]);
        let post = gf.len();
        gf.push(248);
        gf.extend(0u32.to_be_bytes());
        gf.extend((10u32 << 20).to_be_bytes());
        gf.extend(0u32.to_be_bytes());
        gf.extend((65536u32 * 2).to_be_bytes());
        gf.extend((65536u32 * 2).to_be_bytes());
        gf.extend([0u8; 16]);
        gf.extend([246, 65, 4]);
        gf.extend(0u32.to_be_bytes());
        gf.extend((boc as u32).to_be_bytes());
        gf.push(249);
        gf.extend((post as u32).to_be_bytes());
        gf.extend([131, 223, 223, 223, 223]);
        let s = read_gf(&gf, "t").unwrap();
        assert_eq!(s.ppem, 20);
        let a = s.glyph('A').unwrap();
        assert_eq!((a.left, a.top, a.advance, a.rows.clone()), (0, 2, 4, vec![vec![true, true, true], vec![true, true, true]]));
        // PK: the same block as a dyn_f 14 bitmap (short form).
        let mut pk = vec![247, 89, 0];
        pk.extend((10u32 << 20).to_be_bytes());
        pk.extend(0u32.to_be_bytes());
        pk.extend((65536u32 * 2).to_be_bytes());
        pk.extend((65536u32 * 2).to_be_bytes());
        let body = [65u8, 0, 0, 0, 4, 3, 2, 0, 1, 0b1111_1100];
        pk.push(14 << 4);
        pk.push(body.len() as u8);
        pk.extend(body);
        pk.push(245);
        let p = read_pk(&pk, "t").unwrap();
        assert_eq!(p.glyph('A').map(|b| (b.left, b.top, b.advance, b.rows.clone())), Some((0, 2, 4, vec![vec![true, true, true], vec![true, true, true]])));
        // Packed runs: dyn_f 1, black first; 6 black, then the end.
        assert_eq!(pk_raster(&[0x24], 3, 2, 1, true), vec![vec![true, true, true], vec![true, true, true]]);
        // Tracing the strike gives the block's outline.
        let font = traced(s, Path::new("t.gf")).unwrap();
        assert_eq!(font.glyph("A").unwrap().contours.len(), 1);
    }
}
