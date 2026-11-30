//! Reading PostScript fonts beyond Type 1, as FontForge's psread.c and
//! parsepfa.c do: Type 42 (the `/sfnts` TrueType inside), CIDFontType 0
//! (through read-fonts' Type 1 interpreter) and 2, Type 0 composites (their
//! first descendant Type 1 font), and Type 3, whose glyphs are PostScript
//! procedures run by a small interpreter for the path, arithmetic, stack,
//! matrix and control operators fonts use.

use std::collections::HashMap;
use std::path::Path;

use crate::font::{Font, Format, Glyph, Source};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::outline::{Contour, Point, PointType};
use crate::LoadError;

fn err(m: impl Into<String>) -> LoadError {
    LoadError::Io(std::io::Error::other(m.into()))
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Name(String),
    Lit(String),
    Str(Vec<u8>),
    Proc(Vec<Tok>),
    ArrOpen,
    ArrClose,
}

/// PostScript tokens, procedures nested.
fn tokens(b: &[u8], at: &mut usize, until_brace: bool) -> Vec<Tok> {
    let mut out = Vec::new();
    while *at < b.len() {
        let c = b[*at];
        match c {
            b'%' => {
                while *at < b.len() && b[*at] != b'\n' && b[*at] != b'\r' {
                    *at += 1;
                }
            }
            b'{' => {
                *at += 1;
                out.push(Tok::Proc(tokens(b, at, true)));
                continue;
            }
            b'}' if until_brace => {
                *at += 1;
                return out;
            }
            b'[' => out.push(Tok::ArrOpen),
            b']' => out.push(Tok::ArrClose),
            b'(' => {
                let mut depth = 1;
                let mut s = Vec::new();
                *at += 1;
                while *at < b.len() && depth > 0 {
                    match b[*at] {
                        b'\\' => {
                            *at += 1;
                            s.push(*b.get(*at).unwrap_or(&0));
                        }
                        b'(' => {
                            depth += 1;
                            s.push(b'(');
                        }
                        b')' => {
                            depth -= 1;
                            if depth > 0 {
                                s.push(b')');
                            }
                        }
                        x => s.push(x),
                    }
                    *at += 1;
                }
                out.push(Tok::Str(s));
                continue;
            }
            b'<' => {
                *at += 1;
                let start = *at;
                while *at < b.len() && b[*at] != b'>' {
                    *at += 1;
                }
                let hex: Vec<u8> = b[start..*at].iter().copied().filter(u8::is_ascii_hexdigit).collect();
                out.push(Tok::Str(hex.chunks(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap_or("0"), 16).unwrap_or(0) << if p.len() == 1 { 4 } else { 0 }).collect()));
            }
            b'/' => {
                let start = *at + 1;
                *at += 1;
                while *at < b.len() && !b" \t\r\n/{}[]()<>%".contains(&b[*at]) {
                    *at += 1;
                }
                out.push(Tok::Lit(String::from_utf8_lossy(&b[start..*at]).into_owned()));
                continue;
            }
            c if c.is_ascii_whitespace() => {}
            _ => {
                let start = *at;
                while *at < b.len() && !b" \t\r\n/{}[]()<>%".contains(&b[*at]) {
                    *at += 1;
                }
                let word = String::from_utf8_lossy(&b[start..*at]).into_owned();
                out.push(word.parse::<f64>().map(Tok::Num).unwrap_or(Tok::Name(word)));
                continue;
            }
        }
        *at += 1;
    }
    out
}

#[derive(Clone, Debug)]
enum V {
    N(f64),
    B(bool),
    Name,
    Proc(Vec<Tok>),
    Arr(Vec<V>),
    Mark,
}

/// Runs a Type 3 glyph procedure; returns its outline and width.
struct Machine {
    stack: Vec<V>,
    ctm: kurbo::Affine,
    saved: Vec<kurbo::Affine>,
    path: kurbo::BezPath,
    filled: kurbo::BezPath,
    width: f64,
    procs: HashMap<String, Vec<Tok>>,
    steps: usize,
}

impl Machine {
    fn num(&mut self) -> f64 {
        match self.stack.pop() {
            Some(V::N(n)) => n,
            _ => 0.0,
        }
    }
    fn pt(&mut self) -> kurbo::Point {
        let y = self.num();
        let x = self.num();
        self.ctm * kurbo::Point::new(x, y)
    }
    fn current(&self) -> kurbo::Point {
        self.path.elements().last().and_then(|e| e.end_point()).unwrap_or_default()
    }
    fn run(&mut self, toks: &[Tok], depth: usize) {
        if depth > 32 {
            return;
        }
        let mut i = 0;
        while i < toks.len() {
            self.steps += 1;
            if self.steps > 200_000 {
                return;
            }
            match &toks[i] {
                Tok::Num(n) => self.stack.push(V::N(*n)),
                Tok::Lit(_) => self.stack.push(V::Name),
                Tok::Str(_) => self.stack.push(V::Name),
                Tok::Proc(p) => self.stack.push(V::Proc(p.clone())),
                Tok::ArrOpen => self.stack.push(V::Mark),
                Tok::ArrClose => {
                    let at = self.stack.iter().rposition(|v| matches!(v, V::Mark)).unwrap_or(0);
                    let items = self.stack.split_off(at);
                    self.stack.push(V::Arr(items.into_iter().skip(1).collect()));
                }
                Tok::Name(op) => self.op(op, depth),
            }
            i += 1;
        }
    }
    fn op(&mut self, op: &str, depth: usize) {
        let bin = |m: &mut Machine, f: fn(f64, f64) -> f64| {
            let b = m.num();
            let a = m.num();
            m.stack.push(V::N(f(a, b)));
        };
        match op {
            "add" => bin(self, |a, b| a + b),
            "sub" => bin(self, |a, b| a - b),
            "mul" => bin(self, |a, b| a * b),
            "div" => bin(self, |a, b| if b == 0.0 { 0.0 } else { a / b }),
            "idiv" => bin(self, |a, b| if b == 0.0 { 0.0 } else { (a / b).trunc() }),
            "neg" => {
                let a = self.num();
                self.stack.push(V::N(-a));
            }
            "abs" => {
                let a = self.num();
                self.stack.push(V::N(a.abs()));
            }
            "dup" => {
                if let Some(v) = self.stack.last().cloned() {
                    self.stack.push(v);
                }
            }
            "pop" => drop(self.stack.pop()),
            "exch" => {
                let n = self.stack.len();
                if n >= 2 {
                    self.stack.swap(n - 1, n - 2);
                }
            }
            "index" => {
                let k = self.num() as usize;
                if let Some(v) = self.stack.iter().rev().nth(k).cloned() {
                    self.stack.push(v);
                }
            }
            "copy" => {
                let k = self.num() as usize;
                let n = self.stack.len();
                if k <= n {
                    let tail = self.stack[n - k..].to_vec();
                    self.stack.extend(tail);
                }
            }
            "roll" => {
                let j = self.num() as i64;
                let n = self.num() as usize;
                let len = self.stack.len();
                if n > 0 && n <= len {
                    let s = &mut self.stack[len - n..];
                    let r = j.rem_euclid(n as i64) as usize;
                    s.rotate_right(r);
                }
            }
            "eq" | "ne" | "gt" | "lt" | "ge" | "le" => {
                let b = self.num();
                let a = self.num();
                self.stack.push(V::B(match op {
                    "eq" => a == b,
                    "ne" => a != b,
                    "gt" => a > b,
                    "lt" => a < b,
                    "ge" => a >= b,
                    _ => a <= b,
                }));
            }
            "true" => self.stack.push(V::B(true)),
            "false" => self.stack.push(V::B(false)),
            "if" => {
                let p = self.stack.pop();
                let c = self.stack.pop();
                if let (Some(V::Proc(p)), Some(V::B(true))) = (p, c) {
                    self.run(&p, depth + 1);
                }
            }
            "ifelse" => {
                let (f, t, c) = (self.stack.pop(), self.stack.pop(), self.stack.pop());
                let p = match c {
                    Some(V::B(true)) => t,
                    _ => f,
                };
                if let Some(V::Proc(p)) = p {
                    self.run(&p, depth + 1);
                }
            }
            "exec" => {
                if let Some(V::Proc(p)) = self.stack.pop() {
                    self.run(&p, depth + 1);
                }
            }
            "repeat" => {
                let p = self.stack.pop();
                let n = self.num() as usize;
                if let Some(V::Proc(p)) = p {
                    (0..n.min(10_000)).for_each(|_| self.run(&p, depth + 1));
                }
            }
            "setcachedevice" => {
                (0..5).for_each(|_| drop(self.stack.pop()));
                self.width = self.num();
            }
            "setcachedevice2" => {
                (0..9).for_each(|_| drop(self.stack.pop()));
                self.width = self.num();
            }
            "setcharwidth" => {
                self.num();
                self.width = self.num();
            }
            "newpath" => self.path = kurbo::BezPath::new(),
            "moveto" => {
                let p = self.pt();
                self.path.move_to(p);
            }
            "lineto" => {
                let p = self.pt();
                self.path.line_to(p);
            }
            "curveto" => {
                let p3 = self.pt();
                let p2 = self.pt();
                let p1 = self.pt();
                self.path.curve_to(p1, p2, p3);
            }
            "rmoveto" | "rlineto" => {
                let dy = self.num();
                let dx = self.num();
                let p = self.current() + linear(self.ctm, dx, dy);
                if op == "rmoveto" { self.path.move_to(p) } else { self.path.line_to(p) }
            }
            "rcurveto" => {
                let v: Vec<f64> = (0..6).map(|_| self.num()).collect();
                let c = self.current();
                let ctm = self.ctm;
                let d = |x: f64, y: f64| c + linear(ctm, x, y);
                self.path.curve_to(d(v[5], v[4]), d(v[3], v[2]), d(v[1], v[0]));
            }
            "arc" | "arcn" => {
                let a2 = self.num().to_radians();
                let a1 = self.num().to_radians();
                let r = self.num();
                let cy = self.num();
                let cx = self.num();
                let sweep = if op == "arc" { (a2 - a1).rem_euclid(std::f64::consts::TAU) } else { -(a1 - a2).rem_euclid(std::f64::consts::TAU) };
                let arc = kurbo::Arc::new((cx, cy), (r, r), a1, sweep, 0.0);
                let start = self.ctm * (kurbo::Point::new(cx, cy) + kurbo::Vec2::from_angle(a1) * r);
                if self.path.elements().is_empty() { self.path.move_to(start) } else { self.path.line_to(start) }
                arc.append_iter(0.1).skip(1).for_each(|e| self.path.push(self.ctm * e));
            }
            "closepath" => self.path.close_path(),
            "fill" | "eofill" => {
                self.filled.extend(self.path.elements().iter().copied());
                self.path = kurbo::BezPath::new();
            }
            "stroke" => self.path = kurbo::BezPath::new(),
            "gsave" => self.saved.push(self.ctm),
            "grestore" => self.ctm = self.saved.pop().unwrap_or(self.ctm),
            "translate" => {
                let ty = self.num();
                let tx = self.num();
                self.ctm *= kurbo::Affine::translate((tx, ty));
            }
            "scale" => {
                let sy = self.num();
                let sx = self.num();
                self.ctm *= kurbo::Affine::scale_non_uniform(sx, sy);
            }
            "rotate" => {
                let a = self.num();
                self.ctm *= kurbo::Affine::rotate(a.to_radians());
            }
            "concat" => {
                if let Some(V::Arr(m)) = self.stack.pop() {
                    let v: Vec<f64> = m.iter().map(|x| if let V::N(n) = x { *n } else { 0.0 }).collect();
                    if v.len() == 6 {
                        self.ctm *= kurbo::Affine::new([v[0], v[1], v[2], v[3], v[4], v[5]]);
                    }
                }
            }
            // Procedures defined in the font (shared subroutines).
            name => {
                if let Some(p) = self.procs.get(name).cloned() {
                    self.run(&p, depth + 1);
                }
            }
        }
    }
}

/// A distance through the matrix, without its translation.
fn linear(m: kurbo::Affine, x: f64, y: f64) -> kurbo::Vec2 {
    let c = m.as_coeffs();
    kurbo::Vec2::new(c[0] * x + c[2] * y, c[1] * x + c[3] * y)
}

/// The values of `/Key value def` pairs at the top of a token list, and
/// the contents of `/CharProcs` and `/Encoding`.
fn find_after<'a>(toks: &'a [Tok], key: &str) -> Option<&'a [Tok]> {
    toks.iter().position(|t| *t == Tok::Lit(key.into())).map(|i| &toks[i + 1..])
}

fn type3(path: &Path, text: &[u8]) -> Result<Font, LoadError> {
    let mut at = 0;
    let toks = tokens(text, &mut at, false);
    let matrix: Vec<f64> = find_after(&toks, "FontMatrix").map_or(Vec::new(), |t| t.iter().skip_while(|t| **t == Tok::ArrOpen).take_while(|t| matches!(t, Tok::Num(_))).map(|t| if let Tok::Num(n) = t { *n } else { 0.0 }).collect());
    let upm = matrix.first().filter(|v| **v > 0.0).map_or(1000.0, |v| (1.0 / v).round());
    // FontForge and most Type 3 fonts scale glyph space by the FontMatrix;
    // glyph coordinates are kept as they are and the em set to match.
    let name = find_after(&toks, "FontName").and_then(|t| if let Some(Tok::Lit(n)) = t.first() { Some(n.clone()) } else { None }).unwrap_or_else(|| path.file_stem().map_or("Type3".into(), |s| s.to_string_lossy().into_owned()));
    // Procedures, as /name { … } (bind) def pairs anywhere in the file.
    let mut procs: Vec<(String, Vec<Tok>)> = Vec::new();
    toks.windows(2).for_each(|w| {
        if let (Tok::Lit(n), Tok::Proc(p)) = (&w[0], &w[1]) {
            procs.push((n.clone(), p.clone()));
        }
    });
    let char_procs: Vec<(String, Vec<Tok>)> = match find_after(&toks, "CharProcs") {
        Some(rest) => {
            // Up to the `end` that closes the CharProcs dictionary.
            let mut out = Vec::new();
            let mut k = 0;
            while k + 1 < rest.len() && rest[k] != Tok::Name("end".into()) {
                if let (Tok::Lit(n), Tok::Proc(p)) = (&rest[k], &rest[k + 1]) {
                    out.push((n.clone(), p.clone()));
                    k += 1;
                }
                k += 1;
            }
            out
        }
        None => Vec::new(),
    };
    if char_procs.is_empty() {
        return Err(err("no CharProcs in the Type 3 font"));
    }
    // Encoding: `dup code /name put` entries, or a literal array.
    let mut encoding: HashMap<String, u32> = HashMap::new();
    if let Some(rest) = find_after(&toks, "Encoding") {
        rest.windows(4).take_while(|w| w[0] != Tok::Name("def".into())).for_each(|w| {
            if let (Tok::Name(d), Tok::Num(c), Tok::Lit(n), Tok::Name(p)) = (&w[0], &w[1], &w[2], &w[3])
                && d == "dup"
                && p == "put"
            {
                encoding.entry(n.clone()).or_insert(*c as u32);
            }
        });
    }
    let shared: HashMap<String, Vec<Tok>> = procs.into_iter().filter(|(n, _)| !char_procs.iter().any(|c| &c.0 == n)).collect();
    let glyphs: Vec<Glyph> = char_procs
        .iter()
        .map(|(n, p)| {
            // FontForge's CharProcs take (fontdict 0) on the stack.
            let mut m = Machine { stack: vec![V::Name, V::N(0.0)], ctm: kurbo::Affine::IDENTITY, saved: Vec::new(), path: kurbo::BezPath::new(), filled: kurbo::BezPath::new(), width: 0.0, procs: shared.clone(), steps: 0 };
            m.run(p, 0);
            // BuildGlyph fills what the procedure leaves as its path.
            let rest = std::mem::take(&mut m.path);
            m.filled.extend(rest.elements().iter().copied());
            let contours: Vec<Contour> = crate::ops::from_kurbo(&m.filled, false);
            let unicode = crate::agl::unicode(n).or_else(|| encoding.get(n).and_then(|c| char::from_u32(*c)));
            Glyph { name: n.clone(), unicodes: unicode.into_iter().collect(), advance: m.width as f64, contours, ..Default::default() }
        })
        .collect();
    let info = Info { family: name.clone(), postscript_name: name, style: "Regular".into(), version: "1.000".into(), units_per_em: upm as f64, typo_ascender: upm as f64 * 0.8, typo_descender: -upm as f64 * 0.2, hhea_ascender: upm as f64 * 0.8, hhea_descender: -upm as f64 * 0.2, win_ascent: upm as f64 * 0.8, win_descent: upm as f64 * 0.2, x_height: upm as f64 * 0.5, cap_height: upm as f64 * 0.7, weight_class: 400.0, ..Default::default() };
    Ok(Font::new(info, String::new(), glyphs, path.to_path_buf(), Format::Sfd, Source::Imported, Kerning::default()))
}

/// The TrueType inside a Type 42 font's `/sfnts` strings.
fn type42(path: &Path, text: &[u8]) -> Result<Font, LoadError> {
    let at_sfnts = text.windows(7).position(|w| w == b"/sfnts ").or_else(|| text.windows(6).position(|w| w == b"/sfnts")).ok_or_else(|| err("no /sfnts in the Type 42 font"))?;
    let mut at = at_sfnts;
    let toks = tokens(text, &mut at, false);
    let mut bytes = Vec::new();
    toks.iter().skip(1).skip_while(|t| **t == Tok::ArrOpen).take_while(|t| matches!(t, Tok::Str(_))).for_each(|t| {
        if let Tok::Str(s) = t {
            // An odd-length string carries one byte of padding.
            let s = if s.len() % 2 == 1 { &s[..s.len() - 1] } else { &s[..] };
            bytes.extend(s);
        }
    });
    let mut font = crate::binary::load(path, bytes)?;
    font.path = path.with_extension("ttf");
    Ok(font)
}

/// PostScript outlines turned to FontForge's (TrueType) direction, as
/// psread.c reverses them.
fn reversed(mut cs: Vec<Contour>) -> Vec<Contour> {
    cs.iter_mut().for_each(crate::problems::reverse_keeping_start);
    cs
}

/// Collects charstring output into contours.
#[derive(Default)]
pub(crate) struct Pen(pub(crate) Vec<Contour>, Vec<Point>);
impl Pen {
    pub(crate) fn finish(&mut self) {
        let mut pts = std::mem::take(&mut self.1);
        if pts.len() > 1 {
            let last = pts[pts.len() - 1];
            if (pts[0].x - last.x).abs() < 0.01 && (pts[0].y - last.y).abs() < 0.01 {
                pts.pop();
                pts[0].typ = last.typ;
            } else {
                pts[0].typ = PointType::Line;
            }
            self.0.push(Contour { points: pts });
        }
    }
}
impl read_fonts::ps::charstring::CommandSink for Pen {
    fn move_to(&mut self, x: read_fonts::types::Fixed, y: read_fonts::types::Fixed) {
        self.finish();
        self.1.push(Point { x: x.to_f64(), y: y.to_f64(), typ: PointType::Move, smooth: false });
    }
    fn line_to(&mut self, x: read_fonts::types::Fixed, y: read_fonts::types::Fixed) {
        self.1.push(Point { x: x.to_f64(), y: y.to_f64(), typ: PointType::Line, smooth: false });
    }
    fn curve_to(&mut self, a: read_fonts::types::Fixed, b: read_fonts::types::Fixed, c: read_fonts::types::Fixed, d: read_fonts::types::Fixed, x: read_fonts::types::Fixed, y: read_fonts::types::Fixed) {
        self.1.push(Point { x: a.to_f64(), y: b.to_f64(), typ: PointType::OffCurve, smooth: false });
        self.1.push(Point { x: c.to_f64(), y: d.to_f64(), typ: PointType::OffCurve, smooth: false });
        self.1.push(Point { x: x.to_f64(), y: y.to_f64(), typ: PointType::Curve, smooth: false });
    }
    fn close(&mut self) {
        self.finish();
    }
}

/// A CIDFontType 0 font through read-fonts, glyphs named by CID.
fn cid0(path: &Path, data: &[u8]) -> Result<Font, LoadError> {
    let f = read_fonts::ps::type1::Type1Font::new(data).map_err(|_| err("not a CIDFontType 0 font"))?;
    let text = String::from_utf8_lossy(&data[..data.len().min(64 * 1024)]).into_owned();
    let field = |key: &str| text.split(key).nth(1).and_then(|r| r.split(['(', '/']).nth(1)).and_then(|r| r.split([')', ' ', '\n']).next()).map(str::to_string);
    let fds: Vec<String> = text.split("%ADOBeginFontDict").skip(1).filter_map(|d| d.split("/FontName /").nth(1)).filter_map(|n| n.split_whitespace().next()).map(str::to_string).collect();
    let max = f.max_cid().unwrap_or(0);
    let glyphs: Vec<Glyph> = (0..=max)
        .filter_map(|cid| {
            let gid = f.glyph_by_cid(cid)?;
            let mut pen = Pen::default();
            f.evaluate_charstring(gid, &mut pen).ok()?;
            pen.finish();
            pen.0.iter_mut().for_each(crate::outline::infer_smooth);
            let advance = f.advance(gid, None).ok().flatten().map_or(0.0, f64::from);
            Some(Glyph { name: if cid == 0 { ".notdef".into() } else { format!("cid{cid:05}") }, advance, contours: reversed(pen.0), fd: f.subfont_index(gid).map(|i| i as u16), ..Default::default() })
        })
        .collect();
    let name = field("/CIDFontName").unwrap_or_else(|| f.name().unwrap_or("CIDFont").to_string());
    let upm = f.upem() as f64;
    let info = Info { family: f.family_name().unwrap_or(&name).to_string(), postscript_name: name, style: "Regular".into(), version: "1.000".into(), units_per_em: upm, typo_ascender: upm * 0.88, typo_descender: -upm * 0.12, hhea_ascender: upm * 0.88, hhea_descender: -upm * 0.12, win_ascent: upm * 0.88, win_descent: upm * 0.12, x_height: upm * 0.5, cap_height: upm * 0.7, weight_class: 400.0, ..Default::default() };
    let mut font = Font::new(info, String::new(), glyphs, path.to_path_buf(), Format::Sfd, Source::Imported, Kerning::default());
    font.cid = Some(crate::font::Cid { registry: field("/Registry").unwrap_or_else(|| "Adobe".into()), ordering: field("/Ordering").unwrap_or_else(|| "Identity".into()), supplement: text.split("/Supplement").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|v| v.parse().ok()).unwrap_or(0), fds });
    Ok(font)
}

/// A bare CFF file (FontForge's "CFF (Bare)"), name-keyed or CID-keyed.
pub fn cff(path: &Path, data: &[u8]) -> Result<Font, LoadError> {
    use read_fonts::FontRead;
    use read_fonts::ps::cff::dict::{Entry, entries};
    // A PostScript FontSet resource (what FontForge writes as .cff):
    // parsepfa.c takes `/Name LEN StartData ` or `(Binary) LEN StartData `
    // and parses the LEN bytes that follow (hex when the type says Hex).
    let unwrapped;
    let data = match data.starts_with(b"%!").then(|| data.windows(9).position(|w| w == b"StartData")).flatten() {
        Some(at) => {
            let head = String::from_utf8_lossy(&data[..at]);
            let mut words = head.split_whitespace().rev();
            let len: usize = words.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).ok_or_else(|| err("Failed to parse the StartData command properly, bad count"))?;
            let hex = words.next().is_some_and(|t| t.starts_with("(H") || t.starts_with("(h"));
            // "StartData" and the one character after it.
            let body = data.get(at + 10..).unwrap_or_default();
            unwrapped = if hex {
                let digits: Vec<u8> = body.iter().copied().filter(|c| !c.is_ascii_whitespace()).take(len * 2).collect();
                digits.chunks(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap_or("00"), 16).unwrap_or(0)).collect()
            } else {
                body[..len.min(body.len())].to_vec()
            };
            &unwrapped[..]
        }
        None => data,
    };
    let fref = read_fonts::ps::cff::CffFontRef::new(data, 0, None).map_err(|_| err("not a CFF font"))?;
    let cff = read_fonts::ps::cff::v1::Cff::read(read_fonts::FontData::new(data)).map_err(|_| err("not a CFF font"))?;
    let strings = cff.strings();
    let text = |sid: read_fonts::ps::Sid| match sid.resolve_standard() {
        Ok(b) => String::from_utf8_lossy(b).into_owned(),
        Err(i) => strings.get(i).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default(),
    };
    let top = cff.top_dicts().get(0).ok_or_else(|| err("no Top DICT"))?;
    let ros = entries(top, None).flatten().find_map(|e| if let Entry::Ros { registry, ordering, supplement } = e { Some((text(registry), text(ordering), supplement.to_f64() as i32)) } else { None });
    let (mut full, mut family) = (String::new(), String::new());
    entries(top, None).flatten().for_each(|e| match e {
        Entry::FullName(s) => full = text(s),
        Entry::FamilyName(s) => family = text(s),
        _ => {}
    });
    let ps_name = cff.names().get(0).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    let charset = fref.charset();
    let n = fref.num_glyphs();
    let glyphs: Vec<Glyph> = (0..n)
        .map(|g| {
            let gid = read_fonts::types::GlyphId::new(g);
            let sid = charset.as_ref().and_then(|c| c.string_id(gid));
            let name = match (&ros, sid) {
                _ if g == 0 => ".notdef".to_string(),
                (Some(_), Some(s)) => format!("cid{:05}", s.to_u16()),
                (None, Some(s)) => text(s),
                _ => format!("glyph{g:05}"),
            };
            let mut pen = Pen::default();
            let sub = fref.subfont_index(gid).and_then(|i| fref.subfont(i, &[]).ok());
            let width = sub.as_ref().and_then(|sub| fref.evaluate_charstring(sub, gid, &[], &mut pen).ok().flatten().map(|w| w.to_f64()).or(sub.default_width().map(|w| w.to_f64()))).unwrap_or(0.0);
            pen.finish();
            pen.0.iter_mut().for_each(crate::outline::infer_smooth);
            Glyph { unicodes: crate::agl::unicode(&name).into_iter().collect(), name, advance: width, contours: reversed(pen.0), fd: ros.as_ref().and(fref.subfont_index(gid).map(|i| i as u16)), ..Default::default() }
        })
        .collect();
    let upm = fref.upem() as f64;
    let info = Info { family: if family.is_empty() { ps_name.clone() } else { family }, postscript_name: ps_name, style: full.split_whitespace().last().filter(|s| *s != "Regular").map_or("Regular".to_string(), str::to_string), version: "1.000".into(), units_per_em: upm, typo_ascender: upm * 0.8, typo_descender: -upm * 0.2, hhea_ascender: upm * 0.8, hhea_descender: -upm * 0.2, win_ascent: upm * 0.8, win_descent: upm * 0.2, x_height: upm * 0.5, cap_height: upm * 0.7, weight_class: 400.0, ..Default::default() };
    let mut font = Font::new(info, String::new(), glyphs, path.to_path_buf(), Format::Sfd, Source::Imported, Kerning::default());
    font.cid = ros.map(|(registry, ordering, supplement)| crate::font::Cid { registry, ordering, supplement, fds: Vec::new() });
    Ok(font)
}

/// Any PostScript font file: Type 1, 3, 42, 0 or CID-keyed.
pub fn load(path: &Path) -> Result<Font, LoadError> {
    let data = std::fs::read(path)?;
    let head = String::from_utf8_lossy(&data[..data.len().min(16 * 1024)]).into_owned();
    if data.first() == Some(&0x80) {
        return crate::type1::load_data(path, &data);
    }
    // parsepfa.c: a FontSetInit resource holds a CFF after StartData.
    if head.contains("FontSetInit") && head.contains("StartData") {
        return cff(path, &data);
    }
    if head.contains("/CIDFontType 2") || head.contains("/FontType 42") || head.starts_with("%!PS-TrueTypeFont") {
        return type42(path, &data);
    }
    if head.contains("/CIDFontType 0") {
        return cid0(path, &data);
    }
    if head.contains("/FontType 3") {
        return type3(path, &data);
    }
    // Type 1, including the Base font a Type 0 composite starts with.
    crate::type1::load_data(path, &data)
}

#[cfg(test)]
mod tests {
    #[test]
    fn postscript_fonts_read_back_what_was_written() {
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-psread", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ambrosia = crate::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/Ambrosia.sfd")).unwrap();
        let ends = |f: &crate::Font, n: &str| -> Vec<(i32, i32)> {
            f.outline(f.index_of(n).unwrap()).iter().filter_map(|e| match *e {
                crate::PathEl::MoveTo(x, y) | crate::PathEl::LineTo(x, y) | crate::PathEl::QuadTo(_, _, x, y) | crate::PathEl::CubicTo(_, _, _, _, x, y) => Some((x.round() as i32, y.round() as i32)),
                crate::PathEl::Close => None,
            }).collect::<std::collections::BTreeSet<_>>().into_iter().collect()
        };
        // Type 3: procedures run back into the same outlines.
        std::fs::write(dir.join("A.pt3"), crate::ps_write::type3(&ambrosia)).unwrap();
        let t3 = crate::open(dir.join("A.pt3")).unwrap();
        assert_eq!(ends(&t3, "a"), ends(&ambrosia, "a"));
        assert_eq!(t3.glyph("a").unwrap().advance, ambrosia.glyph("a").unwrap().advance);
        // Type 0: its base Type 1 font.
        std::fs::write(dir.join("A.ps"), crate::ps_write::type0(&ambrosia)).unwrap();
        assert_eq!(ends(&crate::open(dir.join("A.ps")).unwrap(), "a"), ends(&ambrosia, "a"));
        // Type 42: the TrueType inside.
        let ttf = std::fs::read("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let georgia = crate::open_bytes(&ttf).unwrap();
        std::fs::write(dir.join("G.t42"), crate::ps_write::type42(&georgia, &ttf, false).unwrap()).unwrap();
        let t42 = crate::open(dir.join("G.t42")).unwrap();
        assert_eq!((t42.glyphs.len(), &t42.glyph("a").unwrap().contours), (georgia.glyphs.len(), &georgia.glyph("a").unwrap().contours));
        // CIDFontType 0: CIDs, font dicts and outlines.
        let sample = crate::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/CidSample.sfd")).unwrap();
        std::fs::write(dir.join("C.cid"), crate::ps_write::cid(&sample)).unwrap();
        let c = crate::open(dir.join("C.cid")).unwrap();
        assert_eq!(c.cid.as_ref().map(|c| c.fds.clone()), sample.cid.as_ref().map(|c| c.fds.clone()));
        assert_eq!(ends(&c, "cid00007"), ends(&sample, "cid00007"));
        assert_eq!(c.glyph("cid00007").unwrap().fd, Some(1));
        // Bare CFF, name-keyed and CID-keyed.
        let bare = crate::cff_write::bare_font(&ambrosia);
        std::fs::write(dir.join("A.cff"), &bare).unwrap();
        let back = crate::open(dir.join("A.cff")).unwrap();
        assert_eq!((ends(&back, "a"), back.glyph("a").unwrap().advance), (ends(&ambrosia, "a"), ambrosia.glyph("a").unwrap().advance));
        // Opened by content when the extension says nothing.
        std::fs::write(dir.join("mystery.font"), &bare).unwrap();
        assert!(crate::open(dir.join("mystery.font")).unwrap().glyph("a").is_some());
        std::fs::copy("/System/Library/Fonts/Supplemental/Georgia.ttf", dir.join("georgia.data")).unwrap();
        assert_eq!(crate::open(dir.join("georgia.data")).unwrap().glyphs.len(), georgia.glyphs.len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The outline an EPS or PostScript drawing fills or strokes, in its own
/// coordinates (FontForge's Import of EPS into a glyph).
pub fn eps_outline(text: &[u8]) -> Vec<Contour> {
    let mut at = 0;
    let toks = tokens(text, &mut at, false);
    let mut procs: HashMap<String, Vec<Tok>> = HashMap::new();
    toks.windows(2).for_each(|w| {
        if let (Tok::Lit(n), Tok::Proc(p)) = (&w[0], &w[1]) {
            procs.insert(n.clone(), p.clone());
        }
    });
    let mut m = Machine { stack: Vec::new(), ctm: kurbo::Affine::IDENTITY, saved: Vec::new(), path: kurbo::BezPath::new(), filled: kurbo::BezPath::new(), width: 0.0, procs, steps: 0 };
    m.run(&toks, 0);
    let rest = std::mem::take(&mut m.path);
    m.filled.extend(rest.elements().iter().copied());
    crate::ops::from_kurbo(&m.filled, false)
}
