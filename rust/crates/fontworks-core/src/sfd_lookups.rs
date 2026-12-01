//! OpenType lookups in a FontForge SFD, ported from `fontforge/sfd.cpp`
//! (`Lookup:` headers, the per-glyph `Substitution2:` … `PairPos2:` and
//! `Kerns2:` entries, `KernClass2:`, `AnchorClass2:`, the contextual
//! `ChainSub2:` … blocks, `MarkAttachClasses:` and `MarkAttachSets:`) and
//! from `fontforge/sfd1.c`, which turns the tag-based records of version 0
//! and 1 files (`ScriptLang:`, `Substitution:`, `Kerns:`, `KernClass:`,
//! `ChainSub:`, `AnchorClass:`, `TableOrder:`) into lookups named the way
//! FontForge names them. [`write`] puts them back in the modern form.
//!
//! Kerning stays in the font's kerning (`Font::kerning`, `vkerning`): the
//! pair lookups FontForge would have are made too, their subtables marked
//! as kerning-backed ([`crate::lookups::Subtable::kerning`]).

use std::collections::HashMap;

use crate::font::Font;
use crate::lookups::{Context, KernClass, Lookup, Rule, Subtable};
use crate::sfd::{utf7_quoted, utf7_unquote};

/// FontForge's `SLI_NESTED`: a record used only from contextual lookups.
const NESTED: i64 = 0xfffe;
/// FontForge's `SLI_UNKNOWN`, an anchor class whose scripts are found later.
const UNKNOWN: i64 = 0xffff;

type Features = Vec<(String, Vec<(String, Vec<String>)>)>;

/// One glyph as the SFD reader saw it, in file order.
pub(crate) struct GlyphIn<'a> {
    pub name: String,
    pub unicode: Option<u32>,
    /// Its PST, `Script:` and kerning lines, in order.
    pub lines: Vec<&'a str>,
    /// Anchor points: class and FontForge type (`mark`, `basechar`, …).
    pub anchors: Vec<(String, String)>,
    /// Its glyph index (`orig_pos`); lookups are made in this order.
    pub orig: usize,
}

/// A kerning class table as read, for the font's kerning groups.
pub(crate) struct KernTable {
    pub vertical: bool,
    pub subtable: String,
    pub first: Vec<Vec<String>>,
    pub second: Vec<Vec<String>>,
    pub offsets: Vec<f64>,
}

pub(crate) struct Read {
    pub lookups: Vec<Lookup>,
    pub mark_classes: Vec<(String, Vec<String>)>,
    pub mark_sets: Vec<(String, Vec<String>)>,
    pub kern_tables: Vec<KernTable>,
    /// Anchor classes split for ligatures (`ACDisassociateLigatures`): the
    /// class and its ligature twin.
    pub ligature_classes: Vec<(String, String)>,
    /// Anchor class names in the font's order (sf->anchor).
    pub anchor_order: Vec<String>,
    /// Per glyph, the subtables of its PST lines in file order (sc->possub).
    pub pst_order: HashMap<String, Vec<String>>,
}

/// The line kinds [`read`] wants from a glyph block.
pub(crate) fn is_glyph_line(key: &str) -> bool {
    matches!(
        key,
        "Script" | "Position" | "Position2" | "PairPos" | "PairPos2" | "Ligature" | "Ligature2" | "Substitution" | "Substitution2" | "MultipleSubs" | "MultipleSubs2" | "AlternateSubs" | "AlternateSubs2" | "Kerns2" | "VKerns2" | "Kerns" | "KernsSLI" | "KernsSLIF" | "KernsSLIFO" | "VKernsSLIF" | "VKernsSLIFO"
    )
}

// ------------------------------------------------------------ reading text

/// A cursor over SFD text, reading values the way sfd.cpp's `getint`,
/// `gettag` and `SFDReadUTF7Str` do.
struct Cur<'a> {
    s: &'a str,
    at: usize,
}

impl<'a> Cur<'a> {
    fn new(s: &'a str) -> Self {
        Cur { s, at: 0 }
    }
    fn rest(&self) -> &'a str {
        &self.s[self.at..]
    }
    fn ws(&mut self) {
        self.at += self.rest().len() - self.rest().trim_start().len();
    }
    fn peek(&mut self) -> Option<char> {
        self.ws();
        self.rest().chars().next()
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.at += c.len_utf8();
            true
        } else {
            false
        }
    }
    fn int(&mut self) -> Option<i64> {
        self.ws();
        let r = self.rest();
        let n = r.char_indices().take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && (*c == '-' || *c == '+'))).count();
        let v = r[..n].parse().ok()?;
        self.at += n;
        Some(v)
    }
    fn word(&mut self) -> Option<&'a str> {
        self.ws();
        let r = self.rest();
        let n = r.find(char::is_whitespace).unwrap_or(r.len());
        (n > 0).then(|| {
            self.at += n;
            &r[..n]
        })
    }
    /// A four-character tag, quoted or not.
    fn tag(&mut self) -> Option<String> {
        self.at += self.rest().len() - self.rest().trim_start_matches(' ').len();
        let quoted = self.rest().starts_with('\'');
        if quoted {
            self.at += 1;
        }
        let t: String = self.rest().chars().take(4).collect();
        if t.chars().count() < 4 {
            return None;
        }
        self.at += t.len();
        if quoted && self.rest().starts_with('\'') {
            self.at += 1;
        }
        Some(t)
    }
    /// A double-quoted UTF-7 string.
    fn quoted(&mut self) -> Option<String> {
        self.at += self.rest().len() - self.rest().trim_start_matches([' ', '\t']).len();
        let r = self.rest().strip_prefix('"')?;
        let end = r.find('"').unwrap_or(r.len());
        self.at += 1 + end + usize::from(end < r.len());
        Some(utf7_unquote(&r[..end]))
    }
    /// `len text`: exactly `len` bytes after one space, as `fread` takes them.
    fn counted(&mut self) -> Option<String> {
        let n = self.int()?.max(0) as usize;
        if self.rest().starts_with([' ', '\n']) {
            self.at += 1;
        }
        let r = self.rest();
        let mut end = n.min(r.len());
        while !r.is_char_boundary(end) {
            end -= 1;
        }
        self.at += end;
        Some(r[..end].to_string())
    }
    /// Skips a `{…}` device table.
    fn device(&mut self) {
        if self.peek() == Some('{') {
            let end = self.rest().find('}').map_or(self.rest().len(), |e| e + 1);
            self.at += end;
        }
    }
}

fn names(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

/// `dx=… dy=… dh=… dv=…` value records, in order.
fn value_records(s: &str) -> Vec<[i32; 4]> {
    s.match_indices("dx=")
        .map(|(at, _)| {
            let mut v = [0; 4];
            ["dx=", "dy=", "dh=", "dv="].iter().enumerate().for_each(|(k, key)| {
                if let Some(p) = s[at..].find(key) {
                    let t = &s[at + p + 3..];
                    let n = t.char_indices().take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && *c == '-')).count();
                    v[k] = t[..n].parse().unwrap_or(0);
                }
            });
            v
        })
        .collect()
}

/// The lines of a record: its own, then the lines that continue it
/// (indented, as FontForge writes them).
fn record(lines: &[&str], at: usize) -> String {
    std::iter::once(lines[at]).chain(lines[at + 1..].iter().take_while(|l| l.starts_with([' ', '\t'])).copied()).collect::<Vec<_>>().join("\n")
}

fn kind_of(t: i64) -> &'static str {
    match t {
        0x001 => "gsub_single",
        0x002 => "gsub_multiple",
        0x003 => "gsub_alternate",
        0x004 => "gsub_ligature",
        0x005 => "gsub_context",
        0x006 => "gsub_contextchain",
        0x008 => "gsub_reversecchain",
        0x0fd => "morx_indic",
        0x0fe => "morx_context",
        0x0ff => "morx_insert",
        0x101 => "gpos_single",
        0x102 => "gpos_pair",
        0x103 => "gpos_cursive",
        0x104 => "gpos_mark2base",
        0x105 => "gpos_mark2ligature",
        0x106 => "gpos_mark2mark",
        0x107 => "gpos_context",
        0x108 => "gpos_contextchain",
        0x1ff => "kern_statemachine",
        _ => "",
    }
}

fn type_of(kind: &str) -> i64 {
    [0x001, 0x002, 0x003, 0x004, 0x005, 0x006, 0x008, 0x0fd, 0x0fe, 0x0ff, 0x101, 0x102, 0x103, 0x104, 0x105, 0x106, 0x107, 0x108, 0x1ff].into_iter().find(|t| kind_of(*t) == kind).unwrap_or(0)
}

// ------------------------------------------------------------ the model being read

#[derive(Default)]
struct Sub {
    name: Option<String>,
    rules: Vec<Rule>,
    kc: Option<usize>,
    fpst: Option<usize>,
    anchors: Vec<String>,
    vertical: bool,
    kerning: bool,
    per_glyph: bool,
    anchor: bool,
}

#[derive(Default)]
struct Lk {
    kind: &'static str,
    flags: i64,
    store_in_afm: bool,
    name: Option<String>,
    features: Features,
    subs: Vec<Sub>,
}

impl Lk {
    fn gpos(&self) -> bool {
        self.kind.starts_with("gpos") || self.kind == "kern_statemachine"
    }
}

struct Kc {
    vertical: bool,
    first: Vec<Vec<String>>,
    second: Vec<Vec<String>>,
    offsets: Vec<i32>,
    sub: Option<(usize, usize)>,
    sli: i64,
    flags: i64,
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Glyph,
    Class,
    Coverage,
    Reverse,
}

#[derive(Clone)]
enum Call {
    Name(String),
    Tag(String),
    Lookup(usize),
}

#[derive(Default)]
struct FRule {
    /// Match, backtrack (in OpenType's reversed order) and lookahead:
    /// glyph names, class numbers or coverage tables.
    parts: [Vec<String>; 3],
    calls: Vec<(usize, Call)>,
    replacements: String,
}

struct Fpst {
    kind: &'static str,
    format: Format,
    sub: Option<(usize, usize)>,
    tag: String,
    flags: i64,
    sli: i64,
    classes: [Vec<Vec<String>>; 3],
    rules: Vec<FRule>,
}

impl Fpst {
    /// The rules as FontForge's text form (`FPSTRule_To_Str`), with each
    /// lookup call named.
    fn text(&self, name: &dyn Fn(&Call) -> Option<String>) -> String {
        let chain = !self.kind.ends_with("_context");
        self.rules
            .iter()
            .map(|r| {
                let mut out = String::new();
                let item = |t: &str| if matches!(self.format, Format::Coverage | Format::Reverse) { format!("[{t}] ") } else { format!("{t} ") };
                r.parts[1].iter().rev().for_each(|t| out += &item(t));
                if chain {
                    out += "| ";
                }
                r.parts[0].iter().enumerate().for_each(|(seq, t)| {
                    out += &item(t);
                    if self.format == Format::Reverse {
                        out += &format!("=> [{}] ", r.replacements);
                    }
                    r.calls.iter().filter(|(s, _)| *s == seq).filter_map(|(_, c)| name(c)).for_each(|n| out += &format!("@<{n}> "));
                });
                if chain {
                    out += "| ";
                }
                r.parts[2].iter().for_each(|t| out += &item(t));
                out.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

#[derive(Clone, Copy, PartialEq)]
enum AcType {
    Mark,
    Mkmk,
    Curs,
    Mklg,
}

#[derive(Clone)]
struct Ac {
    name: String,
    sub: Option<(usize, usize)>,
    tag: String,
    flags: i64,
    sli: i64,
    merge: i64,
    kind: AcType,
}

/// An old-style PST: its feature tag, script record and flags.
struct OldPst {
    kind: &'static str,
    tag: String,
    sli: i64,
    flags: i64,
    rule: Rule,
    sub: Option<(usize, usize)>,
}

struct OldKern {
    vertical: bool,
    sli: i64,
    flags: i64,
    rule: Rule,
    sub: Option<(usize, usize)>,
}

/// A version 1 font's script-language records (`SplineFont1.script_lang`)
/// and how many of them are valid (`sli_cnt`), which FontForge keeps
/// apart.
#[derive(Default)]
struct ScriptLangs {
    list: Option<Vec<Vec<(String, Vec<String>)>>>,
    cnt: i64,
}

impl ScriptLangs {
    /// `SFGuessScriptList`: one record of every script the glyphs read so
    /// far use.
    fn guess(&mut self, seen: &[(&str, Option<u32>)]) {
        let mut scripts: Vec<&str> = Vec::new();
        seen.iter().map(|(n, u)| crate::lookups::glyph_script(n, *u)).filter(|s| *s != "DFLT").for_each(|s| {
            if !scripts.contains(&s) && scripts.len() < 32 {
                scripts.push(s);
            }
        });
        if scripts.is_empty() {
            scripts.push("latn");
        }
        scripts.sort();
        if self.list.is_none() {
            self.list = Some(vec![scripts.iter().map(|s| (s.to_string(), vec!["dflt".to_string()])).collect()]);
            self.cnt = 1;
        }
    }

    /// `SFFindBiggestScriptLangIndex`: the record with the most languages
    /// that holds the script and language, added when none does.
    fn biggest(&mut self, script: &str, lang: &str, seen: &[(&str, Option<u32>)]) -> i64 {
        if self.list.is_none() {
            self.guess(seen);
        }
        let list = self.list.as_ref().unwrap();
        let contains = |sr: &[(String, Vec<String>)]| {
            script == "DFLT" || sr.iter().find(|(s, _)| s == script).is_some_and(|(_, langs)| lang.is_empty() || langs.iter().any(|l| l == lang))
        };
        let mut best = (-1i64, -1i64);
        list.iter().enumerate().for_each(|(i, sr)| {
            let cnt = sr.iter().map(|(_, l)| l.len() as i64).sum();
            if contains(sr) && cnt > best.1 {
                best = (i as i64, cnt);
            }
        });
        if best.0 >= 0 {
            return best.0;
        }
        // SFAddScriptLangIndex
        let list = self.list.get_or_insert_with(Vec::new);
        if let Some(i) = list.iter().position(|sr| sr.len() == 1 && sr[0].0 == script && sr[0].1 == [lang]) {
            return i as i64;
        }
        list.push(vec![(script.to_string(), vec![lang.to_string()])]);
        self.cnt = list.len() as i64;
        self.cnt - 1
    }

    /// `SFAddScriptIndex`: the record of exactly these scripts, added when
    /// missing (without counting it, as FontForge does).
    fn add_scripts(&mut self, mut scripts: Vec<String>) -> i64 {
        if scripts.is_empty() {
            scripts.push("latn".into());
        }
        scripts.sort();
        let list = self.list.get_or_insert_with(Vec::new);
        if let Some(i) = list.iter().position(|sr| sr.len() == scripts.len() && sr.iter().zip(&scripts).all(|((s, _), t)| s == t)) {
            return i as i64;
        }
        list.push(scripts.into_iter().map(|s| (s, vec!["dflt".to_string()])).collect());
        list.len() as i64 - 1
    }

    /// `FeaturesFromTagSli`: the feature with the record's scripts, or none
    /// for a nested or unknown record.
    fn features(&self, tag: &str, sli: i64) -> Features {
        if tag.is_empty() {
            return Vec::new();
        }
        let scripts = match &self.list {
            Some(l) if sli != NESTED && sli >= 0 && sli < self.cnt => l.get(sli as usize).cloned().unwrap_or_default(),
            _ => Vec::new(),
        };
        vec![(tag.to_string(), scripts)]
    }
}

// ------------------------------------------------------------ read

/// Reads the lookups of one SFD font: `header` is its lines before
/// `BeginChars:`, `glyphs` its glyphs in file order, `resolve` turns a
/// kerning target (glyph index, or encoding slot when `false`) into a
/// glyph name. Version 0 files with script-language or table-order
/// records are rejected, as FontForge rejects them.
pub(crate) fn read(header: &[&str], glyphs: &[GlyphIn], resolve: &dyn Fn(usize, bool) -> Option<String>) -> Result<Read, String> {
    let version = header.first().and_then(|l| l.strip_prefix("SplineFontDB:")).and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0).floor() as i64;
    let old = version < 2;
    let mut lks: Vec<Lk> = Vec::new();
    let mut by_sub: HashMap<String, (usize, usize)> = HashMap::new();
    let mut kcs: Vec<Kc> = Vec::new();
    let mut fpsts: Vec<Fpst> = Vec::new();
    let mut acs: Vec<Ac> = Vec::new();
    let mut slis = ScriptLangs::default();
    let mut order: Option<Vec<String>> = None;
    let (mut mark_classes, mut mark_sets) = (Vec::new(), Vec::new());

    for (at, line) in header.iter().enumerate() {
        let Some((key, rest)) = line.split_once(':') else { continue };
        if line.starts_with([' ', '\t']) {
            continue;
        }
        match key {
            "ScriptLang" => {
                if version == 0 || !old {
                    return Err("Script lang lists should not happen in version 2 sfd files.".into());
                }
                let text = record(header, at);
                let mut c = Cur::new(&text["ScriptLang:".len()..]);
                let n = c.int().unwrap_or(0).max(0);
                let list = (0..n)
                    .map(|_| {
                        let j = c.int().unwrap_or(0).max(0);
                        (0..j)
                            .map(|_| {
                                c.ws();
                                let script = c.tag().unwrap_or_default();
                                let k = c.int().unwrap_or(0).max(0);
                                let langs = (0..k).map(|_| {
                                    c.ws();
                                    c.tag().unwrap_or_default()
                                });
                                (script, langs.collect())
                            })
                            .collect()
                    })
                    .collect();
                slis = ScriptLangs { list: Some(list), cnt: n };
            }
            "TableOrder" => {
                if version == 0 || !old {
                    return Err("Table ordering specified in version 2 sfd file.".into());
                }
                let text = record(header, at);
                let mut c = Cur::new(&text["TableOrder:".len()..]);
                let table = c.tag().unwrap_or_default();
                let n = c.int().unwrap_or(0).max(0);
                let tags: Vec<String> = (0..n)
                    .filter_map(|_| match c.peek() {
                        Some('\'') => c.tag(),
                        Some('<') => c.word().map(str::to_string),
                        _ => None,
                    })
                    .collect();
                if table == "GSUB" && order.is_none() {
                    order = Some(tags);
                }
            }
            "Lookup" if !old => {
                let mut c = Cur::new(rest);
                let kind = kind_of(c.int().unwrap_or(0));
                let flags = c.int().unwrap_or(0);
                let store_in_afm = c.int().unwrap_or(0) != 0;
                let name = c.quoted();
                let mut lk = Lk { kind, flags, store_in_afm, name, ..Default::default() };
                if c.eat('{') {
                    while let Some(sub) = c.quoted() {
                        let mut s = Sub { name: Some(sub), ..Default::default() };
                        match kind {
                            "gsub_single" => {
                                if c.eat('(') {
                                    // The subtable's default suffix, which the model does not keep.
                                    c.quoted();
                                    c.eat(')');
                                }
                                s.per_glyph = true;
                            }
                            "gsub_multiple" | "gsub_alternate" | "gsub_ligature" | "gpos_single" => s.per_glyph = true,
                            "gpos_pair" => {
                                c.ws();
                                if c.rest().starts_with('(') {
                                    s.vertical = c.rest()[1..].starts_with('1');
                                    let end = c.rest().find(')').map_or(c.rest().len(), |e| e + 1);
                                    c.at += end;
                                }
                                if c.rest().starts_with('[') {
                                    let end = c.rest().find(']').map_or(c.rest().len(), |e| e + 1);
                                    c.at += end;
                                }
                                s.per_glyph = true;
                            }
                            "gpos_cursive" | "gpos_mark2base" | "gpos_mark2ligature" | "gpos_mark2mark" => s.anchor = true,
                            _ => {}
                        }
                        lk.subs.push(s);
                    }
                    c.eat('}');
                }
                if c.eat('[') {
                    while !c.eat(']') {
                        let tag = match c.peek() {
                            Some('<') => {
                                let end = c.rest().find('>').map_or(c.rest().len(), |e| e + 1);
                                let t = c.rest()[..end].to_string();
                                c.at += end;
                                t
                            }
                            Some('\'') => c.tag().unwrap_or_default(),
                            None => break,
                            _ => {
                                c.at += 1;
                                continue;
                            }
                        };
                        let mut scripts = Vec::new();
                        if c.eat('(') {
                            while !c.eat(')') {
                                if c.peek().is_none() {
                                    break;
                                }
                                let script = if c.peek() == Some('\'') { c.tag().unwrap_or_default() } else { String::new() };
                                let mut langs = Vec::new();
                                if c.eat('<') {
                                    while !c.eat('>') {
                                        match c.peek() {
                                            Some('\'') => langs.extend(c.tag()),
                                            None => break,
                                            _ => c.at += 1,
                                        }
                                    }
                                }
                                scripts.push((script, langs));
                            }
                        }
                        lk.features.push((tag, scripts));
                    }
                }
                let l = lks.len();
                lk.subs.iter().enumerate().for_each(|(s, sub)| {
                    by_sub.insert(sub.name.clone().unwrap_or_default(), (l, s));
                });
                lks.push(lk);
            }
            "MarkAttachClasses" | "MarkAttachSets" => {
                let mut c = Cur::new(rest);
                let n = c.int().unwrap_or(0);
                // Mark class 0 is unused; mark set 0 is a set.
                let first = if key == "MarkAttachClasses" { 1 } else { 0 };
                let list: Vec<(String, Vec<String>)> = header[at + 1..]
                    .iter()
                    .take((n - first).max(0) as usize)
                    .filter_map(|l| {
                        let mut c = Cur::new(l);
                        Some((c.quoted()?, names(&c.counted()?)))
                    })
                    .collect();
                if key == "MarkAttachClasses" {
                    mark_classes = list;
                } else {
                    mark_sets = list;
                }
            }
            "KernClass" | "KernClass2" | "KernClass3" | "VKernClass" | "VKernClass2" | "VKernClass3" => {
                let vertical = key.starts_with('V');
                let v3 = key.ends_with('3');
                let modern = key.ends_with('2') || v3;
                let text = record(header, at);
                let mut c = Cur::new(&text[key.len() + 1..]);
                let first_cnt = c.int().unwrap_or(0).max(0) as usize;
                let class0 = c.rest().starts_with('+');
                if class0 {
                    c.at += 1;
                }
                let second_cnt = c.int().unwrap_or(0).max(0) as usize;
                let (sli, flags, sub) = if modern {
                    let name = c.quoted().unwrap_or_default();
                    (0, 0, by_sub.get(&name).copied())
                } else {
                    (c.int().unwrap_or(0), c.int().unwrap_or(0), None)
                };
                let class = |c: &mut Cur| -> Vec<String> {
                    if v3 {
                        c.int();
                        c.quoted();
                        names(&c.quoted().unwrap_or_default())
                    } else {
                        names(&c.counted().unwrap_or_default())
                    }
                };
                let mut first = vec![Vec::new(); first_cnt.max(1)];
                (if class0 { 0 } else { 1 }..first_cnt).for_each(|i| first[i] = class(&mut c));
                let mut second = vec![Vec::new(); second_cnt.max(1)];
                (1..second_cnt).for_each(|i| second[i] = class(&mut c));
                let offsets = (0..first_cnt * second_cnt)
                    .map(|_| {
                        if v3 {
                            c.int();
                        }
                        let v = c.int().unwrap_or(0) as i32;
                        c.device();
                        v
                    })
                    .collect();
                // A modern class whose subtable is missing is dropped, as FontForge drops it.
                if !modern || sub.is_some() {
                    kcs.push(Kc { vertical, first, second, offsets, sub, sli, flags });
                    if let Some((l, s)) = sub {
                        lks[l].subs[s].kc = Some(kcs.len() - 1);
                        lks[l].subs[s].per_glyph = false;
                    }
                }
            }
            "ContextPos" | "ContextSub" | "ChainPos" | "ChainSub" | "ReverseChain" | "ContextPos2" | "ContextSub2" | "ChainPos2" | "ChainSub2" | "ReverseChain2" => {
                let modern = key.ends_with('2');
                if modern == old {
                    continue;
                }
                let end = (at..header.len()).find(|&j| header[j].starts_with("EndFPST")).unwrap_or(header.len());
                let text = header[at..end].join("\n");
                let kind = match key.trim_end_matches('2') {
                    "ContextPos" => "gpos_context",
                    "ContextSub" => "gsub_context",
                    "ChainPos" => "gpos_contextchain",
                    "ChainSub" => "gsub_contextchain",
                    _ => "gsub_reversecchain",
                };
                let mut c = Cur::new(&text[key.len() + 1..]);
                let format = match c.word().unwrap_or("") {
                    "glyph" => Format::Glyph,
                    "class" => Format::Class,
                    "coverage" => Format::Coverage,
                    _ => Format::Reverse,
                };
                let (mut tag, mut flags, mut sli, mut sub) = (String::new(), 0, 0, None);
                if modern {
                    sub = c.quoted().and_then(|n| by_sub.get(&n).copied());
                } else {
                    flags = c.int().unwrap_or(0);
                    sli = c.int().unwrap_or(0);
                    if sli >= slis.cnt && sli != NESTED && slis.cnt != 0 {
                        sli = slis.cnt - 1;
                    }
                    if c.peek() == Some('\'') {
                        tag = c.tag().unwrap_or_default();
                    }
                }
                let counts: Vec<usize> = (0..4).map(|_| c.int().unwrap_or(0).max(0) as usize).collect();
                let mut classes: [Vec<Vec<String>>; 3] = Default::default();
                (0..3).for_each(|j| {
                    classes[j] = vec![Vec::new(); counts[j]];
                    let mut i = 1;
                    while i < counts[j] {
                        let tok = c.word().unwrap_or("");
                        let at = if i == 1 && j == 0 && tok == "Class0:" { 0 } else { i };
                        classes[j][at] = names(&c.counted().unwrap_or_default());
                        if at != 0 {
                            i += 1;
                        }
                    }
                });
                let rules = (0..counts[3])
                    .map(|_| {
                        let mut r = FRule::default();
                        match format {
                            Format::Glyph => (0..3).for_each(|j| {
                                c.word();
                                r.parts[j] = names(&c.counted().unwrap_or_default());
                            }),
                            Format::Class => {
                                let n: Vec<usize> = (0..3).map(|_| c.int().unwrap_or(0).max(0) as usize).collect();
                                (0..3).for_each(|j| {
                                    c.word();
                                    r.parts[j] = (0..n[j]).map(|_| c.int().unwrap_or(0).to_string()).collect();
                                });
                            }
                            Format::Coverage | Format::Reverse => {
                                let n: Vec<usize> = (0..3).map(|_| c.int().unwrap_or(0).max(0) as usize).collect();
                                (0..3).for_each(|j| {
                                    r.parts[j] = (0..n[j])
                                        .map(|_| {
                                            c.word();
                                            c.counted().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ")
                                        })
                                        .collect()
                                });
                            }
                        }
                        if format == Format::Reverse {
                            c.word();
                            r.replacements = c.counted().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
                        } else {
                            let n = c.int().unwrap_or(0).max(0);
                            (0..n).for_each(|_| {
                                c.word();
                                let seq = c.int().unwrap_or(0).max(0) as usize;
                                let call = match c.peek() {
                                    Some('~') => {
                                        c.at += 1;
                                        None
                                    }
                                    Some('\'') if !modern => c.tag().map(Call::Tag),
                                    Some('"') if modern => c.quoted().map(Call::Name),
                                    _ => None,
                                };
                                r.calls.extend(call.map(|k| (seq, k)));
                            });
                        }
                        r
                    })
                    .collect();
                let f = fpsts.len();
                fpsts.push(Fpst { kind, format, sub, tag, flags, sli, classes, rules });
                if let Some((l, s)) = sub {
                    lks[l].subs[s].fpst = Some(f);
                }
            }
            k if k.starts_with("AnchorClass") => {
                let new_style = k.contains('2');
                let mut c = Cur::new(rest);
                while let Some(name) = c.quoted() {
                    let mut ac = Ac { name, sub: None, tag: String::new(), flags: 0, sli: 0, merge: 0, kind: AcType::Mark };
                    if !new_style {
                        let t = c.word().unwrap_or("0");
                        ac.tag = if t == "0" { String::new() } else { format!("{t:<4}").chars().take(4).collect() };
                        ac.flags = if c.peek().is_some_and(|ch| ch.is_ascii_digit()) { c.int().unwrap_or(0) } else { 0 };
                        ac.sli = if c.peek().is_some_and(|ch| ch.is_ascii_digit()) { c.int().unwrap_or(0) } else { UNKNOWN };
                        ac.merge = if c.peek().is_some_and(|ch| ch.is_ascii_digit()) { c.int().unwrap_or(0) } else { UNKNOWN };
                    } else {
                        ac.sub = c.quoted().and_then(|n| by_sub.get(&n).copied());
                    }
                    let digit = c.peek().is_some_and(|ch| ch.is_ascii_digit());
                    ac.kind = if digit {
                        match c.int().unwrap_or(0) {
                            1 => AcType::Mkmk,
                            2 => AcType::Curs,
                            3 => AcType::Mklg,
                            _ => AcType::Mark,
                        }
                    } else if !new_style {
                        match ac.tag.as_str() {
                            "curs" => AcType::Curs,
                            "mkmk" => AcType::Mkmk,
                            _ => AcType::Mark,
                        }
                    } else {
                        match ac.sub.map(|(l, _)| lks[l].kind) {
                            Some("gpos_cursive") => AcType::Curs,
                            Some("gpos_mark2ligature") => AcType::Mklg,
                            Some("gpos_mark2mark") => AcType::Mkmk,
                            _ => AcType::Mark,
                        }
                    };
                    if let Some((l, s)) = ac.sub {
                        lks[l].subs[s].anchors.push(ac.name.clone());
                    }
                    acs.push(ac);
                }
            }
            _ => {}
        }
    }

    // Glyph entries, in file order.
    let mut old_psts: Vec<Vec<OldPst>> = Vec::new();
    // Each glyph's PSTs in file order: a subtable, or an old record's index.
    let mut pst_refs: Vec<Vec<Result<(usize, usize), usize>>> = Vec::new();
    let mut old_kerns: Vec<Vec<OldKern>> = Vec::new();
    let mut seen: Vec<(&str, Option<u32>)> = Vec::new();
    for g in glyphs {
        let me = g.name.clone();
        let mine = crate::lookups::glyph_script(&g.name, g.unicode);
        let mut script = String::new();
        let (mut psts, mut kerns) = (Vec::new(), Vec::new());
        let mut refs = Vec::new();
        for line in &g.lines {
            let Some((key, rest)) = line.split_once(':') else { continue };
            let mut c = Cur::new(rest);
            if key == "Script" {
                script = c.tag().unwrap_or_default();
                continue;
            }
            if key.contains("Kerns") {
                let vertical = key.starts_with('V');
                if key.ends_with('2') {
                    while let (Some(t), Some(off)) = (c.int(), c.int()) {
                        let Some((l, s)) = c.quoted().and_then(|n| by_sub.get(&n).copied()) else { break };
                        c.device();
                        if let Some(other) = resolve(t as usize, true) {
                            let sub = &mut lks[l].subs[s];
                            sub.kerning = true;
                            sub.rules.push(Rule::Pair { glyph: me.clone(), other, first: if vertical { [0, 0, 0, off as i32] } else { [0, 0, off as i32, 0] }, second: [0; 4] });
                        }
                    }
                } else if old {
                    let k = key.trim_start_matches('V');
                    let has = match k {
                        "KernsSLI" => 1,
                        "KernsSLIF" | "KernsSLIFO" => 2,
                        _ => 0,
                    };
                    let by_orig = k == "KernsSLIFO";
                    loop {
                        let (Some(t), Some(off)) = (c.int(), c.int()) else { break };
                        let (mut sli, flags) = match has {
                            1 => (c.int().unwrap_or(0), 0),
                            2 => (c.int().unwrap_or(0), c.int().unwrap_or(0)),
                            _ => (slis.biggest(if script.is_empty() { mine } else { &script }, "dflt", &seen), 0),
                        };
                        if sli >= slis.cnt && sli != NESTED {
                            sli = slis.biggest(mine, "dflt", &seen);
                        }
                        c.device();
                        if let Some(other) = resolve(t as usize, by_orig) {
                            kerns.push(OldKern { vertical, sli, flags, rule: Rule::Pair { glyph: me.clone(), other, first: if vertical { [0, 0, 0, off as i32] } else { [0, 0, off as i32, 0] }, second: [0; 4] }, sub: None });
                        }
                    }
                }
                continue;
            }
            let modern = key.ends_with('2');
            let kind = match key.trim_end_matches('2') {
                "Position" => "gpos_single",
                "PairPos" => "gpos_pair",
                "Ligature" => "gsub_ligature",
                "Substitution" => "gsub_single",
                "MultipleSubs" => "gsub_multiple",
                _ => "gsub_alternate",
            };
            let mut target: Option<(usize, usize)> = None;
            let (mut tag, mut sli, mut flags) = ("liga".to_string(), 0, 0);
            if modern {
                if old {
                    continue;
                }
                match c.quoted().and_then(|n| by_sub.get(&n).copied()) {
                    Some(t) => target = Some(t),
                    None => continue,
                }
            } else {
                if !old {
                    continue;
                }
                if c.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                    flags = c.int().unwrap_or(0);
                }
                sli = if c.peek().is_some_and(|ch| ch.is_ascii_digit()) { c.int().unwrap_or(0) } else { slis.biggest(if script.is_empty() { mine } else { &script }, "dflt", &seen) };
                match c.peek() {
                    Some('\'') => tag = c.tag().unwrap_or_default(),
                    Some('<') => {
                        let end = c.rest().find('>').map_or(c.rest().len(), |e| e + 1);
                        tag = c.rest()[..end].to_string();
                        c.at += end;
                    }
                    _ => {}
                }
                if sli >= slis.cnt && sli != NESTED {
                    sli = slis.biggest(mine, "dflt", &seen);
                }
            }
            let data = c.rest().trim();
            let rules: Vec<Rule> = match kind {
                "gpos_single" => vec![Rule::Position { glyph: me.clone(), value: value_records(data).first().copied().unwrap_or([0; 4]) }],
                "gpos_pair" => {
                    let other = data.split_whitespace().next().unwrap_or("").to_string();
                    let v = value_records(data);
                    vec![Rule::Pair { glyph: me.clone(), other, first: v.first().copied().unwrap_or([0; 4]), second: v.get(1).copied().unwrap_or([0; 4]) }]
                }
                "gsub_single" => vec![Rule::Single { glyph: me.clone(), by: data.split_whitespace().next().unwrap_or("").to_string() }],
                "gsub_multiple" => vec![Rule::Multiple { glyph: me.clone(), by: names(data) }],
                "gsub_alternate" => vec![Rule::Alternate { glyph: me.clone(), alternates: names(data) }],
                // Old files list several ligatures of a glyph separated by ';'.
                _ if !modern => data.split(';').map(|p| Rule::Ligature { glyph: me.clone(), parts: names(p) }).collect(),
                _ => vec![Rule::Ligature { glyph: me.clone(), parts: names(data) }],
            };
            match target {
                Some((l, s)) => {
                    refs.push(Ok((l, s)));
                    lks[l].subs[s].rules.extend(rules)
                }
                None => {
                    refs.push(Err(psts.len()));
                    psts.extend(rules.into_iter().map(|rule| OldPst { kind, tag: tag.clone(), sli, flags, rule, sub: None }))
                }
            }
        }
        pst_refs.push(refs);
        old_psts.push(psts);
        old_kerns.push(kerns);
        seen.push((&g.name, g.unicode));
    }

    let mut gsub: Vec<usize> = Vec::new();
    let mut gpos: Vec<usize> = Vec::new();
    let mut ligature_classes = Vec::new();
    if old {
        assign(&mut Assign { lks: &mut lks, gsub: &mut gsub, gpos: &mut gpos, slis: &mut slis }, glyphs, &mut old_psts, &mut old_kerns, &mut kcs, &mut fpsts, &mut acs, order.as_deref(), &mut ligature_classes);
    } else {
        lks.iter().enumerate().for_each(|(i, l)| if l.gpos() { gpos.push(i) } else { gsub.push(i) });
    }

    let pst_order: HashMap<String, Vec<String>> = glyphs
        .iter()
        .zip(&pst_refs)
        .enumerate()
        .filter(|(_, (_, r))| r.len() > 1)
        .map(|(gi, (g, refs))| {
            let names = refs
                .iter()
                .filter_map(|r| {
                    let (l, s) = match r {
                        Ok(t) => *t,
                        Err(i) => old_psts[gi].get(*i)?.sub?,
                    };
                    lks[l].subs[s].name.clone()
                })
                .collect();
            (g.name.clone(), names)
        })
        .collect();
    // The model's lookups, GSUB first.
    let lookup_names: Vec<String> = lks.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    let call_name = |c: &Call| match c {
        Call::Lookup(i) => lookup_names.get(*i).cloned(),
        Call::Name(n) => lookup_names.contains(n).then(|| n.clone()),
        Call::Tag(_) => None,
    };
    let flag_names = |flags: i64| -> Vec<String> {
        let mut out = Vec::new();
        if flags & 0xff00 != 0 {
            out.extend(mark_classes.get(((flags & 0xff00) >> 8) as usize - 1).map(|(n, _): &(String, Vec<String>)| n.clone()));
        }
        if flags & 0x10 != 0 {
            out.extend(mark_sets.get(((flags >> 16) & 0xffff) as usize).map(|(n, _): &(String, Vec<String>)| n.clone()));
        }
        [(1, "right_to_left"), (2, "ignore_bases"), (4, "ignore_ligatures"), (8, "ignore_marks")].iter().filter(|(b, _)| flags & b != 0).for_each(|(_, n)| out.push(n.to_string()));
        out
    };
    let mut kern_tables = Vec::new();
    let lookups = gsub
        .iter()
        .chain(&gpos)
        .map(|&i| {
            let lk = &lks[i];
            let lname = lookup_names[i].clone();
            Lookup {
                name: lname,
                kind: lk.kind.to_string(),
                flags: flag_names(lk.flags),
                features: lk.features.clone(),
                store_in_afm: lk.store_in_afm,
                subtables: lk
                    .subs
                    .iter()
                    .map(|s| {
                        let name = s.name.clone().unwrap_or_default();
                        let kern_class = s.kc.map(|k| {
                            let kc = &kcs[k];
                            kern_tables.push(KernTable { vertical: kc.vertical, subtable: name.clone(), first: kc.first.clone(), second: kc.second.clone(), offsets: kc.offsets.iter().map(|v| *v as f64).collect() });
                            KernClass { first: kc.first.clone(), second: kc.second.clone(), offsets: kc.offsets.clone() }
                        });
                        let context = s.fpst.map(|f| {
                            let fp = &fpsts[f];
                            let format = match fp.format {
                                Format::Glyph => "glyph",
                                Format::Class => "class",
                                Format::Coverage => "coverage",
                                Format::Reverse => "reversecoverage",
                            };
                            Context { format: format.into(), rule: fp.text(&call_name), classes: fp.classes[0].clone(), back: fp.classes[1].clone(), ahead: fp.classes[2].clone() }
                        });
                        Subtable { name, rules: s.rules.clone(), kerning: s.kerning || kern_class.is_some(), kern_class, anchor_classes: s.anchors.clone(), context, vertical: s.vertical, state_machine: None, created: Vec::new() }
                    })
                    .collect(),
                gpos: false,
            }
        })
        .collect();
    // Kerning tables in the order FontForge keeps them (file order).
    let mut by_order: Vec<(usize, KernTable)> = Vec::new();
    let names_of: HashMap<String, usize> = kcs.iter().enumerate().filter_map(|(k, kc)| kc.sub.map(|(l, s)| (lks[l].subs[s].name.clone().unwrap_or_default(), k))).collect();
    kern_tables.into_iter().for_each(|t| by_order.push((names_of.get(&t.subtable).copied().unwrap_or(usize::MAX), t)));
    by_order.sort_by_key(|(k, _)| *k);
    Ok(Read { lookups, mark_classes, mark_sets, kern_tables: by_order.into_iter().map(|(_, t)| t).collect(), ligature_classes, anchor_order: acs.iter().map(|a| a.name.clone()).collect(), pst_order })
}

// ------------------------------------------------------------ sfd1.c

struct Assign<'a> {
    lks: &'a mut Vec<Lk>,
    gsub: &'a mut Vec<usize>,
    gpos: &'a mut Vec<usize>,
    slis: &'a mut ScriptLangs,
}

impl Assign<'_> {
    /// `CreateLookup`: a new lookup at the head of its table.
    fn lookup(&mut self, tag: &str, sli: i64, flags: i64, kind: &'static str) -> usize {
        let i = self.lks.len();
        self.lks.push(Lk { kind, flags, features: self.slis.features(tag, sli), ..Default::default() });
        if self.lks[i].gpos() { self.gpos.insert(0, i) } else { self.gsub.insert(0, i) }
        i
    }

    /// `CreateSubtable`.
    fn subtable(&mut self, l: usize) -> (usize, usize) {
        let lk = &mut self.lks[l];
        let per_glyph = matches!(lk.kind, "gsub_single" | "gsub_multiple" | "gsub_alternate" | "gsub_ligature" | "gpos_single" | "gpos_pair");
        let anchor = matches!(lk.kind, "gpos_cursive" | "gpos_mark2base" | "gpos_mark2ligature" | "gpos_mark2mark");
        let vertical = lk.kind == "gpos_pair" && lk.features.first().is_some_and(|(t, _)| t == "vkrn");
        lk.subs.push(Sub { per_glyph, anchor, vertical, ..Default::default() });
        (l, lk.subs.len() - 1)
    }
}

/// `TTFFeatureIndex`: where a feature runs among the GSUB features.
fn feature_index(tag: &str, order: Option<&[String]>) -> i64 {
    if let Some(order) = order {
        return order.iter().position(|t| t == tag).unwrap_or(order.len()) as i64;
    }
    2 + match tag {
        "ccmp" => -2,
        "locl" => -1,
        "isol" => 0,
        "jalt" => 1,
        "fina" => 2,
        "fin2" | "falt" => 3,
        "fin3" => 4,
        "medi" => 5,
        "med2" => 6,
        "init" => 7,
        "rtla" => 100,
        "smcp" | "c2sc" => 200,
        "rlig" => 300,
        "calt" => 301,
        "liga" => 302,
        "dlig" | "hlig" => 303,
        "cswh" => 304,
        "mset" => 305,
        "frac" => 306,
        "nukt" | "pref" => 301,
        "akhn" => 302,
        "rphf" => 303,
        "blwf" => 304,
        "half" | "abvf" => 305,
        "pstf" => 306,
        "vatu" => 307,
        "pres" => 310,
        "blws" => 311,
        "abvs" => 312,
        "psts" => 313,
        "clig" => 314,
        "haln" => 320,
        "afrc" | "ljmo" | "vjmo" => 350,
        "vrt2" | "vert" => 1010,
        _ => 1000,
    }
}

/// `SFD_AssignLookups`: lookups for the tag-based records of an old file.
#[allow(clippy::too_many_arguments)]
fn assign(a: &mut Assign, glyphs: &[GlyphIn], psts: &mut [Vec<OldPst>], kerns: &mut [Vec<OldKern>], kcs: &mut [Kc], fpsts: &mut [Fpst], acs: &mut Vec<Ac>, order: Option<&[String]>, ligature_classes: &mut Vec<(String, String)>) {
    // Glyphs by glyph index, as FontForge walks them.
    let mut by_gid: Vec<usize> = (0..glyphs.len()).collect();
    by_gid.sort_by_key(|&g| glyphs[g].orig);

    // SFDCleanupAnchorClasses
    let mut merge = 0;
    for k in 0..acs.len() {
        if acs[k].sli == UNKNOWN {
            let mut scripts: Vec<String> = Vec::new();
            by_gid.iter().map(|&g| &glyphs[g]).filter(|g| g.anchors.iter().any(|(c, _)| *c == acs[k].name)).for_each(|g| {
                let s = crate::lookups::glyph_script(&g.name, g.unicode).to_string();
                if !scripts.contains(&s) && scripts.len() < 100 {
                    scripts.push(s);
                }
            });
            acs[k].sli = a.slis.add_scripts(scripts);
        }
        if acs[k].merge == UNKNOWN {
            merge += 1;
            acs[k].merge = merge;
        }
    }

    // PSTs: one lookup per tag, script record, flags and type.
    for (n, &g) in by_gid.iter().enumerate() {
        for p in 0..psts[g].len() {
            if psts[g][p].sub.is_some() {
                continue;
            }
            let (kind, tag, sli, flags) = (psts[g][p].kind, psts[g][p].tag.clone(), psts[g][p].sli, psts[g][p].flags);
            let l = a.lookup(&tag, sli, flags, kind);
            let sub = a.subtable(l);
            let same = |q: &OldPst| q.tag == tag && q.sli == sli && q.flags == flags && q.kind == kind;
            psts[g][p..].iter_mut().filter(|q| same(q)).for_each(|q| q.sub = Some(sub));
            by_gid[n + 1..].iter().for_each(|&h| psts[h].iter_mut().filter(|q| same(q)).for_each(|q| q.sub = Some(sub)));
        }
    }
    by_gid.iter().for_each(|&g| psts[g].iter().for_each(|q| if let Some((l, s)) = q.sub { a.lks[l].subs[s].rules.push(q.rule.clone()) }));

    // Kerning: pairs by script record and flags, with the kerning classes
    // that share them, then the classes left over.
    for vertical in [false, true] {
        let tag = if vertical { "vkrn" } else { "kern" };
        for (n, &g) in by_gid.iter().enumerate() {
            for p in 0..kerns[g].len() {
                if kerns[g][p].vertical != vertical || kerns[g][p].sub.is_some() {
                    continue;
                }
                let (sli, flags) = (kerns[g][p].sli, kerns[g][p].flags);
                let l = a.lookup(tag, sli, flags, "gpos_pair");
                let sub = a.subtable(l);
                a.lks[l].subs[sub.1].kerning = true;
                let same = |q: &OldKern| q.vertical == vertical && q.sli == sli && q.flags == flags;
                kerns[g][p..].iter_mut().filter(|q| same(q)).for_each(|q| q.sub = Some(sub));
                by_gid[n + 1..].iter().for_each(|&h| kerns[h].iter_mut().filter(|q| same(q)).for_each(|q| q.sub = Some(sub)));
                for k in 0..kcs.len() {
                    if kcs[k].vertical == vertical && kcs[k].sli == sli && kcs[k].flags == flags && kcs[k].sub.is_none() {
                        let s = a.subtable(l);
                        a.lks[l].subs[s.1].per_glyph = false;
                        a.lks[l].subs[s.1].kc = Some(k);
                        kcs[k].sub = Some(s);
                    }
                }
            }
        }
        for k in 0..kcs.len() {
            if kcs[k].vertical != vertical || kcs[k].sub.is_some() {
                continue;
            }
            let (sli, flags) = (kcs[k].sli, kcs[k].flags);
            let l = a.lookup(tag, sli, flags, "gpos_pair");
            for k2 in k..kcs.len() {
                if kcs[k2].vertical == vertical && kcs[k2].sli == sli && kcs[k2].flags == flags && kcs[k2].sub.is_none() {
                    let s = a.subtable(l);
                    a.lks[l].subs[s.1].per_glyph = false;
                    a.lks[l].subs[s.1].kc = Some(k2);
                    kcs[k2].sub = Some(s);
                }
            }
        }
    }
    by_gid.iter().for_each(|&g| {
        kerns[g].iter().for_each(|q| {
            if let Some((l, s)) = q.sub {
                a.lks[l].subs[s].rules.push(q.rule.clone());
            }
        })
    });

    // Each contextual record is a lookup of one subtable; the lookups its
    // rules call, named by feature tag, become the lookups of that tag
    // used only from contextual rules.
    for f in 0..fpsts.len() {
        let (tag, sli, flags, kind) = (fpsts[f].tag.clone(), fpsts[f].sli, fpsts[f].flags, fpsts[f].kind);
        let l = a.lookup(&tag, sli, flags, kind);
        let s = a.subtable(l);
        a.lks[l].subs[s.1].per_glyph = false;
        a.lks[l].subs[s.1].fpst = Some(f);
        fpsts[f].sub = Some(s);
        if fpsts[f].format == Format::Reverse {
            continue;
        }
        let nested = |t: &str| a.gsub.iter().chain(a.gpos.iter()).copied().find(|&i| a.lks[i].features.first().is_some_and(|(ft, sc)| sc.is_empty() && ft == t));
        let found: Vec<Vec<Option<usize>>> = fpsts[f].rules.iter().map(|r| r.calls.iter().map(|(_, c)| if let Call::Tag(t) = c { nested(t) } else { None }).collect()).collect();
        fpsts[f].rules.iter_mut().zip(found).for_each(|(r, found)| {
            r.calls = r.calls.iter().zip(found).filter_map(|((seq, _), i)| Some((*seq, Call::Lookup(i?)))).collect();
        });
    }
    // The nested lookups' tags were only kept to find them.
    a.lks.iter_mut().filter(|l| l.features.first().is_some_and(|(_, s)| s.is_empty())).for_each(|l| l.features.clear());

    // Anchor classes holding both base and ligature anchors split in two.
    let mut k = 0;
    while k < acs.len() {
        if !matches!(acs[k].kind, AcType::Mkmk | AcType::Curs) {
            let has = |t: &str| glyphs.iter().any(|g| g.anchors.iter().any(|(c, ty)| *c == acs[k].name && ty == t));
            let (bases, ligatures) = (has("basechar"), has("baselig"));
            if ligatures && !bases {
                acs[k].kind = AcType::Mklg;
            } else if ligatures && bases {
                let mut lig = acs[k].clone();
                lig.kind = AcType::Mklg;
                lig.name = format!("Ligature {}", acs[k].name);
                ligature_classes.push((acs[k].name.clone(), lig.name.clone()));
                acs.insert(k + 1, lig);
                k += 1;
            }
        }
        k += 1;
    }
    for k in 0..acs.len() {
        if acs[k].sub.is_some() {
            continue;
        }
        let kind = match acs[k].kind {
            AcType::Mark => "gpos_mark2base",
            AcType::Mkmk => "gpos_mark2mark",
            AcType::Curs => "gpos_cursive",
            AcType::Mklg => "gpos_mark2ligature",
        };
        let (tag, sli, flags, ty, merge) = (acs[k].tag.clone(), acs[k].sli, acs[k].flags, acs[k].kind, acs[k].merge);
        let l = a.lookup(&tag, sli, flags, kind);
        let s = a.subtable(l);
        for k2 in k..acs.len() {
            if acs[k2].sub.is_none() && acs[k2].tag == tag && acs[k2].sli == sli && acs[k2].flags == flags && acs[k2].kind == ty && acs[k2].merge == merge {
                acs[k2].sub = Some(s);
                a.lks[l].subs[s.1].anchors.push(acs[k2].name.clone());
            }
        }
    }

    // GSUB lookups in feature order (a stable sort of the reversed list).
    let gsub_order: Vec<i64> = a.gsub.iter().map(|&i| a.lks[i].features.iter().map(|(t, _)| feature_index(t, order)).fold(30000, i64::min)).collect();
    // order_lookups through the C library's qsort, which is not stable:
    // lookups of equal order come out as its partitioning leaves them.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Keyed {
        key: i32,
        at: usize,
    }
    extern "C" fn order_lookups(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
        // SAFETY: called by qsort on elements of a `[Keyed]`.
        let (a, b) = unsafe { (*a.cast::<Keyed>(), *b.cast::<Keyed>()) };
        a.key - b.key
    }
    let mut keyed: Vec<Keyed> = gsub_order.into_iter().zip(a.gsub.iter().copied()).map(|(key, at)| Keyed { key: key as i32, at }).collect();
    crate::splineutil::splineoverlap::c_qsort(&mut keyed, order_lookups);
    *a.gsub = keyed.into_iter().map(|k| k.at).collect();

    // NameOTLookup
    for list in [a.gsub.clone(), a.gpos.clone()] {
        for (index, &i) in list.iter().enumerate() {
            let lk = &mut a.lks[i];
            let name = crate::lookups::lookup_name(lk.kind, &lk.features, index);
            let single = lk.subs.len() == 1;
            lk.subs.iter_mut().enumerate().for_each(|(cnt, s)| {
                if s.name.is_none() {
                    s.name = Some(if single {
                        format!("{name} subtable")
                    } else if s.per_glyph {
                        format!("{name} per glyph data {cnt}")
                    } else if s.kc.is_some() {
                        format!("{name} kerning class {cnt}")
                    } else if s.fpst.is_some() {
                        format!("{name} contextual {cnt}")
                    } else {
                        format!("{name} anchor {cnt}")
                    });
                }
            });
            if lk.kind == "gsub_ligature" && lk.features.iter().any(|(t, _)| t == "liga" || t == "rlig") {
                lk.store_in_afm = true;
            }
            lk.name.get_or_insert(name);
        }
    }
}

// ------------------------------------------------------------ write

/// The font's lookups in the modern SFD form: `Lookup:` headers, mark
/// classes, kerning classes, contextual subtables and anchor classes,
/// then per glyph its PST and kerning lines (`glyph_lines`).
pub(crate) struct Written {
    pub header: String,
    pub anchor_header: String,
    pub glyph_lines: HashMap<String, String>,
}

/// A pair positioning lookup for kerning the font's lookups do not cover,
/// named as FontForge names the lookups it makes on import.
fn kerning_lookup(font: &Font, vertical: bool, index: usize) -> Lookup {
    let mut scripts: Vec<&str> = font.glyphs.iter().map(|g| crate::lookups::glyph_script(&g.name, g.unicode().map(|c| c as u32))).filter(|s| *s != "DFLT").collect();
    scripts.sort();
    scripts.dedup();
    if scripts.is_empty() {
        scripts.push("latn");
    }
    let tag = if vertical { "vkrn" } else { "kern" };
    let features = vec![(tag.to_string(), scripts.iter().map(|s| (s.to_string(), vec!["dflt".to_string()])).collect())];
    let name = crate::lookups::lookup_name("gpos_pair", &features, index);
    Lookup { subtables: vec![Subtable { name: format!("{name} subtable"), kerning: true, vertical, ..Default::default() }], name, kind: "gpos_pair".into(), features, ..Default::default() }
}

/// Parses FontForge's contextual rule text back into SFD rules (the
/// parts of `FPSTRule_From_Str` the writer needs).
fn parse_rule(text: &str, chain: bool) -> FRule {
    let mut items: Vec<(String, Option<String>, Vec<String>)> = Vec::new();
    let (mut first, mut last): (Option<usize>, Option<usize>) = (None, None);
    let mut replacing = false;
    let mut c = Cur::new(text);
    while let Some(ch) = c.peek() {
        if ch == '|' {
            c.at += 1;
            if first.is_none() {
                first = Some(items.len());
            } else if last.is_none() {
                last = Some(items.len().saturating_sub(1));
            }
        } else if ch == '[' {
            let end = c.rest().find(']').unwrap_or(c.rest().len());
            let inner = c.rest()[1..end].split_whitespace().collect::<Vec<_>>().join(" ");
            c.at += (end + 1).min(c.rest().len());
            if replacing {
                if let Some(it) = items.last_mut() {
                    it.1 = Some(inner);
                }
                replacing = false;
            } else {
                items.push((inner, None, Vec::new()));
            }
        } else if c.rest().starts_with("=>") {
            c.at += 2;
            replacing = true;
        } else if c.rest().starts_with("@<") || ch == '<' {
            let start = c.rest().find('<').unwrap_or(0) + 1;
            let end = c.rest().find('>').unwrap_or(c.rest().len());
            let name = c.rest()[start..end].to_string();
            c.at += (end + 1).min(c.rest().len());
            if let Some(it) = items.last_mut() {
                it.2.push(name);
                if first.is_none() {
                    first = Some(items.len() - 1);
                }
            }
        } else {
            let w = c.rest().split(|ch: char| ch.is_whitespace() || ch == '@' || ch == '<' || ch == '[').next().unwrap_or("").to_string();
            c.at += w.len().max(1);
            if !w.is_empty() {
                items.push((w, None, Vec::new()));
            }
        }
    }
    // Back, match and ahead: the marks, else the items calling lookups.
    items.iter().enumerate().filter(|(_, it)| !it.2.is_empty() || it.1.is_some()).for_each(|(i, _)| {
        if last.is_none_or(|l| i > l) {
            last = Some(i);
        }
        first.get_or_insert(i);
    });
    let (first, last) = if !chain { (0, items.len().saturating_sub(1)) } else { (first.unwrap_or(0), last.unwrap_or(items.len().saturating_sub(1))) };
    let mut r = FRule::default();
    items.iter().enumerate().for_each(|(i, (e, rep, calls))| {
        let j = if i < first { 1 } else if i <= last { 0 } else { 2 };
        if j == 0 {
            calls.iter().for_each(|n| r.calls.push((r.parts[0].len(), Call::Name(n.clone()))));
            if let Some(rep) = rep {
                r.replacements = rep.clone();
            }
        }
        r.parts[j].push(e.clone());
    });
    // SFD keeps the backtrack in OpenType's reversed order.
    r.parts[1].reverse();
    r
}

pub(crate) fn write(font: &Font) -> Written {
    let q = |s: &str| utf7_quoted(s);
    let marks = crate::lookups::mark_classes(font);
    let sets = crate::lookups::mark_sets(font);
    // Class pairs not held by a kerning class subtable, and pairs between a
    // class and a glyph, are written glyph by glyph.
    let owned: std::collections::HashSet<String> = font
        .lookups
        .iter()
        .flat_map(|l| l.subtables.iter().filter(|s| s.kerning).filter_map(|s| s.kern_class.as_ref().map(|kc| (s, kc))))
        .flat_map(|(s, kc)| (0..kc.first.len()).map(|i| crate::lookups::kern_group(1, &s.name, i)).chain((0..kc.second.len()).map(|j| crate::lookups::kern_group(2, &s.name, j))).collect::<Vec<_>>())
        .collect();
    let expand = |k: &crate::kerning::Kerning| {
        let groups = k.groups();
        let is_group = |n: &str| groups.contains_key(n);
        let members = |n: &str| groups.get(n).cloned().unwrap_or_else(|| vec![n.to_string()]);
        let (mut pairs, mut rest): (std::collections::BTreeMap<(String, String), f64>, Vec<((String, String), f64)>) = (Default::default(), Vec::new());
        k.pairs().iter().for_each(|((l, r), v)| {
            if (!is_group(l) && !is_group(r)) || (owned.contains(l) && owned.contains(r)) {
                pairs.insert((l.clone(), r.clone()), *v);
            } else {
                rest.push(((l.clone(), r.clone()), *v));
            }
        });
        // A glyph's own pair wins over its class's, as kerning lookups apply.
        rest.sort_by_key(|((l, r), _)| (is_group(l) as u8) * 2 + is_group(r) as u8);
        rest.iter().for_each(|((l, r), v)| members(l).iter().for_each(|a| members(r).iter().for_each(|b| {
            pairs.entry((a.clone(), b.clone())).or_insert(*v);
        })));
        crate::kerning::Kerning::new(pairs, groups.iter().filter(|(g, _)| owned.contains(*g)).map(|(g, m)| (g.clone(), m.clone())).collect())
    };
    // Kerning outside the lookups goes to lookups of its own.
    let mut lookups = font.lookups.clone();
    let (kerning, vkerning) = (expand(&font.kerning), expand(&font.vkerning));
    for vertical in [false, true] {
        let k = if vertical { &vkerning } else { &kerning };
        let covered = lookups.iter().any(|l| l.subtables.iter().any(|s| s.kerning && s.kern_class.is_none() && (s.vertical || l.features.iter().any(|(t, _)| t == "vkrn")) == vertical));
        if k.pairs().keys().any(|(l, _)| !l.starts_with("public.kern")) && !covered {
            let index = lookups.iter().filter(|l| l.is_gpos()).count();
            lookups.push(kerning_lookup(font, vertical, index));
        }
    }
    let mut lookups_font = Font::blank(font.path.clone());
    lookups_font.kerning = kerning;
    lookups_font.vkerning = vkerning;
    lookups_font.lookups = lookups.clone();

    let mut h = String::new();
    let (subs, poss): (Vec<&Lookup>, Vec<&Lookup>) = lookups.iter().partition(|l| !l.is_gpos());
    for lk in subs.iter().chain(&poss) {
        let mut flags = 0i64;
        lk.flags.iter().for_each(|f| match f.as_str() {
            "right_to_left" => flags |= 1,
            "ignore_bases" => flags |= 2,
            "ignore_ligatures" => flags |= 4,
            "ignore_marks" => flags |= 8,
            n => {
                if let Some(i) = marks.iter().position(|(m, _)| m == n) {
                    flags |= ((i as i64 + 1) & 0xff) << 8;
                } else if let Some(i) = sets.iter().position(|(m, _)| m == n) {
                    flags |= (i as i64) << 16 | 0x10;
                }
            }
        });
        h += &format!("Lookup: {} {flags} {} {} {{ ", type_of(&lk.kind), lk.store_in_afm as u8, q(&lk.name));
        lk.subtables.iter().for_each(|s| {
            // Name, space, the optional suffix, space (SFD_Dump).
            h += &q(&s.name);
            h += " ";
            if lk.kind == "gpos_pair" && s.vertical {
                h += "(1)";
            }
            h += " ";
        });
        h += "} [";
        lk.features.iter().for_each(|(t, scripts)| {
            if t.starts_with('<') {
                h += &format!("{t} (");
            } else {
                h += &format!("'{t:<4}' (");
            }
            scripts.iter().for_each(|(s, langs)| {
                h += &format!("'{s:<4}' <");
                langs.iter().for_each(|l| h += &format!("'{l:<4}' "));
                h += "> ";
            });
            h += ") ";
        });
        h += "]\n";
    }
    if !marks.is_empty() {
        h += &format!("MarkAttachClasses: {}\n", marks.len() + 1);
        marks.iter().for_each(|(n, g)| {
            let g = g.join(" ");
            h += &format!("{} {} {g}\n", q(n), g.len());
        });
    }
    if !sets.is_empty() {
        h += &format!("MarkAttachSets: {}\n", sets.len());
        sets.iter().for_each(|(n, g)| {
            let g = g.join(" ");
            h += &format!("{} {} {g}\n", q(n), g.len());
        });
    }
    h += "DEI: 91125\n";
    // Kerning classes, horizontal then vertical.
    for vertical in [false, true] {
        lookups.iter().enumerate().for_each(|(l, lk)| {
            lk.subtables.iter().enumerate().for_each(|(s, st)| {
                let Some(kc) = (if st.kerning { crate::lookups::kerning_class(&lookups_font, l, s) } else { st.kern_class.clone() }) else { return };
                let v = st.vertical || lk.features.iter().any(|(t, _)| t == "vkrn");
                if v != vertical {
                    return;
                }
                let class0 = kc.first.first().is_some_and(|c| !c.is_empty());
                h += &format!("{}: {}{} {} {}\n", if vertical { "VKernClass2" } else { "KernClass2" }, kc.first.len(), if class0 { "+" } else { "" }, kc.second.len(), q(&st.name));
                kc.first.iter().enumerate().filter(|(i, _)| *i > 0 || class0).for_each(|(_, c)| {
                    let c = c.join(" ");
                    h += &format!(" {} {c}\n", c.len());
                });
                kc.second.iter().skip(1).for_each(|c| {
                    let c = c.join(" ");
                    h += &format!(" {} {c}\n", c.len());
                });
                kc.offsets.iter().for_each(|o| h += &format!(" {o} {{}}"));
                h += "\n";
            })
        });
    }
    // Contextual subtables.
    for lk in &lookups {
        for st in &lk.subtables {
            let Some(c) = &st.context else { continue };
            let chain = !lk.kind.ends_with("_context");
            let format = match c.format.as_str() {
                "glyph" => Format::Glyph,
                "class" => Format::Class,
                "reversecoverage" => Format::Reverse,
                _ => Format::Coverage,
            };
            let keyword = match lk.kind.as_str() {
                "gpos_context" => "ContextPos2",
                "gsub_context" => "ContextSub2",
                "gpos_contextchain" => "ChainPos2",
                "gsub_contextchain" => "ChainSub2",
                _ => "ReverseChain2",
            };
            let fkey = ["glyph", "class", "coverage", "revcov"][format as usize];
            let rules: Vec<FRule> = c.rule.split(';').map(str::trim).filter(|r| !r.is_empty()).map(|r| parse_rule(r, chain)).collect();
            let classes = [&c.classes, &c.back, &c.ahead];
            let counts: Vec<usize> = classes.iter().map(|v| if format == Format::Class { v.len() } else { 0 }).collect();
            h += &format!("{keyword}: {fkey} {} {} {} {} {}\n", q(&st.name), counts[0], counts[1], counts[2], rules.len());
            if format == Format::Class {
                if let Some(c0) = c.classes.first().filter(|c| !c.is_empty()) {
                    let c0 = c0.join(" ");
                    h += &format!("  Class0: {} {c0}\n", c0.len());
                }
                for (key, list) in [("Class", &c.classes), ("BClass", &c.back), ("FClass", &c.ahead)] {
                    list.iter().skip(1).for_each(|g| {
                        let g = g.join(" ");
                        h += &format!("  {key}: {} {g}\n", g.len());
                    });
                }
            }
            for r in &rules {
                match format {
                    Format::Glyph => {
                        for (key, part) in [("String", &r.parts[0]), ("BString", &r.parts[1]), ("FString", &r.parts[2])] {
                            let t = part.join(" ");
                            h += &if t.is_empty() { format!(" {key}: 0\n") } else { format!(" {key}: {} {t}\n", t.len()) };
                        }
                    }
                    Format::Class => {
                        h += &format!(" {} {} {}\n", r.parts[0].len(), r.parts[1].len(), r.parts[2].len());
                        for (key, part) in [("ClsList", &r.parts[0]), ("BClsList", &r.parts[1]), ("FClsList", &r.parts[2])] {
                            h += &format!("  {key}:");
                            part.iter().for_each(|n| h += &format!(" {n}"));
                            h += "\n";
                        }
                    }
                    Format::Coverage | Format::Reverse => {
                        h += &format!(" {} {} {}\n", r.parts[0].len(), r.parts[1].len(), r.parts[2].len());
                        for (key, part) in [("Coverage", &r.parts[0]), ("BCoverage", &r.parts[1]), ("FCoverage", &r.parts[2])] {
                            part.iter().for_each(|t| h += &format!("  {key}: {} {t}\n", t.len()));
                        }
                    }
                }
                if format == Format::Reverse {
                    h += &format!("  Replace: {} {}\n", r.replacements.len(), r.replacements);
                } else {
                    h += &format!(" {}\n", r.calls.len());
                    r.calls.iter().for_each(|(seq, call)| {
                        if let Call::Name(n) = call {
                            h += &format!("  SeqLookup: {seq} {}\n", q(n));
                        }
                    });
                }
            }
            h += "EndFPST\n";
        }
    }
    // In the font's anchor class order when the file gave one.
    let order: Vec<String> = match font.extra.lib.get(&format!("{}anchorclassorder", crate::ufo::ATTR_PREFIX)) {
        Some(plist::Value::Array(a)) => a.iter().filter_map(|v| v.as_string().map(str::to_string)).collect(),
        _ => Vec::new(),
    };
    let mut anchors: Vec<(&String, &String)> = lookups.iter().flat_map(|l| l.subtables.iter().flat_map(|s| s.anchor_classes.iter().map(move |a| (a, &s.name)))).collect();
    anchors.sort_by_key(|(a, _)| order.iter().position(|o| o == *a).unwrap_or(usize::MAX));
    let anchors: Vec<String> = anchors.iter().map(|(a, s)| format!("{} {}", q(a), q(s))).collect();
    // SFD_Dump writes the anchor classes near the end of the header.
    let anchor_header = if anchors.is_empty() { String::new() } else { format!("AnchorClass2: {}\n", anchors.join(" ")) };

    // Per glyph: PSTs, then kerning pairs by glyph index.
    let newgids = crate::sfd::sfd_new_gids(font);
    let index: HashMap<&str, usize> = font.glyphs.iter().enumerate().filter_map(|(i, g)| newgids[i].map(|n| (g.name.as_str(), n))).collect();
    let mut glyph_lines: HashMap<String, String> = HashMap::new();
    let vr = |v: &[i32; 4]| format!("dx={} dy={} dh={} dv={}", v[0], v[1], v[2], v[3]);
    for (l, lk) in lookups.iter().enumerate() {
        for (s, st) in lk.subtables.iter().enumerate() {
            let vertical = st.vertical || lk.features.iter().any(|(t, _)| t == "vkrn");
            let rules = if st.kerning { crate::lookups::kerning_rules(&lookups_font, l, s) } else { st.rules.clone() };
            for r in &rules {
                let line = match r {
                    Rule::Pair { other, first, .. } if st.kerning => {
                        let Some(t) = index.get(other.as_str()) else { continue };
                        let v = if vertical { first[3] } else { first[2] };
                        format!("{}: {t} {v} {}\n", if vertical { "VKerns2" } else { "Kerns2" }, q(&st.name))
                    }
                    Rule::Single { by, .. } => format!("Substitution2: {} {by}\n", q(&st.name)),
                    Rule::Multiple { by, .. } => format!("MultipleSubs2: {} {}\n", q(&st.name), by.join(" ")),
                    Rule::Alternate { alternates, .. } => format!("AlternateSubs2: {} {}\n", q(&st.name), alternates.join(" ")),
                    Rule::Ligature { parts, .. } => format!("Ligature2: {} {}\n", q(&st.name), parts.join(" ")),
                    Rule::Position { value, .. } => format!("Position2: {} {}\n", q(&st.name), vr(value)),
                    Rule::Pair { other, first, second, .. } => format!("PairPos2: {} {other} {} {}\n", q(&st.name), vr(first), vr(second)),
                };
                glyph_lines.entry(r.glyph().to_string()).or_default().push_str(&line);
            }
        }
    }
    // Kerns2 entries of one glyph share a line in FontForge's files, and
    // SFDDumpChar writes the kerning lines before the PSTs.
    glyph_lines.values_mut().for_each(|text| {
        let mut psts = String::new();
        let mut kerns: [Vec<String>; 2] = Default::default();
        text.lines().for_each(|l| match l.split_once(": ") {
            Some(("Kerns2", rest)) => kerns[0].push(rest.to_string()),
            Some(("VKerns2", rest)) => kerns[1].push(rest.to_string()),
            _ => psts += &format!("{l}\n"),
        });
        let mut out = String::new();
        ["Kerns2", "VKerns2"].iter().zip(&kerns).filter(|(_, k)| !k.is_empty()).for_each(|(key, k)| out += &format!("{key}: {}\n", k.join(" ")));
        out.push_str(&psts);
        *text = out;
    });
    Written { header: h, anchor_header, glyph_lines }
}
