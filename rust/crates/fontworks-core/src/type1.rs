//! PostScript Type 1 fonts (`.pfb` and `.pfa`): the clear-text header, the
//! eexec-encrypted private dictionary, and its charstrings run into cubic
//! outlines. Flex becomes its two curves, `seac` accented glyphs become a
//! base and an accent component, and stem hints are kept per glyph.

use std::path::Path;

use crate::font::{Component, Font, Format, Glyph, Source};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::outline::{Contour, Point, PointType};
use crate::LoadError;

fn err(msg: &str) -> LoadError {
    LoadError::Io(std::io::Error::other(msg.to_string()))
}

/// Splits a font into its clear text and its still-encrypted private part.
fn segments(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    if data.first() == Some(&0x80) {
        // PFB: 0x80, a type (1 text, 2 binary, 3 end), a little-endian length.
        let (mut text, mut binary, mut at) = (Vec::new(), Vec::new(), 0);
        while at + 6 <= data.len() && data[at] == 0x80 && data[at + 1] != 3 {
            let len = u32::from_le_bytes(data[at + 2..at + 6].try_into().ok()?) as usize;
            let body = data.get(at + 6..at + 6 + len)?;
            if data[at + 1] == 1 && binary.is_empty() { text.extend_from_slice(body) } else if data[at + 1] == 2 { binary.extend_from_slice(body) }
            at += 6 + len;
        }
        return Some((text, binary));
    }
    // PFA: text, `eexec`, then hex digits up to the trailing zeros.
    let start = find(data, b"eexec", 0)? + 5;
    let rest = &data[start..];
    let digits: Vec<u8> = rest.iter().copied().filter(u8::is_ascii_hexdigit).collect();
    let bytes = (0..digits.len() / 2).filter_map(|i| u8::from_str_radix(std::str::from_utf8(&digits[i * 2..i * 2 + 2]).ok()?, 16).ok()).collect();
    Some((data[..start].to_vec(), bytes))
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

fn decrypt(data: &[u8], key: u16, skip: usize) -> Vec<u8> {
    let mut r = key;
    let plain: Vec<u8> = data
        .iter()
        .map(|&c| {
            let p = c ^ (r >> 8) as u8;
            r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
            p
        })
        .collect();
    plain.get(skip..).map(<[u8]>::to_vec).unwrap_or_default()
}

/// A cursor over PostScript tokens in the decrypted private dictionary.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn space(&mut self) {
        while self.data.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }
    fn token(&mut self) -> &str {
        self.space();
        let start = self.at;
        while self.data.get(self.at).is_some_and(|b| !b.is_ascii_whitespace()) {
            self.at += 1;
        }
        std::str::from_utf8(&self.data[start..self.at]).unwrap_or("")
    }
    fn int(&mut self) -> Option<usize> {
        self.token().parse().ok()
    }
    /// `len RD <bytes>`: the length, the read token, one space, the bytes.
    fn binary(&mut self) -> Option<&[u8]> {
        let len = self.int()?;
        self.token();
        let start = self.at + 1;
        self.at = start + len;
        self.data.get(start..self.at)
    }
}

/// Runs charstrings into one glyph's outline.
/// Every glyph but `.notdef` has its width set (PSCharStringToSplines).
fn notdef_width(name: &str) -> std::collections::BTreeMap<String, plist::Value> {
    let mut lib = std::collections::BTreeMap::new();
    if name == ".notdef" {
        lib.insert(format!("{}widthset", crate::ufo::ATTR_PREFIX), plist::Value::Boolean(false));
    }
    lib
}

/// HintCleanup (autohint.c): a negative width runs back from its start
/// and makes a ghost (kept here with its width negative); then the hints
/// sort by start and width, and exact repeats go.
fn hint_cleanup(raw: &[(f64, f64)]) -> Vec<(f32, f32)> {
    let mut list: Vec<(f64, f64, bool)> = raw.iter().map(|&(s, w)| if w < 0.0 { (s + w, -w, true) } else { (s, w, false) }).collect();
    list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    list.dedup_by(|b, a| a.0 == b.0 && a.1 == b.1);
    list.into_iter().map(|(s, w, ghost)| (s as f32, if ghost { -w as f32 } else { w as f32 })).collect()
}

/// The current point after each step, to 1/1024 as psread.c keeps it.
fn trim(v: f64) -> f64 {
    (v * 1024.0).round_ties_even() / 1024.0
}

struct Machine<'a> {
    subrs: &'a [Vec<u8>],
    stack: Vec<f64>,
    ps: Vec<f64>,
    x: f64,
    y: f64,
    advance: f64,
    contours: Vec<Contour>,
    current: Vec<Point>,
    flex: Option<Vec<(f64, f64)>>,
    seac: Option<(f64, f64, f64, usize, usize)>,
    /// Hints as the charstring gives them, before HintCleanup.
    raw_h: Vec<(f64, f64)>,
    raw_v: Vec<(f64, f64)>,
    /// Left sidebearing point from `hsbw`/`sbw`; vstems are relative to it.
    lsb: f64,
    ops: usize,
}

impl Machine<'_> {
    /// Ends the path; `closepath` (psread.c) closes it: a last point within
    /// .05 of the first is dropped, the control before it moved by the
    /// difference, else a line closes it. A path never closed stays open,
    /// and a moveto alone is a path of its one point.
    fn finish(&mut self, closed: bool) {
        let mut pts = std::mem::take(&mut self.current);
        if pts.is_empty() {
            return;
        }
        if closed && pts.len() > 1 {
            let (first, last) = (pts[0], pts[pts.len() - 1]);
            if (first.x as f64 - last.x as f64).abs() <= 0.05 && (first.y as f64 - last.y as f64).abs() <= 0.05 {
                pts.pop();
                let n = pts.len();
                if n > 1 && !pts[n - 1].on_curve() {
                    pts[n - 1].x += first.x - last.x;
                    pts[n - 1].y += first.y - last.y;
                }
                pts[0].typ = last.typ;
            } else {
                pts[0].typ = PointType::Line;
            }
        }
        self.contours.push(Contour { points: pts });
    }

    fn line(&mut self, dx: f64, dy: f64) {
        (self.x, self.y) = (trim(self.x + dx), trim(self.y + dy));
        self.current.push(Point::new(self.x as f32, self.y as f32, PointType::Line));
    }

    fn curve(&mut self, d: [f64; 6]) {
        let (x0, y0) = (self.x, self.y);
        let (x1, y1) = (trim(self.x + d[0]), trim(self.y + d[1]));
        let (x2, y2) = (trim(x1 + d[2]), trim(y1 + d[3]));
        (self.x, self.y) = (trim(x2 + d[4]), trim(y2 + d[5]));
        // Controls on their own points make a line (nonextcp, noprevcp).
        if (x1, y1) == (x0, y0) && (x2, y2) == (self.x, self.y) {
            self.current.push(Point::new(self.x as f32, self.y as f32, PointType::Line));
            return;
        }
        self.current.extend([Point::new(x1 as f32, y1 as f32, PointType::OffCurve), Point::new(x2 as f32, y2 as f32, PointType::OffCurve), Point::new(self.x as f32, self.y as f32, PointType::Curve)]);
    }

    /// A curve to `to` from `from`; controls on their own points make a
    /// line (nonextcp, noprevcp).
    fn curve_to(&mut self, from: Option<(f64, f64)>, c1: (f64, f64), c2: (f64, f64), to: (f64, f64)) {
        if from == Some(c1) && c2 == to {
            self.current.push(Point::new(to.0 as f32, to.1 as f32, PointType::Line));
            return;
        }
        self.current.extend([
            Point::new(c1.0 as f32, c1.1 as f32, PointType::OffCurve),
            Point::new(c2.0 as f32, c2.1 as f32, PointType::OffCurve),
            Point::new(to.0 as f32, to.1 as f32, PointType::Curve),
        ]);
    }

    fn move_to(&mut self, dx: f64, dy: f64) {
        (self.x, self.y) = (trim(self.x + dx), trim(self.y + dy));
        if let Some(points) = &mut self.flex {
            points.push((self.x, self.y));
            return;
        }
        self.finish(false);
        self.current.push(Point::new(self.x as f32, self.y as f32, PointType::Move));
    }

    /// Returns true at `endchar` or `seac`.
    fn run(&mut self, code: &[u8], depth: usize) -> bool {
        let mut i = 0;
        while i < code.len() {
            self.ops += 1;
            if self.ops > 100_000 || depth > 10 {
                return true;
            }
            let v = code[i] as i32;
            i += 1;
            if v >= 32 {
                let n = match v {
                    32..=246 => v - 139,
                    247..=250 => (v - 247) * 256 + *code.get(i).unwrap_or(&0) as i32 + 108,
                    251..=254 => -(v - 251) * 256 - *code.get(i).unwrap_or(&0) as i32 - 108,
                    _ => code.get(i..i + 4).map_or(0, |b| i32::from_be_bytes([b[0], b[1], b[2], b[3]])),
                };
                i += match v {
                    32..=246 => 0,
                    247..=254 => 1,
                    _ => 4,
                };
                self.stack.push(n as f64);
                continue;
            }
            let op = if v == 12 {
                i += 1;
                100 + *code.get(i - 1).unwrap_or(&0) as i32
            } else {
                v
            };
            let s = std::mem::take(&mut self.stack);
            let a = |k: usize| s.get(k).copied().unwrap_or(0.0);
            match op {
                // lsidebearing is an int16 in FontForge (truncated); the
                // current point keeps the exact value.
                13 => {
                    (self.x, self.y, self.advance, self.lsb) = (a(0), 0.0, a(1), a(0).trunc());
                }
                107 => {
                    (self.x, self.y, self.advance, self.lsb) = (a(0), a(1), a(2), a(0).trunc());
                }
                1 => self.raw_h.push((a(0), a(1))),
                3 => self.raw_v.push((self.lsb + a(0), a(1))),
                102 => (0..3).for_each(|k| self.raw_h.push((a(2 * k), a(2 * k + 1)))),
                101 => (0..3).for_each(|k| self.raw_v.push((self.lsb + a(2 * k), a(2 * k + 1)))),
                21 => self.move_to(a(0), a(1)),
                22 => self.move_to(a(0), 0.0),
                4 => self.move_to(0.0, a(0)),
                5 => self.line(a(0), a(1)),
                6 => self.line(a(0), 0.0),
                7 => self.line(0.0, a(0)),
                8 => self.curve([a(0), a(1), a(2), a(3), a(4), a(5)]),
                30 => self.curve([0.0, a(0), a(1), a(2), a(3), 0.0]),
                31 => self.curve([a(0), 0.0, a(1), a(2), 0.0, a(3)]),
                9 => self.finish(true),
                10 => {
                    let n = s.last().copied().unwrap_or(-1.0);
                    self.stack = s[..s.len().saturating_sub(1)].to_vec();
                    if let Some(sub) = (n >= 0.0).then(|| self.subrs.get(n as usize)).flatten() {
                        if self.run(sub, depth + 1) {
                            return true;
                        }
                    }
                }
                11 => {
                    self.stack = s;
                    return false;
                }
                14 => {
                    self.finish(false);
                    return true;
                }
                106 => {
                    self.seac = Some((a(0), a(1), a(2), a(3) as usize, a(4) as usize));
                    return true;
                }
                112 => {
                    let mut s = s;
                    let b = s.pop().unwrap_or(1.0);
                    let top = s.pop().unwrap_or(0.0);
                    s.push(if b == 0.0 { 0.0 } else { top / b });
                    self.stack = s;
                }
                116 => {
                    // othersubr# nargs callothersubr, with the arguments below.
                    let mut s = s;
                    let which = s.pop().unwrap_or(-1.0) as i32;
                    let n = (s.pop().unwrap_or(0.0).max(0.0) as usize).min(s.len());
                    let args = s.split_off(s.len() - n);
                    self.stack = s;
                    match which {
                        1 => self.flex = Some(Vec::new()),
                        0 => {
                            let points = self.flex.take().unwrap_or_default();
                            if points.len() == 7 {
                                let p = &points[1..];
                                let start = self.current.iter().rev().find(|q| q.on_curve()).map(|q| (q.x as f64, q.y as f64));
                                self.curve_to(start, p[0], p[1], p[2]);
                                self.curve_to(Some(p[2]), p[3], p[4], p[5]);
                            } else {
                                points.iter().skip(1).for_each(|&(x, y)| self.current.push(Point::new(x as f32, y as f32, PointType::Line)));
                            }
                            self.ps = vec![self.y, self.x];
                        }
                        2 => {}
                        _ => self.ps = args.into_iter().rev().collect(),
                    }
                }
                117 => {
                    self.stack = s;
                    let v = self.ps.pop().unwrap_or(0.0);
                    self.stack.push(v);
                }
                133 => (self.x, self.y) = (a(0), a(1)),
                // Hints and dot sections.
                _ => {}
            }
        }
        false
    }
}

/// Reads a Type 1 font into cubic outlines.
/// A Type 1 font from `.pfa`/`.pfb` bytes (also from Mac POST resources).
pub fn load_data(path: &Path, data: &[u8]) -> Result<Font, LoadError> {
    let data = data.to_vec();
    let (text, encrypted) = segments(&data).ok_or_else(|| err("not a Type 1 font"))?;
    let text = String::from_utf8_lossy(&text).into_owned();
    if !text.starts_with("%!") {
        return Err(err("not a Type 1 font"));
    }
    let string = |key: &str| {
        let at = text.find(key)? + key.len();
        let rest = text[at..].trim_start();
        Some(match rest.strip_prefix('(') {
            Some(s) => s[..s.find(')')?].to_string(),
            None => rest.trim_start_matches('/').split_whitespace().next()?.to_string(),
        })
    };
    let numbers = |key: &str| -> Vec<f32> {
        text.find(key).map_or(Vec::new(), |at| {
            let rest = &text[at + key.len()..];
            let open = rest.find(['[', '{']).unwrap_or(0);
            let close = rest.find([']', '}']).unwrap_or(0);
            rest.get(open + 1..close).map_or(Vec::new(), |s| s.split_whitespace().filter_map(|t| t.parse().ok()).collect())
        })
    };
    let private = decrypt(&encrypted, 55665, 4);
    let mut r = Reader { data: &private, at: 0 };
    let len_iv = find(&private, b"/lenIV", 0).and_then(|at| {
        r.at = at + 6;
        r.token().parse::<i32>().ok()
    });
    let charstring = |code: &[u8]| match len_iv {
        Some(n) if n < 0 => code.to_vec(),
        n => decrypt(code, 4330, n.unwrap_or(4) as usize),
    };
    let mut subrs: Vec<Vec<u8>> = Vec::new();
    if let Some(at) = find(&private, b"/Subrs", 0) {
        r.at = at + 6;
        let count = r.int().unwrap_or(0);
        subrs = vec![Vec::new(); count];
        (0..count).for_each(|_| {
            let Some(at) = find(&private, b"dup", r.at) else { return };
            r.at = at + 3;
            if let (Some(i), Some(code)) = (r.int(), r.binary().map(<[u8]>::to_vec)) {
                if i < count {
                    subrs[i] = charstring(&code);
                }
            }
        });
    }
    let at = find(&private, b"/CharStrings", r.at).or_else(|| find(&private, b"/CharStrings", 0)).ok_or_else(|| err("the font has no CharStrings"))?;
    r.at = at + 12;
    let count = r.int().unwrap_or(0);
    r.at = find(&private, b"begin", r.at).map_or(r.at, |b| b + 5);
    let mut programs: Vec<(String, Vec<u8>)> = Vec::new();
    while programs.len() < count {
        let name = r.token().to_string();
        let Some(name) = name.strip_prefix('/') else { break };
        let Some(code) = r.binary().map(<[u8]>::to_vec) else { break };
        r.token();
        programs.push((name.to_string(), charstring(&code)));
    }
    if programs.is_empty() {
        return Err(err("the font has no glyphs"));
    }

    let glyphs: Vec<Glyph> = programs
        .iter()
        .map(|(name, code)| {
            let mut m = Machine { subrs: &subrs, stack: Vec::new(), ps: Vec::new(), x: 0.0, y: 0.0, advance: 0.0, contours: Vec::new(), current: Vec::new(), flex: None, seac: None, raw_h: Vec::new(), raw_v: Vec::new(), lsb: 0.0, ops: 0 };
            m.run(code, 0);
            m.finish(false);
            // seac draws a StandardEncoding base and accent, the accent's
            // origin at (adx - (asb - lsb), ady), lsb being this glyph's
            // left sidebearing (psread.c).
            let lsb = m.lsb;
            let components = m.seac.map_or(Vec::new(), |(asb, adx, ady, base, accent)| {
                [(base, 0.0, 0.0), (accent, adx - (asb - lsb), ady)]
                    .into_iter()
                    .filter_map(|(code, dx, dy)| Some(Component { base: crate::agl::standard_encoding(code)?.to_string(), transform: [1.0, 0.0, 0.0, 1.0, dx as f32, dy as f32] }))
                    .collect()
            });
            // The width is an int16 in FontForge: C truncates it.
            Glyph { name: name.clone(), unicodes: crate::agl::unicode(name).into_iter().collect(), advance: m.advance.trunc() as f32, contours: {
                // FontForge reverses PostScript outlines to its TrueType direction (psread.c).
                let mut cs = m.contours;
                cs.iter_mut().for_each(crate::problems::reverse_keeping_start);
                cs
            }, components, stems: crate::pshints::Stems { h: hint_cleanup(&m.raw_h), v: hint_cleanup(&m.raw_v) }, lib: notdef_width(name), ..Default::default() }
        })
        .collect();

    let matrix = numbers("/FontMatrix");
    let upm = matrix.first().filter(|s| **s > 0.0).map_or(1000.0, |s| (1.0 / s).round());
    let bbox = numbers("/FontBBox");
    let family = string("/FamilyName").or_else(|| string("/FontName")).unwrap_or_else(|| path.file_stem().map_or("Type 1".into(), |s| s.to_string_lossy().into_owned()));
    let weight = string("/Weight").unwrap_or_else(|| "Regular".into());
    // Hint values live in the decrypted private dictionary.
    let private_numbers = |key: &str| -> Vec<f32> {
        find(&private, key.as_bytes(), 0).map_or(Vec::new(), |at| {
            let rest = &private[at + key.len()..];
            let open = rest.iter().position(|b| *b == b'[' || *b == b'{');
            let close = rest.iter().position(|b| *b == b']' || *b == b'}');
            match (open, close) {
                (Some(o), Some(c)) if o < c && rest[..o].iter().all(u8::is_ascii_whitespace) => {
                    String::from_utf8_lossy(&rest[o + 1..c]).split_whitespace().filter_map(|t| t.parse().ok()).collect()
                }
                _ => Vec::new(),
            }
        })
    };
    let ps = crate::pshints::PsHints {
        blue_values: private_numbers("/BlueValues"),
        other_blues: private_numbers("/OtherBlues"),
        stem_snap_h: { let v = private_numbers("/StemSnapH"); if v.is_empty() { private_numbers("/StdHW") } else { v } },
        stem_snap_v: { let v = private_numbers("/StemSnapV"); if v.is_empty() { private_numbers("/StdVW") } else { v } },
    };
    let mut font = Font::new(Info::default(), String::new(), glyphs, path.to_path_buf(), Format::Sfd, Source::Imported, Kerning::default());
    let top = |name: &str| font.index_of(name).and_then(|i| font.bounds(i)).map(|b| b.3);
    let (ascent, descent) = (bbox.get(3).copied().unwrap_or(upm * 0.8), bbox.get(1).copied().unwrap_or(-upm * 0.2));
    let info = Info {
        family,
        style: if weight == "Medium" || weight == "Book" || weight == "Roman" { "Regular".into() } else { weight },
        version: string("/version").unwrap_or_else(|| "1.000".into()),
        copyright: string("/Notice").unwrap_or_default(),
        weight_class: 400.0,
        units_per_em: upm,
        typo_ascender: ascent,
        typo_descender: descent,
        hhea_ascender: ascent,
        hhea_descender: descent,
        win_ascent: ascent,
        win_descent: -descent,
        cap_height: top("H").unwrap_or(ascent * 0.9),
        x_height: top("x").unwrap_or(ascent * 0.6),
        italic_angle: numbers("/ItalicAngle").first().copied().unwrap_or(0.0),
        ps,
        ..Default::default()
    };
    font.set_info(info);
    font.mm = crate::mm::from_type1(&font, &data).map(Box::new);
    Ok(font)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/");

    #[test]
    fn type1_fonts_open_with_outlines() {
        let font = crate::open(Path::new(&format!("{FONTS}n019003l.pfb"))).unwrap();
        assert!(font.glyphs.len() > 300, "{} glyphs", font.glyphs.len());
        assert_eq!(font.info.units_per_em, 1000.0);
        let o = font.index_of_char('o').unwrap();
        assert_eq!(font.glyphs[o].contours.len(), 2, "o has a counter");
        // Hint values come from the private dictionary.
        assert!(font.info.ps.blue_values.len() >= 4 && font.info.ps.blue_values[1] == 0.0, "{:?}", font.info.ps);
        assert!(!font.info.ps.stem_snap_v.is_empty());
        assert!(font.glyphs[o].advance > 400.0 && font.glyphs[o].advance < 700.0);
        let b = font.bounds(font.index_of_char('H').unwrap()).unwrap();
        assert!((650.0..800.0).contains(&b.3), "cap height {}", b.3);
        // Accented glyphs come in as a base and an accent.
        let aacute = font.glyph("aacute").unwrap();
        assert!(aacute.contours.len() + aacute.components.len() >= 2);
        // Every font in the test set opens with outlines.
        // The test set's ecrm1000.pfb is damaged on purpose (a 0x81 marker).
        assert!(crate::open(Path::new(&format!("{FONTS}ecrm1000.pfb"))).is_err());
        ["cmbsy10.pfb", "feta20.pfb"].iter().for_each(|f| {
            let font = crate::open(Path::new(&format!("{FONTS}{f}"))).unwrap();
            assert!(font.glyphs.iter().filter(|g| !g.contours.is_empty()).count() > 20, "{f}");
        });
    }
}
