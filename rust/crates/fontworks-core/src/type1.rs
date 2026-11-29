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

/// HintCleanup (autohint.c): a negative width runs back from its start and
/// makes a ghost; the hints sort by start and width and exact repeats go.
/// Then HintsRenumber: the hints are numbered in order, h then v, and the
/// mapping from the charstring's numbers is returned for the masks.
fn hint_cleanup_numbered(h: &[(f64, f64, u32)], v: &[(f64, f64, u32)]) -> (Vec<(f64, f64, bool)>, Vec<(f64, f64, bool)>, Vec<u32>) {
    let clean = |raw: &[(f64, f64, u32)]| {
        let mut list: Vec<(f64, f64, bool, u32)> = raw.iter().map(|&(s, w, n)| if w < 0.0 { (s + w, -w, true, n) } else { (s, w, false, n) }).collect();
        list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        list.dedup_by(|b, a| a.0 == b.0 && a.1 == b.1 && a.3 == b.3);
        list
    };
    let (h, v) = (clean(h), clean(v));
    let mut mapping: Vec<u32> = (0..96).collect();
    let mut i = 0u32;
    h.iter().chain(v.iter()).for_each(|s| {
        if s.3 < 96 && i < 96 {
            mapping[s.3 as usize] = i;
            i += 1;
        }
    });
    let strip = |l: Vec<(f64, f64, bool, u32)>| l.into_iter().map(|(s, w, g, _)| (s, w, g)).collect();
    (strip(h), strip(v), mapping)
}

/// The hint lists and point masks as the glyph lib keeps an SFD's
/// (`splinesave::stash_sfd`), the masks renumbered (RemapHintMask).
fn hint_stash(h: &[(f64, f64, bool)], v: &[(f64, f64, bool)], masks: &[(usize, usize, u128)], mapping: &[u32], shape: &[usize]) -> Option<plist::Value> {
    use plist::Value;
    if h.is_empty() && v.is_empty() && masks.is_empty() {
        return None;
    }
    let list = |l: &[(f64, f64, bool)]| Value::Array(l.iter().map(|s| Value::Array(vec![Value::Real(s.0), Value::Real(s.1), Value::Boolean(s.2), Value::Array(Vec::new())])).collect());
    let hex = |m: u128| {
        let mut bytes = [0u8; 12];
        (0..96).filter(|n| m >> n & 1 == 1).for_each(|n| {
            let to = mapping[n] as usize;
            bytes[to >> 3] |= 0x80 >> (to & 7);
        });
        let last = bytes.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
        bytes[..last.max(1)].iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let mut d = plist::Dictionary::new();
    d.insert("h".into(), list(h));
    d.insert("v".into(), list(v));
    d.insert("counters".into(), Value::Array(Vec::new()));
    d.insert("masks".into(), Value::Array(masks.iter().map(|&(c, k, m)| Value::Array(vec![Value::Integer((c as i64).into()), Value::Integer((k as i64).into()), Value::String(hex(m))])).collect()));
    d.insert("shape".into(), Value::Array(shape.iter().map(|&n| Value::Integer((n as i64).into())).collect()));
    Some(Value::Dictionary(d))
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
    /// Hints as the charstring gives them, before HintCleanup: the
    /// glyph's lists (ret->hstem), then the group being declared (activeh).
    raw_h: Vec<(f64, f64, u32)>,
    raw_v: Vec<(f64, f64, u32)>,
    active_h: Vec<(f64, f64, u32)>,
    active_v: Vec<(f64, f64, u32)>,
    hint_cnt: u32,
    /// The mask the next point takes (pending_hm), and the masks points
    /// took: (contour, on-curve point, mask).
    pending: Option<u128>,
    masks: Vec<(usize, usize, u128)>,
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
                // The last point goes, with its mask.
                let (c, k) = (self.contours.len(), pts.iter().filter(|p| p.on_curve()).count() - 1);
                self.masks.retain(|m| !(m.0 == c && m.1 == k));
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

    /// A hint: the number of the same hint already in the glyph's lists
    /// (SameH), else the next; its bit goes in the pending mask.
    fn hint(&mut self, horizontal: bool, start: f64, width: f64) {
        let merged = if horizontal { &self.raw_h } else { &self.raw_v };
        let num = match merged.iter().find(|h| h.0 == start && h.1 == width) {
            Some(h) => h.2,
            None => {
                self.hint_cnt += 1;
                self.hint_cnt - 1
            }
        };
        if horizontal { &mut self.active_h } else { &mut self.active_v }.push((start, width, num));
        if num < 96 {
            *self.pending.get_or_insert(0) |= 1u128 << num;
        }
    }

    /// HintsAppend: the group joins the glyph's lists.
    fn merge_hints(&mut self) {
        let (h, v) = (std::mem::take(&mut self.active_h), std::mem::take(&mut self.active_v));
        self.raw_h.extend(h);
        self.raw_v.extend(v);
    }

    /// The point about to be added takes the pending mask.
    fn mark_point(&mut self) {
        if let Some(m) = self.pending.take() {
            let at = self.current.iter().filter(|p| p.on_curve()).count();
            self.masks.push((self.contours.len(), at, m));
        }
    }

    fn line(&mut self, dx: f64, dy: f64) {
        self.mark_point();
        (self.x, self.y) = (trim(self.x + dx), trim(self.y + dy));
        self.current.push(Point::new(self.x as f64, self.y as f64, PointType::Line));
    }

    fn curve(&mut self, d: [f64; 6]) {
        self.mark_point();
        let (x0, y0) = (self.x, self.y);
        let (x1, y1) = (trim(self.x + d[0]), trim(self.y + d[1]));
        let (x2, y2) = (trim(x1 + d[2]), trim(y1 + d[3]));
        (self.x, self.y) = (trim(x2 + d[4]), trim(y2 + d[5]));
        // Controls on their own points make a line (nonextcp, noprevcp).
        if (x1, y1) == (x0, y0) && (x2, y2) == (self.x, self.y) {
            self.current.push(Point::new(self.x as f64, self.y as f64, PointType::Line));
            return;
        }
        self.current.extend([Point::new(x1 as f64, y1 as f64, PointType::OffCurve), Point::new(x2 as f64, y2 as f64, PointType::OffCurve), Point::new(self.x as f64, self.y as f64, PointType::Curve)]);
    }

    /// A curve to `to` from `from`; controls on their own points make a
    /// line (nonextcp, noprevcp).
    fn curve_to(&mut self, from: Option<(f64, f64)>, c1: (f64, f64), c2: (f64, f64), to: (f64, f64)) {
        self.mark_point();
        if from == Some(c1) && c2 == to {
            self.current.push(Point::new(to.0 as f64, to.1 as f64, PointType::Line));
            return;
        }
        self.current.extend([
            Point::new(c1.0 as f64, c1.1 as f64, PointType::OffCurve),
            Point::new(c2.0 as f64, c2.1 as f64, PointType::OffCurve),
            Point::new(to.0 as f64, to.1 as f64, PointType::Curve),
        ]);
    }

    fn move_to(&mut self, dx: f64, dy: f64) {
        (self.x, self.y) = (trim(self.x + dx), trim(self.y + dy));
        if let Some(points) = &mut self.flex {
            points.push((self.x, self.y));
            // The flex moveto's own point takes the pending mask, and goes.
            self.pending = None;
            return;
        }
        self.finish(false);
        self.mark_point();
        self.current.push(Point::new(self.x as f64, self.y as f64, PointType::Move));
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
                1 => self.hint(true, a(0), a(1)),
                3 => self.hint(false, self.lsb + a(0), a(1)),
                102 => (0..3).for_each(|k| self.hint(true, a(2 * k), a(2 * k + 1))),
                101 => (0..3).for_each(|k| self.hint(false, self.lsb + a(2 * k), a(2 * k + 1))),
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
                                points.iter().skip(1).for_each(|&(x, y)| self.current.push(Point::new(x as f64, y as f64, PointType::Line)));
                            }
                            self.ps = vec![self.y, self.x];
                        }
                        2 => {}
                        // Hint replacement: the declared group joins the lists.
                        3 => {
                            self.merge_hints();
                            self.ps = args.into_iter().rev().collect();
                        }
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
    let numbers = |key: &str| -> Vec<f64> {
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
            let mut m = Machine { subrs: &subrs, stack: Vec::new(), ps: Vec::new(), x: 0.0, y: 0.0, advance: 0.0, contours: Vec::new(), current: Vec::new(), flex: None, seac: None, raw_h: Vec::new(), raw_v: Vec::new(), active_h: Vec::new(), active_v: Vec::new(), hint_cnt: 0, pending: None, masks: Vec::new(), lsb: 0.0, ops: 0 };
            m.run(code, 0);
            m.finish(false);
            // seac draws a StandardEncoding base and accent, the accent's
            // origin at (adx - (asb - lsb), ady), lsb being this glyph's
            // left sidebearing (psread.c).
            let lsb = m.lsb;
            let components = m.seac.map_or(Vec::new(), |(asb, adx, ady, base, accent)| {
                [(base, 0.0, 0.0), (accent, adx - (asb - lsb), ady)]
                    .into_iter()
                    .filter_map(|(code, dx, dy)| Some(Component { base: crate::agl::standard_encoding(code)?.to_string(), transform: [1.0, 0.0, 0.0, 1.0, dx as f64, dy as f64] }))
                    .collect()
            });
            // The width is an int16 in FontForge: C truncates it.
            m.merge_hints();
            // Paths never closed are closed at the end (PSCharStringToSplines).
            let mut cs = std::mem::take(&mut m.contours);
            cs.iter_mut().filter(|c| !c.points.is_empty() && c.points[0].typ == PointType::Move).for_each(|c| c.points[0].typ = PointType::Line);
            // FontForge reverses PostScript outlines to its TrueType direction
            // (psread.c), keeping the start; the other points' places turn.
            let on_counts: Vec<usize> = cs.iter().map(|c| c.points.iter().filter(|p| p.on_curve()).count()).collect();
            cs.iter_mut().for_each(crate::problems::reverse_keeping_start);
            let masks: Vec<(usize, usize, u128)> = m.masks.iter().map(|&(c, k, mask)| (c, on_counts.get(c).map_or(k, |&n| if n == 0 { k } else { (n - k) % n }), mask)).collect();
            let (h, v, mapping) = hint_cleanup_numbered(&m.raw_h, &m.raw_v);
            let mut lib = notdef_width(name);
            if let Some(stash) = hint_stash(&h, &v, &masks, &mapping, &on_counts) {
                lib.insert(format!("{}ffhints", crate::ufo::ATTR_PREFIX), stash);
            }
            let stems = crate::pshints::Stems { h: h.iter().map(|s| (s.0 as f64, if s.2 { -s.1 as f64 } else { s.1 as f64 })).collect(), v: v.iter().map(|s| (s.0 as f64, if s.2 { -s.1 as f64 } else { s.1 as f64 })).collect() };
            Glyph { name: name.clone(), unicodes: crate::agl::unicode(name).into_iter().collect(), advance: m.advance.trunc() as f64, contours: cs, components, stems, lib, ..Default::default() }
        })
        .collect();

    // The dictionaries as parsepfa.c reads them, then SplineFontMetaData:
    // the font takes them as an SFD header would give them.
    let fd = crate::parsepfa::parse(text.as_bytes(), &private);
    let g = |v: f64| crate::ffscript::format_g(v);
    let esc = |t: &str| t.replace('\\', "\\\\").replace('\n', "\\n");
    let fontname = fd.fontname.clone().filter(|n| !n.is_empty()).or_else(|| fd.fullname.as_deref().map(|n| n.chars().filter(|c| !c.is_whitespace()).collect())).or_else(|| fd.familyname.as_deref().map(|n| n.chars().filter(|c| !c.is_whitespace()).collect())).unwrap_or_else(|| "Untitled1".into());
    let em = if fd.fontmatrix[0] == 0.0 || fd.fontmatrix[0] == 1.0 { 1000 } else { (1.0 / fd.fontmatrix[0]).round_ties_even() as i64 };
    let (mut ascent, mut descent) = (fd.ascent, fd.descent);
    if ascent == 0 && descent != 0 {
        ascent = em - descent;
    } else if (fd.fontbb[3] - fd.fontbb[1]) as i64 == em && fd.fontbb[3] - fd.fontbb[1] == em as f64 {
        if ascent == 0 {
            ascent = fd.fontbb[3] as i64;
        }
        if descent == 0 {
            descent = fd.fontbb[1] as i64;
        }
    } else if ascent == 0 {
        ascent = 8 * em / 10;
    }
    descent = em - ascent;
    let mut h = String::from("SplineFontDB: 3.0\n");
    h += &format!("FontName: {fontname}\n");
    h += &format!("FullName: {}\n", fd.fullname.as_deref().map_or(fontname.clone(), crate::parsepfa::copyparse));
    h += &format!("FamilyName: {}\n", fd.familyname.as_deref().map_or(fontname.clone(), crate::parsepfa::copyparse));
    h += &format!("Weight: {}\n", fd.weight.as_deref().map_or(String::new(), crate::parsepfa::copyparse));
    if let Some(n) = &fd.notice {
        h += &format!("Copyright: {}\n", esc(&crate::parsepfa::copyparse(n)));
    }
    if let Some(v) = &fd.version {
        h += &format!("Version: {}\n", crate::parsepfa::copyparse(v));
    }
    h += &format!("ItalicAngle: {}\nUnderlinePosition: {}\nUnderlineWidth: {}\nAscent: {ascent}\nDescent: {descent}\n", g(fd.italicangle), g(fd.underlineposition), g(fd.underlinethickness));
    if fd.fstype != -1 {
        h += &format!("FSType: {}\n", fd.fstype);
    }
    if fd.uniqueid != 0 {
        h += &format!("UniqueID: {}\n", fd.uniqueid);
    }
    if let Some(last) = fd.xuid.iter().rposition(|v| *v != 0) {
        h += &format!("XUID: [{}]\n", fd.xuid[..=last].iter().map(i64::to_string).collect::<Vec<_>>().join(" "));
    }
    if fd.painttype == 2 {
        h += &format!("StrokedFont: 1\nStrokeWidth: {}\n", g(fd.strokewidth));
    }
    h += &format!("Encoding: {}\n", if fd.encoding_name.is_empty() { "Custom" } else { fd.encoding_name.as_str() });
    let private_list: Vec<&(String, String)> = fd.private.iter().filter(|(k, _)| k != "OtherSubrs").collect();
    if !private_list.is_empty() {
        h += &format!("BeginPrivate: {}\n", private_list.len());
        private_list.iter().for_each(|(k, v)| h += &format!("{k} {} {v}\n", v.len()));
        h += "EndPrivate\n";
    }
    let mut font = crate::sfd::parse_header(&h, path)?;
    // The header alone has no glyphs, which an SFD reads as a bitmap font.
    font.extra.lib.remove(&format!("{}onlybitmaps", crate::ufo::ATTR_PREFIX));
    // The encoding's map: each glyph at the first slot naming it, the rest
    // after the 256 (_SplineFontFromType1).
    let slot_key = format!("{}slot", crate::ufo::ATTR_PREFIX);
    let mut glyphs = glyphs;
    let notdef = glyphs.iter().position(|g| g.name == ".notdef");
    let mut next = 256i64;
    let mut backmap: Vec<Option<i64>> = vec![None; glyphs.len()];
    (0..256).for_each(|i| {
        let k = fd.encoding[i].as_deref().and_then(|n| glyphs.iter().position(|g| g.name == n)).or(notdef);
        if let Some(k) = k {
            if backmap[k].is_none() {
                backmap[k] = Some(i as i64);
            }
        }
    });
    glyphs.iter_mut().enumerate().for_each(|(k, gl)| {
        let in_enc = fd.encoding.iter().any(|e| e.as_deref() == Some(gl.name.as_str()));
        let slot = match backmap[k] {
            Some(s) => s,
            None if !in_enc => {
                next += 1;
                next - 1
            }
            None => -1,
        };
        if slot >= 0 {
            gl.lib.insert(slot_key.clone(), plist::Value::Integer(slot.into()));
        }
    });
    // Slots past a glyph's first that the encoding also gives it.
    let dups: Vec<plist::Value> = (0..256)
        .filter_map(|i| {
            let k = fd.encoding[i].as_deref().and_then(|n| glyphs.iter().position(|g| g.name == n))?;
            (backmap[k] != Some(i as i64)).then(|| plist::Value::Array(vec![plist::Value::Integer((i as i64).into()), plist::Value::Integer((k as i64).into())]))
        })
        .collect();
    if !dups.is_empty() {
        font.extra.lib.insert(format!("{}dupenc", crate::ufo::ATTR_PREFIX), plist::Value::Array(dups));
    }
    font.glyphs = glyphs;
    font.reindex();
    font.path = path.to_path_buf();
    font.source = Source::Imported;
    font.format = Format::Sfd;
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
