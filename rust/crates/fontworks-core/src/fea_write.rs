//! FontForge's feature file writer (the dump half of featurefile.c:
//! `FeatDumpFontLookups` and `FeatDumpOneLookup`), written from the
//! lookup model so the output matches FontForge's byte for byte: the
//! languagesystem header, the `# GSUB` and `# GPOS` sections with each
//! lookup and feature block, the GDEF table with its glyph classes and
//! ligature carets, and the BASE table.
//!
//! The model is FontForge's in another shape: per-glyph rules sit in
//! their subtables instead of on glyphs (they are dumped glyph by glyph,
//! in glyph order), kerning-backed subtables read their pairs and classes
//! from the font's kerning, and anchors are UFO anchors (`_name` a mark,
//! `name` a base, `caret_N` a ligature caret).

use std::collections::{HashMap, HashSet};

use crate::font::Font;
use crate::lookups::{self, KernClass, Rule};

#[derive(Clone, Copy, PartialEq)]
enum ApType {
    Mark,
    BaseChar,
    BaseLig,
    BaseMark,
    Entry,
    Exit,
}

/// An anchor point as FontForge holds it: its class, the class's
/// subtable, its type and, on ligatures, its component.
struct Ap {
    class: String,
    sub: Option<(usize, usize)>,
    ty: ApType,
    x: f64,
    y: f64,
    lig: usize,
}

/// A contextual rule (FontForge's `fpst_rule`) read from the text form:
/// backtrack, match and lookahead items in reading order (glyph names,
/// coverage tables as space-separated names, or class numbers), the
/// lookups called at each match position, and a reverse rule's
/// replacements.
#[derive(Clone)]
struct FRule {
    back: Vec<String>,
    names: Vec<String>,
    ahead: Vec<String>,
    lookups: Vec<(usize, usize)>,
    repl: String,
}

struct Fpst {
    format: String,
    rules: Vec<FRule>,
    nclass: Vec<Vec<String>>,
    bclass: Vec<Vec<String>>,
    fclass: Vec<Vec<String>>,
    /// Coverage rules whose first match table holds one glyph.
    by_glyphs: bool,
}

struct Sub {
    rules: Vec<Rule>,
    kc: Option<KernClass>,
    fpst: Option<Fpst>,
    anchors: bool,
    vertical: bool,
    /// Glyph name to the indices of its rules.
    by_glyph: HashMap<String, Vec<usize>>,
}

struct W<'a> {
    font: &'a Font,
    /// GSUB lookups, then GPOS lookups (FontForge's two lists).
    order: Vec<usize>,
    subs: Vec<Vec<Sub>>,
    offsets: Vec<Vec<usize>>,
    ticked: Vec<bool>,
    /// How often contextual lookups call each lookup (`lookup_length`).
    uses: Vec<usize>,
    unused: Vec<bool>,
    /// Unique lookup names (`tempname`), when `preparenames` ran.
    names: Vec<Option<String>>,
    aps: Vec<Vec<Ap>>,
    carets: Vec<Vec<i32>>,
    worth: Vec<bool>,
    ligatures: HashSet<String>,
    marks: Vec<(String, Vec<String>)>,
    sets: Vec<(String, Vec<String>)>,
    cid: bool,
    /// A binary font's glyph classes by glyph index, FontForge's
    /// `glyph_class` (0 for automatic, 1 for none, then GDEF's plus one).
    binary_classes: Option<Vec<u16>>,
}

const RIGHT_TO_LEFT: u32 = 1;
const USE_MARK_FILTERING_SET: u32 = 0x10;

fn tag4(t: &str) -> String {
    format!("{t:<4}").chars().take(4).collect()
}

fn tag_u32(t: &str) -> u32 {
    tag4(t).bytes().fold(0u32, |a, b| (a << 8) | b as u32)
}

/// `dump_ascii`: a name as a feature file token.
fn ascii(name: &str) -> String {
    name.bytes().filter_map(|b| if b == b' ' { Some('_') } else if b & 0x80 != 0 { None } else if b.is_ascii_alphanumeric() || b == b'.' || b == b'_' { Some(b as char) } else { None }).collect()
}

/// `lookupname`: letters, `_`, `.` and digits after the first byte, at
/// most 63 of them.
fn lookup_label(name: &str) -> String {
    name.bytes().enumerate().filter(|(i, b)| b & 0x80 == 0 && (b.is_ascii_alphabetic() || *b == b'_' || *b == b'.' || (*i > 0 && b.is_ascii_digit()))).map(|(_, b)| b as char).take(63).collect()
}

/// C's `%g` for a whole number.
fn fmt_g(v: f64) -> String {
    if v == 0.0 {
        return if v.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    if v.abs() < 1e6 {
        return format!("{}", v as i64);
    }
    let s = format!("{v:.5e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
    let e: i32 = e.parse().unwrap_or(0);
    format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
}

fn vr(v: &[i32; 4]) -> String {
    format!("<{} {} {} {}>", v[0], v[1], v[2], v[3])
}

fn is_contextual(kind: &str) -> bool {
    matches!(kind, "gsub_context" | "gsub_contextchain" | "gpos_context" | "gpos_contextchain")
}

/// The variant of a substitution (`pst->u.subs.variant`).
fn variant(r: &Rule) -> Option<String> {
    match r {
        Rule::Single { by, .. } => Some(by.clone()),
        Rule::Multiple { by, .. } => Some(by.join(" ")),
        Rule::Alternate { alternates, .. } => Some(alternates.join(" ")),
        Rule::Ligature { parts, .. } => Some(parts.join(" ")),
        _ => None,
    }
}

/// Splits a contextual rule's text form into its parts.
fn parse_rule(text: &str, format: &str, lookup_index: &dyn Fn(&str) -> Option<usize>) -> FRule {
    let toks = lookups::rule_tokens(text);
    let bars: Vec<usize> = toks.iter().enumerate().filter(|(_, t)| *t == "|").map(|(i, _)| i).collect();
    let (back, mid, ahead) = match bars.as_slice() {
        [] => (&toks[..0], &toks[..], &toks[..0]),
        [a] => (&toks[..*a], &toks[a + 1..], &toks[..0]),
        [a, b, ..] => (&toks[..*a], &toks[a + 1..*b], &toks[b + 1..]),
    };
    let item = |t: &str| -> String {
        if matches!(format, "coverage" | "reversecoverage") {
            t.trim_start_matches('[').trim_end_matches(']').split_whitespace().collect::<Vec<_>>().join(" ")
        } else {
            t.to_string()
        }
    };
    let mut r = FRule { back: back.iter().map(|t| item(t)).collect(), names: Vec::new(), ahead: ahead.iter().map(|t| item(t)).collect(), lookups: Vec::new(), repl: String::new() };
    let mut k = 0;
    while k < mid.len() {
        let t = &mid[k];
        if let Some(n) = t.strip_prefix("@<").and_then(|t| t.strip_suffix('>')) {
            if let (Some(l), Some(seq)) = (lookup_index(n), r.names.len().checked_sub(1)) {
                r.lookups.push((seq, l));
            }
        } else if t == "=>" {
            if let Some(rep) = mid.get(k + 1) {
                r.repl = item(rep);
                k += 1;
            }
        } else {
            r.names.push(item(t));
        }
        k += 1;
    }
    r
}

impl<'a> W<'a> {
    fn new(font: &'a Font) -> Self {
        let lks = &font.lookups;
        let order: Vec<usize> = (0..lks.len()).filter(|&i| !lks[i].is_gpos()).chain((0..lks.len()).filter(|&i| lks[i].is_gpos())).collect();
        let lookup_index = |n: &str| lks.iter().position(|l| l.name == n);
        let binary = matches!(font.source, crate::font::Source::Binary { .. });
        let subs: Vec<Vec<Sub>> = lks
            .iter()
            .enumerate()
            .map(|(l, lk)| {
                lk.subtables
                    .iter()
                    .enumerate()
                    .map(|(s, st)| {
                        let rules = if st.kerning && st.kern_class.is_none() { lookups::kerning_rules(font, l, s) } else { st.rules.clone() };
                        let kc = if st.kerning && st.kern_class.is_some() { lookups::kerning_class(font, l, s) } else { st.kern_class.clone() };
                        let fpst = st.context.as_ref().map(|c| {
                            let rules: Vec<FRule> = c.rule.split(';').map(str::trim).filter(|r| !r.is_empty()).map(|r| parse_rule(r, &c.format, &lookup_index)).collect();
                            let by_glyphs = c.format == "coverage" && rules.iter().all(|r| r.names.first().is_none_or(|n| !n.contains(' ')));
                            Fpst { format: c.format.clone(), rules, nclass: c.classes.clone(), bclass: c.back.clone(), fclass: c.ahead.clone(), by_glyphs }
                        });
                        let mut by_glyph: HashMap<String, Vec<usize>> = HashMap::new();
                        rules.iter().enumerate().for_each(|(i, r)| by_glyph.entry(r.glyph().to_string()).or_default().push(i));
                        // FontForge reading a binary font puts each entry
                        // first in its glyph's list (parsettfatt.c).
                        if binary {
                            by_glyph.values_mut().for_each(|v| v.reverse());
                        }
                        Sub { rules, kc, fpst, anchors: !st.anchor_classes.is_empty(), vertical: st.vertical || lk.features.iter().any(|(t, _)| t == "vkrn"), by_glyph }
                    })
                    .collect()
            })
            .collect();
        let mut offsets: Vec<Vec<usize>> = lks.iter().map(|l| vec![0; l.subtables.len()]).collect();
        let mut cnt = 0;
        order.iter().for_each(|&l| {
            offsets[l].iter_mut().for_each(|o| {
                *o = cnt;
                cnt += 1;
            })
        });
        let dependents: HashSet<&str> = font.glyphs.iter().flat_map(|g| g.components.iter().map(|c| c.base.as_str())).collect();
        let mut carets: Vec<Vec<i32>> = Vec::new();
        let aps: Vec<Vec<Ap>> = font
            .glyphs
            .iter()
            .map(|g| {
                let mut c: Vec<(usize, i32)> = Vec::new();
                let mut plain: HashMap<String, usize> = HashMap::new();
                let kinds = crate::font::anchor_kinds(g);
                let list = g
                    .anchors
                    .iter()
                    .zip(kinds)
                    .filter_map(|(a, (stored, lig_index))| {
                        let (class, mark) = match a.name.strip_prefix('_') {
                            Some(n) => (n, true),
                            None => (a.name.as_str(), false),
                        };
                        let sub = lookups::anchor_subtable(lks, class);
                        if sub.is_none() && !mark {
                            if let Some(n) = class.strip_prefix("caret_").and_then(|n| n.parse::<usize>().ok()) {
                                c.push((n, a.x.round() as i32));
                                return None;
                            }
                        }
                        let kind = sub.map_or("", |(l, _)| lks[l].kind.as_str());
                        let seen = if mark { 0 } else { *plain.entry(class.to_string()).and_modify(|n| *n += 1).or_insert(0) };
                        let count = g.anchors.iter().filter(|b| b.name == class).count();
                        // The FontForge type kept with the anchor, else one
                        // read from its name and its class's lookup.
                        let ty = match (stored.as_str(), kind, mark) {
                            ("entry", ..) => ApType::Entry,
                            ("exit", ..) => ApType::Exit,
                            ("ligature", ..) => ApType::BaseLig,
                            ("basemark", ..) => ApType::BaseMark,
                            ("mark", _, false) => ApType::Mark,
                            (_, kind, mark) => match (kind, mark) {
                            ("gpos_cursive", true) => ApType::Entry,
                            ("gpos_cursive", false) if count > 1 && seen == 0 => ApType::Entry,
                            ("gpos_cursive", false) => ApType::Exit,
                            (_, true) => ApType::Mark,
                            ("gpos_mark2ligature", false) => ApType::BaseLig,
                            ("gpos_mark2mark", false) => ApType::BaseMark,
                            _ => ApType::BaseChar,
                            },
                        };
                        let lig = if lig_index >= 0 { lig_index as usize } else if ty == ApType::BaseLig { seen } else { 0 };
                        Some(Ap { class: class.to_string(), sub, ty, x: a.x, y: a.y, lig })
                    })
                    .collect::<Vec<_>>();
                c.sort();
                carets.push(c.into_iter().map(|(_, x)| x).collect());
                list
            })
            .collect();
        // SCWorthOutputting: it draws, its width was set, it has anchors,
        // or other glyphs use it.
        let width_set = |g: &crate::font::Glyph| g.lib.get(&format!("{}widthset", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_boolean) != Some(false);
        let worth: Vec<bool> = font.glyphs.iter().zip(&aps).map(|(g, a)| !g.contours.is_empty() || !g.components.is_empty() || g.image.is_some() || width_set(g) || !a.is_empty() || dependents.contains(g.name.as_str())).collect();
        let ligatures: HashSet<String> = subs.iter().flatten().flat_map(|s| s.rules.iter()).filter_map(|r| matches!(r, Rule::Ligature { .. }).then(|| r.glyph().to_string())).collect();
        let n = lks.len();
        W {
            font,
            order,
            subs,
            offsets,
            ticked: vec![false; n],
            uses: vec![0; n],
            unused: vec![false; n],
            names: vec![None; n],
            aps,
            carets,
            worth,
            ligatures,
            marks: lookups::mark_classes(font),
            sets: lookups::mark_sets(font),
            cid: font.cid.is_some(),
            binary_classes: match &font.source {
                crate::font::Source::Binary { data } => Some(binary_classes(data, font)),
                _ => None,
            },
        }
    }

    fn kind(&self, l: usize) -> &str {
        &self.font.lookups[l].kind
    }

    fn gpos(&self, l: usize) -> bool {
        self.font.lookups[l].is_gpos()
    }

    fn table(&self, gpos: bool) -> Vec<usize> {
        self.order.iter().copied().filter(|&l| self.gpos(l) == gpos).collect()
    }

    fn name(&self, l: usize) -> String {
        self.names[l].clone().unwrap_or_else(|| lookup_label(&self.font.lookups[l].name))
    }

    fn glyph_worth(&self, name: &str) -> bool {
        self.font.index_of(name).is_some_and(|i| self.worth[i])
    }

    /// `dump_glyphname`.
    fn gname(&self, gi: usize) -> String {
        if self.cid { format!("\\{gi}") } else { format!("\\{}", self.font.glyphs[gi].name) }
    }

    fn gname_of(&self, name: &str) -> String {
        match self.font.index_of(name) {
            Some(i) => self.gname(i),
            None => format!("\\{name}"),
        }
    }

    /// `dump_glyphnamelist`: names wrapped before column 72.
    fn list(&self, names: &str) -> String {
        let mut out = String::new();
        let mut len = 0;
        for n in names.split(' ').filter(|n| !n.is_empty()) {
            let nm = if self.cid { self.font.index_of(n).map_or_else(|| n.to_string(), |i| format!("\\{i}")) } else { format!("\\{n}") };
            let w = if self.cid { nm.len() } else { n.len() };
            if w + len + 1 > 72 {
                out += "\n\t";
                len = 8;
            }
            out += &nm;
            out.push(' ');
            len += w + 1;
        }
        out
    }

    /// A pair rule kept as a FontForge kerning pair (`KernPair`): its
    /// offset and whether it is vertical.
    fn kern_pair(&self, r: &Rule, vertical: bool) -> Option<(i32, bool)> {
        let Rule::Pair { other, first, second, .. } = r else { return None };
        if first[0] != 0 || first[1] != 0 || second[0] != 0 || second[1] != 0 || second[3] != 0 || self.font.index_of(other).is_none() {
            return None;
        }
        if second[2] == 0 && first[3] == 0 {
            Some((first[2], vertical))
        } else if first[2] == 0 && second[2] == 0 {
            Some((first[3], true))
        } else {
            None
        }
    }

    /// The rules of a glyph in lookup `l` that FontForge keeps as PSTs.
    fn psts(&self, l: usize, glyph: &str) -> Vec<&Rule> {
        self.subs[l].iter().flat_map(|s| s.by_glyph.get(glyph).into_iter().flatten().map(move |&i| (s, &s.rules[i]))).filter(|(s, r)| self.kern_pair(r, s.vertical).is_none()).map(|(_, r)| r).collect()
    }

    /// `pst_from_single_lookup`.
    fn pst_single(&self, l: usize, glyph: &str) -> Option<&Rule> {
        self.font.index_of(glyph)?;
        self.psts(l, glyph).into_iter().next()
    }

    /// `pst_from_pos_pair_lookup`: the pair's two value records.
    fn pst_pair(&self, l: usize, a: &str, b: &str) -> Option<[[i32; 4]; 2]> {
        self.font.index_of(a)?;
        let find = |kp: bool| {
            self.subs[l].iter().flat_map(|s| s.by_glyph.get(a).into_iter().flatten().map(move |&i| (s, &s.rules[i]))).find_map(|(s, r)| match r {
                Rule::Pair { other, first, second, .. } if other == b && self.kern_pair(r, s.vertical).is_some() == kp => Some([*first, *second]),
                _ => None,
            })
        };
        find(false).or_else(|| self.font.index_of(b).and_then(|_| find(true)))
    }

    /// `pst_from_ligature`: the ligature glyph of the components.
    fn pst_ligature(&self, l: usize, components: &str) -> Option<usize> {
        (0..self.font.glyphs.len()).find(|&gi| self.psts(l, &self.font.glyphs[gi].name).iter().any(|r| matches!(r, Rule::Ligature { parts, .. } if parts.join(" ") == components)))
    }

    /// `pst_any_from_otl`: the first glyph with a PST in the lookup.
    fn pst_any(&self, l: usize) -> Option<(usize, &Rule)> {
        (0..self.font.glyphs.len()).find_map(|gi| self.psts(l, &self.font.glyphs[gi].name).into_iter().next().map(|r| (gi, r)))
    }

    fn rule_valid(&self, r: &Rule) -> bool {
        match r {
            Rule::Position { .. } => true,
            Rule::Pair { other, .. } => self.glyph_worth(other),
            _ => variant(r).unwrap_or_default().split(' ').filter(|n| !n.is_empty()).all(|n| self.glyph_worth(n)),
        }
    }

    /// `SFFindUnusedLookups`.
    fn find_unused(&mut self) {
        let mut has: HashMap<&str, (bool, bool)> = HashMap::new();
        self.aps.iter().zip(&self.worth).filter(|(_, w)| **w).flat_map(|(a, _)| a.iter()).for_each(|ap| {
            let e = has.entry(ap.class.as_str()).or_default();
            match ap.ty {
                ApType::Mark | ApType::Entry => e.0 = true,
                _ => e.1 = true,
            }
        });
        let unused: Vec<bool> = (0..self.font.lookups.len())
            .map(|l| {
                self.subs[l].iter().enumerate().all(|(s, sub)| {
                    if sub.kc.is_some() || sub.fpst.is_some() || self.font.lookups[l].subtables[s].state_machine.is_some() {
                        return false;
                    }
                    let used = sub.rules.iter().any(|r| self.glyph_worth(r.glyph()) && self.rule_valid(r));
                    let anchored = self.font.lookups[l].subtables[s].anchor_classes.iter().any(|c| has.get(c.as_str()).is_some_and(|(m, b)| *m && *b));
                    !used && !anchored
                })
            })
            .collect();
        self.unused = unused;
    }

    /// `note_nested_lookups_used_twice`.
    fn count_uses(&mut self, gpos: bool) {
        let table = self.table(gpos);
        table.iter().for_each(|&l| self.uses[l] = 0);
        for &l in &table {
            if !is_contextual(self.kind(l)) {
                continue;
            }
            let calls: Vec<usize> = self.subs[l].iter().filter_map(|s| s.fpst.as_ref()).flat_map(|f| f.rules.iter().flat_map(|r| r.lookups.iter().map(|(_, n)| *n))).collect();
            calls.into_iter().for_each(|n| self.uses[n] += 1);
        }
    }

    /// `preparenames`: lookup names made unique.
    fn prepare_names(&mut self) {
        let mut taken: Vec<String> = Vec::new();
        for l in self.order.clone() {
            let lk = &self.font.lookups[l];
            let mut name = lookup_label(&lk.name);
            let mut attempt = 0;
            loop {
                if !taken.contains(&name) {
                    taken.push(name.clone());
                    self.names[l] = Some(name);
                    break;
                }
                let (feat, script) = lk.features.first().map_or((String::new(), String::new()), |(t, scripts)| (tag4(t), scripts.iter().find(|(s, _)| tag4(s) != "DFLT").map_or(String::new(), |(s, _)| tag4(s))));
                let kind = match lk.kind.as_str() {
                    "gsub_single" | "gpos_single" => "single",
                    "gsub_multiple" => "mult",
                    "gsub_alternate" => "alt",
                    "gsub_ligature" => "ligature",
                    "gsub_context" | "gpos_context" => "context",
                    "gsub_contextchain" | "gpos_contextchain" => "chain",
                    "gsub_reversecchain" => "reversecc",
                    "gpos_pair" => "pair",
                    "gpos_cursive" => "cursive",
                    "gpos_mark2base" => "mark2base",
                    "gpos_mark2ligature" => "mark2liga",
                    "gpos_mark2mark" => "mark2mark",
                    _ => "unknown",
                };
                name = format!("{}_{kind}_{feat}{script}_{attempt}", if lk.is_gpos() { "pos" } else { "sub" });
                // FontForge bumps the counter twice a round.
                attempt += 2;
            }
        }
    }

    fn flag_bits(&self, l: usize) -> u32 {
        self.font.lookups[l].flags.iter().fold(0, |bits, f| {
            bits | match f.as_str() {
                "right_to_left" => RIGHT_TO_LEFT,
                "ignore_bases" => 2,
                "ignore_ligatures" => 4,
                "ignore_marks" => 8,
                n => {
                    if let Some(i) = self.sets.iter().position(|(m, _)| m == n) {
                        USE_MARK_FILTERING_SET | ((i as u32) << 16)
                    } else if let Some(i) = self.marks.iter().position(|(m, _)| m == n) {
                        ((i as u32 + 1) & 0xff) << 8
                    } else {
                        0
                    }
                }
            }
        })
    }

    /// `MarkNeeded`.
    fn mark_needed(&self, l: usize, needed: &mut [bool], sets: &mut [bool], depth: usize) -> u8 {
        let bits = self.flag_bits(l);
        let mut any = 0;
        let index = ((bits >> 8) & 0xff) as usize;
        if index != 0 {
            any |= 1;
            if let Some(n) = needed.get_mut(index) {
                *n = true;
            }
        }
        if bits & USE_MARK_FILTERING_SET != 0 {
            any |= 2;
            if let Some(n) = sets.get_mut((bits >> 16) as usize) {
                *n = true;
            }
        }
        if depth < 64 {
            let calls: Vec<usize> = self.subs[l].iter().filter_map(|s| s.fpst.as_ref()).flat_map(|f| f.rules.iter().rev().flat_map(|r| r.lookups.iter().map(|(_, n)| *n))).collect();
            calls.into_iter().for_each(|n| any |= self.mark_needed(n, needed, sets, depth + 1));
        }
        any
    }

    /// `gdef_markclasscheck`.
    fn mark_class_check(&self, one: Option<usize>) -> String {
        if self.marks.is_empty() && self.sets.is_empty() {
            return String::new();
        }
        let mut needed = vec![false; self.marks.len() + 1];
        let mut sets = vec![false; self.sets.len()];
        let mut any = 0;
        match one {
            Some(l) => any = self.mark_needed(l, &mut needed, &mut sets, 0),
            None => self.order.iter().for_each(|&l| {
                let bits = self.flag_bits(l);
                let index = ((bits >> 8) & 0xff) as usize;
                if index != 0 {
                    any |= 1;
                    if let Some(n) = needed.get_mut(index) {
                        *n = true;
                    }
                }
                if bits & USE_MARK_FILTERING_SET != 0 {
                    any |= 2;
                    if let Some(n) = sets.get_mut((bits >> 16) as usize) {
                        *n = true;
                    }
                }
            }),
        }
        let mut out = String::new();
        if any & 1 != 0 {
            out += "# GDEF Mark Attachment Classes\n";
            self.marks.iter().enumerate().filter(|(i, _)| needed[i + 1]).for_each(|(_, (n, g))| out += &format!("@{}=[{}];\n", ascii(n), self.list(&g.join(" "))));
            out += "\n";
        }
        if any & 2 != 0 {
            out += "# GDEF Mark Attachment Sets\n";
            self.sets.iter().enumerate().filter(|(i, _)| sets[*i]).for_each(|(_, (n, g))| out += &format!("@{}=[{}];\n", ascii(n), self.list(&g.join(" "))));
            out += "\n";
        }
        out
    }

    /// `fea_bad_contextual_nestedlookup`.
    fn bad_nested(&self, fpst: &Fpst, nested: usize) -> bool {
        match self.kind(nested) {
            "gsub_single" => false,
            "gpos_cursive" | "gpos_pair" => fpst.format != "glyph",
            k @ ("gsub_ligature" | "gpos_single") => {
                if fpst.format == "glyph" || fpst.by_glyphs {
                    return false;
                }
                let found: Vec<&Rule> = self.font.glyphs.iter().filter_map(|g| self.psts(nested, &g.name).into_iter().next()).collect();
                let Some(first) = found.first() else { return true };
                if k == "gsub_ligature" {
                    return found.len() > 1;
                }
                let val = |r: &Rule| if let Rule::Position { value, .. } = r { *value } else { [0; 4] };
                found.iter().any(|r| val(r) != val(first))
            }
            _ => true,
        }
    }

    /// `dump_needednestedlookups`.
    fn dump_nested(&mut self, out: &mut String, l: usize) {
        for s in 0..self.subs[l].len() {
            let Some(fpst) = self.subs[l][s].fpst.as_ref() else { continue };
            let calls: Vec<(Vec<usize>, Vec<bool>)> = fpst.rules.iter().map(|r| (r.lookups.iter().map(|(_, n)| *n).collect(), r.lookups.iter().map(|(_, n)| self.bad_nested(fpst, *n)).collect())).collect();
            for (lks, bad) in calls {
                if lks.len() > 1 {
                    for n in lks {
                        if self.font.lookups[n].features.is_empty() && !self.ticked[n] {
                            self.dump_lookup(out, n);
                        }
                    }
                } else if let Some(&n) = lks.first() {
                    if self.font.lookups[n].features.is_empty() && !self.ticked[n] && (self.uses[n] > 1 || bad[0]) {
                        self.dump_lookup(out, n);
                    }
                }
            }
        }
    }

    /// `dump_lookup`.
    fn dump_lookup(&mut self, out: &mut String, l: usize) {
        let kind = self.kind(l).to_string();
        if kind.starts_with("morx") || kind == "kern_statemachine" {
            return;
        }
        self.ticked[l] = true;
        if is_contextual(&kind) {
            self.dump_nested(out, l);
        }
        let name = self.name(l);
        *out += &format!("\nlookup {name} {{\n");
        let bits = self.flag_bits(l);
        if bits == 0 || bits & 0xe0 != 0 {
            *out += &format!("  lookupflag {bits};\n");
        } else {
            *out += "  lookupflag";
            ["RightToLeft", "IgnoreBaseGlyphs", "IgnoreLigatures", "IgnoreMarks"].iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).for_each(|(_, f)| *out += &format!(" {f}"));
            if bits & 0xff00 != 0 {
                let index = ((bits >> 8) & 0xff) as usize;
                if let Some((n, _)) = index.checked_sub(1).and_then(|i| self.marks.get(i)) {
                    *out += &format!(" MarkAttachmentType @{}", ascii(n));
                }
            }
            if bits & USE_MARK_FILTERING_SET != 0 {
                if let Some((n, _)) = self.sets.get((bits >> 16) as usize) {
                    *out += &format!(" UseMarkFilteringSet @{}", ascii(n));
                }
            }
            *out += ";\n";
        }
        for s in 0..self.subs[l].len() {
            let sub = &self.subs[l][s];
            if s > 0 && sub.kc.is_some() {
                *out += "  subtable;\n";
            }
            if let Some(kc) = &sub.kc {
                *out += &self.kern_class(self.offsets[l][s], kc);
            } else if sub.fpst.is_some() {
                *out += &self.contextual(l, s);
            } else if sub.anchors {
                *out += &self.anchors(l, s);
            } else {
                *out += &self.per_glyph(l, s);
            }
        }
        *out += &format!("}} {name};\n");
    }

    fn per_glyph(&self, l: usize, s: usize) -> String {
        let sub = &self.subs[l][s];
        let kind = self.kind(l);
        let mut out = String::new();
        for gi in 0..self.font.glyphs.len() {
            let Some(idx) = sub.by_glyph.get(&self.font.glyphs[gi].name) else { continue };
            let g = self.gname(gi);
            let rules: Vec<&Rule> = idx.iter().map(|&i| &sub.rules[i]).collect();
            rules.iter().filter(|r| self.kern_pair(r, sub.vertical).is_none()).for_each(|r| match (kind, r) {
                ("gsub_single" | "gsub_multiple", _) => {
                    let v = variant(r).unwrap_or_default();
                    out += &format!("    sub {g} by {};\n", if v.is_empty() { "NULL".to_string() } else { self.list(&v) });
                }
                ("gsub_alternate", _) => out += &format!("    sub {g} from [{}];\n", self.list(&variant(r).unwrap_or_default())),
                ("gsub_ligature", _) => out += &format!("    sub {} by {g};\n", self.list(&variant(r).unwrap_or_default())),
                ("gpos_single", Rule::Position { value, .. }) => out += &format!("    pos {g} {};\n", vr(value)),
                ("gpos_pair", Rule::Pair { other, first, .. }) => out += &format!("    pos {g} {} {};\n", self.list(other), vr(first)),
                _ => {}
            });
            for v in [false, true] {
                rules.iter().filter_map(|r| self.kern_pair(r, sub.vertical).filter(|k| k.1 == v).map(|k| (r, k.0))).for_each(|(r, off)| {
                    let Rule::Pair { other, .. } = r else { return };
                    out += &format!("    pos {g} {} {off};\n", self.gname_of(other));
                });
            }
        }
        out
    }

    fn kern_class(&self, o: usize, kc: &KernClass) -> String {
        let mut out = String::new();
        // Only class 0, "everything else", may be missing.
        let exists = |(i, c): &(usize, &Vec<String>)| *i > 0 || !c.is_empty();
        kc.first.iter().enumerate().filter(exists).for_each(|(i, c)| out += &format!("    @kc{o}_first_{i} = [{}];\n", self.list(&c.join(" "))));
        kc.second.iter().enumerate().filter(exists).for_each(|(i, c)| out += &format!("    @kc{o}_second_{i} = [{}];\n", self.list(&c.join(" "))));
        let cols = kc.second.len();
        for (i, _) in kc.first.iter().enumerate().filter(exists) {
            for (j, _) in kc.second.iter().enumerate().filter(exists) {
                let v = kc.offsets.get(i * cols + j).copied().unwrap_or(0);
                if v != 0 {
                    out += &format!("    pos @kc{o}_first_{i} @kc{o}_second_{j} {v};\n");
                }
            }
        }
        out
    }

    /// `lookup_in_rule`: the lookup acting at a match position, and the
    /// position's offset from the lookup's.
    fn lookup_in_rule(&self, r: &FRule, seq: usize) -> (Option<usize>, usize) {
        if r.lookups.is_empty() {
            return (None, 0);
        }
        let mut i = 0;
        while i < r.lookups.len() && seq > r.lookups[i].0 {
            i += 1;
        }
        if i == r.lookups.len() || (i > 0 && seq < r.lookups[i].0) {
            i -= 1;
        }
        let (at, l) = r.lookups[i];
        let pos = seq as i64 - at as i64;
        if pos == 0 || (self.kind(l) == "gpos_pair" && pos == 1) { (Some(l), pos as usize) } else { (None, 0) }
    }

    /// `dump_fpst_everythingelse`: the glyphs in none of the classes, or
    /// what lookup `otl` substitutes them with.
    fn everything_else(&self, classes: &[Vec<String>], otl: Option<usize>) -> String {
        let listed: HashSet<&str> = classes.iter().skip(1).flatten().map(String::as_str).collect();
        let mut out = String::new();
        let mut len = 8;
        for (gi, g) in self.font.glyphs.iter().enumerate().filter(|(_, g)| !listed.contains(g.name.as_str())) {
            let text = match otl {
                Some(l) => self.psts(l, &g.name).first().and_then(|r| variant(r)),
                None => Some(g.name.clone()),
            };
            if self.cid {
                if len + 8 > 76 {
                    out += "\n\t";
                    len = 8;
                }
                match text.as_deref().and_then(|t| if otl.is_some() { self.font.index_of(t) } else { Some(gi) }) {
                    Some(i) => {
                        out += &format!("\\{i} ");
                        len += 8;
                    }
                    None => {
                        out += "NULL ";
                        len += 5;
                    }
                }
                continue;
            }
            if (text.is_none() && len + 6 > 72) || text.as_ref().is_some_and(|t| t.len() + len + 2 > 72) {
                out += "\n\t";
                len = 8;
            }
            match text {
                Some(t) => {
                    out += &format!("\\{t} ");
                    len += t.len() + 2;
                }
                None => {
                    out += "NULL ";
                    len += 5;
                }
            }
        }
        out
    }

    fn anchor(&self, ap: Option<&Ap>) -> String {
        match ap {
            None => "<anchor NULL>".into(),
            Some(a) => format!("<anchor {} {}>", fmt_g((a.x as f64).round_ties_even()), fmt_g((a.y as f64).round_ties_even())),
        }
    }

    /// `apfind_entry_exit`.
    fn entry_exit(&self, l: usize, name: &str) -> (Option<&Ap>, Option<&Ap>) {
        let Some(gi) = self.font.index_of(name) else { return (None, None) };
        let mine = |a: &&Ap| a.sub.is_some_and(|(al, _)| al == l);
        (self.aps[gi].iter().filter(mine).filter(|a| a.ty == ApType::Entry).last(), self.aps[gi].iter().filter(mine).filter(|a| a.ty == ApType::Exit).last())
    }

    /// The value written for a positioning lookup at a match position.
    fn inline_value(&self, otl: usize, pos: usize, here: &str, prev: Option<&str>, next: Option<&str>) -> String {
        match self.kind(otl) {
            "gpos_single" => match self.pst_single(otl, here) {
                Some(Rule::Position { value, .. }) => vr(value),
                _ => String::new(),
            },
            "gpos_pair" => {
                let p = if pos == 1 { prev.and_then(|p| self.pst_pair(otl, p, here)) } else { next.and_then(|n| self.pst_pair(otl, here, n)) };
                p.map_or_else(String::new, |v| vr(&v[pos.min(1)]))
            }
            _ => String::new(),
        }
    }

    fn contextual(&self, l: usize, s: usize) -> String {
        let fpst = self.subs[l][s].fpst.as_ref().unwrap();
        let o = self.offsets[l][s];
        let mut out = String::new();
        if fpst.format == "class" {
            let class_used = |which: usize, num: usize| {
                fpst.rules.iter().any(|r| {
                    let items = match which {
                        0 => &r.names,
                        1 => &r.back,
                        _ => &r.ahead,
                    };
                    items.iter().any(|c| c.parse::<usize>().ok() == Some(num))
                })
            };
            for (which, side, classes) in [(0, "match", &fpst.nclass), (1, "back", &fpst.bclass), (2, "ahead", &fpst.fclass)] {
                for (i, c) in classes.iter().enumerate() {
                    if !c.is_empty() || (i == 0 && class_used(which, 0)) {
                        let body = if c.is_empty() { self.everything_else(classes, None) } else { self.list(&c.join(" ")) };
                        out += &format!("    @cc{o}_{side}_{i} = [{body}];\n");
                    }
                }
            }
        }
        let gpos = self.gpos(l);
        let reverse = self.kind(l) == "gsub_reversecchain";
        for r in &fpst.rules {
            // FontForge orders the rule's lookups by position this way.
            let mut r = r.clone();
            for i in 0..r.lookups.len() {
                for k in i + 1..r.lookups.len() {
                    if r.lookups[i].0 > r.lookups[k].0 {
                        r.lookups.swap(i, k);
                    }
                }
            }
            let ignore = r.lookups.is_empty();
            out += if gpos {
                if ignore { "    ignore pos " } else { "    pos " }
            } else if reverse {
                if r.repl.is_empty() { "    ignore reversesub " } else { "    reversesub " }
            } else if ignore {
                "    ignore sub "
            } else {
                "    sub "
            };
            out += &match fpst.format.as_str() {
                "class" => self.context_class(l, o, fpst, &r, ignore),
                "glyph" => self.context_glyphs(l, &r),
                _ => self.context_coverage(l, fpst, &r, ignore),
            };
        }
        out
    }

    fn context_glyphs(&self, l: usize, r: &FRule) -> String {
        let mut out = String::new();
        let mut uses = false;
        if !r.back.is_empty() {
            out += &self.list(&r.back.join(" "));
            out.push(' ');
        }
        for (i, name) in r.names.iter().enumerate() {
            let (otl, pos) = self.lookup_in_rule(r, i);
            if let Some(n) = otl.filter(|n| !self.ticked[*n]) {
                match self.kind(n) {
                    "gpos_cursive" => out += "cursive ",
                    "gpos_mark2mark" => out += "mark ",
                    _ => {}
                }
            }
            out += &format!("\\{name}'");
            if let Some(n) = otl {
                if self.ticked[n] {
                    out += &format!("lookup {} ", self.name(n));
                    uses = true;
                } else if self.kind(n) == "gpos_cursive" {
                    let (entry, exit) = self.entry_exit(n, name);
                    out += &format!("{} {} ", self.anchor(entry), self.anchor(exit));
                } else {
                    out += &self.inline_value(n, pos, name, i.checked_sub(1).map(|p| r.names[p].as_str()), r.names.get(i + 1).map(String::as_str));
                }
            }
            out.push(' ');
        }
        if !r.ahead.is_empty() {
            out += &self.list(&r.ahead.join(" "));
            out.push(' ');
        }
        if !r.lookups.is_empty() && !self.gpos(l) && !uses {
            out += " by ";
            for &(seq, n) in &r.lookups {
                // FontForge looks the glyph up by the rest of the match
                // from this position, so only the last glyph is found.
                let rest = r.names.get(seq..).map_or(String::new(), |v| v.join(" "));
                match self.kind(n) {
                    "gsub_single" => {
                        if let Some(v) = self.pst_single(n, &rest).and_then(variant) {
                            out += &format!("\\{v}");
                        }
                    }
                    "gsub_ligature" => {
                        if let Some(gi) = self.pst_ligature(n, &rest) {
                            out += &self.gname(gi);
                        }
                        out.push(' ');
                    }
                    _ if !self.gpos(n) && self.ticked[n] => out += &format!("<lookup {}> ", self.name(n)),
                    _ => {}
                }
            }
        }
        out + ";\n"
    }

    fn context_coverage(&self, l: usize, fpst: &Fpst, r: &FRule, ignore: bool) -> String {
        let first = |c: &str| c.split(' ').find(|n| !n.is_empty()).unwrap_or("").to_string();
        let mut out = String::new();
        let mut uses = false;
        r.back.iter().for_each(|c| out += &format!("[{}] ", self.list(c)));
        for (i, c) in r.names.iter().enumerate() {
            out += &format!("[{}]'", self.list(c));
            if !ignore {
                let (otl, pos) = self.lookup_in_rule(r, i);
                if let Some(n) = otl {
                    if self.ticked[n] {
                        out += &format!("lookup {} ", self.name(n));
                        uses = true;
                    } else {
                        let prev = i.checked_sub(1).map(|p| first(&r.names[p]));
                        let next = r.names.get(i + 1).map(|c| first(c));
                        out += &self.inline_value(n, pos, &first(c), prev.as_deref(), next.as_deref());
                    }
                }
            }
            out.push(' ');
        }
        r.ahead.iter().for_each(|c| out += &format!("[{}] ", self.list(c)));
        if self.kind(l) == "gsub_reversecchain" {
            out += " by ";
            out += &if r.repl.contains(' ') { format!("[{}]", self.list(&r.repl)) } else { self.list(&r.repl) };
        } else if !r.lookups.is_empty() && !self.gpos(l) && !uses {
            out += " by ";
            for &(seq, n) in &r.lookups {
                match self.kind(n) {
                    "gsub_single" => {
                        let mut len = 40;
                        out.push('[');
                        for name in r.names.get(seq).map_or("", String::as_str).split(' ').filter(|n| !n.is_empty()) {
                            let v = self.pst_single(n, name).and_then(variant);
                            if len + v.as_ref().map_or(4, String::len) > 80 {
                                out += "\n\t";
                                len = 8;
                            }
                            match v {
                                Some(v) => {
                                    out += &format!("\\{v}");
                                    len += v.len();
                                }
                                None => {
                                    out += "NULL";
                                    len += 4;
                                }
                            }
                            out.push(' ');
                            len += 1;
                        }
                        out.push(']');
                    }
                    "gsub_ligature" => {
                        let lig = if fpst.by_glyphs { self.pst_ligature(n, &r.names.join(" ")) } else { self.pst_any(n).map(|(gi, _)| gi) };
                        if let Some(gi) = lig {
                            out += &self.gname(gi);
                        }
                    }
                    _ => {}
                }
            }
        }
        out + ";\n"
    }

    fn context_class(&self, l: usize, o: usize, fpst: &Fpst, r: &FRule, ignore: bool) -> String {
        let class = |c: &str| c.parse::<usize>().ok().and_then(|i| fpst.nclass.get(i)).filter(|c| !c.is_empty());
        let first = |c: &str| class(c).and_then(|m| m.first().cloned()).unwrap_or_default();
        let mut out = String::new();
        let mut uses = false;
        // The text form's backtrack is FontForge's class order reversed.
        r.back.iter().rev().for_each(|c| out += &format!("@cc{o}_back_{c} "));
        for (i, c) in r.names.iter().enumerate() {
            if i == 0 && class(c).is_none() {
                continue;
            }
            out += &format!("@cc{o}_match_{c}'");
            if !ignore {
                let (otl, pos) = self.lookup_in_rule(r, i);
                if let Some(n) = otl {
                    if self.ticked[n] {
                        out += &format!("lookup {} ", self.name(n));
                        uses = true;
                    } else {
                        let prev = i.checked_sub(1).map(|p| first(&r.names[p]));
                        let next = r.names.get(i + 1).map(|c| first(c));
                        out += &self.inline_value(n, pos, &first(c), prev.as_deref(), next.as_deref());
                    }
                }
            }
            out.push(' ');
        }
        r.ahead.iter().for_each(|c| out += &format!("@cc{o}_ahead_{c} "));
        if !r.lookups.is_empty() && !self.gpos(l) && !uses {
            out += " by ";
            for &(seq, n) in &r.lookups {
                match self.kind(n) {
                    "gsub_single" => {
                        out.push('[');
                        match r.names.get(seq).and_then(|c| class(c)) {
                            Some(members) => members.iter().for_each(|name| {
                                match self.pst_single(n, name).and_then(variant) {
                                    Some(v) => out += &format!("\\{v}"),
                                    None => out += "NULL",
                                }
                                out.push(' ');
                            }),
                            None => out += &self.everything_else(&fpst.nclass, Some(n)),
                        }
                        out.push(']');
                    }
                    "gsub_ligature" => {
                        if let Some((gi, _)) = self.pst_any(n) {
                            out += &self.gname(gi);
                        }
                    }
                    _ => {}
                }
                out.push(' ');
            }
        }
        out + ";\n"
    }

    fn in_sub(&self, ap: &Ap, l: usize, s: usize) -> bool {
        ap.sub == Some((l, s))
    }

    /// `AsymmetricSameBaseAP`.
    fn same_base_one(&self, a: usize, b: usize, l: usize, s: usize) -> bool {
        let base = |t: ApType| matches!(t, ApType::BaseChar | ApType::BaseMark);
        self.aps[a].iter().filter(|p| self.in_sub(p, l, s) && base(p.ty)).all(|p| match self.aps[b].iter().find(|q| q.class == p.class && q.sub == p.sub && base(q.ty)) {
            Some(q) => p.x == q.x && p.y == q.y,
            None => false,
        })
    }

    fn anchors(&self, l: usize, s: usize) -> String {
        let kind = self.kind(l);
        let mut out = String::new();
        let n = self.font.glyphs.len();
        for ac in &self.font.lookups[l].subtables[s].anchor_classes {
            let of = |a: &&Ap| a.class == *ac && self.in_sub(a, l, s);
            if kind == "gpos_cursive" {
                for gi in 0..n {
                    let entry = self.aps[gi].iter().filter(of).filter(|a| a.ty == ApType::Entry).last();
                    let exit = self.aps[gi].iter().filter(of).filter(|a| a.ty == ApType::Exit).last();
                    if entry.is_some() || exit.is_some() {
                        out += &format!("    pos cursive {} {} {};\n", self.gname(gi), self.anchor(entry), self.anchor(exit));
                    }
                }
                continue;
            }
            let marks: Vec<(usize, &Ap)> = (0..n).filter_map(|gi| self.aps[gi].iter().filter(of).find(|a| a.ty == ApType::Mark).map(|a| (gi, a))).collect();
            let mut ticked = vec![false; marks.len()];
            for k in 0..marks.len() {
                if ticked[k] {
                    continue;
                }
                let ap = marks[k].1;
                out += "  markClass [";
                for j in k..marks.len() {
                    if !ticked[j] && marks[j].1.x == ap.x && marks[j].1.y == ap.y {
                        out += &self.gname(marks[j].0);
                        out.push(' ');
                        ticked[j] = true;
                    }
                }
                out += &format!("] {} @{};\n", self.anchor(Some(ap)), ascii(ac));
            }
        }
        if kind == "gpos_cursive" {
            return out;
        }
        let mut ticked = vec![false; n];
        let word = match kind {
            "gpos_mark2base" => "base",
            "gpos_mark2mark" => "mark",
            _ => "ligature",
        };
        for i in 0..n {
            if ticked[i] || !self.aps[i].iter().any(|a| self.in_sub(a, l, s) && a.ty != ApType::Mark) {
                continue;
            }
            out += &format!("  pos {word} ");
            if kind != "gpos_mark2ligature" {
                out.push('[');
                for j in i..n {
                    if !ticked[j] && self.same_base_one(j, i, l, s) && self.same_base_one(i, j, l, s) {
                        ticked[j] = true;
                        out += &self.gname(j);
                        out.push(' ');
                    }
                }
                out += "] ";
                let mut first = true;
                for ap in self.aps[i].iter().filter(|a| self.in_sub(a, l, s) && a.ty != ApType::Mark) {
                    if !first {
                        out += "\n\t";
                    }
                    first = false;
                    out += &format!("{} mark @{}", self.anchor(Some(ap)), ascii(&ap.class));
                }
                out += ";\n";
            } else {
                out += &self.gname(i);
                out.push(' ');
                let mut li = 0;
                loop {
                    let (mut any, mut anymore) = (false, false);
                    for ap in self.aps[i].iter().filter(|a| self.in_sub(a, l, s)) {
                        if ap.lig > li {
                            anymore = true;
                        } else if ap.lig == li {
                            if li != 0 && !any {
                                out += "\n    ligComponent\n      ";
                            }
                            out += &format!("{} mark @{} ", self.anchor(Some(ap)), ascii(&ap.class));
                            any = true;
                        }
                    }
                    if !any && anymore {
                        if li != 0 {
                            out += "\n    ligComponent\n      ";
                        }
                        out += "<anchor NULL>";
                    }
                    if !anymore {
                        break;
                    }
                    li += 1;
                }
                out += ";\n";
            }
        }
        out
    }

    /// FontForge's glyph class: 0 automatic, then noclass, base,
    /// ligature, mark, component.
    fn glyph_class(&self, gi: usize) -> usize {
        let cat = self.font.extra.lib.get("public.openTypeCategories").and_then(|v| v.as_dictionary()).and_then(|d| d.get(&self.font.glyphs[gi].name)).and_then(|v| v.as_string());
        match cat {
            Some("unassigned") => 1,
            Some("base") => 2,
            Some("ligature") => 3,
            Some("mark") => 4,
            Some("component") => 5,
            // FontForge gives a binary font's glyphs their GDEF class, else
            // no class (parsettf.c, readttfgdef).
            _ => self.binary_classes.as_ref().map_or(0, |c| c.get(gi).map_or(0, |k| *k as usize)),
        }
    }

    /// `gdefclass` for a glyph without a class.
    fn gdef_class(&self, gi: usize) -> usize {
        let g = &self.font.glyphs[gi];
        if g.name == ".notdef" {
            return 0;
        }
        if self.aps[gi].iter().find(|a| !matches!(a.ty, ApType::Entry | ApType::Exit)).is_some_and(|a| matches!(a.ty, ApType::Mark | ApType::BaseMark)) {
            return 3;
        }
        if self.ligatures.contains(&g.name) {
            return 2;
        }
        1
    }

    fn gdef(&self) -> String {
        const NAMES: [&str; 4] = ["@GDEF_Simple", "@GDEF_Ligature", "@GDEF_Mark", "@GDEF_Component"];
        let n = self.font.glyphs.len();
        let mut has = [false; 4];
        (0..n).for_each(|gi| {
            let c = self.glyph_class(gi);
            let idx = if c != 0 { c } else { self.gdef_class(gi) + 1 };
            if idx > 1 {
                has[idx - 2] = true;
            }
        });
        let needs = has.iter().any(|h| *h);
        let carets: Vec<usize> = (0..n).filter(|&gi| self.carets[gi].iter().any(|c| *c != 0)).collect();
        let class_cnt = !self.marks.is_empty() || self.font.extra.lib.contains_key(&format!("{}markClasses", crate::ufo::ATTR_PREFIX));
        if !needs && carets.is_empty() && !class_cnt {
            return String::new();
        }
        let mut out = String::new();
        if class_cnt {
            out += "#Mark attachment classes (defined in GDEF, used in lookupflags)\n";
            self.marks.iter().for_each(|(m, g)| out += &format!("@{} = [ {} ];\n", ascii(m), g.join(" ")));
        }
        if needs {
            out.push('\n');
            for (i, cls) in NAMES.iter().enumerate().filter(|(i, _)| has[*i]) {
                let mut len = cls.len() + 8;
                out += &format!("{cls} = [");
                for gi in (0..n).filter(|&gi| self.worth[gi]) {
                    let c = self.glyph_class(gi);
                    if c == i + 2 || (c == 0 && self.gdef_class(gi) == i + 1) {
                        let name = &self.font.glyphs[gi].name;
                        if len + name.len() + 1 > 80 {
                            out += "\n\t";
                            len = 8;
                        }
                        out += &self.gname(gi);
                        out.push(' ');
                        len += name.len() + 1;
                    }
                }
                out += "];\n";
            }
        }
        out += "\ntable GDEF {\n";
        if needs {
            let pick = |i: usize| if has[i] { NAMES[i] } else { "" };
            out += &format!("  GlyphClassDef {}, {}, {}, {};\n\n", pick(0), pick(1), pick(2), pick(3));
        }
        carets.iter().for_each(|&gi| {
            out += &format!("  LigatureCaretByPos {}", self.gname(gi));
            self.carets[gi].iter().for_each(|c| out += &format!(" {c}"));
            out += ";\n";
        });
        out + "} GDEF;\n\n"
    }

    fn base(&self) -> String {
        let Some(base) = self.font.base.as_ref().filter(|b| b.horizontal.is_some() || b.vertical.is_some()) else { return String::new() };
        let mut out = String::from("table BASE {\n");
        for (axis, key) in [(&base.horizontal, "Horiz"), (&base.vertical, "Vert")] {
            let Some(a) = axis else { continue };
            out += &format!("  {key}Axis.BaseTagList");
            a.tags.iter().for_each(|t| out += &format!(" {}", tag4(t)));
            out += ";\n";
            out += &format!("  {key}Axis.BaseScriptList\n");
            for (k, (script, dflt, pos)) in a.scripts.iter().enumerate() {
                out += &format!("\t{} {}", tag4(script), tag4(dflt));
                pos.iter().for_each(|p| out += &format!(" {p}"));
                out += if k + 1 < a.scripts.len() { ",\n" } else { ";\n" };
            }
        }
        out + "} BASE;\n\n"
    }

    /// FontForge's design size, in points, and the rest of the `size`
    /// feature (range bottom and top, style id, menu names).
    fn size(&self) -> Option<(f64, Vec<plist::Value>)> {
        let get = |k: &str| self.font.extra.lib.get(&format!("{}{k}", crate::ufo::ATTR_PREFIX));
        let num = |v: Option<&plist::Value>| v.and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64))).unwrap_or(0.0);
        let (design, rest) = match get("size_feature").and_then(plist::Value::as_array) {
            Some(a) if !a.is_empty() => (num(a.first()), a[1..].to_vec()),
            _ => (num(get("design_size")), Vec::new()),
        };
        // FontForge keeps decipoints.
        ((design * 10.0).round() != 0.0).then_some((design, rest))
    }

    fn is_mac(tag: &str) -> bool {
        tag.chars().count() != 4
    }

    /// `SFScriptsInLookups`.
    fn scripts(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        self.order.iter().filter(|&&l| !self.unused[l]).flat_map(|&l| self.font.lookups[l].features.iter()).filter(|(t, _)| !Self::is_mac(t)).flat_map(|(_, s)| s.iter()).for_each(|(s, _)| {
            let s = tag4(s);
            if !v.contains(&s) {
                v.push(s);
            }
        });
        v.sort_by_key(|s| tag_u32(s));
        v
    }

    /// `SFLangsInScript`.
    fn langs(&self, gpos: bool, script: &str) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        self.table(gpos).iter().filter(|&&l| !self.unused[l]).flat_map(|&l| self.font.lookups[l].features.iter()).flat_map(|(_, s)| s.iter()).filter(|(s, _)| tag4(s) == script).flat_map(|(_, ls)| ls.iter()).for_each(|lang| {
            let lang = tag4(lang);
            if !v.contains(&lang) {
                v.push(lang);
            }
        });
        if v.is_empty() {
            return vec!["dflt".into()];
        }
        v.sort_by_key(|l| if l == "dflt" { (0, 0) } else { (1, tag_u32(l)) });
        v
    }

    /// `SFFeaturesInScriptLang` for every script and language.
    fn features(&self, gpos: bool) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        self.table(gpos).iter().filter(|&&l| !self.unused[l]).flat_map(|&l| self.font.lookups[l].features.iter()).filter(|(t, _)| !Self::is_mac(t)).for_each(|(t, _)| {
            let t = tag4(t);
            if !v.contains(&t) {
                v.push(t);
            }
        });
        if gpos && self.size().is_some() {
            v.push("size".into());
        }
        v
    }

    fn has_feature_script(&self, l: usize, feat: &str, script: &str) -> Vec<String> {
        self.font.lookups[l].features.iter().filter(|(t, _)| tag4(t) == feat).flat_map(|(_, s)| s.iter()).filter(|(s, _)| tag4(s) == script).flat_map(|(_, ls)| ls.iter().map(|l| tag4(l))).collect()
    }

    /// `dump_header_languagesystem`.
    fn languagesystems(&mut self) -> String {
        let scripts = self.scripts();
        if scripts.is_empty() {
            return String::new();
        }
        let mut keys: Vec<String> = Vec::new();
        let mut dflt = false;
        for gpos in [false, true] {
            let feats = self.features(gpos);
            if feats.is_empty() {
                continue;
            }
            self.count_uses(gpos);
            for f in &feats {
                for s in &scripts {
                    for lang in self.langs(gpos, s) {
                        for l in self.table(gpos) {
                            for _ in self.has_feature_script(l, f, s) {
                                if s == "DFLT" && lang == "dflt" {
                                    dflt = true;
                                } else {
                                    let key = format!("{s} {lang}");
                                    // A set ordered and deduplicated ignoring case.
                                    if let Err(at) = keys.binary_search_by(|k| k.to_ascii_lowercase().cmp(&key.to_ascii_lowercase())) {
                                        keys.insert(at, key);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut out = String::new();
        if dflt {
            out += "languagesystem DFLT dflt;\n";
        }
        keys.iter().for_each(|k| out += &format!("languagesystem {k};\n"));
        out + "\n"
    }

    /// Names of a style set or character variant field: (language, name).
    fn feat_names(&self, tag: &str, part: Option<usize>) -> Vec<(i64, String)> {
        let Some(entries) = self.font.extra.lib.get(&format!("{}style_set_names", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_array) else { return Vec::new() };
        entries
            .iter()
            .filter_map(|e| {
                let e = e.as_array()?;
                (e.get(1)?.as_string()? == tag).then_some(())?;
                let lang = e.first()?.as_signed_integer()?;
                let v = e.get(2)?;
                let text = match part {
                    None => v.as_string()?.to_string(),
                    Some(k) if k < 3 => v.as_array()?.get(k)?.as_string()?.to_string(),
                    Some(k) => v.as_array()?.get(3)?.as_array()?.get(k - 3)?.as_string()?.to_string(),
                };
                (!text.is_empty()).then_some((lang, text))
            })
            .collect()
    }

    /// `dump_feature_names`.
    fn dump_feature_names(&self, out: &mut String, tag: &str, part: Option<usize>, field: &str, cv: Option<&mut bool>) -> bool {
        let names = self.feat_names(tag, part);
        if names.is_empty() {
            return false;
        }
        let indent = if cv.is_some() { "  " } else { "" };
        if cv.as_ref().is_some_and(|c| !**c) {
            *out += "  cvParameters {\n";
        }
        *out += &format!("{indent}  {field} {{\n");
        for (lang, name) in names {
            let esc: String = name.chars().map(|c| if (c as u32) < 0x20 || (c as u32) >= 0x7f || c == '\\' || c == '"' { format!("\\{:04x}", c as u32) } else { c.to_string() }).collect();
            *out += &format!("{indent}    name 3 1 0x{lang:x} \"{esc}\";\n");
        }
        *out += &format!("{indent}  }};\n");
        if let Some(c) = cv {
            *c = true;
        }
        true
    }

    /// `dump_gsubgpos`.
    fn gsubgpos(&mut self) -> String {
        let mut out = String::new();
        for gpos in [false, true] {
            let feats = self.features(gpos);
            if feats.is_empty() {
                continue;
            }
            let scripts = self.scripts();
            out += &format!("\n# {} \n\n", if gpos { "GPOS" } else { "GSUB" });
            self.count_uses(gpos);
            for l in self.table(gpos) {
                if !self.font.lookups[l].features.is_empty() && !self.unused[l] {
                    self.dump_lookup(&mut out, l);
                }
            }
            for f in &feats {
                out += &format!("\nfeature {f} {{\n");
                let num = f.get(2..).and_then(|n| n.parse::<u32>().ok());
                if f.starts_with("ss") && num.is_some_and(|n| (1..=20).contains(&n)) {
                    self.dump_feature_names(&mut out, f, None, "featureNames", None);
                }
                if f.starts_with("cv") && num.is_some_and(|n| (1..=99).contains(&n)) {
                    let mut cv = false;
                    self.dump_feature_names(&mut out, f, Some(0), "FeatUILabelNameID", Some(&mut cv));
                    self.dump_feature_names(&mut out, f, Some(1), "FeatUITooltipTextNameID", Some(&mut cv));
                    self.dump_feature_names(&mut out, f, Some(2), "SampleTextNameID", Some(&mut cv));
                    let mut k = 3;
                    while self.dump_feature_names(&mut out, f, Some(k), "ParamUILabelNameID", Some(&mut cv)) {
                        k += 1;
                    }
                    if cv {
                        out += "  };\n";
                    }
                }
                if f == "size" {
                    let (design, rest) = self.size().unwrap_or((0.0, Vec::new()));
                    let num = |v: Option<&plist::Value>| v.and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64))).unwrap_or(0.0);
                    out += &format!("  parameters {design:.1}");
                    let style = num(rest.get(2)) as i64;
                    if rest.len() >= 3 && style != 0 {
                        out += &format!(" {style} {:.1} {:.1};\n", num(rest.first()), num(rest.get(1)));
                        rest.get(3).and_then(plist::Value::as_array).into_iter().flatten().filter_map(plist::Value::as_array).for_each(|e| {
                            let lang = e.first().and_then(|l| l.as_signed_integer()).unwrap_or(0x409);
                            if let Some(name) = e.get(1).and_then(plist::Value::as_string) {
                                let esc: String = name.chars().map(|c| if (' '..='\u{7f}').contains(&c) && c != '"' && c != '\\' { c.to_string() } else { format!("\\{:04x}", c as u32) }).collect();
                                out += &format!("  sizemenuname 3 1 0x{lang:x} \"{esc}\";\n");
                            }
                        });
                    } else {
                        out += " 0 0 0;\n";
                    }
                } else {
                    for s in &scripts {
                        let mut firsts = true;
                        for lang in self.langs(gpos, s) {
                            let mut first = true;
                            for l in self.table(gpos) {
                                if !self.has_feature_script(l, f, s).contains(&lang) {
                                    continue;
                                }
                                if firsts {
                                    out += &format!("\n script {s};\n");
                                    firsts = false;
                                }
                                if first {
                                    out += &format!("     language {lang} {};\n", if lang != "dflt" { "exclude_dflt" } else { "" });
                                    first = false;
                                }
                                out += &format!("      lookup {};\n", self.name(l));
                            }
                        }
                    }
                }
                out += &format!("}} {f};\n");
            }
        }
        out
    }
}

/// The GDEF glyph classes of the binary a font was read from.
fn binary_classes(data: &[u8], font: &Font) -> Vec<u16> {
    use read_fonts::TableProvider;
    let file = match &font.collection {
        Some((_, i)) => read_fonts::FileRef::new(data).ok().and_then(|f| match f {
            read_fonts::FileRef::Font(f) => Some(f),
            read_fonts::FileRef::Collection(c) => c.get(*i).ok(),
        }),
        None => read_fonts::FontRef::new(data).ok(),
    };
    let count = file.as_ref().and_then(|f| f.maxp().ok()).map_or(font.glyphs.len(), |m| m.num_glyphs() as usize);
    let mut by_gid = vec![0u16; count];
    if let Some(cd) = file.as_ref().and_then(|f| f.gdef().ok()).and_then(|g| g.glyph_class_def()).and_then(|c| c.ok()) {
        cd.iter().for_each(|(g, c)| {
            if let Some(k) = by_gid.get_mut(g.to_u32() as usize) {
                *k = c as u16;
            }
        });
    }
    // Every glyph read takes class 1 (none) before GDEF gives its own
    // (parsettf.c); glyphs made later, as the placeholders for glyph ids
    // past the font, keep 0 and get gdefclass's.
    let orig = format!("{}orig", crate::ufo::ATTR_PREFIX);
    font.glyphs
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let gid = g.lib.get(&orig).and_then(plist::Value::as_signed_integer).map_or(i, |o| o as usize);
            by_gid.get(gid).map_or(0, |k| k + 1)
        })
        .collect()
}

/// The font's lookups as FontForge's `FeatDumpFontLookups` writes them.
pub fn write(font: &Font) -> String {
    let mut w = W::new(font);
    w.find_unused();
    w.prepare_names();
    let mut out = w.mark_class_check(None);
    out += &w.languagesystems();
    out += &w.gsubgpos();
    out += &w.gdef();
    out += &w.base();
    out
}

/// One lookup, the lookups it needs and its feature blocks, as
/// FontForge's `FeatDumpOneLookup` writes them; None when the font has no
/// lookup of that name.
pub fn write_lookup(font: &Font, name: &str) -> Option<String> {
    let l = font.lookups.iter().position(|lk| lk.name == name)?;
    let mut w = W::new(font);
    let mut out = w.mark_class_check(Some(l));
    w.dump_lookup(&mut out, l);
    for (tag, scripts) in font.lookups[l].features.iter().filter(|(t, _)| !W::is_mac(t)) {
        let tag = tag4(tag);
        out += &format!("\nfeature {tag} {{\n");
        for (script, langs) in scripts {
            out += &format!("  script {};\n", tag4(script));
            for lang in langs {
                let lang = tag4(lang);
                out += &format!("     language {lang} {};\n", if lang != "dflt" { "exclude_dflt" } else { "" });
                out += &format!("      lookup {};\n", w.name(l));
            }
        }
        out += &format!("\n}} {tag};\n");
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fea_write_number_and_name_forms() {
        assert_eq!(fmt_g(250.0), "250");
        assert_eq!(fmt_g(-0.0), "-0");
        assert_eq!(fmt_g(1234567.0), "1.23457e+06");
        assert_eq!(lookup_label("'kern' Horizontal Kerning lookup 0"), "kernHorizontalKerninglookup0");
        assert_eq!(lookup_label("1abc"), "abc");
        assert_eq!(ascii("a b-c"), "a_bc");
    }
}
