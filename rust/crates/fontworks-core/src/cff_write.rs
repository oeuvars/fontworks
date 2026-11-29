//! FontForge's CFF output, ported from tottf.c: dumptype2glyphs and
//! dumpcidglyphs with their header, name, top dict, string, charset,
//! encoding, FDSelect, FDArray and private dict writers (finishup,
//! finishupcid), the default `.notdef` FontForge adds when a font has
//! none, and the PostScript FontSet wrapper of a bare `.cff`. Charstrings
//! and subroutines come from [`crate::splinesave`].
//!
//! [`otf`] compiles a UFO with fontc for every other table, then swaps
//! `glyf` and `loca` for the CFF table and `hmtx` for FontForge's.

use std::path::Path;

use read_fonts::{FontRef, TableProvider};

use crate::font::Font;
use crate::splinesave::{self as ss, Sc};

/// dumpint: DICT integers.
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

/// dumpdbl: an integer when within 1e-5 of one (truncated, as the C
/// casts), else a real from `%g`.
fn dict_real(out: &mut Vec<u8>, d: f64) {
    if d - ss_rint(d) > -0.00001 && d - ss_rint(d) < 0.00001 {
        return dict_int(out, d as i32);
    }
    out.push(30);
    let text = crate::ffscript::format_g(d);
    let b = text.as_bytes();
    let (mut sofar, mut odd) = (0u8, true);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let n = if c.is_ascii_digit() {
            c - b'0'
        } else if c == b'.' {
            0xa
        } else if c == b'-' {
            0xe
        } else if (c == b'E' || c == b'e') && b.get(i + 1) == Some(&b'-') {
            i += 1;
            0xc
        } else if c == b'E' || c == b'e' {
            0xb
        } else {
            0
        };
        if odd {
            sofar = n << 4;
            odd = false;
        } else {
            out.push(sofar | n);
            sofar = 0;
            odd = true;
        }
        i += 1;
    }
    out.push(if sofar == 0 { 0xff } else { sofar | 0xf });
}

fn ss_rint(v: f64) -> f64 {
    v.round_ties_even()
}

fn op(out: &mut Vec<u8>, code: u16) {
    if code >= 256 {
        out.push((code >> 8) as u8);
    }
    out.push((code & 0xff) as u8);
}

const ESC: u16 = 12 << 8;

/// dumpsizedint: a 3 or 5 byte integer, for offsets whose size must not
/// depend on their value.
fn sized_int(out: &mut Vec<u8>, big: bool, n: i32) {
    if big {
        out.push(29);
        out.extend(n.to_be_bytes());
    } else {
        out.push(28);
        out.extend((n as i16).to_be_bytes());
    }
}

/// _dumpcffstrings: a CFF INDEX.
fn index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    if items.is_empty() {
        return out;
    }
    let total: usize = items.iter().map(Vec::len).sum::<usize>() + 1;
    let size = if total <= 255 {
        1
    } else if total <= 65535 {
        2
    } else if total <= 0xffffff {
        3
    } else {
        4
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

/// The String INDEX as storesid builds it: no sharing past the standard
/// strings, 2-byte offsets until they no longer fit.
#[derive(Default)]
struct Strings {
    data: Vec<u8>,
    offsets: Vec<usize>,
}

impl Strings {
    fn sid(&mut self, s: &str) -> i32 {
        if let Some(i) = (0..391u16).find(|i| read_fonts::ps::Sid::new(*i).resolve_standard().ok() == Some(s.as_bytes())) {
            return i as i32;
        }
        self.offsets.push(self.data.len() + 1);
        self.data.extend(s.as_bytes());
        (self.offsets.len() - 1) as i32 + 391
    }
    fn long(&self) -> bool {
        self.data.len() + 1 >= 65536
    }
    /// The INDEX, and its header length (`strhead`).
    fn index(&self) -> Vec<u8> {
        let mut out = (self.offsets.len() as u16).to_be_bytes().to_vec();
        if self.offsets.is_empty() {
            return out;
        }
        let long = self.long();
        out.push(if long { 4 } else { 2 });
        self.offsets.iter().chain(std::iter::once(&(self.data.len() + 1))).for_each(|o| {
            if long {
                out.extend((*o as u32).to_be_bytes());
            } else {
                out.extend((*o as u16).to_be_bytes());
            }
        });
        out.extend(&self.data);
        out
    }
}

fn ps_name(font: &Font) -> String {
    let i = &font.info;
    if i.postscript_name.is_empty() { format!("{}-{}", i.family, i.style).replace(' ', "") } else { i.postscript_name.clone() }
}

fn info_str(font: &Font, key: &str) -> Option<String> {
    crate::fontinfo::get(font, key).and_then(|v| v.as_string().map(str::to_string)).filter(|s| !s.is_empty())
}

fn info_num(font: &Font, key: &str) -> Option<f64> {
    crate::fontinfo::get(font, key).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)))
}

/// SFOneWidth for one font: -2 unknown, -1 variable, else the width.
fn one_width(scs: &[Sc]) -> i32 {
    #[derive(PartialEq)]
    enum Pitch {
        Unknown,
        Fixed,
        Dual,
        Variable,
    }
    let (mut pitch, mut width) = (Pitch::Unknown, -1i32);
    for sc in scs {
        if !sc.worth || sc.name == ".null" || sc.name == "nonmarkingreturn" || (sc.name == ".notdef" && sc.splines.is_empty()) {
            continue;
        }
        let w = sc.width as i16 as i32;
        if w == 0 {
            continue;
        }
        match pitch {
            Pitch::Unknown => {
                width = w;
                pitch = Pitch::Fixed;
            }
            Pitch::Fixed => {
                if w == 2 * width {
                    pitch = Pitch::Dual;
                } else if 2 * w == width {
                    width = w;
                    pitch = Pitch::Dual;
                } else if w != width {
                    width = -1;
                    pitch = Pitch::Variable;
                    break;
                }
            }
            Pitch::Dual if w != width && w != 2 * width => {
                width = -1;
                pitch = Pitch::Variable;
                break;
            }
            _ => {}
        }
    }
    if pitch == Pitch::Unknown { -2 } else { width }
}

/// The glyph order of a name-keyed CFF (AssignTTFGlyph with `iscff`):
/// `.notdef` first (`None` when the font lacks one), then the encoded
/// glyphs in encoding order, then the rest in font order.
pub(crate) fn glyph_order(font: &Font, scs: &[Sc]) -> Vec<Option<usize>> {
    let mut order: Vec<Option<usize>> = vec![scs.iter().position(|s| s.name == ".notdef")];
    let mut placed = vec![false; scs.len()];
    if let Some(n) = order[0] {
        placed[n] = true;
    }
    encoding_map(font).iter().flatten().for_each(|&g| {
        if scs[g].worth && !placed[g] {
            placed[g] = true;
            order.push(Some(g));
        }
    });
    (0..scs.len()).for_each(|g| {
        if scs[g].worth && !placed[g] {
            placed[g] = true;
            order.push(Some(g));
        }
    });
    order
}

/// The font's EncMap: each slot's glyph.
fn encoding_map(font: &Font) -> Vec<Option<usize>> {
    let slots = crate::encoding::encoding_slots(font);
    let mut map: Vec<Option<usize>> = Vec::new();
    slots.iter().enumerate().for_each(|(g, &s)| {
        if s >= 0 {
            let s = s as usize;
            if map.len() <= s {
                map.resize(s + 1, None);
            }
            if map[s].is_none() {
                map[s] = Some(g);
            }
        }
    });
    ss::dup_slots(font).into_iter().for_each(|(s, g)| {
        if map.len() <= s {
            map.resize(s + 1, None);
        }
        map[s] = Some(g);
    });
    map
}

/// isStdEncoding: every encoded glyph in the first 256 slots carries the
/// code point Adobe's standard encoding puts there.
fn is_std_encoding(map: &[Option<usize>], scs: &[Sc]) -> bool {
    map.iter().take(256).enumerate().all(|(i, g)| {
        let Some(g) = g else { return true };
        let u = scs[*g].unicode;
        u == -1 || crate::agl::standard_encoding(i).and_then(crate::agl::unicode).map_or(0, |c| c as i32) == u
    })
}

/// strstrmatch.
fn contains_ci(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.to_lowercase())
}

/// DumpStrArray: a psdict array as DICT deltas; the operator is written
/// even when the array is empty.
fn str_array(out: &mut Vec<u8>, text: &str, oper: u16) {
    let mut pt = text.trim_start_matches(' ');
    if pt.is_empty() {
        return;
    }
    pt = pt.strip_prefix('[').unwrap_or(pt).trim_start_matches(' ');
    let mut last = 0.0;
    while !pt.starts_with(']') && !pt.is_empty() {
        let (d, n) = ss::strtod(pt);
        if n == 0 {
            break;
        }
        dict_real(out, d - last);
        last = d;
        pt = pt[n..].trim_start_matches(' ');
    }
    op(out, oper);
}

/// DumpStrDouble.
fn str_double(out: &mut Vec<u8>, text: &str, oper: u16) {
    let t = text.strip_prefix('[').unwrap_or(text);
    dict_real(out, ss::strtod(t).0);
    op(out, oper);
}

/// DumpDblArray: deltas up to the last non-zero entry.
fn dbl_array(out: &mut Vec<u8>, arr: &[f64], oper: u16) {
    let Some(mi) = arr.iter().rposition(|v| *v != 0.0) else { return };
    dict_real(out, arr[0]);
    (1..=mi).for_each(|i| dict_real(out, arr[i] - arr[i - 1]));
    op(out, oper);
}

/// dumpcffprivate: one private dict (without its Subrs INDEX).
fn private_dict(font: &Font, scs: &mut [Sc], private: &[(String, String)], nomwid: i32, defwid: i32, subrcnt: usize, cjk: bool) -> Vec<u8> {
    let get = |k: &str| private.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let mut out = Vec::new();
    dict_int(&mut out, defwid);
    op(&mut out, 20);
    dict_int(&mut out, nomwid);
    op(&mut out, 21);
    let bs = ss::font_is_flexible(scs, private, false);
    let (hasblue, hash, hasv) = (get("BlueValues").is_some(), get("StdHW").is_some(), get("StdVW").is_some());
    let (mut blues, mut other) = ([0.0f64; 14], [0.0f64; 10]);
    if !hasblue {
        (blues, other) = ss::find_blues(scs);
    }
    let std_of = |snaps: &[f64; 12], cnt: &[f64; 12]| {
        let mut mi: Option<usize> = None;
        (0..12).take_while(|&i| snaps[i] != 0.0).for_each(|i| {
            if mi.is_none_or(|m| cnt[i] > cnt[m]) {
                mi = Some(i);
            }
        });
        mi.map_or(0.0, |m| snaps[m])
    };
    let (snaph, cnth) = if hash { ([0.0; 12], [0.0; 12]) } else { ss::figure_stems(scs, true) };
    let (snapv, cntv) = if hasv { ([0.0; 12], [0.0; 12]) } else { ss::figure_stems(scs, false) };
    let (stdhw, stdvw) = (if hash { 0.0 } else { std_of(&snaph, &cnth) }, if hasv { 0.0 } else { std_of(&snapv, &cntv) });
    match get("BlueValues") {
        Some(b) => str_array(&mut out, &b, 6),
        None => dbl_array(&mut out, &blues, 6),
    }
    match get("OtherBlues") {
        Some(o) => str_array(&mut out, &o, 7),
        None if !hasblue => dbl_array(&mut out, &other, 7),
        None => {}
    }
    if let Some(v) = get("FamilyBlues") {
        str_array(&mut out, &v, 8);
    }
    let bluescale = ss::blue_scale_figure(private, Some(&blues), Some(&other));
    if let Some(v) = get("FamilyOtherBlues") {
        str_array(&mut out, &v, 9);
    }
    match get("BlueScale") {
        Some(v) => str_double(&mut out, &v, ESC | 9),
        None if bluescale != -1.0 => {
            dict_real(&mut out, bluescale);
            op(&mut out, ESC | 9);
        }
        None => {}
    }
    match get("BlueShift") {
        Some(v) => str_double(&mut out, &v, ESC | 10),
        None => {
            dict_int(&mut out, bs);
            op(&mut out, ESC | 10);
        }
    }
    if let Some(v) = get("BlueFuzz") {
        str_double(&mut out, &v, ESC | 11);
    }
    if hash {
        str_double(&mut out, &get("StdHW").unwrap(), 10);
        if let Some(v) = get("StemSnapH") {
            str_array(&mut out, &v, ESC | 12);
        }
    } else {
        if stdhw != 0.0 {
            dict_real(&mut out, stdhw);
            op(&mut out, 10);
        }
        dbl_array(&mut out, &snaph, ESC | 12);
    }
    if hasv {
        str_double(&mut out, &get("StdVW").unwrap(), 11);
        if let Some(v) = get("StemSnapV") {
            str_array(&mut out, &v, ESC | 13);
        }
    } else {
        if stdvw != 0.0 {
            dict_real(&mut out, stdvw);
            op(&mut out, 11);
        }
        dbl_array(&mut out, &snapv, ESC | 13);
    }
    let weight = info_str(font, "postscriptWeightName");
    match get("ForceBold") {
        Some(v) => {
            dict_int(&mut out, v.starts_with(['t', 'T']) as i32);
            op(&mut out, ESC | 14);
        }
        None if weight.as_deref().is_some_and(|w| ["Bold", "Demi", "Fett", "Gras", "Heavy", "Black"].iter().any(|k| contains_ci(w, k))) => {
            dict_int(&mut out, 1);
            op(&mut out, ESC | 14);
        }
        None => {}
    }
    match get("LanguageGroup") {
        Some(v) => str_double(&mut out, &v, ESC | 17),
        None if cjk => {
            dict_int(&mut out, 1);
            op(&mut out, ESC | 17);
        }
        None => {}
    }
    if let Some(v) = get("ExpansionFactor") {
        str_double(&mut out, &v, ESC | 18);
    }
    if subrcnt != 0 {
        let at = out.len() as i32 + 3 + 1;
        sized_int(&mut out, false, at);
        op(&mut out, 19);
    }
    out
}

/// Whether the font's encoding is a CJK one (LanguageGroup 1).
fn cjk_encoding(font: &Font) -> bool {
    let l = crate::encoding::encoding_name(font).to_lowercase();
    l.contains("jis") || l.contains("sjis") || l.contains("ksc") || l.contains("wansung") || l.contains("johab") || l.contains("big5") || l.starts_with("gb") || l.contains("euc")
}

/// What a CFF table holds besides its bytes: the glyphs in order (`None`
/// for the made-up `.notdef`) and FontForge's view of them.
pub(crate) struct Built {
    pub bytes: Vec<u8>,
    pub order: Vec<Option<usize>>,
    pub scs: Vec<Sc>,
    pub bounds: ss::Bounds,
}

/// dumptype2glyphs: a name-keyed CFF of `order`.
fn name_keyed(font: &Font, mut scs: Vec<Sc>, order: Vec<Option<usize>>, round: bool, bare: bool) -> Built {
    let mut strings = Strings::default();
    // dumpcffcharset: format 0, glyph names as SIDs, in that order first.
    let mut charset = vec![0u8];
    let mut gn_sid = vec![0i32; order.len()];
    order.iter().enumerate().skip(1).for_each(|(i, g)| {
        if let Some(g) = g.filter(|g| scs[*g].worth) {
            gn_sid[i] = strings.sid(&scs[g].name);
            charset.extend((gn_sid[i] as u16).to_be_bytes());
        }
    });
    let (nomwid, defwid) = ss::figure_def_width(&scs);
    let one = one_width(&scs);
    let (asc, desc) = (crate::pfminfo::ascent(font), crate::pfminfo::descent(font));
    let notdef_width = if one == -1 || one == -2 { (asc + desc) / 2 } else { one };
    let glyphs: Vec<(Option<usize>, usize)> = order.iter().enumerate().filter(|(i, g)| g.is_some() || *i == 0).map(|(_, g)| (*g, 0)).collect();
    let t2 = ss::type2(&mut scs, &glyphs, &[(nomwid, defwid)], (notdef_width, asc, desc), round, false);
    let private = crate::psdict::entries(font);
    let subrs = &t2.subrs[0];
    let mut private_file = private_dict(font, &mut scs, &private, nomwid, defwid, subrs.len(), cjk_encoding(font));
    let privatelen = private_file.len();
    if !subrs.is_empty() {
        private_file.extend(index(subrs));
    }
    let charstrings = index(&t2.chars);
    // dumpcffencoding, after the glyph ids are known.
    let map = encoding_map(font);
    let output_enc = bare && !is_std_encoding(&map, &scs);
    let mut encoding = Vec::new();
    if output_enc {
        let gid_of: std::collections::HashMap<usize, usize> = order.iter().enumerate().filter_map(|(i, g)| g.map(|g| (g, i))).collect();
        let mut ticked = vec![false; scs.len()];
        let (mut cnt, mut anydups) = (0usize, 0usize);
        let mut codes = Vec::new();
        for (i, g) in map.iter().take(256).enumerate() {
            let Some(g) = g else { continue };
            let Some(&tg) = gid_of.get(g) else { continue };
            if tg > 255 {
                continue;
            }
            if ticked[*g] {
                anydups += 1;
            } else if tg > 0 {
                if cnt >= 255 {
                    break;
                }
                codes.push(i as u8);
                cnt += 1;
                ticked[*g] = true;
            }
        }
        if anydups > 0 {
            encoding.extend([0x80, cnt as u8]);
            encoding.extend(&codes);
            encoding.push(anydups as u8);
            let mut ticked = vec![false; scs.len()];
            map.iter().take(256).enumerate().for_each(|(i, g)| {
                let Some(g) = g else { return };
                let Some(&tg) = gid_of.get(g) else { return };
                if tg > 255 {
                    return;
                }
                if ticked[*g] {
                    encoding.push(i as u8);
                    encoding.extend((gn_sid[tg] as u16).to_be_bytes());
                }
                ticked[*g] = true;
            });
        } else {
            encoding.extend([0, cnt as u8]);
            encoding.extend(&codes);
        }
    }
    // dumpcfftopdict.
    let info = &font.info;
    let fontname = ps_name(font);
    let mut top = Vec::new();
    let mut sid = |top: &mut Vec<u8>, s: Option<String>, oper: u16| {
        if let Some(s) = s {
            dict_int(top, strings.sid(&s));
            if oper != u16::MAX {
                op(top, oper);
            }
        }
    };
    let nonempty = |s: &str| (!s.is_empty()).then(|| s.to_string());
    sid(&mut top, nonempty(&info.version), 0);
    sid(&mut top, nonempty(&info.copyright), 1);
    sid(&mut top, Some(info_str(font, "postscriptFullName").unwrap_or_else(|| fontname.clone())), 2);
    sid(&mut top, nonempty(&info.family), 3);
    sid(&mut top, info_str(font, "postscriptWeightName"), 4);
    if one > 0 {
        dict_int(&mut top, 1);
        op(&mut top, ESC | 1);
    }
    let italic = ss::widen(info.italic_angle);
    if italic != 0.0 {
        dict_real(&mut top, italic);
        op(&mut top, ESC | 2);
    }
    let em = asc + desc;
    let upos = info_num(font, "postscriptUnderlinePosition").unwrap_or(-(em as f64) / 10.0);
    let uwidth = info_num(font, "postscriptUnderlineThickness").unwrap_or(em as f64 / 20.0);
    if upos != -100.0 {
        dict_real(&mut top, upos);
        op(&mut top, ESC | 3);
    }
    if uwidth != 50.0 {
        dict_real(&mut top, uwidth);
        op(&mut top, ESC | 4);
    }
    if em != 1000 {
        let m = 1.0 / em as f64;
        dict_real(&mut top, m);
        dict_int(&mut top, 0);
        dict_int(&mut top, 0);
        dict_real(&mut top, m);
        dict_int(&mut top, 0);
        dict_int(&mut top, 0);
        op(&mut top, ESC | 7);
    }
    let b = ss::font_bounds(&scs);
    dict_real(&mut top, b.minx.floor());
    dict_real(&mut top, b.miny.floor());
    dict_real(&mut top, b.maxx.ceil());
    dict_real(&mut top, b.maxy.ceil());
    op(&mut top, 5);
    // finishup.
    let header = vec![1u8, 0, 4, 4];
    let mut names = vec![0, 1, 1, 1, 1 + fontname.len() as u8];
    names.extend(fontname.as_bytes());
    let string_index = strings.index();
    let strlen = string_index.len() - if strings.offsets.is_empty() { 2 } else { 3 };
    let glen = 2;
    let (enclen, csetlen, cstrlen, prvlen) = (encoding.len(), charset.len(), charstrings.len(), private_file.len());
    // Header, name index, then the top dict index head (count, offsize, 2 offsets).
    let mut base = header.len() + names.len() + 7 + top.len();
    let long = base + 6 * 3 + strlen + glen + enclen + csetlen + cstrlen + prvlen > 32767;
    base += if long { 5 * 5 + 4 } else { 5 * 3 + 4 };
    let strhead = 2 + (!strings.offsets.is_empty()) as usize;
    base += strhead;
    let at = |n: usize| (base + strlen + glen + n) as i32;
    sized_int(&mut top, long, at(0));
    op(&mut top, 15);
    sized_int(&mut top, long, if output_enc { at(csetlen) } else { 0 });
    op(&mut top, 16);
    let enclen = if output_enc { enclen } else { 0 };
    sized_int(&mut top, long, at(csetlen + enclen));
    op(&mut top, 17);
    sized_int(&mut top, long, privatelen as i32);
    sized_int(&mut top, long, at(csetlen + enclen + cstrlen));
    op(&mut top, 18);
    let mut out = header;
    if long {
        out[3] = 4;
    }
    out.extend(names);
    out.extend([0, 1, 2, 0, 1]);
    out.extend(((top.len() + 1) as u16).to_be_bytes());
    out.extend(&top);
    out.extend(string_index);
    out.extend([0, 0]);
    out.extend(charset);
    if output_enc {
        out.extend(encoding);
    }
    out.extend(charstrings);
    out.extend(private_file);
    Built { bytes: out, order, scs, bounds: b }
}

/// dumpcidglyphs: a CID-keyed CFF, one font dict per subfont.
fn cid_keyed(font: &Font, mut scs: Vec<Sc>, round: bool) -> Built {
    let cid = font.cid.as_ref().unwrap();
    let nfd = cid.fds.len().max(1);
    let cid_of = |s: &Sc| if s.name == ".notdef" { Some(0usize) } else { s.name.strip_prefix("cid").and_then(|n| n.parse().ok()) };
    // CID order; each CID's glyph from the first subfont that has one worth
    // outputting.
    let max = scs.iter().filter_map(cid_of).max().map_or(0, |m| m + 1);
    let mut by_cid: Vec<Option<usize>> = vec![None; max.max(1)];
    scs.iter().enumerate().for_each(|(i, s)| {
        if let Some(c) = cid_of(s).filter(|_| s.worth)
            && by_cid[c].is_none_or(|o| scs[o].fd > s.fd)
        {
            by_cid[c] = Some(i);
        }
    });
    // Per subfont: widths from its own glyphs.
    let widths: Vec<(i32, i32)> = (0..nfd).map(|f| ss::figure_def_width(&scs.iter().filter(|s| s.fd == f).cloned().collect::<Vec<_>>())).collect();
    let (asc, desc) = (crate::pfminfo::ascent(font), crate::pfminfo::descent(font));
    let one = one_width(&scs);
    let notdef_width = if one < 0 { asc + desc } else { one };
    let mut glyphs: Vec<(Option<usize>, usize)> = Vec::new();
    let mut cids: Vec<usize> = Vec::new();
    by_cid.iter().enumerate().for_each(|(c, g)| match g {
        Some(g) => {
            glyphs.push((Some(*g), scs[*g].fd.min(nfd - 1)));
            cids.push(c);
        }
        None if c == 0 => {
            glyphs.push((None, nfd - 1));
            cids.push(0);
        }
        None => {}
    });
    let t2 = ss::type2(&mut scs, &glyphs, &widths, (notdef_width, asc, desc), round, true);
    let private = crate::psdict::entries(font);
    let privates: Vec<(Vec<u8>, usize)> = (0..nfd)
        .map(|f| {
            let mut sub: Vec<Sc> = scs.iter().filter(|s| s.fd == f).cloned().collect();
            let mut p = private_dict(font, &mut sub, &private, widths[f].0, widths[f].1, t2.subrs[f].len(), cjk_encoding(font));
            let len = p.len();
            if !t2.subrs[f].is_empty() {
                p.extend(index(&t2.subrs[f]));
            }
            (p, len)
        })
        .collect();
    let gsubrs = index(&t2.gsubrs);
    let mut strings = Strings::default();
    // dumpcffcidset: format 2 ranges of consecutive CIDs.
    let mut charset = vec![2u8];
    let mut start: Option<usize> = None;
    for gid in 1..cids.len() {
        match start {
            None => start = Some(gid),
            Some(s) if cids[gid] - cids[s] != gid - s => {
                charset.extend((cids[s] as u16).to_be_bytes());
                charset.extend(((cids[gid - 1] - cids[s]) as u16).to_be_bytes());
                start = Some(gid);
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        charset.extend((cids[s] as u16).to_be_bytes());
        charset.extend(((cids[cids.len() - 1] - cids[s]) as u16).to_be_bytes());
    }
    // dumpcfffdselect: format 3.
    let mut fdselect = vec![3u8, 0, 0];
    let mut ranges = 1u16;
    let mut lastfd = glyphs[0].1;
    fdselect.extend(0u16.to_be_bytes());
    fdselect.push(lastfd as u8);
    glyphs.iter().enumerate().skip(1).for_each(|(gid, (_, fd))| {
        if *fd != lastfd {
            fdselect.extend((gid as u16).to_be_bytes());
            fdselect.push(*fd as u8);
            lastfd = *fd;
            ranges += 1;
        }
    });
    fdselect.extend((glyphs.len() as u16).to_be_bytes());
    fdselect[1..3].copy_from_slice(&ranges.to_be_bytes());
    // dumpcffdictindex: FontName, FontMatrix and Private of each subfont.
    let em = asc + desc;
    let fd_names: Vec<String> = if cid.fds.is_empty() { vec![format!("{}-0", ps_name(font))] } else { cid.fds.clone() };
    let mut dicts: Vec<Vec<u8>> = fd_names
        .iter()
        .map(|n| {
            let mut d = Vec::new();
            dict_int(&mut d, strings.sid(n));
            op(&mut d, ESC | 38);
            if em != 1000 {
                let m = 1.0 / em as f64;
                dict_real(&mut d, m);
                dict_int(&mut d, 0);
                dict_int(&mut d, 0);
                dict_real(&mut d, m);
                dict_int(&mut d, 0);
                dict_int(&mut d, 0);
                op(&mut d, ESC | 7);
            }
            d
        })
        .collect();
    let charstrings = index(&t2.chars);
    // dumpcffcidtopdict.
    let info = &font.info;
    let fontname = ps_name(font);
    let mut top = Vec::new();
    dict_int(&mut top, strings.sid(&cid.registry));
    dict_int(&mut top, strings.sid(&cid.ordering));
    dict_int(&mut top, cid.supplement);
    op(&mut top, ESC | 30);
    let lib_str = |k: &str| font.extra.lib.get(&format!("{}{k}", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_string().map(str::to_string));
    let cidversion = font.extra.lib.get(&format!("{}cidversion", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64))).unwrap_or_else(|| info.version.parse().unwrap_or(1.0));
    dict_real(&mut top, cidversion);
    op(&mut top, ESC | 31);
    dict_int(&mut top, max as i32);
    op(&mut top, ESC | 34);
    let nonempty = |s: &str| (!s.is_empty()).then(|| s.to_string());
    [(lib_str("cidcopyright").or_else(|| nonempty(&info.copyright)), 1u16), (Some(lib_str("cidfullname").or_else(|| info_str(font, "postscriptFullName")).unwrap_or_else(|| format!("{} {}", info.family, info.style))), 2), (lib_str("cidfamilyname").or_else(|| nonempty(&info.family)), 3), (lib_str("cidweight").or_else(|| info_str(font, "postscriptWeightName")).or_else(|| nonempty(&info.style)), 4)].into_iter().for_each(|(s, o)| {
        if let Some(s) = s {
            dict_int(&mut top, strings.sid(&s));
            op(&mut top, o);
        }
    });
    let b = ss::font_bounds(&scs);
    dict_real(&mut top, b.minx.floor());
    dict_real(&mut top, b.miny.floor());
    dict_real(&mut top, b.maxx.ceil());
    dict_real(&mut top, b.maxy.ceil());
    op(&mut top, 5);
    // finishupcid: long offsets always.
    let header = vec![1u8, 0, 4, 4];
    let mut names = vec![0, 1, 1, 1, 1 + fontname.len() as u8];
    names.extend(fontname.as_bytes());
    let string_index = strings.index();
    let strlen = string_index.len() - if strings.offsets.is_empty() { 2 } else { 3 };
    let glen = gsubrs.len();
    // The FDArray INDEX with 2-byte offsets, each dict ending in its
    // Private (3-byte length, 5-byte offset).
    let fdarrlen = 2 + 1 + 2 * (dicts.len() + 1) + dicts.iter().map(|d| d.len() + 3 + 5 + 1).sum::<usize>();
    let (csetlen, fdsellen, cstrlen) = (charset.len(), fdselect.len(), charstrings.len());
    let mut base = header.len() + names.len() + 7 + top.len();
    base += 5 * 4 + 4 + 2;
    let strhead = 2 + (!strings.offsets.is_empty()) as usize;
    base += strhead;
    let mut prvlen = 0;
    dicts.iter_mut().zip(&privates).for_each(|(d, (p, len))| {
        sized_int(d, false, *len as i32);
        sized_int(d, true, (base + strlen + glen + csetlen + fdsellen + cstrlen + fdarrlen + prvlen) as i32);
        op(d, 18);
        prvlen += p.len();
    });
    let mut fdarray = (dicts.len() as u16).to_be_bytes().to_vec();
    fdarray.push(2);
    let mut at = 1usize;
    fdarray.extend(1u16.to_be_bytes());
    dicts.iter().for_each(|d| {
        at += d.len();
        fdarray.extend((at as u16).to_be_bytes());
    });
    dicts.iter().for_each(|d| fdarray.extend(d));
    let at = |n: usize| (base + strlen + glen + n) as i32;
    sized_int(&mut top, true, at(0));
    op(&mut top, 15);
    sized_int(&mut top, true, at(csetlen));
    op(&mut top, ESC | 37);
    sized_int(&mut top, true, at(csetlen + fdsellen));
    op(&mut top, 17);
    sized_int(&mut top, true, at(csetlen + fdsellen + cstrlen));
    op(&mut top, ESC | 36);
    let mut out = header;
    out.extend(names);
    out.extend([0, 1, 2, 0, 1]);
    out.extend(((top.len() + 1) as u16).to_be_bytes());
    out.extend(&top);
    out.extend(string_index);
    out.extend(gsubrs);
    out.extend(charset);
    out.extend(fdselect);
    out.extend(charstrings);
    out.extend(fdarray);
    privates.iter().for_each(|(p, _)| out.extend(p));
    let order = glyphs.iter().map(|(g, _)| *g).collect();
    Built { bytes: out, order, scs, bounds: b }
}

/// The CFF table of `font` as FontForge writes it: name-keyed in the
/// FontForge glyph order, or CID-keyed for a CID-keyed font when `cid`.
/// `round` is ps_flag_round (FontForge's default for `.cff`, not `.otf`).
pub(crate) fn build(font: &Font, cid: bool, round: bool, bare: bool) -> Built {
    build_with(font, cid, round, bare, false)
}

/// [`build`], with every glyph written when `keep_all`.
fn build_with(font: &Font, cid: bool, round: bool, bare: bool, keep_all: bool) -> Built {
    let mut scs = ss::build(font);
    if keep_all {
        scs.iter_mut().for_each(|s| s.worth = true);
    }
    if cid && font.cid.is_some() {
        return cid_keyed(font, scs, round);
    }
    // A CID-keyed font written name-keyed is its first subfont.
    let scs: Vec<Sc> = if font.cid.is_some() { scs.into_iter().map(|mut s| { s.worth &= s.fd == 0; s }).collect() } else { scs };
    let order = glyph_order(font, &scs);
    name_keyed(font, scs, order, round, bare)
}

/// Builds the CFF table for `font` with glyphs in `order` (names; one the
/// font lacks becomes FontForge's `.notdef`).
pub fn cff(font: &Font, order: &[String]) -> Result<Vec<u8>, String> {
    let scs = ss::build(font);
    let order = order.iter().map(|n| scs.iter().position(|s| s.name == *n)).collect();
    Ok(name_keyed(font, scs, order, false, true).bytes)
}

/// FontForge's `.cff`: the CFF table, rounded, padded to four bytes and
/// wrapped as a PostScript FontSet resource.
pub fn bare_font(font: &Font) -> Vec<u8> {
    let mut cff = build(font, false, true, true).bytes;
    while cff.len() % 4 != 0 {
        cff.push(0);
    }
    let name = ps_name(font);
    let mut out = format!("%!PS-Adobe-3.0 Resource-FontSet\n%%DocumentNeedResources:ProcSet (FontSetInit)\n%%Title: (FontSet/{name})\n%%EndComments\n%%IncludeResource: ProcSet(FontSetInit)\n%%BeginResource: FontSet({name})\n/FontSetInit /ProcSet findresource begin\n").into_bytes();
    let start = format!("/{name} {} StartData\n", cff.len());
    out.extend(format!("%%BeginData: {} Binary Bytes\n", cff.len() + start.len()).into_bytes());
    out.extend(start.into_bytes());
    out.extend(cff);
    out.extend(b"\n%%EndData\n%%EndResource\n%%EOF\n");
    out
}

/// The `.cff` of a UFO.
pub fn bare(ufo: &Path) -> Result<Vec<u8>, String> {
    let font = crate::open(ufo).map_err(|e| e.to_string())?;
    Ok(bare_font(&font))
}

/// dumpcffhmtx: FontForge's horizontal metrics for the CFF glyph order,
/// and the number of full entries (hhea numberOfHMetrics).
fn hmtx(built: &Built, font: &Font) -> (Vec<u8>, u16) {
    let scs = &built.scs;
    let order = &built.order;
    let width = one_width(scs);
    let w = |g: usize| scs[g].width;
    // FigureFullMetricsEnd.
    let n = order.len();
    let mut lasthwidth = 0;
    let mut i = n as i64 - 1;
    while i > 1 && order[i as usize].is_none() {
        i -= 1;
    }
    if i >= 1 {
        let last = order[i as usize].map_or(0, w);
        lasthwidth = i as usize;
        let mut k = i - 1;
        while k >= 1 {
            if let Some(g) = order[k as usize].filter(|g| scs[*g].worth) {
                if w(g) != last {
                    break;
                }
                lasthwidth = k as usize;
            }
            k -= 1;
        }
    }
    let mut out = Vec::new();
    let mut put = |v: i32| out.extend((v as i16).to_be_bytes());
    let (asc, desc) = (crate::pfminfo::ascent(font), crate::pfminfo::descent(font));
    match order[0] {
        Some(g) if w(g) == width || width <= 0 => {
            put(w(g));
            put(ss::char_bounds(&scs[g]).minx as i32);
        }
        _ => {
            put(if width <= 0 { (asc + desc) / 2 } else { width });
            put(0);
        }
    }
    let mut hfullcnt = 1;
    let mut cnt = 1;
    order.iter().enumerate().skip(1).for_each(|(i, g)| {
        let Some(g) = g.filter(|g| scs[*g].worth) else { return };
        if i <= lasthwidth {
            put(w(g).max(0));
        }
        put(ss::char_bounds(&scs[g]).minx as i32);
        cnt += 1;
        if i == lasthwidth {
            hfullcnt = cnt;
        }
    });
    (out, hfullcnt as u16)
}

/// An OpenType CFF font: fontc builds the other tables from a UFO of the
/// glyphs FontForge would write, in its order, then the CFF table, `hmtx`,
/// `maxp` 0.5 and `post` 3 replace the TrueType parts.
pub fn otf_font(font: &Font) -> Result<Vec<u8>, String> {
    // Features naming a glyph FontForge leaves out fail to compile; then
    // every glyph goes in.
    // FontForge drops the lookups naming a glyph it leaves out; here the
    // feature statements naming one go.
    otf_with(font, false, false).or_else(|e| otf_with(font, false, true).map_err(|e2| format!("{e}; without those statements: {e2}")))
}

/// The feature text without the statements (between semicolons) naming
/// any of `gone`.
fn features_without(fea: &str, gone: &std::collections::HashSet<String>) -> String {
    let named = |stmt: &str| stmt.split(|c: char| c.is_whitespace() || "[](){}'\",;<>".contains(c)).any(|t| gone.contains(t.trim_start_matches(char::from(92))));
    let mut out = String::new();
    let mut rest = fea;
    while let Some(i) = rest.find(';') {
        let stmt = &rest[..=i];
        // Keep block openings that share the statement's text.
        let head = stmt.rfind(['{', '}']).map_or(0, |k| k + 1);
        out += &stmt[..head];
        if !named(&stmt[head..]) {
            out += &stmt[head..];
        }
        rest = &rest[i + 1..];
    }
    out + rest
}

fn otf_with(font: &Font, keep_all: bool, prune: bool) -> Result<Vec<u8>, String> {
    let cid = font.cid.is_some();
    let built = build_with(font, cid, false, false, keep_all);
    // The UFO fontc compiles: the output glyphs only, in output order.
    let mut subset = font.clone();
    let notdef_width = hmtx_notdef_width(&built, font);
    subset.glyphs = built
        .order
        .iter()
        .map(|g| match g {
            Some(g) => font.glyphs[*g].clone(),
            None => crate::font::Glyph { name: ".notdef".into(), advance: notdef_width as f32, ..Default::default() },
        })
        .collect();
    // fontc keeps one glyph per name; a repeated name gets a suffix there.
    let mut seen = std::collections::HashSet::new();
    subset.glyphs.iter_mut().for_each(|g| {
        let mut k = 0;
        let base = g.name.clone();
        while !seen.insert(g.name.clone()) {
            k += 1;
            g.name = format!("{base}.dup{k}");
        }
    });
    subset.reindex();
    let dir = std::env::temp_dir().join(format!("fontworks-otf-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let ufo = dir.join("font.ufo");
    let saved = crate::save_ufo(&subset, &ufo).map_err(|e| e.to_string());
    if prune && saved.is_ok() {
        let kept: std::collections::HashSet<&str> = subset.glyphs.iter().map(|g| g.name.as_str()).collect();
        let gone: std::collections::HashSet<String> = font.glyphs.iter().map(|g| g.name.clone()).filter(|n| !kept.contains(n.as_str())).collect();
        let fea = ufo.join("features.fea");
        if let Ok(text) = std::fs::read_to_string(&fea) {
            let _ = std::fs::write(&fea, features_without(&text, &gone));
        }
    }
    let compiled = saved.and_then(|_| crate::export::compile(&ufo));
    if std::env::var_os("FW_KEEP_OTF_UFO").is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    let ttf = compiled?;
    let src = FontRef::new(&ttf).map_err(|e| e.to_string())?;
    let count = src.maxp().map_err(|e| e.to_string())?.num_glyphs() as usize;
    if count != built.order.len() {
        return Err(format!("fontc wrote {count} glyphs for {} charstrings", built.order.len()));
    }
    let (hmtx, hfull) = hmtx(&built, font);
    let mut maxp = vec![0, 0, 0x50, 0];
    maxp.extend((built.order.len() as u16).to_be_bytes());
    let post = src.table_data(read_fonts::types::Tag::new(b"post")).map(|d| d.as_bytes()[..32].to_vec()).ok_or("no post table")?;
    let post = [&[0u8, 3, 0, 0][..], &post[4..]].concat();
    let mut hhea = src.table_data(read_fonts::types::Tag::new(b"hhea")).map(|d| d.as_bytes().to_vec()).ok_or("no hhea table")?;
    hhea[34..36].copy_from_slice(&hfull.to_be_bytes());
    // sethead: FontForge's flags, smallest size and the CFF bounds
    // (truncated into glyphinfo's ints).
    let mut head = src.table_data(read_fonts::types::Tag::new(b"head")).map(|d| d.as_bytes().to_vec()).ok_or("no head table")?;
    head[16..18].copy_from_slice(&11u16.to_be_bytes());
    let bb = built.bounds;
    [bb.minx, bb.miny, bb.maxx, bb.maxy].iter().enumerate().for_each(|(k, v)| head[36 + 2 * k..38 + 2 * k].copy_from_slice(&(*v as i32 as i16).to_be_bytes()));
    head[46..48].copy_from_slice(&8u16.to_be_bytes());
    let mut b = write_fonts::FontBuilder::new();
    b.add_raw(read_fonts::types::Tag::new(b"CFF "), built.bytes);
    b.add_raw(read_fonts::types::Tag::new(b"maxp"), maxp);
    b.add_raw(read_fonts::types::Tag::new(b"post"), post);
    b.add_raw(read_fonts::types::Tag::new(b"hmtx"), hmtx);
    b.add_raw(read_fonts::types::Tag::new(b"hhea"), hhea);
    b.add_raw(read_fonts::types::Tag::new(b"head"), head);
    let skip: [&[u8; 4]; 8] = [b"glyf", b"loca", b"fpgm", b"prep", b"cvt ", b"gasp", b"hdmx", b"LTSH"];
    let replaced = [b"CFF ", b"maxp", b"post", b"hmtx", b"hhea", b"head"].map(|t| read_fonts::types::Tag::new(t));
    src.table_directory().table_records().iter().map(|r| r.tag()).filter(|t| !replaced.contains(t) && !skip.iter().any(|s| read_fonts::types::Tag::new(s) == *t)).for_each(|t| {
        if let Some(d) = src.data_for_tag(t) {
            b.add_raw(t, d);
        }
    });
    crate::tables::add_math(&b.build(), font)
}

fn hmtx_notdef_width(built: &Built, font: &Font) -> i32 {
    let width = one_width(&built.scs);
    if width <= 0 { (crate::pfminfo::ascent(font) + crate::pfminfo::descent(font)) / 2 } else { width }
}

/// The OpenType CFF font of a UFO.
pub fn otf(ufo: &Path) -> Result<Vec<u8>, String> {
    let font = crate::open(ufo).map_err(|e| e.to_string())?;
    otf_font(&font)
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
        // CID-keyed: the FontForge CID sample keeps its CIDs, collection
        // and font dicts.
        let sample = crate::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/CidSample.sfd")).unwrap();
        crate::save_ufo(&sample, dir.join("C.ufo")).unwrap();
        let cid_bytes = super::otf(&dir.join("C.ufo")).unwrap();
        let cid = crate::open_bytes(&cid_bytes).unwrap();
        let c = cid.cid.as_ref().expect("CID-keyed");
        assert_eq!((c.to_string().as_str(), c.fds.as_slice()), ("Adobe-Identity-0", sample.cid.as_ref().unwrap().fds.as_slice()));
        assert_eq!(cid.glyph("cid00007").and_then(|g| g.fd), Some(1));
        assert_eq!(cid.glyph("cid00007").unwrap().stems, sample.glyph("cid00007").unwrap().stems);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
