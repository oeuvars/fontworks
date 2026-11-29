//! Fonts inside PDF files, after FontForge's parsepdf.c: every font
//! object is listed; embedded programs come out of their streams
//! (FontFile: Type 1, FontFile2: TrueType, FontFile3: CFF, CID-keyed CFF
//! or OpenType) through the ASCIIHex, ASCII85, Flate and RunLength
//! filters, and Type 3 fonts are rebuilt by running their glyph content
//! streams. Objects inside object streams are found too.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use crate::font::{Font, Format, Glyph, Source};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::LoadError;

fn err(m: impl Into<String>) -> LoadError {
    LoadError::Io(std::io::Error::other(m.into()))
}

#[derive(Clone, Debug, PartialEq)]
enum Obj {
    Num(f64),
    Name(String),
    Str(Vec<u8>),
    Arr(Vec<Obj>),
    Dict(HashMap<String, Obj>),
    Ref(u32),
    Bool(bool),
    Null,
    /// An operator in a content stream.
    Op(String),
}

impl Obj {
    fn get(&self, k: &str) -> Option<&Obj> {
        if let Obj::Dict(d) = self { d.get(k) } else { None }
    }
    fn num(&self) -> Option<f64> {
        if let Obj::Num(n) = self { Some(*n) } else { None }
    }
    fn name(&self) -> Option<&str> {
        if let Obj::Name(n) = self { Some(n) } else { None }
    }
}

struct Lexer<'a> {
    b: &'a [u8],
    at: usize,
}

impl Lexer<'_> {
    fn skip(&mut self) {
        while self.at < self.b.len() {
            match self.b[self.at] {
                b'%' => {
                    while self.at < self.b.len() && self.b[self.at] != b'\n' && self.b[self.at] != b'\r' {
                        self.at += 1;
                    }
                }
                c if c.is_ascii_whitespace() || c == 0 => self.at += 1,
                _ => break,
            }
        }
    }
    fn word(&mut self) -> String {
        let start = self.at;
        while self.at < self.b.len() && !b" \t\r\n\x0c\0/[]<>(){}%".contains(&self.b[self.at]) {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.b[start..self.at]).into_owned()
    }
    /// One object; numbers followed by `g R` become references.
    fn obj(&mut self) -> Option<Obj> {
        self.skip();
        let c = *self.b.get(self.at)?;
        Some(match c {
            b'/' => {
                self.at += 1;
                Obj::Name(self.word())
            }
            b'[' => {
                self.at += 1;
                let mut v = Vec::new();
                loop {
                    self.skip();
                    if self.b.get(self.at) == Some(&b']') || self.at >= self.b.len() {
                        self.at += 1;
                        break;
                    }
                    v.push(self.obj()?);
                }
                Obj::Arr(v)
            }
            b'<' if self.b.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                let mut d = HashMap::new();
                loop {
                    self.skip();
                    if self.b.get(self.at..self.at + 2) == Some(b">>") || self.at >= self.b.len() {
                        self.at += 2;
                        break;
                    }
                    let Some(Obj::Name(k)) = self.obj() else { break };
                    let v = self.obj()?;
                    d.insert(k, v);
                }
                Obj::Dict(d)
            }
            b'<' => {
                self.at += 1;
                let start = self.at;
                while self.at < self.b.len() && self.b[self.at] != b'>' {
                    self.at += 1;
                }
                let hex: Vec<u8> = self.b[start..self.at].iter().copied().filter(u8::is_ascii_hexdigit).collect();
                self.at += 1;
                Obj::Str(hex.chunks(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap_or("0"), 16).unwrap_or(0) << if p.len() == 1 { 4 } else { 0 }).collect())
            }
            b'(' => {
                self.at += 1;
                let mut depth = 1;
                let mut s = Vec::new();
                while self.at < self.b.len() && depth > 0 {
                    let ch = self.b[self.at];
                    match ch {
                        b'\\' => {
                            self.at += 1;
                            let e = *self.b.get(self.at).unwrap_or(&0);
                            match e {
                                b'n' => s.push(b'\n'),
                                b'r' => s.push(b'\r'),
                                b't' => s.push(b'\t'),
                                b'0'..=b'7' => {
                                    let oct: String = self.b[self.at..].iter().take(3).take_while(|c| (b'0'..=b'7').contains(c)).map(|c| *c as char).collect();
                                    self.at += oct.len() - 1;
                                    s.push(u8::from_str_radix(&oct, 8).unwrap_or(0));
                                }
                                other => s.push(other),
                            }
                        }
                        b'(' => {
                            depth += 1;
                            s.push(ch);
                        }
                        b')' => {
                            depth -= 1;
                            if depth > 0 {
                                s.push(ch);
                            }
                        }
                        _ => s.push(ch),
                    }
                    self.at += 1;
                }
                Obj::Str(s)
            }
            _ => {
                let w = self.word();
                if w.is_empty() {
                    self.at += 1;
                    return Some(Obj::Null);
                }
                match w.as_str() {
                    "true" => Obj::Bool(true),
                    "false" => Obj::Bool(false),
                    "null" => Obj::Null,
                    _ => match w.parse::<f64>() {
                        Ok(n) => {
                            // `n g R` is a reference.
                            let save = self.at;
                            self.skip();
                            let g = self.word();
                            self.skip();
                            if g.parse::<u32>().is_ok() && self.b.get(self.at) == Some(&b'R') {
                                self.at += 1;
                                return Some(Obj::Ref(n as u32));
                            }
                            self.at = save;
                            Obj::Num(n)
                        }
                        Err(_) => Obj::Op(w),
                    },
                }
            }
        })
    }
}

/// Every object in the file: `n g obj … endobj`, streams with their raw
/// bytes, and the contents of object streams.
fn objects(b: &[u8]) -> HashMap<u32, (Obj, Option<Vec<u8>>)> {
    let mut out: HashMap<u32, (Obj, Option<Vec<u8>>)> = HashMap::new();
    let mut i = 0;
    while let Some(p) = b[i..].windows(3).position(|w| w == b"obj") {
        let at = i + p;
        i = at + 3;
        // The object number and generation before `obj`.
        let before: String = b[at.saturating_sub(24)..at].iter().map(|c| *c as char).collect();
        let nums: Vec<&str> = before.split_whitespace().collect();
        let [.., num, _gen] = nums[..] else { continue };
        let Some(num) = num.trim_start_matches(|c: char| !c.is_ascii_digit()).parse::<u32>().ok() else { continue };
        let mut lx = Lexer { b, at: i };
        let Some(obj) = lx.obj() else { continue };
        lx.skip();
        let stream = if b.get(lx.at..lx.at + 6) == Some(b"stream") {
            let mut s = lx.at + 6;
            if b.get(s) == Some(&b'\r') {
                s += 1;
            }
            if b.get(s) == Some(&b'\n') {
                s += 1;
            }
            let len = obj.get("Length").and_then(Obj::num).map(|n| n as usize);
            let end = len.filter(|l| b.get(s + l..s + l + 20).is_some_and(|t| t.windows(9).any(|w| w == b"endstream"))).map(|l| s + l).or_else(|| b[s..].windows(9).position(|w| w == b"endstream").map(|p| s + p)).unwrap_or(b.len());
            i = end;
            Some(b[s..end].to_vec())
        } else {
            None
        };
        out.insert(num, (obj, stream));
    }
    // Objects packed in object streams.
    let packed: Vec<(Obj, Vec<u8>)> = out.values().filter(|(o, s)| o.get("Type").and_then(Obj::name) == Some("ObjStm") && s.is_some()).map(|(o, s)| (o.clone(), s.clone().unwrap())).collect();
    packed.into_iter().for_each(|(o, raw)| {
        let Ok(data) = decode(&o, &raw) else { return };
        let n = o.get("N").and_then(Obj::num).unwrap_or(0.0) as usize;
        let first = o.get("First").and_then(Obj::num).unwrap_or(0.0) as usize;
        let mut lx = Lexer { b: &data, at: 0 };
        let pairs: Vec<(u32, usize)> = (0..n).filter_map(|_| Some((lx.obj()?.num()? as u32, lx.obj()?.num()? as usize))).collect();
        pairs.iter().for_each(|&(num, off)| {
            let mut l = Lexer { b: &data, at: first + off };
            if let Some(obj) = l.obj() {
                out.entry(num).or_insert((obj, None));
            }
        });
    });
    out
}

/// A stream's bytes through its filters.
fn decode(dict: &Obj, raw: &[u8]) -> Result<Vec<u8>, String> {
    let filters: Vec<String> = match dict.get("Filter") {
        Some(Obj::Name(n)) => vec![n.clone()],
        Some(Obj::Arr(a)) => a.iter().filter_map(|f| f.name().map(str::to_string)).collect(),
        _ => Vec::new(),
    };
    filters.iter().try_fold(raw.to_vec(), |data, f| match f.as_str() {
        "FlateDecode" | "Fl" => {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(&data[..]).read_to_end(&mut out).map(|_| out).or_else(|_| {
                let mut out = Vec::new();
                flate2::read::DeflateDecoder::new(&data[..]).read_to_end(&mut out).map(|_| out).map_err(|e| e.to_string())
            })
        }
        "ASCIIHexDecode" | "AHx" => {
            let hex: Vec<u8> = data.iter().copied().take_while(|c| *c != b'>').filter(u8::is_ascii_hexdigit).collect();
            Ok(hex.chunks(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap_or("0"), 16).unwrap_or(0) << if p.len() == 1 { 4 } else { 0 }).collect())
        }
        "ASCII85Decode" | "A85" => {
            let mut out = Vec::new();
            let mut group = Vec::new();
            let text: Vec<u8> = data.iter().copied().filter(|c| !c.is_ascii_whitespace()).collect();
            let text = text.strip_prefix(b"<~").unwrap_or(&text);
            for &c in text.iter().take_while(|c| **c != b'~') {
                if c == b'z' && group.is_empty() {
                    out.extend([0u8; 4]);
                    continue;
                }
                group.push(c - b'!');
                if group.len() == 5 {
                    let v = group.iter().fold(0u32, |a, d| a.wrapping_mul(85).wrapping_add(*d as u32));
                    out.extend(v.to_be_bytes());
                    group.clear();
                }
            }
            if !group.is_empty() {
                let n = group.len();
                group.resize(5, 84);
                let v = group.iter().fold(0u32, |a, d| a.wrapping_mul(85).wrapping_add(*d as u32));
                out.extend(&v.to_be_bytes()[..n - 1]);
            }
            Ok(out)
        }
        "RunLengthDecode" | "RL" => {
            let mut out = Vec::new();
            let mut i = 0;
            while i < data.len() {
                let n = data[i] as usize;
                if n == 128 {
                    break;
                } else if n < 128 {
                    out.extend(data.get(i + 1..i + 2 + n).unwrap_or(&[]));
                    i += n + 2;
                } else {
                    out.extend(std::iter::repeat_n(*data.get(i + 1).unwrap_or(&0), 257 - n));
                    i += 2;
                }
            }
            Ok(out)
        }
        other => Err(format!("the PDF uses the {other} filter")),
    })
}

/// The fonts a PDF holds: object number and name.
pub fn fonts(path: &Path) -> Result<Vec<(u32, String)>, LoadError> {
    let objs = objects(&std::fs::read(path)?);
    let mut v: Vec<(u32, String)> = objs
        .iter()
        .filter(|(_, (o, _))| o.get("Type").and_then(Obj::name) == Some("Font") && o.get("Subtype").and_then(Obj::name) != Some("Type0"))
        .map(|(n, (o, _))| (*n, o.get("BaseFont").and_then(Obj::name).or_else(|| o.get("Name").and_then(Obj::name)).unwrap_or("Type3").to_string()))
        .collect();
    v.sort();
    Ok(v)
}

/// The first font (or the `index`th) of a PDF.
pub fn load(path: &Path, index: usize) -> Result<Font, LoadError> {
    let data = std::fs::read(path)?;
    let objs = objects(&data);
    let list = fonts(path)?;
    let (num, base_name) = list.get(index).cloned().ok_or_else(|| err("the PDF has no fonts"))?;
    let resolve = |o: &Obj| -> Obj {
        match o {
            Obj::Ref(r) => objs.get(r).map_or(Obj::Null, |x| x.0.clone()),
            other => other.clone(),
        }
    };
    let stream = |o: &Obj| -> Option<(Obj, Vec<u8>)> {
        let Obj::Ref(r) = o else { return None };
        let (d, s) = objs.get(r)?;
        Some((d.clone(), decode(d, s.as_ref()?).ok()?))
    };
    let font = &objs[&num].0;
    // The name without its subset tag (ABCDEF+Name).
    let clean = base_name.split_once('+').filter(|(t, _)| t.len() == 6).map_or(base_name.clone(), |(_, n)| n.to_string());
    let named = |mut f: Font| {
        if f.info.family.is_empty() || f.info.family.starts_with("glyph") {
            f.info.family = clean.clone();
        }
        f.info.postscript_name = clean.clone();
        f.path = path.with_extension("ufo");
        f
    };
    if font.get("Subtype").and_then(Obj::name) == Some("Type3") {
        return type3(path, font, &resolve, &stream, &clean);
    }
    let desc = resolve(font.get("FontDescriptor").unwrap_or(&Obj::Null));
    if let Some((d, bytes)) = desc.get("FontFile2").and_then(stream) {
        let _ = d;
        return crate::binary::load(path, bytes).map(named);
    }
    if let Some((d, bytes)) = desc.get("FontFile3").and_then(stream) {
        return match d.get("Subtype").and_then(Obj::name) {
            Some("OpenType") => crate::binary::load(path, bytes).map(named),
            _ => crate::ps_read::cff(path, &bytes).map(named),
        };
    }
    if let Some((d, bytes)) = desc.get("FontFile").and_then(stream) {
        // Type 1: clear text (Length1) and the eexec part (Length2) as a PFB.
        let (l1, l2) = (d.get("Length1").and_then(Obj::num).unwrap_or(0.0) as usize, d.get("Length2").and_then(Obj::num).unwrap_or(0.0) as usize);
        let (clear, rest) = bytes.split_at(l1.min(bytes.len()));
        let binary = &rest[..l2.min(rest.len())];
        let seg = |kind: u8, b: &[u8]| [&[0x80, kind][..], &(b.len() as u32).to_le_bytes(), b].concat();
        let pfb = [seg(1, clear), seg(2, binary), vec![0x80, 3]].concat();
        return crate::type1::load_data(path, &pfb).map(named);
    }
    Err(err(format!("{clean} is not embedded in the PDF")))
}

/// A Type 3 font: each CharProcs stream run as PDF graphics operators.
fn type3(path: &Path, font: &Obj, resolve: &dyn Fn(&Obj) -> Obj, stream: &dyn Fn(&Obj) -> Option<(Obj, Vec<u8>)>, name: &str) -> Result<Font, LoadError> {
    let matrix: Vec<f64> = match resolve(font.get("FontMatrix").unwrap_or(&Obj::Null)) {
        Obj::Arr(a) => a.iter().filter_map(Obj::num).collect(),
        _ => vec![0.001, 0.0, 0.0, 0.001, 0.0, 0.0],
    };
    // Glyph space to font units of a 1000-unit em.
    let to_units = kurbo::Affine::scale(1000.0) * kurbo::Affine::new([matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5]]);
    let procs = match resolve(font.get("CharProcs").unwrap_or(&Obj::Null)) {
        Obj::Dict(d) => d,
        _ => return Err(err("a Type 3 font without CharProcs")),
    };
    // Codes from the encoding's Differences, for characters.
    let mut code_of: HashMap<String, u32> = HashMap::new();
    if let Obj::Arr(diff) = resolve(&resolve(font.get("Encoding").unwrap_or(&Obj::Null)).get("Differences").cloned().unwrap_or(Obj::Null)) {
        let mut code = 0u32;
        diff.iter().for_each(|o| match o {
            Obj::Num(n) => code = *n as u32,
            Obj::Name(n) => {
                code_of.insert(n.clone(), code);
                code += 1;
            }
            _ => {}
        });
    }
    let mut names: Vec<&String> = procs.keys().collect();
    names.sort();
    let glyphs: Vec<Glyph> = names
        .iter()
        .map(|n| {
            let (width, path) = stream(&procs[*n]).map_or((0.0, kurbo::BezPath::new()), |(_, content)| run_content(&content));
            let unicode = crate::agl::unicode(n).or_else(|| code_of.get(*n).and_then(|c| char::from_u32(*c)));
            Glyph { name: n.to_string(), unicodes: unicode.into_iter().collect(), advance: (to_units * kurbo::Point::new(width, 0.0)).x as f64, contours: crate::ops::from_kurbo(&(to_units * path), false), ..Default::default() }
        })
        .collect();
    let info = Info { family: name.to_string(), postscript_name: name.to_string(), style: "Regular".into(), version: "1.000".into(), units_per_em: 1000.0, typo_ascender: 800.0, typo_descender: -200.0, hhea_ascender: 800.0, hhea_descender: -200.0, win_ascent: 800.0, win_descent: 200.0, x_height: 500.0, cap_height: 700.0, weight_class: 400.0, ..Default::default() };
    Ok(Font::new(info, String::new(), glyphs, path.with_extension("ufo"), Format::Sfd, Source::Imported, Kerning::default()))
}

/// Runs a content stream's path operators; returns the d0/d1 width and
/// the filled path.
fn run_content(b: &[u8]) -> (f64, kurbo::BezPath) {
    let mut lx = Lexer { b, at: 0 };
    let mut stack: Vec<f64> = Vec::new();
    let mut ctm = kurbo::Affine::IDENTITY;
    let mut saved = Vec::new();
    let (mut path, mut filled) = (kurbo::BezPath::new(), kurbo::BezPath::new());
    let mut width = 0.0;
    while let Some(o) = lx.obj() {
        if lx.at > b.len() {
            break;
        }
        match o {
            Obj::Num(n) => stack.push(n),
            Obj::Op(op) => {
                let p = |k: usize| stack.get(stack.len().wrapping_sub(k)).copied().unwrap_or(0.0);
                let pt = |x: f64, y: f64| ctm * kurbo::Point::new(x, y);
                match op.as_str() {
                    "d0" | "d1" => width = if op == "d0" { p(2) } else { p(6) },
                    "m" => path.move_to(pt(p(2), p(1))),
                    "l" => path.line_to(pt(p(2), p(1))),
                    "c" => path.curve_to(pt(p(6), p(5)), pt(p(4), p(3)), pt(p(2), p(1))),
                    "v" => {
                        let cur = path.elements().last().and_then(|e| e.end_point()).unwrap_or_default();
                        path.curve_to(cur, pt(p(4), p(3)), pt(p(2), p(1)));
                    }
                    "y" => path.curve_to(pt(p(4), p(3)), pt(p(2), p(1)), pt(p(2), p(1))),
                    "h" => path.close_path(),
                    "re" => {
                        let (x, y, w, h) = (p(4), p(3), p(2), p(1));
                        path.move_to(pt(x, y));
                        path.line_to(pt(x + w, y));
                        path.line_to(pt(x + w, y + h));
                        path.line_to(pt(x, y + h));
                        path.close_path();
                    }
                    "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                        filled.extend(path.elements().iter().copied());
                        path = kurbo::BezPath::new();
                    }
                    "n" | "S" | "s" => path = kurbo::BezPath::new(),
                    "q" => saved.push(ctm),
                    "Q" => ctm = saved.pop().unwrap_or(ctm),
                    "cm" => ctm *= kurbo::Affine::new([p(6), p(5), p(4), p(3), p(2), p(1)]),
                    _ => {}
                }
                stack.clear();
            }
            _ => stack.clear(),
        }
    }
    (width, filled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_fonts_come_out_of_their_streams() {
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-pdf", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A Type 3 font with two glyphs; the content streams are Flate
        // and ASCIIHex coded.
        let square = b"500 0 0 0 500 500 d1 0 0 m 500 0 l 500 500 l 0 500 l h f";
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut z, square).unwrap();
        let zipped = z.finish().unwrap();
        let tri_hex: String = b"600 0 d0 0 0 m 600 0 l 300 600 l h f".iter().map(|c| format!("{c:02X}")).collect::<String>() + ">";
        let mut pdf = b"%PDF-1.4\n1 0 obj << /Type /Font /Subtype /Type3 /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs 2 0 R /Encoding << /Differences [65 /A /B] >> >> endobj\n2 0 obj << /A 3 0 R /B 4 0 R >> endobj\n".to_vec();
        pdf.extend(format!("3 0 obj << /Length {} /Filter /FlateDecode >>\nstream\n", zipped.len()).as_bytes());
        pdf.extend(&zipped);
        pdf.extend(format!("\nendstream endobj\n4 0 obj << /Length {} /Filter /ASCIIHexDecode >>\nstream\n{tri_hex}\nendstream endobj\n%%EOF\n", tri_hex.len()).as_bytes());
        std::fs::write(dir.join("t3.pdf"), pdf).unwrap();
        let t3 = crate::open(dir.join("t3.pdf")).unwrap();
        assert_eq!((t3.glyph("A").unwrap().advance, t3.glyph("B").unwrap().advance), (500.0, 600.0));
        assert_eq!(t3.bounds(t3.index_of("A").unwrap()), Some((0.0, 0.0, 500.0, 500.0)));
        assert_eq!(t3.glyph("B").unwrap().unicode(), Some('B'));
        // CoreText's PDFs: TrueType (FontFile2) and CFF (FontFile3).
        for (file, glyph) in [("/tmp/fw/georgia.pdf", "H"), ("/tmp/fw/stix.pdf", "H")] {
            if !Path::new(file).exists() {
                continue;
            }
            assert!(!fonts(Path::new(file)).unwrap().is_empty());
            let f = crate::open(file).unwrap();
            assert!(f.glyphs.iter().any(|g| !g.contours.is_empty()), "{file}: {glyph}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The outlines a PDF page draws (FontForge's Import of a PDF into a
/// glyph): the first page by default, its content streams run as paths.
pub fn page_outline(path: &Path, page: usize) -> Result<Vec<crate::outline::Contour>, LoadError> {
    let data = std::fs::read(path)?;
    let objs = objects(&data);
    let resolve = |o: &Obj| -> Obj {
        match o {
            Obj::Ref(r) => objs.get(r).map_or(Obj::Null, |x| x.0.clone()),
            other => other.clone(),
        }
    };
    // Pages in object order; a /Pages list repeating one page needs no walk.
    let mut pages: Vec<&u32> = objs.iter().filter(|(_, (d, _))| d.get("Type").and_then(Obj::name) == Some("Page")).map(|(k, _)| k).collect();
    pages.sort();
    let num = **pages.get(page).ok_or_else(|| err("the PDF has no such page"))?;
    let contents = objs[&num].0.get("Contents").cloned().unwrap_or(Obj::Null);
    let refs: Vec<Obj> = match resolve(&contents) {
        Obj::Arr(a) => a,
        _ => vec![contents],
    };
    let mut code = Vec::new();
    for r in refs {
        if let Obj::Ref(n) = r {
            if let Some((d, Some(raw))) = objs.get(&n) {
                code.extend(decode(d, raw).map_err(err)?);
                code.push(b'\n');
            }
        }
    }
    let (_, path) = run_content(&code);
    Ok(crate::ops::from_kurbo(&path, false))
}
