//! PostScript font output, as FontForge's dumppfa.c writes it: Type 1
//! (`.pfa` hex, `.pfb` segmented binary), Type 3 (outlines as PostScript
//! procedures), Type 0 (a composite of re-encoded Type 1 blocks), CID-keyed
//! CIDFontType 0, Type 42 (a TrueType font wrapped in PostScript, plain or
//! CIDFontType 2) and Multiple Master Type 1.
//!
//! Charstrings are Type 1: `hsbw` with a zero sidebearing point, stem
//! hints, relative moves, lines and curves (quadratics raised), closepath
//! and endchar. Components are drawn in. Charstrings and the private part
//! use the Type 1 encryption with four leading zero bytes.

use crate::font::Font;
use crate::outline::PathEl;
use crate::ps_procs;

const CHARSTRING_KEY: u16 = 4330;
const EEXEC_KEY: u16 = 55665;

fn encrypt(plain: &[u8], key: u16) -> Vec<u8> {
    let mut r = key;
    [0u8; 4]
        .iter()
        .chain(plain)
        .map(|&p| {
            let c = p ^ (r >> 8) as u8;
            r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
            c
        })
        .collect()
}

/// A Type 1 charstring number; fractions as `a b div`.
fn num(out: &mut Vec<u8>, v: f64) {
    let r = v.round();
    if (v - r).abs() > 0.004 {
        int(out, (v * 100.0).round() as i32);
        int(out, 100);
        out.extend([12, 12]);
    } else {
        int(out, r as i32);
    }
}

fn int(out: &mut Vec<u8>, i: i32) {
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
            out.push(255);
            out.extend(i.to_be_bytes());
        }
    }
}

/// One glyph's Type 1 charstring (unencrypted).
fn charstring(outline: &[PathEl], advance: f64, stems: &crate::pshints::Stems) -> Vec<u8> {
    let mut out = Vec::new();
    num(&mut out, 0.0);
    num(&mut out, advance);
    out.push(13);
    let fits = |l: &[(f64, f64)]| l.windows(2).all(|w| w[0].0 + w[0].1.max(0.0) <= w[1].0);
    if fits(&stems.h) && fits(&stems.v) {
        stems.h.iter().for_each(|&(a, w)| {
            num(&mut out, a);
            num(&mut out, w);
            out.push(1);
        });
        stems.v.iter().for_each(|&(a, w)| {
            num(&mut out, a);
            num(&mut out, w);
            out.push(3);
        });
    }
    let mut pen = (0.0f64, 0.0f64);
    let mut open = false;
    let rel = |pen: &mut (f64, f64), out: &mut Vec<u8>, pts: &[(f64, f64)], op: u8| {
        pts.iter().for_each(|&(px, py)| {
            num(out, px - pen.0);
            num(out, py - pen.1);
            *pen = (px, py);
        });
        out.push(op);
    };
    outline.iter().for_each(|e| match *e {
        PathEl::MoveTo(a, b) => {
            if open {
                out.push(9);
            }
            rel(&mut pen, &mut out, &[(a, b)], 21);
            open = true;
        }
        PathEl::LineTo(a, b) => rel(&mut pen, &mut out, &[(a, b)], 5),
        PathEl::QuadTo(qx, qy, a, b) => {
            let (px, py) = pen;
            let c1 = (px + (qx - px) * 2.0 / 3.0, py + (qy - py) * 2.0 / 3.0);
            let c2 = (a + (qx - a) * 2.0 / 3.0, b + (qy - b) * 2.0 / 3.0);
            rel(&mut pen, &mut out, &[c1, c2, (a, b)], 8);
        }
        PathEl::CubicTo(a, b, c, d, e, f) => rel(&mut pen, &mut out, &[(a, b), (c, d), (e, f)], 8),
        PathEl::Close => {
            out.push(9);
            open = false;
        }
    });
    if open {
        out.push(9);
    }
    out.push(14);
    out
}

/// PostScript string literal contents.
fn ps_str(s: &str) -> String {
    // Parentheses and backslashes as octal escapes, as FontForge writes them.
    s.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).map(|c| if matches!(c, '(' | ')' | '\\') { format!("\\{:03o}", c as u32) } else { c.to_string() }).collect()
}

fn fmt(v: f64) -> String {
    let r = (v * 100000.0).round() / 100000.0;
    if r.fract() == 0.0 { format!("{}", r as i64) } else { format!("{r}") }
}

fn ps_name(font: &Font) -> String {
    let i = &font.info;
    if i.postscript_name.is_empty() { format!("{}-{}", i.family, i.style).replace(' ', "") } else { i.postscript_name.clone() }
}

fn bbox(font: &Font) -> [i32; 4] {
    let b = (0..font.glyphs.len()).filter_map(|i| font.bounds(i)).fold(None::<(f64, f64, f64, f64)>, |a, b| Some(a.map_or(b, |a| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))))).unwrap_or_default();
    [b.0.floor() as i32, b.1.floor() as i32, b.2.ceil() as i32, b.3.ceil() as i32]
}

/// The 256-entry encoding: each glyph at its Latin-1 code.
fn encoding(font: &Font) -> Vec<String> {
    let mut enc = vec![".notdef".to_string(); 256];
    font.glyphs.iter().for_each(|g| {
        if let Some(c) = g.unicode().map(|c| c as u32).filter(|c| *c < 256)
            && enc[c as usize] == ".notdef"
        {
            enc[c as usize] = g.name.clone();
        }
    });
    enc
}

fn encoding_text(enc: &[String]) -> String {
    let mut out = String::from("/Encoding 256 array\n 0 1 255 { 1 index exch /.notdef put} for\n");
    enc.iter().enumerate().filter(|(_, n)| *n != ".notdef").for_each(|(i, n)| out += &format!("dup {i}/{n} put\n"));
    out + "readonly def\n"
}

fn comments(font: &Font, kind: &str) -> String {
    let i = &font.info;
    let mut out = format!("{kind}: {} {}\n%%Title: {}\n%Version: {}\n%%Creator: Ductelle\n", ps_name(font), i.version, ps_name(font), i.version);
    if !i.copyright.is_empty() {
        out += &format!("% {}\n", i.copyright.replace('\n', "\n% "));
    }
    out + "%%EndComments\n"
}

fn font_info(font: &Font) -> String {
    let i = &font.info;
    format!(
        "/FontInfo 10 dict dup begin\n /version ({}) readonly def\n /Notice ({}) readonly def\n /FullName ({} {}) readonly def\n /FamilyName ({}) readonly def\n /Weight ({}) readonly def\n /ItalicAngle {} def\n /isFixedPitch false def\n /UnderlinePosition {} def\n /UnderlineThickness {} def\nend readonly def\n",
        ps_str(&i.version),
        ps_str(&i.copyright),
        ps_str(&i.family),
        ps_str(&i.style),
        ps_str(&i.family),
        ps_str(if i.weight_class >= 600.0 { "Bold" } else { "Regular" }),
        fmt(i.italic_angle),
        fmt(-i.units_per_em / 10.0),
        fmt(i.units_per_em / 20.0),
    )
}

/// The Private dict entries: blues and stems.
fn private_values(font: &Font) -> String {
    let ps = &font.info.ps;
    let arr = |v: &[f64]| format!("[{}]", v.iter().map(|x| fmt(*x)).collect::<Vec<_>>().join(" "));
    let mut out = String::new();
    out += &format!("/BlueValues {} def\n", arr(&ps.blue_values));
    if !ps.other_blues.is_empty() {
        out += &format!("/OtherBlues {} def\n", arr(&ps.other_blues));
    }
    if let Some(w) = ps.stem_snap_h.first() {
        out += &format!("/StdHW [{}] def\n/StemSnapH {} def\n", fmt(*w), arr(&ps.stem_snap_h));
    }
    if let Some(w) = ps.stem_snap_v.first() {
        out += &format!("/StdVW [{}] def\n/StemSnapV {} def\n", fmt(*w), arr(&ps.stem_snap_v));
    }
    out
}

/// FontForge's standard Subrs 0 to 4 (flex and hint replacement).
const SUBRS: [&[u8]; 5] = [
    &[3 + 139, 139, 12, 16, 12, 17, 12, 17, 12, 33, 11],
    &[139, 1 + 139, 12, 16, 11],
    &[139, 2 + 139, 12, 16, 11],
    &[11],
    &[1 + 139, 3 + 139, 12, 16, 12, 17, 10, 11],
];

/// The eexec-encrypted part of a Type 1 font, before encryption.
fn private_part(font: &Font, charstrings: &[(String, Vec<u8>)], extra: &str) -> Vec<u8> {
    let mut p: Vec<u8> = Vec::new();
    p.extend(b"dup/Private 8 dict dup begin\n/RD{string currentfile exch readstring pop}executeonly def\n/ND{noaccess def}executeonly def\n/NP{noaccess put}executeonly def\n/MinFeature{16 16}ND\n/password 5839 def\n");
    p.extend(private_values(font).as_bytes());
    p.extend(extra.as_bytes());
    p.extend(format!("/Subrs {} array\n", SUBRS.len()).as_bytes());
    SUBRS.iter().enumerate().for_each(|(i, s)| {
        let e = encrypt(s, CHARSTRING_KEY);
        p.extend(format!("dup {i} {} RD ", e.len()).as_bytes());
        p.extend(e);
        p.extend(b" NP\n");
    });
    p.extend(b"ND\n");
    p.extend(format!("2 index /CharStrings {} dict dup begin\n", charstrings.len()).as_bytes());
    charstrings.iter().for_each(|(n, cs)| {
        let e = encrypt(cs, CHARSTRING_KEY);
        p.extend(format!("/{n} {} RD ", e.len()).as_bytes());
        p.extend(e);
        p.extend(b" ND\n");
    });
    p.extend(b"end\nend\nreadonly put\nnoaccess put\ndup/FontName get exch definefont pop\nmark currentfile closefile\n");
    p
}

fn glyph_charstrings(font: &Font) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = font.glyphs.iter().enumerate().map(|(i, g)| (g.name.clone(), charstring(&font.ps_outline(i), g.advance, &g.stems))).collect();
    if !v.iter().any(|(n, _)| n == ".notdef") {
        v.insert(0, (".notdef".into(), charstring(&[], 0.0, &Default::default())));
    }
    v
}

/// Joins the clear text and the encrypted part as `.pfa` or `.pfb`.
fn package(clear: &str, private: &[u8], binary: bool) -> Vec<u8> {
    let encrypted = encrypt(private, EEXEC_KEY);
    let trailer = format!("{}cleartomark\n", "0000000000000000000000000000000000000000000000000000000000000000\n".repeat(8));
    if binary {
        let seg = |kind: u8, data: &[u8]| [&[0x80, kind][..], &(data.len() as u32).to_le_bytes(), data].concat();
        [seg(1, clear.as_bytes()), seg(2, &encrypted), seg(1, trailer.as_bytes()), vec![0x80, 3]].concat()
    } else {
        let hex: String = encrypted.chunks(32).map(|c| c.iter().map(|b| format!("{b:02x}")).collect::<String>() + "\n").collect();
        format!("{clear}{hex}{trailer}").into_bytes()
    }
}

fn type1_clear(font: &Font, name: &str, enc: &[String], extra_dict: &str) -> String {
    let upm = font.info.units_per_em;
    let [a, b, c, d] = bbox(font);
    format!(
        "{}11 dict begin\n/FontType 1 def\n/FontMatrix [{} 0 0 {} 0 0 ]readonly def\n/FontName /{name} def\n/FontBBox {{{a} {b} {c} {d} }}readonly def\n/PaintType 0 def\n{}{extra_dict}{}currentdict end\ncurrentfile eexec\n",
        comments(font, "%!PS-AdobeFont-1.0"),
        fmt(1.0 / upm),
        fmt(1.0 / upm),
        font_info(font),
        encoding_text(enc),
    )
}

/// Type 1: `.pfb` when `binary`, else `.pfa`.
pub fn type1(font: &Font, binary: bool) -> Vec<u8> {
    crate::dumppfa::type1(font, binary)
}

/// Type 3: each glyph a PostScript procedure that fills its outline.
pub fn type3(font: &Font) -> Vec<u8> {
    let upm = font.info.units_per_em;
    let [a, b, c, d] = bbox(font);
    let mut out = comments(font, "%!PS-Adobe-3.0 Resource-Font");
    out += &format!("10 dict begin\n/FontType 3 def\n/FontMatrix [{} 0 0 {} 0 0] def\n/FontBBox [{a} {b} {c} {d}] def\n/FontName /{} def\n", fmt(1.0 / upm), fmt(1.0 / upm), ps_name(font));
    out += &font_info(font);
    out += &encoding_text(&encoding(font));
    out += "/BuildChar { 1 index /Encoding get exch get 1 index /BuildGlyph get exec } bind def\n";
    out += "/BuildGlyph { 2 copy exch /CharProcs get exch 2 copy known not { pop /.notdef} if get exch pop 0 exch exec pop pop fill} bind def\n";
    let procs: Vec<String> = font
        .glyphs
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let b = font.bounds(i).unwrap_or_default();
            let mut p = format!("  /{} {{ {} 0 {} {} {} {} setcachedevice\n", g.name, fmt(g.advance), b.0.floor(), b.1.floor(), b.2.ceil(), b.3.ceil());
            let (mut cx, mut cy) = (0.0, 0.0);
            font.outline(i).iter().for_each(|e| {
                p += &match *e {
                    PathEl::MoveTo(x, y) => {
                        (cx, cy) = (x, y);
                        format!("\t{} {} moveto\n", fmt(x), fmt(y))
                    }
                    PathEl::LineTo(x, y) => {
                        (cx, cy) = (x, y);
                        format!("\t{} {} lineto\n", fmt(x), fmt(y))
                    }
                    PathEl::QuadTo(qx, qy, x, y) => {
                        let c1 = (cx + (qx - cx) * 2.0 / 3.0, cy + (qy - cy) * 2.0 / 3.0);
                        let c2 = (x + (qx - x) * 2.0 / 3.0, y + (qy - y) * 2.0 / 3.0);
                        (cx, cy) = (x, y);
                        format!("\t{} {} {} {} {} {} curveto\n", fmt(c1.0), fmt(c1.1), fmt(c2.0), fmt(c2.1), fmt(x), fmt(y))
                    }
                    PathEl::CubicTo(a, b, c, d, x, y) => {
                        (cx, cy) = (x, y);
                        format!("\t{} {} {} {} {} {} curveto\n", fmt(a), fmt(b), fmt(c), fmt(d), fmt(x), fmt(y))
                    }
                    PathEl::Close => "\tclosepath\n".into(),
                };
            });
            p + "  } bind def\n"
        })
        .collect();
    let has_notdef = font.index_of(".notdef").is_some();
    out += &format!("/CharProcs {} dict def\nCharProcs begin\n", procs.len() + !has_notdef as usize);
    if !has_notdef {
        out += &format!("  /.notdef {{ {} 0 0 0 0 0 setcachedevice }} bind def\n", fmt(upm));
    }
    procs.iter().for_each(|p| out += p);
    out += &format!("end\ncurrentdict end\n/{} exch definefont pop\n%%EOF\n", ps_name(font));
    out.into_bytes()
}

/// Type 0: a base Type 1 font named `…Base`, copies re-encoded for each
/// 256-code block of Unicode the font uses, and a composite font with
/// FMapType 2 (8/8 mapping) over them.
pub fn type0(font: &Font) -> Vec<u8> {
    let name = ps_name(font);
    let base = format!("{name}Base");
    let mut out = package(&type1_clear(font, &base, &encoding(font), ""), &private_part(font, &glyph_charstrings(font), ""), false);
    let mut t = String::from("\n/reencodedict 10 dict def\n/ReEncode\n  { reencodedict begin\n\t/newencoding exch def\n\t/newfontname exch def\n\tfindfont /basefontdict exch def\n\t/newfont basefontdict maxlength dict def\n\tbasefontdict\n\t  { exch dup dup /FID ne exch /Encoding ne and\n\t\t{ exch newfont 3 1 roll put }\n\t\t{ pop pop }\n\t\tifelse\n\t  } forall\n\tnewfont /FontName newfontname put\n\tnewfont /Encoding newencoding put\n\tnewfontname newfont definefont pop\n\tend\n  } def\n\n");
    t += &format!("/{base} /{name}NotDef [\n{}] ReEncode\n\n", " /.notdef\n".repeat(256));
    let block = |hi: u32| -> Vec<String> {
        (0..256u32).map(|lo| char::from_u32((hi << 8) | lo).and_then(|c| font.index_of_char(c)).map_or(".notdef".to_string(), |i| font.glyphs[i].name.clone())).collect()
    };
    let used: Vec<bool> = (0..256u32).map(|hi| block(hi).iter().any(|n| n != ".notdef")).collect();
    (1..256u32).filter(|h| used[*h as usize]).for_each(|hi| {
        t += &format!("/{base} /{name}{hi} [\n{}] ReEncode\n\n", block(hi).iter().map(|n| format!(" /{n}\n")).collect::<String>());
    });
    t += &format!("/{name} 21 dict dup begin\n/FontInfo /{base} findfont /FontInfo get def\n/PaintType 0 def\n/FontType 0 def\n/LanguageLevel 2 def\n/FontMatrix [1 0 0 1 0 0] readonly def\n/FMapType 2 def\n/Encoding [\n{}] readonly def\n/FDepVector [\n /{base} findfont\n", (0..256).map(|i| format!(" {i}\n")).collect::<String>());
    (1..256u32).for_each(|hi| t += &if used[hi as usize] { format!(" /{name}{hi} findfont\n") } else { format!(" /{name}NotDef findfont\n") });
    t += "  ] readonly def\nend definefont pop\n%%EOF\n";
    out.extend(t.into_bytes());
    out
}

/// CIDFontType 0: Type 1 charstrings keyed by CID, one font dict per
/// FontForge subfont, with the CIDMap and SubrMaps in the binary data.
pub fn cid(font: &Font) -> Vec<u8> {
    let name = ps_name(font);
    let (registry, ordering, supplement, fds) = font.cid.as_ref().map_or(("Adobe".to_string(), "Identity".to_string(), 0, vec![name.clone()]), |c| (c.registry.clone(), c.ordering.clone(), c.supplement, if c.fds.is_empty() { vec![name.clone()] } else { c.fds.clone() }));
    // CID of each glyph: `cidNNNNN` names (and .notdef as 0), else glyph order.
    let cid_of = |i: usize, n: &str| if n == ".notdef" { Some(0) } else if font.cid.is_some() { n.strip_prefix("cid").and_then(|v| v.parse::<usize>().ok()) } else { Some(i) };
    let mut by_cid: Vec<Option<(usize, Vec<u8>)>> = Vec::new();
    font.glyphs.iter().enumerate().for_each(|(i, g)| {
        if let Some(c) = cid_of(i, &g.name) {
            if by_cid.len() <= c {
                by_cid.resize(c + 1, None);
            }
            let fd = g.fd.unwrap_or(0).min(fds.len() as u16 - 1) as usize;
            by_cid[c] = Some((fd, encrypt(&charstring(&font.ps_outline(i), g.advance, &g.stems), CHARSTRING_KEY)));
        }
    });
    let count = by_cid.len();
    let (fd_bytes, gd_bytes) = (if fds.len() == 1 { 0 } else { 1 }, 3usize);
    let subrs: Vec<Vec<u8>> = SUBRS.iter().map(|s| encrypt(s, CHARSTRING_KEY)).collect();
    let subr_total = fds.len() * subrs.len();
    let put = |out: &mut Vec<u8>, size: usize, v: usize| out.extend(&(v as u32).to_be_bytes()[4 - size..]);
    let map_len = (count + 1) * (fd_bytes + gd_bytes);
    let subr_map_len = (subr_total + 1) * gd_bytes;
    let subr_data: usize = fds.len() * subrs.iter().map(Vec::len).sum::<usize>();
    let mut binary = Vec::new();
    let mut offset = map_len + subr_map_len + subr_data;
    by_cid.iter().for_each(|e| {
        put(&mut binary, fd_bytes, e.as_ref().map_or(0, |e| e.0));
        put(&mut binary, gd_bytes, offset);
        offset += e.as_ref().map_or(0, |e| e.1.len());
    });
    put(&mut binary, fd_bytes, 0xff);
    put(&mut binary, gd_bytes, offset);
    let mut subr_at = map_len + subr_map_len;
    let subr_maps: Vec<usize> = (0..fds.len())
        .map(|_| {
            let start = binary.len();
            subrs.iter().for_each(|s| {
                put(&mut binary, gd_bytes, subr_at);
                subr_at += s.len();
            });
            start
        })
        .collect();
    put(&mut binary, gd_bytes, subr_at);
    (0..fds.len()).for_each(|_| subrs.iter().for_each(|s| binary.extend(s)));
    by_cid.iter().flatten().for_each(|(_, cs)| binary.extend(cs));
    let upm = font.info.units_per_em;
    let [a, b, c, d] = bbox(font);
    let mut out = format!("%!PS-Adobe-3.0 Resource-CIDFont\n%%DocumentNeededResources: ProcSet (CIDInit)\n%%IncludeResource: ProcSet (CIDInit)\n%%BeginResource: CIDFont ({name})\n");
    out += &comments(font, "%");
    out += &format!("/CIDInit /ProcSet findresource begin\n\n20 dict begin\n\n/CIDFontName /{name} def\n/CIDFontVersion 1 def\n/CIDFontType 0 def\n\n/CIDSystemInfo 3 dict dup begin\n  /Registry ({}) def\n  /Ordering ({}) def\n  /Supplement {supplement} def\nend def\n\n/FontBBox [ {a} {b} {c} {d} ] def\n", ps_str(&registry), ps_str(&ordering));
    out += &font_info(font);
    out += &format!("\n/CIDMapOffset 0 def\n/FDBytes {fd_bytes} def\n/GDBytes {gd_bytes} def\n/CIDCount {count} def\n\n/FDArray {} array\n", fds.len());
    fds.iter().enumerate().for_each(|(i, fd)| {
        out += &format!("dup {i}\n\n%ADOBeginFontDict\n15 dict\n  begin\n  /FontName /{fd} def\n  /FontType 1 def\n  /FontMatrix [ {} 0 0 {} 0 0 ] def\n/PaintType 0 def\n\n  %ADOBeginPrivateDict\n  /Private 14 dict begin\n", fmt(1.0 / upm), fmt(1.0 / upm));
        out += &private_values(font);
        out += &format!("/MinFeature {{16 16}} def\n/lenIV 4 def\n/SubrMapOffset {} def\n/SDBytes {gd_bytes} def\n/SubrCount {} def\ncurrentdict end def\n\n  %ADOEndPrivateDict\n  currentdict end\n%ADOEndFontDict\n put\n\n", subr_maps[i], subrs.len());
    });
    out += "def\n\n";
    let lead = format!("(Binary) {} StartData ", binary.len());
    out += &format!("%%BeginData: {} Binary Bytes\n{lead}", binary.len() + lead.len());
    let mut bytes = out.into_bytes();
    bytes.extend(binary);
    bytes.extend(b"\n%%EndData\n%%EndResource\n%%EOF\n");
    bytes
}

/// Type 42: the TrueType bytes as `/sfnts` strings, glyphs named to their
/// glyph ids; with `cid`, a CIDFontType 2 keyed by Unicode (CIDMap).
pub fn type42(font: &Font, ttf: &[u8], cid: bool) -> Result<Vec<u8>, String> {
    use read_fonts::TableProvider;
    let src = read_fonts::FontRef::new(ttf).map_err(|e| e.to_string())?;
    let compiled = crate::open_bytes(ttf).map_err(|e| e.to_string())?;
    let name = ps_name(font);
    let [a, b, c, d] = bbox(font);
    let upm = font.info.units_per_em;
    let mut out = if cid {
        format!("%!PS-Adobe-3.0 Resource-CIDFont\n%%DocumentNeededResources: ProcSet (CIDInit)\n%%IncludeResource: ProcSet (CIDInit)\n%%BeginResource: CIDFont {name}\n{}/CIDInit /ProcSet findresource begin\n\n16 dict begin\n  /CIDFontType 2 def\n  /CIDFontName /{name} def\n  /CIDSystemInfo 3 dict dup begin\n    /Registry (Adobe) def\n    /Ordering (Identity) def\n    /Supplement 0 def\n  end def\n\n", comments(font, "%"))
    } else {
        format!("%!PS-TrueTypeFont\n{}12 dict begin\n  /FontName /{name} def\n  /FontType 42 def\n", comments(font, "%"))
    };
    out += &format!("  /FontMatrix [1 0 0 1 0 0] def\n  /PaintType 0 def\n  /FontBBox [{} {} {} {}] def\n", fmt(a as f64 / upm), fmt(b as f64 / upm), fmt(c as f64 / upm), fmt(d as f64 / upm));
    out += &font_info(font);
    if !cid {
        out += &encoding_text(&encoding(font));
    }
    // Strings of at most 65534 bytes, split between tables, each with the
    // trailing zero byte the format asks for.
    out += "  /sfnts [\n";
    let records: Vec<(usize, usize)> = src.table_directory().table_records().iter().map(|r| (r.offset() as usize, r.length() as usize)).collect();
    let mut cuts: Vec<usize> = std::iter::once(0).chain(records.iter().map(|r| r.0)).collect();
    cuts.sort();
    let mut chunks = Vec::new();
    let mut start = 0;
    cuts.iter().chain([&ttf.len()]).for_each(|&cut| {
        if cut - start > 65534 {
            // A table longer than one string is split at even offsets.
            let mut at = start;
            while cut - at > 65534 {
                chunks.push((at, at + 65532));
                at += 65532;
            }
            start = at;
        }
        if cut > start && cut - start > 0 && chunks.last().is_none_or(|c: &(usize, usize)| c.1 <= start) && (cut == ttf.len() || cut - start > 60000) {
            chunks.push((start, cut));
            start = cut;
        }
    });
    if start < ttf.len() {
        chunks.push((start, ttf.len()));
    }
    chunks.iter().for_each(|&(s, e)| {
        out += "<";
        ttf[s..e].chunks(36).enumerate().for_each(|(k, line)| {
            if k > 0 {
                out += "\n";
            }
            out += &line.iter().map(|b| format!("{b:02X}")).collect::<String>();
        });
        out += "00>\n";
    });
    out += "  ] def\n";
    if cid {
        let mut map: Vec<(u32, usize)> = compiled.glyphs.iter().enumerate().filter_map(|(gid, g)| g.unicode().filter(|c| (*c as u32) < 0x10000).map(|c| (c as u32, gid))).collect();
        map.sort();
        map.dedup_by_key(|m| m.0);
        let max = map.last().map_or(0, |m| m.0);
        out += &format!("  /CIDMap {} dict dup begin\n    0 0 def\n", map.len() + 1);
        map.iter().for_each(|(u, g)| out += &format!("    {u} {g} def\n"));
        out += &format!("  end readonly def\n  /GDBytes {} def\n  /CIDCount {} def\ncurrentdict end dup /CIDFontName get exch /CIDFont defineresource pop\nend\n%%EndResource\n%%EOF\n", if max > 65535 { 3 } else { 2 }, max + 1);
    } else {
        out += &format!("  /CharStrings {} dict dup begin\n", compiled.glyphs.len() + 1);
        if compiled.index_of(".notdef").is_none() {
            out += "    /.notdef 0 def\n";
        }
        compiled.glyphs.iter().enumerate().for_each(|(gid, g)| out += &format!("    /{} {gid} def\n", g.name));
        out += "  end readonly def\nFontName currentdict end definefont pop\n%%EOF\n";
    }
    let _ = src.head();
    Ok(out.into_bytes())
}

/// The masters of a Multiple Master font: every master's outlines must
/// match point for point. `positions` gives each master's corner in blend
/// space (0 or 1 per axis), `maps` each axis's (design, blend) pairs, and
/// `weights` the default instance's weight vector.
pub struct MultipleMaster<'a> {
    pub masters: Vec<&'a Font>,
    pub axes: Vec<String>,
    pub positions: Vec<Vec<f64>>,
    pub maps: Vec<Vec<(f64, f64)>>,
    pub weights: Vec<f64>,
}

impl<'a> MultipleMaster<'a> {
    /// From a designspace family: masters must sit on the corners of the
    /// design space, as Type 1 Multiple Master requires; the default
    /// location gives the weight vector.
    pub fn from_family(family: &crate::family::Family, fonts: &'a [Font]) -> Result<Self, String> {
        let axes = &family.axes;
        let blend = |a: &crate::family::Axis, design: f64| if a.maximum == a.minimum { 0.0 } else { (design - a.minimum) / (a.maximum - a.minimum) };
        let positions: Vec<Vec<f64>> = family.masters.iter().map(|m| axes.iter().map(|a| blend(a, m.location.get(&a.name).copied().unwrap_or(a.default))).collect()).collect();
        if positions.iter().flatten().any(|p| *p != 0.0 && *p != 1.0) || family.masters.len() != 1 << axes.len() || axes.len() > 4 {
            return Err("Multiple Master needs one master at each corner of the design space (2, 4, 8 or 16 masters)".into());
        }
        let maps = axes
            .iter()
            .map(|a| if a.map.is_empty() { vec![(a.minimum, 0.0), (a.maximum, 1.0)] } else { a.map.iter().map(|&(user, design)| (user, blend(a, design))).collect() })
            .collect();
        let default: Vec<f64> = axes.iter().map(|a| blend(a, a.default)).collect();
        let weights = positions.iter().map(|p| p.iter().zip(&default).map(|(c, d)| if *c == 1.0 { *d } else { 1.0 - d }).product()).collect();
        Ok(MultipleMaster { masters: fonts.iter().collect(), axes: axes.iter().map(|a| a.name.replace(' ', "")).collect(), positions, maps, weights })
    }
}

/// Multiple Master Type 1: each number in a charstring is the first
/// master's value followed, through OtherSubrs 14 to 18, by the other
/// masters' differences.
pub fn multiple_master(mm: &MultipleMaster, binary: bool) -> Result<Vec<u8>, String> {
    let first = mm.masters[0];
    let n = mm.masters.len();
    // Per glyph, every master's path numbers in the same order.
    let numbers = |font: &Font, i: usize| -> Vec<(u8, Vec<f64>)> {
        let mut ops = Vec::new();
        let mut pen = (0.0f64, 0.0f64);
        let rel = |pen: &mut (f64, f64), pts: &[(f64, f64)], op: u8, ops: &mut Vec<(u8, Vec<f64>)>| {
            let mut v = Vec::new();
            pts.iter().for_each(|&(px, py)| {
                v.extend([px - pen.0, py - pen.1]);
                *pen = (px, py);
            });
            ops.push((op, v));
        };
        ops.push((13, vec![0.0, font.glyphs[i].advance]));
        font.outline(i).iter().for_each(|e| match *e {
            PathEl::MoveTo(a, b) => rel(&mut pen, &[(a, b)], 21, &mut ops),
            PathEl::LineTo(a, b) => rel(&mut pen, &[(a, b)], 5, &mut ops),
            PathEl::QuadTo(qx, qy, a, b) => {
                let (px, py) = pen;
                rel(&mut pen, &[(px + (qx - px) * 2.0 / 3.0, py + (qy - py) * 2.0 / 3.0), (a + (qx - a) * 2.0 / 3.0, b + (qy - b) * 2.0 / 3.0), (a, b)], 8, &mut ops);
            }
            PathEl::CubicTo(a, b, c, d, e, f) => rel(&mut pen, &[(a, b), (c, d), (e, f)], 8, &mut ops),
            PathEl::Close => ops.push((9, Vec::new())),
        });
        ops
    };
    let charstrings: Vec<(String, Vec<u8>)> = first
        .glyphs
        .iter()
        .map(|g| {
            let all: Vec<Vec<(u8, Vec<f64>)>> = mm.masters.iter().map(|m| m.index_of(&g.name).map_or_else(Vec::new, |j| numbers(m, j))).collect();
            if all.iter().any(|a| a.len() != all[0].len() || a.iter().zip(&all[0]).any(|(x, y)| x.0 != y.0 || x.1.len() != y.1.len())) {
                return Err(format!("{} does not match across the masters", g.name));
            }
            let mut out = Vec::new();
            all[0].iter().enumerate().for_each(|(k, (op, base))| {
                let same = all.iter().all(|a| a[k].1 == *base);
                if same || base.is_empty() {
                    base.iter().for_each(|v| num(&mut out, *v));
                } else {
                    // Blend in groups of up to 6 numbers (OtherSubrs 14-18
                    // take 1, 2, 3, 4 or 6).
                    let mut at = 0;
                    while at < base.len() {
                        let k_n = [6, 4, 3, 2, 1].into_iter().find(|s| at + s <= base.len()).unwrap();
                        (at..at + k_n).for_each(|j| num(&mut out, base[j]));
                        (at..at + k_n).for_each(|j| (1..n).for_each(|m| num(&mut out, all[m][k].1[j] - base[j])));
                        int(&mut out, (k_n * n) as i32);
                        int(&mut out, match k_n { 1 => 14, 2 => 15, 3 => 16, 4 => 17, _ => 18 });
                        out.extend([12, 16]);
                        (0..k_n).for_each(|_| out.extend([12, 17]));
                        at += k_n;
                    }
                }
                out.push(*op);
            });
            out.push(14);
            Ok((g.name.clone(), out))
        })
        .collect::<Result<_, String>>()?;
    let name = ps_name(first);
    let mut info_extra = format!(
        " /BlendDesignPositions [{} ] def\n /BlendDesignMap [{} ] def\n /BlendAxisTypes [{} ] def\n",
        mm.positions.iter().map(|p| format!(" [{}]", p.iter().map(|v| fmt(*v)).collect::<Vec<_>>().join(" "))).collect::<String>(),
        mm.maps.iter().map(|m| format!(" [{}]", m.iter().map(|(d, b)| format!("[{} {}]", fmt(*d), fmt(*b))).collect::<Vec<_>>().join(" "))).collect::<String>(),
        mm.axes.iter().map(|a| format!("/{a} ")).collect::<String>(),
    );
    info_extra = font_info(first).replace("end readonly def\n", &(info_extra + "end readonly def\n"));
    let w = &mm.weights;
    let blend_proc = if n == 2 { format!("{} mul add", fmt(w[1])) } else { format!("{} mul exch{} {} mul add add", fmt(w[1]), (2..n - 1).map(|j| format!(" {} mul add exch", fmt(w[j]))).collect::<String>(), fmt(w[n - 1])) };
    let boxes: Vec<[i32; 4]> = mm.masters.iter().map(|m| bbox(m)).collect();
    let mut dict = format!(" /WeightVector [{} ] def\n /$Blend {{{blend_proc} }} bind def\n /Blend 3 dict dup begin\n  /FontBBox{{", w.iter().map(|v| format!("{} ", fmt(*v))).collect::<String>());
    (0..4).for_each(|k| dict += &format!("{{{}}}", boxes.iter().map(|b| format!("{} ", b[k])).collect::<String>()));
    dict += "} def\n  /Private 20 dict def\n end def\t\t%End of Blend dict\n";
    dict += ps_procs::MAKEBLENDEDFONT;
    dict += &format!("\n /NormalizeDesignVector\n{} bind def\n /ConvertDesignVector\n{} bind def\n\n", normalize_design_vector(&mm.maps), convert_design_vector(mm.axes.len()));
    dict += ps_procs::MMFINDFONT;
    let upm = first.info.units_per_em;
    let [a, b, c, d] = bbox(first);
    let clear = format!(
        "{}12 dict begin\n/FontType 1 def\n/FontMatrix [{} 0 0 {} 0 0 ]readonly def\n/FontName /{name} def\n/FontBBox {{{a} {b} {c} {d} }}readonly def\n/PaintType 0 def\n{info_extra}{dict}{}currentdict end\ncurrentfile eexec\n",
        comments(first, "%!PS-AdobeFont-1.0"),
        fmt(1.0 / upm),
        fmt(1.0 / upm),
        encoding_text(&encoding(first)),
    );
    // OtherSubrs 14-18 blend 1, 2, 3, 4 or 6 values, as FontForge writes them.
    let mut others = String::from("/OtherSubrs\n");
    match OTHER_SUBRS.lock().unwrap().as_ref() {
        // A set read by ReadOtherSubrsFile stands in for Adobe's 0-13.
        Some((copyright, subrs)) => {
            others += copyright;
            others += "[ ";
            subrs.iter().for_each(|s| others += &format!("{s}\n"));
        }
        None => {
            others += ps_procs::OTHERSUBRS_COPYRIGHT;
            others += "[ {}\n {}\n {}\n";
            others += ps_procs::OTHERSUBRS3;
            (4..=13).for_each(|_| others += " {}\n");
        }
    }
    others += &format!("{{ {n} 1 roll $Blend }} bind\n");
    let roll = |k: usize| -> String {
        let mut s = String::from("{ ");
        (0..k).for_each(|j| {
            if k > 1 {
                s += &format!("{k} -1 roll ");
            }
            if j + 1 < k {
                s += &format!("{} {} roll $Blend ", (k - j) * n + j, 1 - n as i32);
            } else {
                s += &format!("{} {} roll $Blend ", n + k - 1, if k == 2 { 2 } else { k - 1 });
            }
        });
        s + "} bind\n"
    };
    [2, 3, 4, 6].iter().filter(|k| *k * n < 22).for_each(|k| others += &roll(*k));
    others += "] ND\n";
    Ok(package(&clear, &private_part(first, &charstrings, &others), binary))
}

/// FontForge's default NormalizeDesignVector: per axis, design values
/// mapped to blend values piecewise through the axis map.
fn normalize_design_vector(maps: &[Vec<(f64, f64)>]) -> String {
    fn piece(m: &[(f64, f64)], i: usize) -> String {
        let (d0, b0) = m[i];
        let (d1, b1) = m[i + 1];
        let here = if b1 == b0 {
            format!("{} ", fmt(b0))
        } else {
            let mut t = String::new();
            if d0 != 0.0 {
                t += &format!("{} sub ", fmt(d0));
            }
            t += &format!("{} div ", fmt((d1 - d0) / (b1 - b0)));
            if b0 != 0.0 {
                t += &format!("{} add ", fmt(b0));
            }
            t
        };
        if i + 2 < m.len() { format!("dup {} le {{{here}}} {{{}}} ifelse", fmt(d1), piece(m, i + 1)) } else { here }
    }
    let header = match maps.len() {
        1 => "  ",
        2 => "  exch ",
        3 => "  3 -1 roll ",
        _ => "  4 -1 roll ",
    };
    let lines: String = maps.iter().filter(|m| m.len() >= 2).map(|m| format!("{header}{}\n", piece(m, 0))).collect();
    format!("{{\n{lines}}}")
}

/// FontForge's standard ConvertDesignVector for 1 to 4 axes: normalized
/// coordinates to weights for the 2^n corner masters.
fn convert_design_vector(axes: usize) -> String {
    match axes {
        1 => "{\n  1 1 index sub 2 1 roll\n  0 index 2 1 roll\n  pop\n}".into(),
        2 => "{\n  1 2 index sub 1 2 index sub mul 3 1 roll\n  1 index 1 2 index sub mul 3 1 roll\n  1 2 index sub 1 index mul 3 1 roll\n  1 index 1 index mul 3 1 roll\n  pop pop\n}".into(),
        3 => "{\n  1 3 index sub 1 3 index sub mul 1 2 index sub mul 4 1 roll\n  2 index 1 3 index sub mul 1 2 index sub mul 4 1 roll\n  1 3 index sub 2 index mul 1 2 index sub mul 4 1 roll\n  2 index 2 index mul 1 2 index sub mul 4 1 roll\n  1 3 index sub 1 3 index sub mul 1 index mul 4 1 roll\n  2 index 1 3 index sub mul 1 index mul 4 1 roll\n  1 3 index sub 2 index mul 1 index mul 4 1 roll\n  2 index 2 index mul 1 index mul 4 1 roll\n  pop pop pop\n}".into(),
        _ => {
            // Each of the 16 weights is a product over the four axes of the
            // coordinate or one minus it, as the three-axis table is.
            let pick = |bit: bool, depth: usize| if bit { format!("{depth} index") } else { format!("1 {depth} index sub") };
            let lines: String = (0..16usize)
                .map(|m| format!("  {} mul {} mul {} mul 5 1 roll\n", [pick(m & 1 != 0, 4), pick(m & 2 != 0, 4)].join(" "), pick(m & 4 != 0, 3), pick(m & 8 != 0, 2)).replacen(" mul ", " ", 0))
                .collect();
            format!("{{\n{lines}  pop pop pop pop\n}}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Glyph outlines through read-fonts' own Type 1 interpreter.
    fn outline_via_read_fonts(data: &[u8], name: &str) -> Vec<(f64, f64)> {
        use read_fonts::ps::charstring::CommandSink;
        use read_fonts::types::Fixed;
        struct Pts(Vec<(f64, f64)>);
        impl CommandSink for Pts {
            fn move_to(&mut self, x: Fixed, y: Fixed) {
                self.0.push((x.to_f64(), y.to_f64()));
            }
            fn line_to(&mut self, x: Fixed, y: Fixed) {
                self.0.push((x.to_f64(), y.to_f64()));
            }
            fn curve_to(&mut self, _: Fixed, _: Fixed, _: Fixed, _: Fixed, x: Fixed, y: Fixed) {
                self.0.push((x.to_f64(), y.to_f64()));
            }
            fn close(&mut self) {}
        }
        let f = read_fonts::ps::type1::Type1Font::new(data).unwrap();
        let gid = f.glyph_names().find(|(_, n)| *n == name).unwrap().0;
        let mut p = Pts(Vec::new());
        f.evaluate_charstring(gid, &mut p).unwrap();
        p.0
    }

    fn ends(font: &Font, name: &str) -> Vec<(f64, f64)> {
        // splinesave.c writes contours reversed, first point kept; a straight
        // closing segment (a line, or a curve whose controls lie on it) is
        // left to closepath.
        let path = font.ps_outline(font.index_of(name).unwrap());
        let (mut start, mut last) = ((0.0, 0.0), (0.0, 0.0));
        let on_chord = |a: (f64, f64), b: (f64, f64), p: (f64, f64)| ((b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)).abs() < 1e-9;
        path.iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let closing = |x: f64, y: f64| (x, y) == start && matches!(path.get(i + 1), Some(PathEl::Close));
                let from = last;
                match *e {
                    PathEl::MoveTo(x, y) | PathEl::LineTo(x, y) | PathEl::QuadTo(_, _, x, y) | PathEl::CubicTo(_, _, _, _, x, y) => last = (x, y),
                    PathEl::Close => {}
                }
                match *e {
                    PathEl::MoveTo(x, y) => {
                        start = (x, y);
                        Some((x, y))
                    }
                    PathEl::LineTo(x, y) if closing(x, y) => None,
                    PathEl::CubicTo(a, b, c, d, x, y) if closing(x, y) && on_chord(from, (x, y), (a, b)) && on_chord(from, (x, y), (c, d)) => None,
                    PathEl::LineTo(x, y) | PathEl::QuadTo(_, _, x, y) | PathEl::CubicTo(_, _, _, _, x, y) => Some((x, y)),
                    PathEl::Close => None,
                }
            })
            .collect()
    }

    #[test]
    fn type1_pfa_pfb_read_back_through_two_interpreters() {
        let font = crate::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/Ambrosia.sfd")).unwrap();
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-ps", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (ext, binary) in [("pfa", false), ("pfb", true)] {
            let bytes = type1(&font, binary);
            // read-fonts parses it and draws `a` through the same points.
            assert_eq!(outline_via_read_fonts(&bytes, "a"), ends(&font, "a"), "{ext}");
            // Fontworks' own Type 1 reader opens it with every glyph.
            let file = dir.join(format!("A.{ext}"));
            std::fs::write(&file, &bytes).unwrap();
            let back = crate::open(&file).unwrap();
            // Every glyph FontForge writes comes back (it skips the rest).
            let written: Vec<&str> = (0..font.glyphs.len()).filter(|&i| font.worth_outputting(i)).map(|i| font.glyphs[i].name.as_str()).collect();
            assert!(written.iter().all(|n| back.index_of(n).is_some()), "{ext}");
            assert_eq!(back.glyph("a").unwrap().advance, font.glyph("a").unwrap().advance);
        }
        let t3 = String::from_utf8(type3(&font)).unwrap();
        assert!(t3.contains("/FontType 3 def") && t3.contains("/a {") && t3.contains("setcachedevice"));
        let t0 = String::from_utf8(type0(&font)).unwrap();
        assert!(t0.contains("/FMapType 2 def") && t0.contains("Base findfont"));
        // CIDFontType 0 from the CID sample, read by read-fonts.
        let cid_font = crate::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/CidSample.sfd")).unwrap();
        let c = cid(&cid_font);
        let parsed = read_fonts::ps::type1::Type1Font::new(&c).expect("CIDFontType 0 parses");
        assert!(parsed.is_cid_keyed());
        assert!(parsed.glyph_by_cid(7).is_some() && parsed.glyph_by_cid(4).is_none_or(|g| parsed.subfont_index(g) == Some(0)));
        // Type 42 around a compiled TrueType.
        let ttf = std::fs::read("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let georgia = crate::open_bytes(&ttf).unwrap();
        let t42 = String::from_utf8(type42(&georgia, &ttf, false).unwrap()).unwrap();
        assert!(t42.starts_with("%!PS-TrueTypeFont") && t42.contains("/FontType 42 def") && t42.contains("/a 68 def"));
        let hex: String = t42.split("/sfnts [").nth(1).unwrap().split("] def").next().unwrap().split('>').map(|s| s.trim().trim_start_matches('<').replace('\n', "")).filter(|s| !s.is_empty()).map(|s| s[..s.len() - 2].to_string()).collect();
        assert_eq!(hex.len(), ttf.len() * 2, "sfnts strings hold the whole font");
        let cid42 = String::from_utf8(type42(&georgia, &ttf, true).unwrap()).unwrap();
        assert!(cid42.contains("/CIDFontType 2 def") && cid42.contains("    97 68 def"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multiple_master_blends_like_the_masters() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/CaslonMM.sfd");
        let (family, masters, _, _, _) = crate::sfd::load_mm(std::path::Path::new(path)).unwrap().unwrap();
        // The family's own masters and axis map build it too.
        let from_family = MultipleMaster::from_family(&family, &masters).unwrap();
        assert_eq!((from_family.positions.len(), from_family.weights.iter().sum::<f64>().round()), (masters.len(), 1.0));
        assert!(multiple_master(&from_family, false).unwrap().starts_with(b"%!PS-AdobeFont-1.0"));
        let ms: Vec<&Font> = masters.iter().take(2).collect();
        let mm = MultipleMaster { masters: ms.clone(), axes: vec!["Weight".into()], positions: vec![vec![0.0], vec![1.0]], maps: vec![vec![(0.0, 0.0), (1.0, 1.0)]], weights: vec![0.5, 0.5] };
        let bytes = multiple_master(&mm, true).unwrap();
        let f = read_fonts::ps::type1::Type1Font::new(&bytes).expect("MM Type 1 parses");
        assert!(f.multiple_master().is_some());
        // At weights (1, 0) the instance is the first master.
        use read_fonts::types::Fixed;
        let inst = f.instance(&[Fixed::ONE, Fixed::ZERO]);
        let name = "a";
        let gid = f.glyph_names().find(|(_, n)| *n == name).unwrap().0;
        struct Pts(Vec<(f64, f64)>);
        impl read_fonts::ps::charstring::CommandSink for Pts {
            fn move_to(&mut self, x: Fixed, y: Fixed) {
                self.0.push((x.to_f64(), y.to_f64()));
            }
            fn line_to(&mut self, x: Fixed, y: Fixed) {
                self.0.push((x.to_f64(), y.to_f64()));
            }
            fn curve_to(&mut self, _: Fixed, _: Fixed, _: Fixed, _: Fixed, x: Fixed, y: Fixed) {
                self.0.push((x.to_f64(), y.to_f64()));
            }
            fn close(&mut self) {}
        }
        let mut p = Pts(Vec::new());
        inst.evaluate_charstring(gid, &mut p).unwrap();
        // The MM writer still draws the model's order (step 9 ports
        // splinesave.c's MM charstrings, reversed like plain Type 1).
        let model_ends = |f: &Font| -> Vec<(f64, f64)> {
            f.outline(f.index_of(name).unwrap())
                .iter()
                .filter_map(|e| match *e {
                    PathEl::MoveTo(x, y) | PathEl::LineTo(x, y) | PathEl::QuadTo(_, _, x, y) | PathEl::CubicTo(_, _, _, _, x, y) => Some((x, y)),
                    PathEl::Close => None,
                })
                .collect()
        };
        let want = model_ends(ms[0]);
        assert_eq!(p.0.len(), want.len());
        assert!(p.0.iter().zip(&want).all(|(a, b)| (a.0 - b.0).abs() < 0.02 && (a.1 - b.1).abs() < 0.02), "{:?} vs {:?}", &p.0[..3], &want[..3]);
        // Halfway, each point is the masters' average.
        let halfway = [Fixed::from_f64(0.5), Fixed::from_f64(0.5)];
        let half = f.instance(&halfway);
        let mut q = Pts(Vec::new());
        half.evaluate_charstring(gid, &mut q).unwrap();
        let other = model_ends(ms[1]);
        assert!(q.0.iter().zip(want.iter().zip(&other)).all(|(a, (b, c))| (a.0 - (b.0 + c.0) / 2.0).abs() < 0.6 && (a.1 - (b.1 + c.1) / 2.0).abs() < 0.6));
    }
}

/// OtherSubrs 0-13 and their copyright from ReadOtherSubrsFile; `None`
/// for FontForge's defaults (DefaultOtherSubrs).
static OTHER_SUBRS: std::sync::Mutex<Option<(String, Vec<String>)>> = std::sync::Mutex::new(None);

/// Reads an OtherSubrs file: a copyright block, then up to 14 routines,
/// each section ended by a `%%%%` line (FontForge's ReadOtherSubrsFile).
pub fn read_other_subrs_file(path: &std::path::Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Failed to read OtherSubrs from {}: {e}", path.display()))?;
    let mut sections: Vec<String> = Vec::new();
    let mut cur = String::new();
    for line in text.lines() {
        if line.starts_with("%%%%") {
            sections.push(std::mem::take(&mut cur));
        } else {
            cur += line;
            cur.push('\n');
        }
    }
    if sections.len() <= 1 {
        return Err(format!("Failed to read OtherSubrs from {}", path.display()));
    }
    let copyright = sections.remove(0);
    let mut subrs: Vec<String> = sections.into_iter().take(14).map(|s| s.trim_end().to_string()).collect();
    subrs.resize(14, "{}".to_string());
    *OTHER_SUBRS.lock().unwrap() = Some((copyright, subrs));
    Ok(())
}

/// Back to FontForge's built-in OtherSubrs.
pub fn default_other_subrs() {
    *OTHER_SUBRS.lock().unwrap() = None;
}

/// The OtherSubrs a ReadOtherSubrsFile call put in place of Adobe's, if any.
pub(crate) fn loaded_other_subrs() -> Option<(String, Vec<String>)> {
    OTHER_SUBRS.lock().unwrap().clone()
}
