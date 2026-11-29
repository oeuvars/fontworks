//! FontForge's reading of a Type 1 font's dictionaries (parseline and its
//! helpers in parsepfa.c): the top-level keys, FontInfo, the encoding and
//! the Private dictionary, line by line as FontForge reads them. The
//! charstrings themselves are read by [`crate::type1`].

/// What parsepfa.c gathers into its `fontdict` (the parts a Type 1 font
/// uses).
#[derive(Debug, Default)]
pub struct FontDict {
    pub fontname: Option<String>,
    pub painttype: i64,
    pub fonttype: i64,
    pub fontmatrix: [f64; 6],
    pub fontbb: [f64; 4],
    pub uniqueid: i64,
    pub xuid: [i64; 20],
    pub strokewidth: f64,
    pub version: Option<String>,
    pub notice: Option<String>,
    pub fullname: Option<String>,
    pub familyname: Option<String>,
    pub weight: Option<String>,
    pub italicangle: f64,
    pub underlineposition: f64,
    pub underlinethickness: f64,
    pub ascent: i64,
    pub descent: i64,
    /// -1 when the font gives none.
    pub fstype: i64,
    /// "AdobeStandard", "ISO8859-1" or "Custom".
    pub encoding_name: String,
    pub encoding: Vec<Option<String>>,
    /// The Private dictionary's entries in order (AddValue).
    pub private: Vec<(String, String)>,
}

#[derive(Default)]
struct Parser {
    fd: FontDict,
    infi: bool,
    inprivate: bool,
    inencoding: bool,
    doneencoding: bool,
    simpleencoding: bool,
    simple_pos: usize,
    insubs: bool,
    inchars: bool,
    inblend: bool,
    inblendprivate: bool,
    inblendfi: bool,
    multiline: bool,
    /// Where a multi-line value goes: the private dict, or nowhere.
    multi_private: bool,
    vbuf: String,
    instring: i32,
    depth: i32,
}

/// strtod/strtol of the text after a key: the leading number, else 0.
fn leading_number(s: &str) -> f64 {
    let s = s.trim_start();
    let end = s.char_indices().find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && i == 0) || c == 'e' || c == 'E')).map_or(s.len(), |(i, _)| i);
    let mut n = &s[..end];
    while !n.is_empty() && n.parse::<f64>().is_err() {
        n = &n[..n.len() - 1];
    }
    n.parse().unwrap_or(0.0)
}

fn leading_int(s: &str) -> i64 {
    let s = s.trim_start();
    let end = s.char_indices().find(|&(i, c)| !(c.is_ascii_digit() || ((c == '-' || c == '+') && i == 0))).map_or(s.len(), |(i, _)| i);
    s[..end].parse().unwrap_or(0)
}

/// fillrealarray: the numbers inside the first [ ] or { }.
fn real_array(s: &str, out: &mut [f64]) {
    let s = s.trim_start();
    let s = s.trim_start_matches(['[', '{']);
    let end = s.find([']', '}']).unwrap_or(s.len());
    s[..end].split_whitespace().take(out.len()).enumerate().for_each(|(i, t)| out[i] = leading_number(t));
}

/// getstring: the text inside the first ( ), escapes kept as written.
fn get_string(s: &str) -> String {
    let Some(start) = s.find('(') else { return String::new() };
    let b = s.as_bytes();
    let (mut i, mut paren) = (start + 1, 0);
    while i < b.len() && (b[i] != b')' || paren > 0) {
        if b[i] == b'\\' && matches!(b.get(i + 1), Some(b'(') | Some(b')')) {
            i += 1;
        } else if b[i] == b'(' {
            paren += 1;
        } else if b[i] == b')' {
            paren -= 1;
        }
        i += 1;
    }
    s[start + 1..i.min(s.len())].to_string()
}

/// gettoken: the name after the key, without its slash.
fn get_token(s: &str) -> String {
    let s = s.trim_start().trim_start_matches('/');
    s.split(|c: char| c.is_whitespace() || c == '/' || c == '{' || c == '[' || c == '(').next().unwrap_or("").to_string()
}

impl Parser {
    /// ContinueValue: a value running over lines, ended by `def`, `|-` or
    /// `ND` outside strings and brackets.
    fn continue_value(&mut self, line: &str) {
        let mut incomment = false;
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let rest = &line[i..];
            if self.instring == 0 && self.depth == 0 && (rest.starts_with("def") || rest.starts_with("|-") || rest.starts_with("ND")) {
                let mut v = self.vbuf.trim_end().to_string();
                loop {
                    let t = v.trim_end().to_string();
                    if let Some(x) = t.strip_suffix("noaccess").or_else(|| t.strip_suffix("readonly")).or_else(|| t.strip_suffix("bind")) {
                        v = x.to_string();
                    } else {
                        v = t;
                        break;
                    }
                }
                if self.multi_private {
                    if let Some(last) = self.fd.private.last_mut() {
                        last.1 = v;
                    }
                }
                self.vbuf.clear();
                self.multiline = false;
                return;
            }
            let c = b[i];
            if self.instring > 0 {
                if c == b')' {
                    self.instring -= 1;
                }
            } else if incomment {
            } else if c == b'(' {
                self.instring += 1;
            } else if c == b'%' {
                incomment = true;
            } else if c == b'[' || c == b'{' {
                self.depth += 1;
            } else if c == b'}' || c == b']' {
                self.depth -= 1;
            }
            let ch_len = rest.chars().next().map_or(1, char::len_utf8);
            self.vbuf.push_str(&rest[..ch_len]);
            i += ch_len;
        }
        // The line break itself.
        self.vbuf.push('\n');
    }

    /// AddValue: `/key value def`, with readonly/noaccess/bind dropped.
    fn add_value(&mut self, private: bool, key: &str, after: &str) {
        if private {
            self.fd.private.push((key.to_string(), String::new()));
        }
        let v = after.trim();
        let end = if let Some(x) = v.strip_suffix("def") {
            x
        } else if let Some(x) = v.strip_suffix("|-").or_else(|| v.strip_suffix("ND")) {
            x
        } else {
            self.multiline = true;
            self.multi_private = private;
            self.vbuf.clear();
            self.instring = 0;
            self.depth = 0;
            self.continue_value(after.trim_start());
            return;
        };
        let mut v = end.trim_end().to_string();
        loop {
            if let Some(x) = v.strip_suffix("noaccess").or_else(|| v.strip_suffix("readonly")).or_else(|| v.strip_suffix("bind")) {
                v = x.trim_end().to_string();
            } else {
                break;
            }
        }
        if private {
            if let Some(last) = self.fd.private.last_mut() {
                last.1 = v;
            }
        }
    }

    /// ParseSimpleEncoding: `/Encoding [ /a /b ... ] def`.
    fn simple_encoding(&mut self, line: &str) {
        for tok in line.split_whitespace() {
            if tok.starts_with(']') {
                self.simpleencoding = false;
                return;
            }
            if let Some(n) = tok.strip_prefix('/') {
                if self.simple_pos < 256 {
                    self.fd.encoding[self.simple_pos] = Some(n.trim_end_matches(']').to_string());
                }
                self.simple_pos += 1;
                if tok.ends_with(']') {
                    self.simpleencoding = false;
                    return;
                }
            }
        }
    }

    fn parse_line(&mut self, line: &str) {
        let line = line.trim_start_matches([' ', '\t']);
        if line.starts_with('%') && !self.multiline {
            return;
        }
        if self.simpleencoding {
            self.simple_encoding(line);
            return;
        }
        let dup_line = line.starts_with("dup ") && line.as_bytes().get(4).is_some_and(u8::is_ascii_digit) && line.trim_end().ends_with(" put") && line.contains('/');
        if (self.inencoding && line.starts_with("dup")) || dup_line {
            self.fd.encoding_name = "Custom".into();
            let mut rest = line;
            while let Some(r) = rest.strip_prefix("dup") {
                let r = r.trim_start();
                let n_end = r.find(|c: char| !c.is_ascii_digit() && c != '-').unwrap_or(r.len());
                let pos = r[..n_end].parse::<i64>().unwrap_or(-1);
                let r = r[n_end..].trim_start().trim_start_matches('/');
                let name_end = r.find(char::is_whitespace).unwrap_or(r.len());
                if (0..256).contains(&pos) {
                    self.fd.encoding[pos as usize] = Some(r[..name_end].to_string());
                }
                let r = r[name_end..].trim_start();
                rest = r.strip_prefix("put").unwrap_or(r).trim_start();
            }
            return;
        } else if self.inencoding && line.contains("for") && line.contains("/.notdef") {
            self.fd.encoding.iter_mut().filter(|e| e.is_none()).for_each(|e| *e = Some(".notdef".into()));
            return;
        } else if self.insubs {
            let l = line.trim_start();
            if l.starts_with("readonly put") || l.starts_with("ND") || l.starts_with("|-") {
                self.insubs = false;
            }
            return;
        } else if self.inchars {
            if line.trim_start().starts_with("end") {
                self.inchars = false;
            }
            return;
        }
        self.inencoding = false;
        let line = line.trim_start();
        let key_end = line.strip_prefix('/').map(|r| 1 + r.find(|c: char| c.is_whitespace() || c == '(' || c == '/' || c == '{' || c == '[').unwrap_or(r.len()));
        let key = key_end.map(|e| &line[1..e]);
        let after = key_end.map_or("", |e| &line[e..]);
        if line.contains("/shareddict") && line.contains("where") {
            self.infi = false;
            self.inprivate = false;
            return;
        }
        if key == Some("Encoding") && !self.doneencoding {
            if after.contains("StandardEncoding") {
                self.fd.encoding_name = "AdobeStandard".into();
                (0..256).for_each(|i| self.fd.encoding[i] = crate::agl::standard_encoding(i).map(str::to_string).or_else(|| Some(".notdef".into())));
            } else if after.contains("ISOLatin1Encoding") {
                self.fd.encoding_name = "ISO8859-1".into();
                let latin = crate::encoding::code_page("ISO8859-1").map(|(_, e)| e.chars());
                (0..256).for_each(|i| {
                    let c = if i < 0x20 { None } else { latin.as_ref().and_then(|t| t.get(i - 0x20).copied()) };
                    self.fd.encoding[i] = Some(c.map_or(".notdef".to_string(), |c| crate::namelist::name(crate::namelist::FOR_NEW_FONTS, c as u32)));
                });
            } else {
                self.fd.encoding_name = "Custom".into();
                self.inencoding = true;
            }
            self.infi = false;
            self.inprivate = false;
            self.doneencoding = true;
            let a = after.trim_start_matches([' ', '\t']);
            if let Some(rest) = a.strip_prefix('[') {
                self.simpleencoding = true;
                self.simple_pos = 0;
                self.simple_encoding(rest);
            }
            return;
        }
        if (line.contains("/Private") || line.contains("/FontInfo")) && line.contains("/Blend") {
            self.infi = false;
            self.inprivate = false;
            if line.contains("/Private") {
                self.inblendprivate = true;
            } else {
                self.inblendfi = true;
            }
            return;
        }
        if self.infi {
            if self.multiline {
                self.multi_private = false;
                self.continue_value(line);
                return;
            }
            let Some(key) = key else {
                if line.starts_with("end") || line.starts_with(">>") {
                    self.infi = false;
                }
                return;
            };
            match key {
                "version" => self.fd.version = Some(get_string(after)),
                "Notice" | "Copyright" => self.fd.notice = Some(get_string(after)),
                "FullName" => {
                    if self.fd.fullname.is_none() {
                        self.fd.fullname = Some(get_string(after));
                    }
                }
                "FamilyName" => self.fd.familyname = Some(get_string(after)),
                "Weight" => self.fd.weight = Some(get_string(after)),
                "ItalicAngle" => self.fd.italicangle = leading_number(after),
                "UnderlinePosition" => self.fd.underlineposition = leading_number(after),
                "UnderlineThickness" => self.fd.underlinethickness = leading_number(after),
                "ascent" => self.fd.ascent = leading_int(after),
                "descent" => self.fd.descent = leading_int(after),
                "FSType" => self.fd.fstype = leading_int(after),
                "BlendDesignPositions" | "BlendDesignMap" | "BlendAxisTypes" => self.add_value(false, key, after),
                _ => {}
            }
            return;
        }
        if self.inblend {
            if key.is_none() && !line.starts_with('/') && line.contains("end") {
                self.inblend = false;
            }
            return;
        }
        if self.inblendprivate || self.inblendfi {
            if self.multiline {
                self.multi_private = false;
                self.continue_value(line);
            } else if key.is_none() {
                if !line.starts_with('/') && line.contains("end") {
                    self.inblendprivate = false;
                    self.inblendfi = false;
                    self.inprivate = true;
                }
            } else if let Some(k) = key {
                self.add_value(false, k, after);
            }
            return;
        }
        if self.inprivate {
            if line.contains("/CharStrings") && line.contains("dict") {
                self.inchars = true;
                self.insubs = false;
                return;
            } else if line.contains("/Subrs") {
                self.insubs = true;
                self.inchars = false;
                return;
            } else if self.multiline {
                self.multi_private = true;
                self.continue_value(line);
                return;
            }
            let Some(key) = key else {
                if !line.starts_with('/') {
                    let mut pt = line;
                    while let Some(at) = pt.find("end") {
                        if self.inchars {
                            self.inchars = false;
                        } else {
                            self.inprivate = false;
                        }
                        pt = &pt[at + 3..];
                    }
                }
                return;
            };
            match key {
                "ND" | "|-" | "NP" | "|" | "RD" | "-|" | "password" | "MinFeature" => {}
                "UniqueID" => {
                    if self.fd.uniqueid == 0 {
                        self.fd.uniqueid = leading_int(after);
                    }
                }
                _ => self.add_value(true, key, after),
            }
            return;
        }
        if line.contains("/Private") && (line.contains("dict") || line.contains("<<")) {
            self.infi = false;
            self.inprivate = true;
            return;
        }
        if line.contains("/FontInfo") && (line.contains("dict") || line.contains("<<")) {
            self.inprivate = false;
            self.infi = !line.contains("end");
            return;
        }
        if line.contains("/Blend") && line.contains("dict") {
            self.inblend = true;
            return;
        }
        if line.contains("/CharStrings") && line.contains("dict") && self.fd.fonttype != 3 {
            self.inchars = true;
            self.insubs = false;
            self.infi = false;
            self.inprivate = false;
            return;
        }
        if self.multiline {
            self.multi_private = false;
            self.continue_value(line);
            return;
        }
        let Some(key) = key else { return };
        match key {
            "FontName" => {
                if self.fd.fontname.is_none() {
                    self.fd.fontname = Some(get_token(after));
                }
            }
            "PaintType" => self.fd.painttype = leading_int(after),
            "FontType" => self.fd.fonttype = leading_int(after),
            "FontMatrix" => {
                if self.fd.fontmatrix[0] == 0.0 {
                    real_array(after, &mut self.fd.fontmatrix);
                }
            }
            "FontBBox" => real_array(after, &mut self.fd.fontbb),
            "UniqueID" | "UniqueId" => {
                if self.fd.uniqueid == 0 {
                    self.fd.uniqueid = leading_int(after);
                }
            }
            "XUID" => {
                if self.fd.xuid[0] == 0 {
                    let mut v = [0f64; 20];
                    real_array(after, &mut v);
                    (0..20).for_each(|i| self.fd.xuid[i] = v[i] as i64);
                }
            }
            "StrokeWidth" => self.fd.strokewidth = leading_number(after),
            _ => {}
        }
    }
}

/// Binary charstrings (`n RD <n bytes>`) become a short marker so the
/// text splits into lines as FontForge's reads take them (findstring
/// skips exactly n bytes).
fn strip_binary(b: &[u8]) -> String {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // `<digits> RD ` or `<digits> -| `.
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_digit()) {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let tag = b.get(j..j + 4);
            if matches!(tag, Some(b" RD ") | Some(b" -| ")) {
                let n: usize = std::str::from_utf8(&b[i..j]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
                out.extend_from_slice(&b[i..j + 4]);
                out.extend_from_slice(b"<bin>");
                i = (j + 4 + n).min(b.len());
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads the clear text and the decrypted private part.
pub fn parse(clear: &[u8], private: &[u8]) -> FontDict {
    let mut p = Parser { fd: FontDict { fstype: -1, encoding: vec![None; 256], ..Default::default() }, ..Default::default() };
    for text in [strip_binary(clear), strip_binary(private)] {
        for line in text.split(['\n', '\r']) {
            p.parse_line(line);
        }
    }
    p.fd
}

/// copyparse (splineutil.c): PostScript string escapes undone; Latin-1 when
/// the bytes are not UTF-8; then StripToASCII.
pub fn copyparse(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
            let c = b[i];
            let ch = match c {
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'b' => 8,
                b'f' => 12,
                b'0'..=b'7' => {
                    let mut v = 0u32;
                    let mut k = 0;
                    while k < 3 && i < b.len() && (b'0'..=b'7').contains(&b[i]) {
                        v = (v << 3) + (b[i] - b'0') as u32;
                        i += 1;
                        k += 1;
                    }
                    i -= 1;
                    v as u8
                }
                other => other,
            };
            out.push(ch);
            i += 1;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let text = match String::from_utf8(out.clone()) {
        Ok(t) => t,
        Err(_) => out.iter().map(|&c| c as char).collect(),
    };
    crate::sfntnames::strip_to_ascii(&text)
}
