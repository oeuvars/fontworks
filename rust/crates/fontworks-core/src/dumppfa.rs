//! FontForge's Type 1 font output, ported from dumppfa.c: the clear text
//! (dumprequiredfontinfo, dumpfontcomments, dumpfontinfo, the encoding),
//! the eexec part (dumpprivatestuff with OtherSubrs, Subrs and
//! CharStrings) with FontForge's encryption and its sequence of "random"
//! leading bytes, and `.pfa` hex or `.pfb` segments. Charstrings come from
//! [`crate::splinesave::type1`].

use crate::font::Font;
use crate::splinesave::{self as ss, Sc};

const C1: u16 = 52845;
const C2: u16 = 22719;

/// The eexec stream: FontForge's encodehex / encodebin.
struct Eexec {
    r: u16,
    hexline: usize,
    binary: bool,
    out: Vec<u8>,
}

impl Eexec {
    fn put(&mut self, plain: u8) {
        let c = plain ^ (self.r >> 8) as u8;
        self.r = (c as u16).wrapping_add(self.r).wrapping_mul(C1).wrapping_add(C2);
        if self.binary {
            self.out.push(c);
        } else {
            self.out.extend(format!("{c:02X}").bytes());
            self.hexline += 2;
            if self.hexline > 70 {
                self.out.push(b'\n');
                self.hexline = 0;
            }
        }
    }
    fn str(&mut self, s: &str) {
        s.bytes().for_each(|b| self.put(b));
    }
    fn bytes(&mut self, b: &[u8]) {
        b.iter().for_each(|b| self.put(*b));
    }
}

/// The static byte sequences startfileencoding and encodestrout advance
/// on every call.
struct Random {
    file: [u8; 4],
    strings: [u8; 10],
}

impl Random {
    fn new() -> Random {
        Random { file: [0xaa, 0x55, 0x3e, 0x4d], strings: [0xaa, 0x55, 0x3e, 0x4d, 0x89, 0x98, b'a', b'4', 0, 0xff] }
    }
    fn bump_file(&mut self) {
        let f = &mut self.file;
        f[0] = f[0].wrapping_add(3);
        f[1] = f[1].wrapping_add(5);
        f[2] = f[2].wrapping_add(7);
        f[3] = f[3].wrapping_add(11);
    }
    /// startfileencoding: in binary, bytes until one encrypts to a non-hex
    /// character.
    fn start(&mut self, binary: bool) -> Eexec {
        self.bump_file();
        let hex = |c: u8| c.is_ascii_hexdigit();
        if binary {
            let hex = |c: u8| c.is_ascii_hexdigit();
            loop {
                let mut r: u16 = 55665;
                let c0 = self.file[0] ^ (r >> 8) as u8;
                if !(c0.is_ascii_whitespace() || c0 == 0x0b) {
                    let mut c = c0;
                    let mut found = !hex(c);
                    for k in 1..4 {
                        if found {
                            break;
                        }
                        r = (c as u16).wrapping_add(r).wrapping_mul(C1).wrapping_add(C2);
                        c = self.file[k] ^ (r >> 8) as u8;
                        found = !hex(c);
                    }
                    if found {
                        break;
                    }
                }
                self.bump_file();
            }
        }
        let mut e = Eexec { r: 55665, hexline: 0, binary, out: Vec::new() };
        let f = self.file;
        f.iter().for_each(|b| e.put(*b));
        e
    }
    /// encodestrout: a charstring encrypted with `leniv` leading bytes.
    fn charstring(&mut self, value: &[u8], leniv: i64) -> Vec<u8> {
        let s = &mut self.strings;
        s[0] = s[0].wrapping_add(3);
        s[1] = s[1].wrapping_add(5);
        s[2] = s[2].wrapping_add(7);
        s[3] = s[3].wrapping_add(11);
        s[4] = s[4].wrapping_add(13);
        let mut r: u16 = 4330;
        let mut out = Vec::new();
        let mut enc = |p: u8, r: &mut u16| {
            let c = p ^ (*r >> 8) as u8;
            *r = (c as u16).wrapping_add(*r).wrapping_mul(C1).wrapping_add(C2);
            out.push(c);
        };
        let mut l = leniv;
        while l > 0 {
            let p = self.strings[(l % 10) as usize];
            l -= 1;
            enc(p, &mut r);
        }
        value.iter().for_each(|p| enc(*p, &mut r));
        out
    }
}

/// C's `%g`.
fn g(v: f64) -> String {
    crate::ffscript::format_g(v)
}

/// dumpcarefully: octal escapes for what PostScript strings cannot hold.
fn carefully(s: &str) -> String {
    s.bytes().map(|ch| if !(b' '..0x7f).contains(&ch) || ch == b'\\' || ch == b'(' || ch == b')' { format!("\\{}{}{}", (b'0' + (ch >> 6)) as char, (b'0' + ((ch >> 3) & 7)) as char, (b'0' + (ch & 7)) as char) } else { (ch as char).to_string() }).collect()
}

/// dumpascomments.
fn as_comments(s: &str) -> String {
    let mut out = String::from("% ");
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < b.len() {
        let ch = b[i];
        i += 1;
        if ch == '\n' || ch == '\r' {
            out.push('\n');
            if ch == '\r' && b.get(i) == Some(&'\n') {
                i += 1;
            }
            if i >= b.len() {
                return out;
            }
            out += "% ";
        } else {
            out.push(ch);
        }
    }
    out + "\n"
}

fn ps_name(font: &Font) -> String {
    let i = &font.info;
    if i.postscript_name.is_empty() { format!("{}-{}", i.family, i.style).replace(' ', "") } else { i.postscript_name.clone() }
}

fn info_str(font: &Font, key: &str) -> Option<String> {
    crate::fontinfo::get(font, key).and_then(|v| v.as_string().map(str::to_string)).filter(|s| !s.is_empty())
}

/// dumpfontcomments.
fn font_comments(font: &Font) -> String {
    let i = &font.info;
    let mut o = format!("%%Title: {}\n%Version: {}\n", ps_name(font), i.version);
    o += &format!("%%CreationDate: {}", crate::metricsfiles::ctime());
    if let Some(a) = crate::font::author() {
        o += &format!("%%Creator: {a}\n");
    }
    let c = &i.copyright;
    if !c.is_empty() {
        // Lines of at most 60 characters, broken at white space.
        let b = c.as_bytes();
        let mut strt = 0;
        while strt < b.len() {
            let mut pt = strt;
            while pt < strt + 60 && pt < b.len() {
                let npt = b[pt..].iter().position(|ch| b"\n\t\r ".contains(ch)).map_or(b.len(), |k| pt + k);
                if npt < strt + 60 || pt == strt {
                    pt = npt;
                    if pt < b.len() && b[pt].is_ascii_whitespace() {
                        pt += 1;
                        if b[pt - 1] == b'\n' || b[pt - 1] == b'\r' {
                            break;
                        }
                    }
                } else {
                    break;
                }
            }
            o += if strt == 0 { "%Copyright: " } else { "%Copyright:  " };
            let end = if pt < b.len() { pt - 1 } else { pt };
            o += &String::from_utf8_lossy(&b[strt..end.max(strt)]);
            o.push('\n');
            strt = pt;
        }
    }
    if let Some(cm) = crate::fontinfo::get(font, "note").and_then(|v| v.as_string().map(str::to_string)).filter(|s| !s.is_empty()) {
        o += &as_comments(&cm);
    }
    o + "% Generated by FontForge 20251009 (http://fontforge.sf.net/)\n%%EndComments\n\n"
}

/// dumpfontinfo.
fn font_info(font: &Font, fixed: bool) -> String {
    let i = &font.info;
    let (asc, desc) = (crate::pfminfo::ascent(font), crate::pfminfo::descent(font));
    let fullname = info_str(font, "postscriptFullName");
    let weight = crate::pfminfo::weight_name(font);
    let fstype = crate::pfminfo::output_state(font).fstype;
    let (upos, uwidth) = crate::pfminfo::underline(font);
    let nonempty = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let (family, copyright, version) = (nonempty(&i.family), nonempty(&i.copyright), nonempty(&i.version));
    let mut cnt = [family.is_some(), fullname.is_some(), copyright.is_some(), weight.is_some(), fstype != -1, version.is_some()].iter().filter(|b| **b).count() + 2;
    cnt += (upos != 0.0) as usize + (uwidth != 0.0) as usize + (asc != 8 * (asc + desc) / 10) as usize;
    let mut o = format!("/FontInfo {cnt} dict dup begin\n");
    if let Some(v) = &version {
        o += &format!(" /version ({}) readonly def\n", carefully(v));
    }
    if let Some(c) = &copyright {
        o += &format!(" /Notice ({}) readonly def\n", carefully(c));
        if c.contains('\n') || c.contains('\r') {
            o += &as_comments(c);
        }
    }
    if let Some(f) = &fullname {
        o += &format!(" /FullName ({}) readonly def\n", carefully(f));
    }
    if let Some(f) = &family {
        o += &format!(" /FamilyName ({}) readonly def\n", carefully(f));
    }
    if let Some(w) = &weight {
        o += &format!(" /Weight ({w}) readonly def\n");
    }
    if fstype != -1 {
        o += &format!(" /FSType {fstype} def\n");
    }
    o += &format!(" /ItalicAngle {} def\n", g(ss::widen(i.italic_angle)));
    o += &format!(" /isFixedPitch {} def\n", if fixed { "true" } else { "false" });
    if upos != 0.0 {
        o += &format!(" /UnderlinePosition {} def\n", g(upos));
    }
    if uwidth != 0.0 {
        o += &format!(" /UnderlineThickness {} def\n", g(uwidth));
    }
    if asc != 8 * (asc + desc) / 10 {
        o += &format!(" /ascent {asc} def\n");
    }
    o + "end readonly def\n"
}

/// SFOneWidth, and whether that makes the font fixed pitch.
fn one_width(scs: &[Sc]) -> (i32, bool) {
    let mut pitch = 0; // 0 unknown, 1 fixed, 2 dual, 3 variable
    let mut width = -1;
    for sc in scs.iter().filter(|s| s.worth && s.name != ".null" && s.name != "nonmarkingreturn" && (s.name != ".notdef" || !s.splines.is_empty())) {
        let w = sc.width as i16 as i32;
        if w == 0 {
            continue;
        }
        match pitch {
            0 => {
                width = w;
                pitch = 1;
            }
            1 if w == 2 * width => pitch = 2,
            1 if 2 * w == width => {
                width = w;
                pitch = 2;
            }
            1 if w != width => {
                width = -1;
                pitch = 3;
                break;
            }
            2 if w != width && w != 2 * width => {
                width = -1;
                pitch = 3;
                break;
            }
            _ => {}
        }
    }
    (if pitch == 0 { -2 } else { width }, pitch == 1 || pitch == 2)
}

/// SFFindNotdef.
fn find_notdef(scs: &[Sc], fixed: i32) -> Option<usize> {
    let worth = |i: usize| scs[i].worth;
    let named = |i: usize| scs[i].name == ".notdef";
    if fixed == -2 {
        let mut pos = None;
        let mut width = -1;
        (0..scs.len()).filter(|&i| worth(i)).for_each(|i| {
            if named(i) {
                pos = pos.or(Some(i));
            } else if width == -1 {
                width = scs[i].width;
            } else if width != scs[i].width {
                width = -2;
            }
        });
        if width >= 0 && scs.len() > 2 && pos.is_some_and(|p| scs[p].width != width) {
            pos = (0..scs.len()).find(|&i| worth(i) && named(i) && scs[i].width == width);
        }
        pos
    } else if fixed >= 0 {
        (0..scs.len()).find(|&i| worth(i) && named(i) && scs[i].width == fixed)
    } else {
        (0..scs.len()).find(|&i| worth(i) && named(i))
    }
}

/// The 256-slot encoding of the clear text.
fn encoding(font: &Font, scs: &[Sc]) -> Vec<String> {
    let slots = crate::encoding::encoding_slots(font);
    let mut map: Vec<Option<usize>> = vec![None; 256];
    slots.iter().enumerate().for_each(|(gi, &s)| {
        if (0..256).contains(&s) && map[s as usize].is_none() {
            map[s as usize] = Some(gi);
        }
    });
    ss::dup_slots(font).into_iter().filter(|(s, _)| *s < 256).for_each(|(s, g)| map[s] = Some(g));
    map.iter().map(|g| g.filter(|g| scs[*g].worth).map_or(".notdef".to_string(), |g| scs[g].name.clone())).collect()
}

/// A Type 1 font as FontForge's `.pfa` (hex) or `.pfb` (`binary`) output.
pub fn type1(font: &Font, binary: bool) -> Vec<u8> {
    let round = true;
    let mut scs = ss::build(font);
    let private = crate::psdict::entries(font);
    let get = |k: &str| private.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let name = ps_name(font);
    let (asc, desc) = (crate::pfminfo::ascent(font), crate::pfminfo::descent(font));
    let (fixed, fixed_pitch) = one_width(&scs);
    let bounds = ss::font_bounds(&scs);
    // dumprequiredfontinfo.
    let mut clear = format!("%!PS-AdobeFont-1.0: {name} {}\n", font.info.version);
    clear += &font_comments(font);
    let info = font_info(font, fixed_pitch);
    clear += &format!("{} dict begin\n/FontType 1 def\n", 10);
    let m = 1.0 / (asc + desc) as f64;
    clear += &format!("/FontMatrix [{} 0 0 {} 0 0 ]readonly def\n", g(m), g(m));
    clear += &format!("/FontName /{name} def\n");
    clear += &format!("/FontBBox {{{} {} {} {} }}readonly def\n", g(bounds.minx.floor()), g(bounds.miny.floor()), g(bounds.maxx.ceil()), g(bounds.maxy.ceil()));
    clear += "/PaintType 0 def\n";
    clear += &info;
    let enc = encoding(font, &scs);
    let std = enc.iter().enumerate().all(|(i, n)| n == ".notdef" || crate::agl::standard_encoding(i) == Some(n.as_str()));
    if std {
        clear += "/Encoding StandardEncoding def\n";
    } else {
        clear += "/Encoding 256 array\n 0 1 255 { 1 index exch /.notdef put} for\n";
        enc.iter().enumerate().filter(|(_, n)| *n != ".notdef").for_each(|(i, n)| clear += &format!("dup {i}/{n} put\n"));
        clear += "readonly def\n";
    }
    clear += "currentdict end\ncurrentfile eexec\n";
    // dumpprivatestuff.
    let flex_max = ss::font_is_flexible(&mut scs, &private, false);
    let iscjk = get("LanguageGroup").map_or(false, |v| ss::strtol(&v) != 0);
    let weight = crate::pfminfo::weight_name(font);
    let pfm = crate::pfminfo::output_state(font);
    let isbold = weight.as_deref().is_some_and(|w| ["Bold", "Heavy", "Black", "Grass", "Fett"].iter().any(|k| w.to_lowercase().contains(&k.to_lowercase()))) || (pfm.pfmset && pfm.weight >= 700);
    let (hasbold, hasblue, hash, hasv, hasshift, haslg) = (get("ForceBold").is_some(), get("BlueValues").is_some(), get("StdHW").is_some(), get("StdVW").is_some(), get("BlueShift").is_some(), get("LanguageGroup").is_some());
    let (mut blues, mut other) = ([0.0f64; 14], [0.0f64; 10]);
    if !hasblue {
        (blues, other) = ss::find_blues(&scs);
    }
    let bluescale = ss::blue_scale_figure(&private, Some(&blues), Some(&other));
    let std_of = |snaps: &[f64; 12], cnt: &[f64; 12]| {
        let mut mi: Option<usize> = None;
        (0..12).take_while(|&i| snaps[i] != 0.0).for_each(|i| {
            if mi.is_none_or(|m| cnt[i] > cnt[m]) {
                mi = Some(i);
            }
        });
        mi.map_or(0.0, |m| snaps[m])
    };
    let (snaph, cnth) = if hash { ([0.0; 12], [0.0; 12]) } else { ss::figure_stems(&scs, true) };
    let (snapv, cntv) = if hasv { ([0.0; 12], [0.0; 12]) } else { ss::figure_stems(&scs, false) };
    let (stdhw, stdvw) = (if hash { 0.0 } else { std_of(&snaph, &cnth) }, if hasv { 0.0 } else { std_of(&snapv, &cntv) });
    // SplineFont2ChrsSubrs: .notdef, then every other glyph in font order.
    let notdef = find_notdef(&scs, fixed);
    let mut glyphs: Vec<Option<usize>> = vec![notdef];
    (0..scs.len()).filter(|&i| scs[i].worth && scs[i].name != ".notdef").for_each(|i| glyphs.push(Some(i)));
    let notdef_width = if fixed == -1 || fixed == -2 { (asc + desc) / 2 } else { fixed };
    let mut subrs = ss::initial_subrs();
    let chars = ss::type1(&mut scs, &glyphs, &mut subrs, round, iscjk, false, notdef_width);
    let names: Vec<String> = glyphs.iter().map(|g| g.map_or(".notdef".to_string(), |g| scs[g].name.clone())).collect();
    let mut cnt = 0;
    cnt += (!hasblue) as usize + (!hasshift && flex_max >= 7) as usize + (bluescale != -1.0) as usize + 1;
    cnt += (!hasblue && (other[0] != 0.0 || other[1] != 0.0)) as usize + 1 + 3;
    cnt += (!haslg && iscjk) as usize;
    if !hash {
        cnt += (stdhw != 0.0) as usize + (snaph[0] != 0.0) as usize;
    }
    if !hasv {
        cnt += (stdvw != 0.0) as usize + (snapv[0] != 0.0) as usize;
    }
    cnt += private.len() + 2 + (flex_max > 0) as usize + (hasbold || isbold) as usize;
    let mut p = String::from("dup\n");
    p += &format!("/Private {cnt} dict dup begin\n/RD{{string currentfile exch readstring pop}}executeonly def\n/ND{{noaccess def}}executeonly def\n/NP{{noaccess put}}executeonly def\n/MinFeature{{16 16}}ND\n/password 5839 def\n");
    let arr = |name: &str, a: &[f64], even: bool| {
        let mut len = a.iter().rposition(|v| *v != 0.0).map_or(0, |k| k + 1);
        if even && len & 1 == 1 {
            len += 1;
        }
        format!("/{name} [{}]", a[..len].iter().map(|v| format!("{} ", g(*v))).collect::<String>())
    };
    if !hasblue {
        p += &format!("{}ND\n", arr("BlueValues", &blues, true));
        if other[0] != 0.0 || other[1] != 0.0 {
            p += &format!("{}ND\n", arr("OtherBlues", &other, true));
        }
    }
    if !hash {
        if stdhw != 0.0 {
            p += &format!("/StdHW [{}] ND\n", g(stdhw));
        }
        if snaph[0] != 0.0 {
            p += &format!("{}ND\n", arr("StemSnapH", &snaph, false));
        }
    }
    if !hasv {
        if stdvw != 0.0 {
            p += &format!("/StdVW [{}] ND\n", g(stdvw));
        }
        if snapv[0] != 0.0 {
            p += &format!("{}ND\n", arr("StemSnapV", &snapv, false));
        }
    }
    if !hasshift && flex_max >= 7 {
        p += &format!("/BlueShift {} def\n", flex_max + 1);
    }
    if bluescale != -1.0 {
        p += &format!("/BlueScale {} def\n", g(bluescale));
    }
    if isbold && !hasbold {
        p += "/ForceBold true def\n";
    }
    if !haslg && iscjk {
        p += "/LanguageGroup 1 def\n";
    }
    private.iter().for_each(|(k, v)| {
        let nd = ["BlueValues", "OtherBlues", "StdHW", "StdVW", "StemSnapH", "StemSnapV"].contains(&k.as_str());
        p += &format!("/{k} {v}{}\n", if nd { " ND" } else { " def" });
    });
    // dumpothersubrs.
    p += "/OtherSubrs \n";
    match crate::ps_write::loaded_other_subrs() {
        Some((copyright, list)) => {
            p += &copyright;
            p += "[ ";
            let (min, max) = (if flex_max > 0 { 0 } else { 3 }, if iscjk { 13 } else { 3 });
            (0..min).for_each(|_| p += " {}\n");
            (min..=max).for_each(|j| p += &format!("{}\n", list.get(j).map_or("{}", String::as_str)));
        }
        None => {
            p += crate::ps_procs::OTHERSUBRS_COPYRIGHT;
            p += "[ ";
            let body = [crate::ps_procs::OTHERSUBRS0, crate::ps_procs::OTHERSUBRS1, crate::ps_procs::OTHERSUBRS2, crate::ps_procs::OTHERSUBRS3];
            let (min, max) = (if flex_max > 0 { 0 } else { 3 }, if iscjk { 13 } else { 3 });
            (0..min).for_each(|_| p += " {}\n");
            (min..=max).for_each(|j| {
                p += match j {
                    0..=3 => body[j],
                    13 => crate::ps_procs::OTHERSUBRS13,
                    _ => crate::ps_procs::OTHERSUBRS4_12,
                }
            });
        }
    }
    p += "] ND\n";
    let leniv = get("lenIV").map_or(4, |v| ss::strtol(&v));
    let mut rnd = Random::new();
    let mut e = rnd.start(binary);
    e.str(&p);
    e.str(&format!("/Subrs {} array\n", subrs.len()));
    subrs.iter().enumerate().for_each(|(i, s)| {
        e.str(&format!("dup {i} {} RD ", s.len() as i64 + leniv));
        let c = rnd.charstring(s, leniv);
        e.bytes(&c);
        e.str(" NP\n");
    });
    e.str("ND\n");
    e.str(&format!("2 index /CharStrings {} dict dup begin\n", chars.len()));
    chars.iter().zip(&names).for_each(|(cs, n)| {
        e.str(&format!("/{n} {} RD ", cs.len() as i64 + leniv));
        let c = rnd.charstring(cs, leniv);
        e.bytes(&c);
        e.str(" ND\n");
    });
    e.str("end end\nreadonly put\nput\n");
    e.str("dup/FontName get exch definefont pop\n mark currentfile closefile\n");
    let encrypted = e.out;
    let mut trailer = String::from("\n");
    (0..8).for_each(|_| trailer += "0000000000000000000000000000000000000000000000000000000000000000\n");
    trailer += "cleartomark\n";
    if binary {
        let seg = |kind: u8, data: &[u8]| [&[0x80, kind][..], &(data.len() as u32).to_le_bytes(), data].concat();
        [seg(1, clear.as_bytes()), seg(2, &encrypted), seg(1, trailer.as_bytes()), vec![0x80, 3]].concat()
    } else {
        [clear.into_bytes(), encrypted, trailer.into_bytes()].concat()
    }
}
