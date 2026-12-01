//! FontForge's lookup model: lookups with a type, flags and feature
//! list, made of named subtables holding per-glyph rules, kerning
//! classes, anchor classes or a contextual rule. Fontworks keeps feature
//! code as the source of truth, so the model is kept in the UFO lib
//! ([`LIB_KEY`]) and compiled into the feature code between markers
//! ([`sync`]), the way the BASE table is.

use crate::font::Font;

pub const LIB_KEY: &str = "com.fontworks.lookups";
const BEGIN: &str = "# Fontworks lookups: generated from the lib, edits here are replaced.";
const END: &str = "# End of Fontworks lookups.";

/// FontForge's lookup types (`lookup_type` in python.cpp).
pub const KINDS: [&str; 20] = [
    "gsub_single", "gsub_multiple", "gsub_alternate", "gsub_ligature", "gsub_context", "gsub_contextchain", "gsub_reversecchain",
    "morx_indic", "morx_context", "morx_insert", "gpos_single", "gpos_pair", "gpos_cursive", "gpos_mark2base", "gpos_mark2ligature",
    "gpos_mark2mark", "gpos_context", "gpos_contextchain", "kern_statemachine", "gpos_kern",
];

/// Lookup flags FontForge accepts, besides a mark class or mark set name.
pub const FLAGS: [&str; 4] = ["right_to_left", "ignore_bases", "ignore_ligatures", "ignore_marks"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lookup {
    pub name: String,
    pub kind: String,
    pub flags: Vec<String>,
    /// Feature tag, then (script, languages) pairs.
    pub features: Vec<(String, Vec<(String, Vec<String>)>)>,
    pub store_in_afm: bool,
    pub subtables: Vec<Subtable>,
    /// Listed with the GPOS lookups whatever its type: FontForge types the
    /// state machines of Apple's `kern` table `morx_insert`.
    pub gpos: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subtable {
    pub name: String,
    pub rules: Vec<Rule>,
    pub kern_class: Option<KernClass>,
    pub anchor_classes: Vec<String>,
    pub context: Option<Context>,
    pub vertical: bool,
    /// Pair positioning kept in the font's kerning (`Font::kerning`, or
    /// `vkerning` when vertical), which fontc compiles: the subtable is
    /// left out of the generated feature code, and its pairs and class
    /// offsets are read from the kerning ([`kerning_rules`],
    /// [`kerning_class`]). `rules` and `kern_class` record which pairs and
    /// classes it holds.
    pub kerning: bool,
    /// An Apple state machine (`morx_*` and `kern_statemachine` lookups),
    /// which has no feature-file form.
    pub state_machine: Option<StateMachine>,
    /// When each rule was made while reading an AAT table, in the order
    /// FontForge attaches them to their glyphs (parsettfatt.c prepends each
    /// to the glyph's list); empty for other subtables.
    pub created: Vec<u32>,
}

/// An Apple state machine as FontForge keeps it (`ASM`): glyph classes
/// (the first four are Apple's fixed classes and stay empty), then one
/// transition per state and class, `transitions[state * classes.len() +
/// class]`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateMachine {
    /// The subtable coverage's top 16 bits.
    pub flags: u16,
    pub classes: Vec<Vec<String>>,
    pub transitions: Vec<Transition>,
}

/// One state machine transition. A contextual machine names the nested
/// lookups it applies to the marked and current glyphs; an insertion
/// machine the glyphs it inserts there; a kerning machine the kerning
/// values it pops.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transition {
    pub next_state: u16,
    pub flags: u16,
    pub mark: Option<String>,
    pub current: Option<String>,
    pub kerns: Vec<i32>,
}

/// A class kerning table: `offsets[i * second.len() + j]` kerns class i
/// of the first glyphs against class j of the second. Class 0 is
/// FontForge's "everything else" and may be empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KernClass {
    pub first: Vec<Vec<String>>,
    pub second: Vec<Vec<String>>,
    pub offsets: Vec<i32>,
}

/// A contextual rule in FontForge's text form (`glyph`, `class`,
/// `coverage` or `reversecoverage`), with the classes a class rule uses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Context {
    pub format: String,
    pub rule: String,
    pub back: Vec<Vec<String>>,
    pub classes: Vec<Vec<String>>,
    pub ahead: Vec<Vec<String>>,
}

/// One glyph's entry in a subtable, as `glyph.addPosSub` takes it.
#[derive(Clone, Debug, PartialEq)]
pub enum Rule {
    Single { glyph: String, by: String },
    Multiple { glyph: String, by: Vec<String> },
    Alternate { glyph: String, alternates: Vec<String> },
    Ligature { glyph: String, parts: Vec<String> },
    Position { glyph: String, value: [i32; 4] },
    Pair { glyph: String, other: String, first: [i32; 4], second: [i32; 4] },
}

impl Rule {
    pub fn glyph(&self) -> &str {
        match self {
            Rule::Single { glyph, .. } | Rule::Multiple { glyph, .. } | Rule::Alternate { glyph, .. } | Rule::Ligature { glyph, .. } | Rule::Position { glyph, .. } | Rule::Pair { glyph, .. } => glyph,
        }
    }
}

impl Lookup {
    pub fn is_gpos(&self) -> bool {
        self.gpos || self.kind.starts_with("gpos") || self.kind.starts_with("kern")
    }
}

/// How far apart the reading phases of a binary font number their rules
/// (Subtable::created): `prop` and `lcar` from 0, GPOS 1, `kern` and
/// `opbd` 2, GSUB 3, `morx` 4, as parsettf.c reads them.
pub const PHASE: u32 = 1 << 28;

/// Substitutions a binary font's glyphs keep from a lookup no longer in
/// the font (an AAT `prop` lookup GSUB replaced): (subtable, glyph, by).
pub const ORPHAN_RULES: &str = "com.fontworks.attr.orphanRules";

/// A tag as FontForge's 32-bit value (`CHR`), space padded, for ordering.
pub fn tag_value(t: &str) -> u32 {
    format!("{t:<4}").bytes().take(4).fold(0u32, |a, b| (a << 8) | u32::from(b))
}

/// The lookup and subtable index of a subtable name.
pub fn find_subtable(lookups: &[Lookup], name: &str) -> Option<(usize, usize)> {
    lookups.iter().enumerate().find_map(|(l, lk)| lk.subtables.iter().position(|s| s.name == name).map(|s| (l, s)))
}

/// The subtable an anchor class belongs to.
pub fn anchor_subtable(lookups: &[Lookup], class: &str) -> Option<(usize, usize)> {
    lookups.iter().enumerate().find_map(|(l, lk)| lk.subtables.iter().position(|s| s.anchor_classes.iter().any(|a| a == class)).map(|s| (l, s)))
}

fn value_record(v: &[i32; 4]) -> String {
    format!("<{} {} {} {}>", v[0], v[1], v[2], v[3])
}

/// A fea identifier made from a FontForge name (which may hold spaces).
pub fn fea_name(name: &str) -> String {
    let mut out: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '.' { c } else { '_' }).collect();
    if out.chars().next().is_none_or(|c| c.is_ascii_digit() || c == '.') {
        out.insert(0, 'L');
    }
    out
}

/// A lookup's label in feature code, made the way FontForge's feature
/// file writer makes it (`lookupname` in featurefile.c): letters, `_`,
/// `.` and digits after the first character, at most 63 of them.
pub fn lookup_label(name: &str) -> String {
    let label: String = name.chars().enumerate().filter(|(i, c)| c.is_ascii_alphabetic() || *c == '_' || *c == '.' || (*i > 0 && c.is_ascii_digit())).map(|(_, c)| c).take(63).collect();
    if label.is_empty() { fea_name(name) } else { label }
}

/// A glyph name in feature code, escaped so that names spelled like
/// keywords still read as glyphs.
fn glyph_ref(name: &str) -> String {
    format!("\\{name}")
}

/// The tokens of a contextual rule: coverage tables `[a b]` and lookup
/// calls `@<name>` (lookup names may hold spaces) stay whole.
pub(crate) fn rule_tokens(s: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut cur = String::new();
    let mut close: Option<char> = None;
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match (close, ch) {
            (Some(end), c) => {
                cur.push(c);
                if c == end {
                    close = None;
                }
            }
            (None, '[') => {
                cur.push(ch);
                close = Some(']');
            }
            (None, '@') if chars.peek() == Some(&'<') => {
                if !cur.is_empty() {
                    v.push(std::mem::take(&mut cur));
                }
                cur.push(ch);
                close = Some('>');
            }
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    v.push(std::mem::take(&mut cur));
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        v.push(cur);
    }
    v
}

/// A contextual rule as fea statements, rules whose glyphs or classes the
/// font lacks dropped, as are calls to lookups `written` rejects. The
/// lookups called go to `called`.
fn context_fea(gpos: bool, sub: &Subtable, c: &Context, known: &dyn Fn(&str) -> bool, written: &dyn Fn(&str, bool) -> bool, called: &mut Vec<String>) -> String {
    let kw = if gpos { "pos" } else { "sub" };
    let class_name = |side: &str, i: usize| format!("@{}_{side}{i}", fea_name(&sub.name));
    let defined = |side: &str, i: usize| {
        let list = match side {
            "b" => &c.back,
            "f" => &c.ahead,
            _ => &c.classes,
        };
        list.get(i).is_some_and(|g| g.iter().any(|n| known(n)))
    };
    let mut rules = String::new();
    'rule: for rule in c.rule.split(';').map(str::trim).filter(|r| !r.is_empty()) {
        // "back | match @<lookup> ... | ahead"; a reverse rule ends "=> replacement".
        let (rule, replace) = match rule.split_once("=>") {
            Some((r, rep)) => {
                // The replacement sits after the match; the lookahead follows it.
                let rep = rep.trim();
                let (rep, rest) = match rep.find(']') {
                    Some(e) if rep.starts_with('[') => (&rep[..=e], &rep[e + 1..]),
                    _ => rep.split_once(' ').unwrap_or((rep, "")),
                };
                (format!("{} {}", r.trim(), rest.trim()), Some(rep.to_string()))
            }
            None => (rule.to_string(), None),
        };
        let parts: Vec<&str> = rule.split('|').collect();
        let (back, mid, ahead) = match parts.as_slice() {
            [m] => ("", *m, ""),
            [b, m] => (*b, *m, ""),
            [b, m, a, ..] => (*b, *m, *a),
            [] => continue,
        };
        // A glyph, a class number or a coverage table, as fea.
        let item = |tok: &str, side: &str| -> Option<String> {
            if let Some(inner) = tok.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
                let names: Vec<String> = inner.split_whitespace().filter(|n| known(n)).map(glyph_ref).collect();
                return (!names.is_empty() && names.len() == inner.split_whitespace().count()).then(|| format!("[{}]", names.join(" ")));
            }
            match c.format.as_str() {
                "class" => tok.parse::<usize>().ok().filter(|i| defined(side, *i)).map(|i| class_name(side, i)),
                _ => known(tok).then(|| glyph_ref(tok)),
            }
        };
        let mut text = String::new();
        for t in rule_tokens(back) {
            let Some(it) = item(&t, "b") else { continue 'rule };
            text += &format!("{it} ");
        }
        let mid = rule_tokens(mid);
        let mut k = 0;
        let mut calls = 0;
        while k < mid.len() {
            let Some(it) = item(&mid[k], "m") else { continue 'rule };
            text += &format!("{it}'");
            while let Some(lk) = mid.get(k + 1).and_then(|t| t.strip_prefix("@<")).and_then(|t| t.strip_suffix('>')) {
                // Only lookups of the same table can be called.
                if written(lk, gpos) {
                    text += &format!(" lookup {}", lookup_label(lk));
                    called.push(lk.to_string());
                    calls += 1;
                }
                k += 1;
            }
            text.push(' ');
            k += 1;
        }
        for t in rule_tokens(ahead) {
            let Some(it) = item(&t, "f") else { continue 'rule };
            text += &format!("{it} ");
        }
        match replace {
            Some(r) => {
                let names: Vec<&str> = r.trim_start_matches('[').trim_end_matches(']').split_whitespace().collect();
                if names.is_empty() || !names.iter().all(|n| known(n)) {
                    continue;
                }
                let r = if r.starts_with('[') { format!("[{}]", names.iter().map(|n| glyph_ref(n)).collect::<Vec<_>>().join(" ")) } else { glyph_ref(names[0]) };
                rules.push_str(&format!("    rsub {}by {r};\n", text));
            }
            // A rule that calls no lookup does nothing; feature code has no form for it.
            None if calls == 0 => {}
            None => rules.push_str(&format!("    {kw} {};\n", text.trim_end())),
        }
    }
    if rules.is_empty() {
        return rules;
    }
    let mut out = String::new();
    [("b", &c.back), ("m", &c.classes), ("f", &c.ahead)].iter().for_each(|(side, classes)| {
        classes.iter().enumerate().for_each(|(i, g)| {
            let g: Vec<String> = g.iter().filter(|n| known(n)).map(|n| glyph_ref(n)).collect();
            if !g.is_empty() {
                out.push_str(&format!("    {} = [{}];\n", class_name(side, i), g.join(" ")));
            }
        })
    });
    out.push_str(&rules);
    out
}

/// Whether every glyph a rule names is in the font.
fn rule_known(r: &Rule, known: &dyn Fn(&str) -> bool) -> bool {
    let all = |v: &[String]| !v.is_empty() && v.iter().all(|n| known(n));
    known(r.glyph())
        && match r {
            Rule::Single { by, .. } => known(by),
            Rule::Multiple { by, .. } => all(by),
            Rule::Alternate { alternates, .. } => all(alternates),
            Rule::Ligature { parts, .. } => all(parts),
            Rule::Position { .. } => true,
            Rule::Pair { other, .. } => known(other),
        }
}

/// One lookup's statements, contextual rules calling only lookups
/// `written` accepts; the lookups called go to `called`.
fn lookup_body(lk: &Lookup, known: &dyn Fn(&str) -> bool, written: &dyn Fn(&str, bool) -> bool, called: &mut Vec<String>) -> String {
    let gpos = lk.is_gpos();
    let mut body = String::new();
    // A substitution whose input an earlier rule of the lookup takes is
    // never reached; feature code rejects it.
    let mut inputs: std::collections::HashSet<Vec<String>> = std::collections::HashSet::new();
    let mut first_input = |r: &Rule| match r {
        Rule::Ligature { parts, .. } => inputs.insert(parts.clone()),
        Rule::Single { glyph, .. } | Rule::Multiple { glyph, .. } | Rule::Alternate { glyph, .. } => inputs.insert(vec![glyph.clone()]),
        _ => true,
    };
    // Kerning-backed subtables are compiled from the font's kerning.
    for sub in lk.subtables.iter().filter(|s| !s.kerning) {
        let mut s = String::new();
        sub.rules.iter().filter(|r| rule_known(r, known)).filter(|r| first_input(r)).for_each(|r| {
            let g = glyph_ref;
            s += &match r {
                Rule::Single { glyph, by } => format!("    sub {} by {};\n", g(glyph), g(by)),
                Rule::Multiple { glyph, by } => format!("    sub {} by {};\n", g(glyph), by.iter().map(|n| g(n)).collect::<Vec<_>>().join(" ")),
                Rule::Alternate { glyph, alternates } => format!("    sub {} from [{}];\n", g(glyph), alternates.iter().map(|n| g(n)).collect::<Vec<_>>().join(" ")),
                Rule::Ligature { glyph, parts } => format!("    sub {} by {};\n", parts.iter().map(|n| g(n)).collect::<Vec<_>>().join(" "), g(glyph)),
                Rule::Position { glyph, value } => format!("    pos {} {};\n", g(glyph), value_record(value)),
                Rule::Pair { glyph, other, first, second } if *second == [0; 4] => format!("    pos {} {} {};\n", g(glyph), g(other), value_record(first)),
                Rule::Pair { glyph, other, first, second } => format!("    pos {} {} {} {};\n", g(glyph), value_record(first), g(other), value_record(second)),
            }
        });
        if let Some(kc) = &sub.kern_class {
            let class = |side: &str, i: usize| format!("@{}_{side}{i}", fea_name(&sub.name));
            let members = |g: &[String]| g.iter().filter(|n| known(n)).map(|n| glyph_ref(n)).collect::<Vec<_>>();
            kc.first.iter().enumerate().filter(|(_, g)| !members(g).is_empty()).for_each(|(i, g)| s += &format!("    {} = [{}];\n", class("l", i), members(g).join(" ")));
            kc.second.iter().enumerate().filter(|(_, g)| !members(g).is_empty()).for_each(|(j, g)| s += &format!("    {} = [{}];\n", class("r", j), members(g).join(" ")));
            let cols = kc.second.len().max(1);
            kc.offsets.iter().enumerate().filter(|(_, v)| **v != 0).for_each(|(k, v)| {
                let (i, j) = (k / cols, k % cols);
                if kc.first.get(i).is_some_and(|g| !members(g).is_empty()) && kc.second.get(j).is_some_and(|g| !members(g).is_empty()) {
                    let v = if sub.vertical { format!("<0 0 0 {v}>") } else { v.to_string() };
                    s += &format!("    pos {} {} {v};\n", class("l", i), class("r", j));
                }
            });
        }
        if let Some(c) = &sub.context {
            s += &context_fea(gpos, sub, c, known, written, called);
        }
        if s.is_empty() {
            continue;
        }
        if !body.is_empty() {
            body.push_str("    subtable;\n");
        }
        body.push_str(&s);
    }
    body
}

/// The lookups as feature code: mark classes and sets, lookups (each
/// after the lookups its contextual rules call), then feature blocks.
/// Rules naming glyphs `known` rejects are left out.
pub fn to_fea(lookups: &[Lookup], mark_classes: &[(String, Vec<String>)], mark_sets: &[(String, Vec<String>)], known: &dyn Fn(&str) -> bool) -> String {
    let mut out = String::new();
    let members = |g: &[String]| g.iter().filter(|n| known(n)).map(|n| glyph_ref(n)).collect::<Vec<_>>();
    mark_classes.iter().chain(mark_sets).filter(|(_, g)| !members(g).is_empty()).for_each(|(n, g)| out.push_str(&format!("@{} = [{}];\n", fea_name(n), members(g).join(" "))));
    // `aalt` takes its rules inline and comes before every other feature.
    let is_aalt = |lk: &Lookup| lk.features.iter().any(|(t, _)| t.trim() == "aalt");
    let aalt: String = lookups
        .iter()
        .filter(|lk| is_aalt(lk))
        .flat_map(|lk| lk.subtables.iter().flat_map(|s| s.rules.iter()))
        .filter(|r| rule_known(r, known))
        .filter_map(|r| match r {
            Rule::Single { glyph, by } => Some(format!("    sub {} by {};\n", glyph_ref(glyph), glyph_ref(by))),
            Rule::Alternate { glyph, alternates } => Some(format!("    sub {} from [{}];\n", glyph_ref(glyph), alternates.iter().map(|n| glyph_ref(n)).collect::<Vec<_>>().join(" "))),
            _ => None,
        })
        .collect();
    // Which lookups have statements: those with rules, then contextual
    // ones calling them, until nothing changes.
    let mut has: Vec<bool> = vec![false; lookups.len()];
    loop {
        let names: std::collections::HashSet<&str> = lookups.iter().zip(&has).filter(|(_, h)| **h).map(|(l, _)| l.name.as_str()).collect();
        let next: Vec<bool> = lookups.iter().map(|lk| !is_aalt(lk) && !lookup_body(lk, known, &|n, g| names.contains(n) && lookups.iter().any(|l| l.name == n && l.is_gpos() == g), &mut Vec::new()).is_empty()).collect();
        if next == has {
            break;
        }
        has = next;
    }
    let names: std::collections::HashSet<&str> = lookups.iter().zip(&has).filter(|(_, h)| **h).map(|(l, _)| l.name.as_str()).collect();
    let written_ok = |n: &str, g: bool| names.contains(n) && lookups.iter().any(|l| l.name == n && l.is_gpos() == g);
    // Each lookup after the lookups it calls.
    let mut order: Vec<usize> = Vec::new();
    let mut seen = vec![false; lookups.len()];
    fn visit(i: usize, lookups: &[Lookup], has: &[bool], seen: &mut Vec<bool>, order: &mut Vec<usize>, known: &dyn Fn(&str) -> bool, written: &dyn Fn(&str, bool) -> bool) {
        if seen[i] || !has[i] {
            return;
        }
        seen[i] = true;
        let mut called = Vec::new();
        lookup_body(&lookups[i], known, written, &mut called);
        called.iter().filter_map(|n| lookups.iter().position(|l| l.name == *n)).for_each(|j| visit(j, lookups, has, seen, order, known, written));
        order.push(i);
    }
    (0..lookups.len()).for_each(|i| visit(i, lookups, &has, &mut seen, &mut order, known, &written_ok));
    let defined = |n: &str| mark_classes.iter().chain(mark_sets).any(|(m, g)| m == n && !members(g).is_empty());
    for &i in &order {
        let lk = &lookups[i];
        let name = lookup_label(&lk.name);
        out.push_str(&format!("lookup {name} {{\n"));
        let flags: Vec<String> = lk
            .flags
            .iter()
            .filter_map(|f| match f.as_str() {
                "right_to_left" => Some("RightToLeft".to_string()),
                "ignore_bases" => Some("IgnoreBaseGlyphs".to_string()),
                "ignore_ligatures" => Some("IgnoreLigatures".to_string()),
                "ignore_marks" => Some("IgnoreMarks".to_string()),
                set if mark_sets.iter().any(|(m, _)| m == set) => defined(set).then(|| format!("UseMarkFilteringSet @{}", fea_name(set))),
                class => defined(class).then(|| format!("MarkAttachmentType @{}", fea_name(class))),
            })
            .collect();
        if !flags.is_empty() {
            out.push_str(&format!("    lookupflag {};\n", flags.join(" ")));
        }
        out.push_str(&lookup_body(lk, known, &written_ok, &mut Vec::new()));
        out.push_str(&format!("}} {name};\n"));
    }
    let written: Vec<&Lookup> = lookups.iter().zip(&has).filter(|(_, h)| **h).map(|(l, _)| l).collect();
    // Feature blocks: per tag, per script and language, the lookups in order.
    // Apple feature/setting pairs (`<1,2>`) have no feature-file form.
    let mut tags: Vec<&str> = Vec::new();
    written.iter().flat_map(|lk| lk.features.iter()).filter(|(t, _)| t.chars().count() == 4).for_each(|(t, _)| {
        if !tags.contains(&t.as_str()) {
            tags.push(t);
        }
    });
    if !aalt.is_empty() {
        out.push_str(&format!("feature aalt {{\n{aalt}}} aalt;\n"));
    }
    for tag in tags.into_iter().filter(|t| t.trim() != "aalt") {
        let tag_fea = tag.trim();
        out.push_str(&format!("feature {tag_fea} {{\n"));
        let mut systems: Vec<(String, String)> = Vec::new();
        written.iter().flat_map(|lk| lk.features.iter().filter(|(t, _)| t == tag)).flat_map(|(_, s)| s.iter()).for_each(|(script, langs)| {
            langs.iter().for_each(|l| {
                let key = (script.trim().to_string(), l.trim().to_string());
                if !systems.contains(&key) {
                    systems.push(key);
                }
            })
        });
        for (script, lang) in systems {
            out.push_str(&format!("    script {script};\n    language {lang};\n"));
            written
                .iter()
                .filter(|lk| lk.features.iter().any(|(t, s)| t == tag && s.iter().any(|(sc, ls)| sc.trim() == script && ls.iter().any(|l| l.trim() == lang))))
                .for_each(|lk| out.push_str(&format!("    lookup {};\n", lookup_label(&lk.name))));
        }
        out.push_str(&format!("}} {tag_fea};\n"));
    }
    out
}

/// Feature code without the generated lookups section.
pub fn strip(features: &str) -> String {
    match (features.find(BEGIN), features.find(END)) {
        (Some(a), Some(b)) if b > a => format!("{}{}", &features[..a], features[b + END.len()..].trim_start_matches('\n')),
        _ => features.to_string(),
    }
}

/// Rewrites the generated section of `font.features` from the model.
pub fn sync(font: &mut Font) {
    let rest = strip(&font.features);
    let (marks, sets) = (mark_classes(font), mark_sets(font));
    let glyphs: std::collections::HashSet<&str> = font.glyphs.iter().map(|g| g.name.as_str()).collect();
    // fontc leaves the kerning out when feature code has a `kern` feature,
    // so once any kern lookup is written as rules, its kerning-backed
    // subtables are written as rules too.
    let kern = |l: &Lookup| l.features.iter().any(|(t, _)| t == "kern");
    let explicit = font.lookups.iter().any(|l| kern(l) && l.subtables.iter().any(|s| !s.kerning && (!s.rules.is_empty() || s.kern_class.is_some())));
    let lookups: Vec<Lookup> = if explicit {
        font.lookups
            .iter()
            .enumerate()
            .map(|(li, l)| {
                let mut l = l.clone();
                if kern(&l) {
                    l.subtables.iter_mut().enumerate().filter(|(_, s)| s.kerning && !s.vertical).for_each(|(si, s)| {
                        s.kern_class = kerning_class(font, li, si);
                        s.rules = if s.kern_class.is_some() { Vec::new() } else { kerning_rules(font, li, si) };
                        s.kerning = false;
                    });
                }
                l
            })
            .collect()
    } else {
        font.lookups.clone()
    };
    let text = to_fea(&lookups, &marks, &sets, &|n| glyphs.contains(n)) + size_feature(font).as_str() + style_set_names(font).as_str();
    font.features = if text.is_empty() {
        rest
    } else {
        let sep = if rest.is_empty() || rest.ends_with('\n') { "" } else { "\n" };
        format!("{rest}{sep}{BEGIN}\n{text}{END}\n")
    };
}

/// The `size` feature from the design size FontForge's AddSizeFeature
/// and `font.size_feature` (or `design_size`) set: sizes in points,
/// written in decipoints.
fn size_feature(font: &Font) -> String {
    let get = |k: &str| font.extra.lib.get(&format!("{}{k}", crate::ufo::ATTR_PREFIX));
    let num = |v: Option<&plist::Value>| v.and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64))).unwrap_or(0.0);
    let (design, rest) = match get("size_feature").and_then(plist::Value::as_array) {
        Some(a) if !a.is_empty() => (num(a.first()), a[1..].to_vec()),
        _ => (num(get("design_size")), Vec::new()),
    };
    if design <= 0.0 {
        return String::new();
    }
    let dp = |p: f64| (p * 10.0).round() as i64;
    let mut out = String::from("feature size {\n");
    if rest.len() >= 3 {
        let (bottom, top, style) = (num(rest.first()), num(rest.get(1)), num(rest.get(2)) as i64);
        out += &format!("    parameters {} {style} {} {};\n", dp(design), dp(bottom), dp(top));
        rest.get(3).and_then(plist::Value::as_array).into_iter().flatten().filter_map(plist::Value::as_array).for_each(|e| {
            let lang = e.first().and_then(|l| l.as_signed_integer()).unwrap_or(0x409);
            if let Some(name) = e.get(1).and_then(plist::Value::as_string) {
                out += &format!("    sizemenuname 3 1 {lang:#x} \"{}\";\n", name.replace('"', ""));
            }
        });
    } else {
        out += &format!("    parameters {} 0;\n", dp(design));
    }
    out + "} size;\n"
}

/// Names of stylistic sets and character variants (font.style_set_names)
/// as featureNames and cvParameters blocks.
fn style_set_names(font: &Font) -> String {
    let Some(entries) = font.extra.lib.get(&format!("{}style_set_names", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_array) else { return String::new() };
    let esc = |t: &str| t.replace('\\', "\\\\").replace('"', "\\\"");
    let mut tags: Vec<String> = Vec::new();
    entries.iter().filter_map(|e| e.as_array()?.get(1)?.as_string().map(str::to_string)).for_each(|t| {
        if !tags.contains(&t) {
            tags.push(t);
        }
    });
    tags.iter()
        .map(|tag| {
            let mine: Vec<(i64, &plist::Value)> = entries.iter().filter_map(|e| {
                let e = e.as_array()?;
                (e.get(1)?.as_string()? == tag).then(|| Some((e.first()?.as_signed_integer()?, e.get(2)?))).flatten()
            }).collect();
            let names = |pick: &dyn Fn(&plist::Value) -> Option<String>| -> String {
                mine.iter().filter_map(|(lang, v)| pick(v).filter(|t| !t.is_empty()).map(|t| format!("        name 3 1 {lang:#x} \"{}\";\n", esc(&t)))).collect()
            };
            if tag.starts_with("ss") {
                format!("feature {tag} {{\n    featureNames {{\n{}    }};\n}} {tag};\n", names(&|v| v.as_string().map(str::to_string)))
            } else {
                let part = |k: usize| move |v: &plist::Value| v.as_array().and_then(|a| a.get(k)).and_then(|x| x.as_string()).map(str::to_string);
                let label = names(&part(0));
                let tip = names(&part(1));
                let sample = names(&part(2));
                let mut body = String::new();
                for (kw, text) in [("FeatUILabelNameID", label), ("FeatUITooltipTextNameID", tip), ("SampleTextNameID", sample)] {
                    if !text.is_empty() {
                        body += &format!("    {kw} {{\n{text}    }};\n");
                    }
                }
                if body.is_empty() { String::new() } else { format!("feature {tag} {{\n    cvParameters {{\n{body}    }};\n}} {tag};\n") }
            }
        })
        .collect()
}

/// Mark classes as `font.markClasses` sets them (font lib).
pub fn mark_classes(font: &Font) -> Vec<(String, Vec<String>)> {
    named_lists(font, "markClasses")
}

/// Mark filtering sets as `font.markSets` sets them (font lib).
pub fn mark_sets(font: &Font) -> Vec<(String, Vec<String>)> {
    named_lists(font, "markSets")
}

fn named_lists(font: &Font, key: &str) -> Vec<(String, Vec<String>)> {
    font.extra
        .lib
        .get(&format!("{}{key}", crate::ufo::ATTR_PREFIX))
        .and_then(plist::Value::as_array)
        .map_or_else(Vec::new, |a| {
            a.iter()
                .filter_map(|e| {
                    let e = e.as_array()?;
                    Some((e.first()?.as_string()?.to_string(), e.get(1)?.as_array()?.iter().filter_map(|g| g.as_string().map(str::to_string)).collect()))
                })
                .collect()
        })
}

// ------------------------------------------------------------ names

/// FontForge's `ScriptFromUnicode`: the OpenType script of a code point,
/// `DFLT` when it has none.
pub fn script_of(u: u32) -> &'static str {
    let script = crate::ot_names::SCRIPTS.iter().find(|(_, ranges)| ranges.iter().any(|(a, b)| (*a..=*b).contains(&u))).map_or("DFLT", |(t, _)| t);
    // With UseNewIndicScripts (on by default) Indic scripts take the tags
    // of Microsoft's newer shaper.
    let second = !matches!(crate::prefs::get("UseNewIndicScripts"), Some(crate::prefs::Pref::Int(0)));
    if !second {
        return script;
    }
    match script {
        "beng" => "bng2",
        "deva" => "dev2",
        "gujr" => "gjr2",
        "guru" => "gur2",
        "knda" => "knd2",
        "mlym" => "mlm2",
        "orya" => "ory2",
        "taml" => "tml2",
        "telu" => "tel2",
        other => other,
    }
}

/// FontForge's `SCScriptFromUnicode`: a glyph's script from its code
/// point, else from the name before its first `.` or `_`, else from a
/// `uniXXXX` name.
pub fn glyph_script(name: &str, unicode: Option<u32>) -> &'static str {
    if let Some(u) = unicode.filter(|u| !(0xe000..0xf8ff).contains(u) && !(0xf0000..0x10ffff).contains(u)) {
        return script_of(u);
    }
    if let Some(cut) = name.char_indices().skip(1).find(|(_, c)| *c == '_' || *c == '.').map(|(i, _)| i) {
        if let Some(c) = crate::agl::unicode(&name[..cut]) {
            return script_of(c as u32);
        }
    }
    if let Some(u) = name.strip_prefix("uni").and_then(|h| h.get(..4)).and_then(|h| u32::from_str_radix(h, 16).ok()) {
        return script_of(u);
    }
    unicode.map_or("DFLT", script_of)
}

/// FontForge's name for a feature tag (`friendlies` in lookups.c).
pub fn feature_name(tag: &str) -> Option<&'static str> {
    let tag = if tag == "nutf" { "afrc" } else { tag };
    crate::ot_names::FEATURES.iter().find(|(t, _)| *t == tag).map(|(_, n)| *n)
}

/// FontForge's name for a script tag (`localscripts` in lookups.c).
pub fn script_name(tag: &str) -> Option<&'static str> {
    crate::ot_names::SCRIPT_NAMES.iter().find(|(t, _)| *t == tag).map(|(_, n)| *n)
}

/// FontForge's name for a lookup type (`lookup_type_names`).
pub fn kind_name(kind: &str) -> &'static str {
    match kind {
        "gsub_single" => "Single Substitution",
        "gsub_multiple" => "Multiple Substitution",
        "gsub_alternate" => "Alternate Substitution",
        "gsub_ligature" => "Ligature Substitution",
        "gsub_context" => "Contextual Substitution",
        "gsub_contextchain" => "Contextual Chaining Substitution",
        "gsub_reversecchain" => "Reverse Contextual Chaining Substitution",
        "gpos_single" => "Single Positioning",
        "gpos_pair" => "Pairwise Positioning (kerning)",
        "gpos_cursive" => "Cursive attachment",
        "gpos_mark2base" => "Mark to base attachment",
        "gpos_mark2ligature" => "Mark to Ligature attachment",
        "gpos_mark2mark" => "Mark to Mark attachment",
        "gpos_context" => "Contextual Positioning",
        "gpos_contextchain" => "Contextual Chaining Positioning",
        k if k.starts_with("morx") || k == "kern_statemachine" => "State Machine",
        _ => "Unknown",
    }
}

/// The name FontForge gives a lookup it makes (`NameOTLookup`): the
/// feature's name (preferring a feature with a default language), the
/// script when one stands out, and the lookup's index in its table, as
/// in "'kern' Horizontal Kerning in Latin lookup 0".
pub fn lookup_name(kind: &str, features: &[(String, Vec<(String, Vec<String>)>)], index: usize) -> String {
    lookup_name_with(kind, features, index, &crate::aat::default_setting_name)
}

/// [`lookup_name`] with the names of Apple feature settings (`<1,2>`)
/// from `mac_name`; FontForge's TagFullName names them "<1,2> " followed
/// by the setting's name, if it has one.
pub fn lookup_name_with(kind: &str, features: &[(String, Vec<(String, Vec<String>)>)], index: usize, mac_name: &dyn Fn(u16, u16) -> Option<String>) -> String {
    let has_dflt = |langs: &[String]| langs.iter().any(|l| l == "dflt");
    let mac = |t: &str| t.starts_with('<');
    let full_name = |tag: &str| match crate::aat::parse_mac_tag(tag) {
        Some((f, s)) => Some(format!("{tag} {}", mac_name(f, s).unwrap_or_default())),
        None => feature_name(tag).filter(|_| !mac(tag)).map(|n| format!("'{tag}' {n}")),
    };
    let mut chosen = None;
    'search: for k in 0..2 {
        for (i, (tag, scripts)) in features.iter().enumerate() {
            if k == 1 || scripts.iter().any(|(s, l)| s != "DFLT" && has_dflt(l)) {
                if let Some(n) = full_name(tag) {
                    chosen = Some((i, n));
                    break 'search;
                }
            }
        }
    }
    let (fl, friendly) = match chosen {
        Some((i, n)) => (Some(i), n),
        None => {
            // NameOTLookup's loop stops at the first Apple feature, so only
            // a lookup with one gets a tag here (a C quirk kept).
            let fl = features.iter().position(|(t, _)| mac(t));
            // "%s '%c%c%c%c'" of the Apple feature's (feature << 16 | setting):
            // a zero byte ends the C string there.
            let quoted = |tag: &str| -> String {
                let Some((f, s)) = crate::aat::parse_mac_tag(tag) else { return format!("'{tag}'") };
                let text: String = std::iter::once(b'\'').chain([(f >> 8) as u8, f as u8, (s >> 8) as u8, s as u8]).chain(std::iter::once(b'\'')).map(char::from).collect();
                text.split('\0').next().unwrap_or("").to_string()
            };
            (fl, fl.map_or_else(|| kind_name(kind).to_string(), |i| format!("{} {}", kind_name(kind), quoted(&features[i].0))))
        }
    };
    let script = fl.or((!features.is_empty()).then_some(0)).and_then(|i| {
        let scripts = &features[i].1;
        // The one script with a default language, else the one without.
        let (mut found, mut other, mut others) = (None, None, 0);
        for (s, langs) in scripts {
            if s == "DFLT" {
                continue;
            }
            if has_dflt(langs) {
                if found.is_some() {
                    return None;
                }
                found = Some(s);
            } else {
                others += 1;
                other = other.or(Some(s));
            }
        }
        let found = found.or(other.filter(|_| others == 1))?;
        // An unnamed script shows the list's first tag, as FontForge does.
        Some(script_name(found).map_or_else(|| format!("'{}'", scripts[0].0), str::to_string))
    });
    match script {
        Some(s) => format!("{friendly} in {s} lookup {index}"),
        None => format!("{friendly} lookup {index}"),
    }
}

// ------------------------------------------------------------ kerning-backed subtables

/// The kerning group class `i` of a kerning-backed class subtable is kept
/// in: side 1 for the first classes, 2 for the second.
pub fn kern_group(side: u8, subtable: &str, i: usize) -> String {
    format!("public.kern{side}.{}_{i}", fea_name(subtable))
}

fn subtable_kerning<'a>(font: &'a Font, lookup: usize, sub: usize) -> (&'a Subtable, bool, &'a crate::kerning::Kerning) {
    let st = &font.lookups[lookup].subtables[sub];
    let vertical = st.vertical || font.lookups[lookup].features.iter().any(|(t, _)| t == "vkrn");
    (st, vertical, if vertical { &font.vkerning } else { &font.kerning })
}

/// A kerning-backed subtable's glyph pairs as they stand in the font's
/// kerning: its own pairs still there, with their current values, and for
/// the first per-glyph kerning subtable of its direction every glyph pair
/// no kerning subtable holds.
pub fn kerning_rules(font: &Font, lookup: usize, sub: usize) -> Vec<Rule> {
    let (st, vertical, k) = subtable_kerning(font, lookup, sub);
    let is_group = |n: &str| n.starts_with("public.kern");
    let same_side = |l: usize, s: usize| subtable_kerning(font, l, s).1 == vertical;
    let backed: Vec<(usize, usize)> = font.lookups.iter().enumerate().flat_map(|(l, lk)| lk.subtables.iter().enumerate().filter(|(_, s)| s.kerning && s.kern_class.is_none()).map(move |(s, _)| (l, s))).filter(|(l, s)| same_side(*l, *s)).collect();
    let pair_of = |r: &Rule| match r {
        Rule::Pair { glyph, other, .. } => Some((glyph.clone(), other.clone())),
        _ => None,
    };
    let claimed: std::collections::HashSet<(String, String)> = backed.iter().flat_map(|(l, s)| font.lookups[*l].subtables[*s].rules.iter().filter_map(pair_of)).collect();
    // A pair a table lists twice keeps each value it was read with: the
    // kerning holds one value per pair.
    let mut times: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    st.rules.iter().filter_map(pair_of).for_each(|p| *times.entry(p).or_default() += 1);
    let own = |r: &Rule| match r {
        Rule::Pair { first, .. } => Some(if vertical { first[3] } else { first[2] }),
        _ => None,
    };
    let mut keys: Vec<((String, String), Option<i32>)> = st.rules.iter().filter_map(|r| pair_of(r).map(|p| (p, r))).filter(|(p, _)| k.get(&p.0, &p.1).is_some()).map(|(p, r)| {
        let repeated = times.get(&p).is_some_and(|n| *n > 1);
        (p, if repeated { own(r) } else { None })
    }).collect();
    if backed.first() == Some(&(lookup, sub)) {
        keys.extend(k.pairs().keys().filter(|(l, r)| !is_group(l) && !is_group(r) && !claimed.contains(&(l.clone(), r.clone()))).cloned().map(|p| (p, None)));
    }
    keys.into_iter()
        .map(|((glyph, other), fixed)| {
            let v = fixed.unwrap_or_else(|| k.get(&glyph, &other).unwrap_or(0.0).round() as i32);
            Rule::Pair { first: if vertical { [0, 0, 0, v] } else { [0, 0, v, 0] }, glyph, other, second: [0; 4] }
        })
        .collect()
}

/// A kerning-backed class subtable's classes with the offsets the font's
/// kerning holds between their groups ([`kern_group`]).
pub fn kerning_class(font: &Font, lookup: usize, sub: usize) -> Option<KernClass> {
    let (st, _, k) = subtable_kerning(font, lookup, sub);
    let mut kc = st.kern_class.clone()?;
    let cols = kc.second.len().max(1);
    kc.offsets.iter_mut().enumerate().for_each(|(at, v)| {
        let (g1, g2) = (kern_group(1, &st.name, at / cols), kern_group(2, &st.name, at % cols));
        if k.groups().contains_key(&g1) && k.groups().contains_key(&g2) {
            *v = k.get(&g1, &g2).unwrap_or(0.0).round() as i32;
        }
    });
    Some(kc)
}

/// Replaces a kerning-backed class subtable's classes and offsets in the
/// font's kerning: its groups and their pairs are rewritten.
pub fn set_kerning_class(font: &mut Font, lookup: usize, sub: usize, kc: KernClass) {
    let (name, vertical) = {
        let (st, v, _) = subtable_kerning(font, lookup, sub);
        (st.name.clone(), v)
    };
    let k = if vertical { &mut font.vkerning } else { &mut font.kerning };
    let prefix = |side: u8| kern_group(side, &name, 0).trim_end_matches('0').to_string();
    let (p1, p2) = (prefix(1), prefix(2));
    let mut pairs = k.pairs().clone();
    pairs.retain(|(l, r), _| !l.starts_with(&p1) && !r.starts_with(&p2));
    let mut groups = k.groups().clone();
    groups.retain(|g, _| !g.starts_with(&p1) && !g.starts_with(&p2));
    *k = crate::kerning::Kerning::new(pairs, groups);
    kc.first.iter().enumerate().skip(1).filter(|(_, m)| !m.is_empty()).for_each(|(i, m)| k.set_group(&kern_group(1, &name, i), m.clone()));
    kc.second.iter().enumerate().skip(1).filter(|(_, m)| !m.is_empty()).for_each(|(j, m)| k.set_group(&kern_group(2, &name, j), m.clone()));
    let cols = kc.second.len().max(1);
    kc.offsets.iter().enumerate().filter(|(_, v)| **v != 0).for_each(|(at, v)| {
        let (g1, g2) = (kern_group(1, &name, at / cols), kern_group(2, &name, at % cols));
        if k.groups().contains_key(&g1) && k.groups().contains_key(&g2) {
            k.set(&g1, &g2, Some(*v as f64));
        }
    });
    font.lookups[lookup].subtables[sub].kern_class = Some(kc);
}

/// FontForge's `FVVKernFromHKern`: vertical kerning made from the
/// horizontal, each glyph and class member replaced by its vertical form
/// (its `vert` or `vrt2` single substitution); pairs and members without
/// one are left out. A font without vertical metrics gets none.
pub fn vkern_from_hkern(font: &Font) -> crate::kerning::Kerning {
    if font.info.vhea.is_none() && font.glyphs.iter().all(|g| g.height.is_none()) {
        return Default::default();
    }
    let mut vert: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    font.lookups
        .iter()
        .filter(|l| l.kind == "gsub_single" && l.features.iter().any(|(t, _)| t == "vert" || t == "vrt2"))
        .flat_map(|l| l.subtables.iter().flat_map(|s| s.rules.iter()))
        .for_each(|r| {
            if let Rule::Single { glyph, by } = r {
                if font.index_of(by).is_some() {
                    vert.entry(glyph.as_str()).or_insert(by.as_str());
                }
            }
        });
    let k = &font.kerning;
    let groups: std::collections::BTreeMap<String, Vec<String>> = k
        .groups()
        .iter()
        .filter_map(|(g, m)| {
            let m: Vec<String> = m.iter().filter_map(|n| vert.get(n.as_str()).map(|v| v.to_string())).collect();
            (!m.is_empty()).then(|| (g.clone(), m))
        })
        .collect();
    let side = |n: &str| if k.groups().contains_key(n) { groups.contains_key(n).then(|| n.to_string()) } else { vert.get(n).map(|v| v.to_string()) };
    let pairs = k.pairs().iter().filter_map(|((l, r), v)| Some(((side(l)?, side(r)?), *v))).collect();
    crate::kerning::Kerning::new(pairs, groups)
}

// ------------------------------------------------------------- the lib form

fn strs(v: &[String]) -> plist::Value {
    plist::Value::Array(v.iter().cloned().map(plist::Value::String).collect())
}

fn ints(v: &[i32]) -> plist::Value {
    plist::Value::Array(v.iter().map(|i| plist::Value::Integer((*i as i64).into())).collect())
}

fn classes(v: &[Vec<String>]) -> plist::Value {
    plist::Value::Array(v.iter().map(|c| strs(c)).collect())
}

fn get_strs(v: Option<&plist::Value>) -> Vec<String> {
    v.and_then(plist::Value::as_array).map_or_else(Vec::new, |a| a.iter().filter_map(|s| s.as_string().map(str::to_string)).collect())
}

fn get_ints(v: Option<&plist::Value>) -> Vec<i32> {
    v.and_then(plist::Value::as_array).map_or_else(Vec::new, |a| a.iter().filter_map(|s| s.as_signed_integer().map(|i| i as i32)).collect())
}

fn get_classes(v: Option<&plist::Value>) -> Vec<Vec<String>> {
    v.and_then(plist::Value::as_array).map_or_else(Vec::new, |a| a.iter().map(|c| get_strs(Some(c))).collect())
}

fn four(v: &[i32]) -> [i32; 4] {
    [0, 1, 2, 3].map(|i| v.get(i).copied().unwrap_or(0))
}

pub fn to_plist(lookups: &[Lookup]) -> plist::Value {
    use plist::{Dictionary, Value};
    let s = |x: &str| Value::String(x.to_string());
    Value::Array(
        lookups
            .iter()
            .map(|lk| {
                let mut d = Dictionary::new();
                d.insert("name".into(), s(&lk.name));
                d.insert("type".into(), s(&lk.kind));
                d.insert("flags".into(), strs(&lk.flags));
                d.insert("storeInAfm".into(), Value::Boolean(lk.store_in_afm));
                d.insert(
                    "features".into(),
                    Value::Array(lk.features.iter().map(|(t, scripts)| Value::Array(vec![s(t), Value::Array(scripts.iter().map(|(sc, ls)| Value::Array(vec![s(sc), strs(ls)])).collect())])).collect()),
                );
                d.insert(
                    "subtables".into(),
                    Value::Array(
                        lk.subtables
                            .iter()
                            .map(|st| {
                                let mut e = Dictionary::new();
                                e.insert("name".into(), s(&st.name));
                                e.insert("vertical".into(), Value::Boolean(st.vertical));
                                if st.kerning {
                                    e.insert("kerning".into(), Value::Boolean(true));
                                }
                                e.insert("anchorClasses".into(), strs(&st.anchor_classes));
                                e.insert(
                                    "rules".into(),
                                    Value::Array(
                                        st.rules
                                            .iter()
                                            .map(|r| {
                                                let (kind, glyph, a, b) = match r {
                                                    Rule::Single { glyph, by } => ("single", glyph, strs(std::slice::from_ref(by)), Value::Array(vec![])),
                                                    Rule::Multiple { glyph, by } => ("multiple", glyph, strs(by), Value::Array(vec![])),
                                                    Rule::Alternate { glyph, alternates } => ("alternate", glyph, strs(alternates), Value::Array(vec![])),
                                                    Rule::Ligature { glyph, parts } => ("ligature", glyph, strs(parts), Value::Array(vec![])),
                                                    Rule::Position { glyph, value } => ("position", glyph, ints(value), Value::Array(vec![])),
                                                    Rule::Pair { glyph, other, first, second } => ("pair", glyph, strs(std::slice::from_ref(other)), Value::Array(vec![ints(first), ints(second)])),
                                                };
                                                Value::Array(vec![s(kind), s(glyph), a, b])
                                            })
                                            .collect(),
                                    ),
                                );
                                if let Some(kc) = &st.kern_class {
                                    e.insert("kernClass".into(), Value::Array(vec![classes(&kc.first), classes(&kc.second), ints(&kc.offsets)]));
                                }
                                if let Some(c) = &st.context {
                                    e.insert("context".into(), Value::Array(vec![s(&c.format), s(&c.rule), classes(&c.back), classes(&c.classes), classes(&c.ahead)]));
                                }
                                if let Some(sm) = &st.state_machine {
                                    let opt = |v: &Option<String>| s(v.as_deref().unwrap_or_default());
                                    let transitions = sm.transitions.iter().map(|t| Value::Array(vec![Value::Integer(t.next_state.into()), Value::Integer(t.flags.into()), opt(&t.mark), opt(&t.current), ints(&t.kerns)])).collect();
                                    e.insert("stateMachine".into(), Value::Array(vec![Value::Integer(sm.flags.into()), classes(&sm.classes), Value::Array(transitions)]));
                                }
                                Value::Dictionary(e)
                            })
                            .collect(),
                    ),
                );
                if lk.gpos {
                    d.insert("gpos".into(), Value::Boolean(true));
                }
                Value::Dictionary(d)
            })
            .collect(),
    )
}

pub fn from_plist(v: &plist::Value) -> Vec<Lookup> {
    let text = |v: Option<&plist::Value>| v.and_then(plist::Value::as_string).unwrap_or_default().to_string();
    v.as_array()
        .map_or_else(Vec::new, |a| {
            a.iter()
                .filter_map(|lk| {
                    let d = lk.as_dictionary()?;
                    let features = d.get("features").and_then(plist::Value::as_array).map_or_else(Vec::new, |fs| {
                        fs.iter()
                            .filter_map(|f| {
                                let f = f.as_array()?;
                                let scripts = f.get(1)?.as_array()?.iter().filter_map(|sc| {
                                    let sc = sc.as_array()?;
                                    Some((text(sc.first()), get_strs(sc.get(1))))
                                });
                                Some((text(f.first()), scripts.collect()))
                            })
                            .collect()
                    });
                    let subtables = d.get("subtables").and_then(plist::Value::as_array).map_or_else(Vec::new, |ss| {
                        ss.iter()
                            .filter_map(|st| {
                                let e = st.as_dictionary()?;
                                let rules = e.get("rules").and_then(plist::Value::as_array).map_or_else(Vec::new, |rs| {
                                    rs.iter()
                                        .filter_map(|r| {
                                            let r = r.as_array()?;
                                            let glyph = text(r.get(1));
                                            let a = r.get(2);
                                            Some(match text(r.first()).as_str() {
                                                "single" => Rule::Single { glyph, by: get_strs(a).into_iter().next()? },
                                                "multiple" => Rule::Multiple { glyph, by: get_strs(a) },
                                                "alternate" => Rule::Alternate { glyph, alternates: get_strs(a) },
                                                "ligature" => Rule::Ligature { glyph, parts: get_strs(a) },
                                                "position" => Rule::Position { glyph, value: four(&get_ints(a)) },
                                                "pair" => {
                                                    let b = r.get(3).and_then(plist::Value::as_array)?;
                                                    Rule::Pair { glyph, other: get_strs(a).into_iter().next()?, first: four(&get_ints(b.first())), second: four(&get_ints(b.get(1))) }
                                                }
                                                _ => return None,
                                            })
                                        })
                                        .collect()
                                });
                                let kern_class = e.get("kernClass").and_then(plist::Value::as_array).map(|k| KernClass { first: get_classes(k.first()), second: get_classes(k.get(1)), offsets: get_ints(k.get(2)) });
                                let context = e.get("context").and_then(plist::Value::as_array).map(|c| Context { format: text(c.first()), rule: text(c.get(1)), back: get_classes(c.get(2)), classes: get_classes(c.get(3)), ahead: get_classes(c.get(4)) });
                                let state_machine = e.get("stateMachine").and_then(plist::Value::as_array).map(|m| {
                                    let num = |v: Option<&plist::Value>| v.and_then(plist::Value::as_unsigned_integer).unwrap_or(0) as u16;
                                    let opt = |v: Option<&plist::Value>| Some(text(v)).filter(|t| !t.is_empty());
                                    let transitions = m.get(2).and_then(plist::Value::as_array).map_or_else(Vec::new, |ts| {
                                        ts.iter().filter_map(plist::Value::as_array).map(|t| Transition { next_state: num(t.first()), flags: num(t.get(1)), mark: opt(t.get(2)), current: opt(t.get(3)), kerns: get_ints(t.get(4)) }).collect()
                                    });
                                    StateMachine { flags: num(m.first()), classes: get_classes(m.get(1)), transitions }
                                });
                                Some(Subtable {
                                    name: text(e.get("name")),
                                    rules,
                                    kern_class,
                                    anchor_classes: get_strs(e.get("anchorClasses")),
                                    context,
                                    vertical: e.get("vertical").and_then(plist::Value::as_boolean).unwrap_or(false),
                                    kerning: e.get("kerning").and_then(plist::Value::as_boolean).unwrap_or(false),
                                    state_machine,
                                    created: Vec::new(),
                                })
                            })
                            .collect()
                    });
                    Some(Lookup {
                        name: text(d.get("name")),
                        kind: text(d.get("type")),
                        flags: get_strs(d.get("flags")),
                        features,
                        store_in_afm: d.get("storeInAfm").and_then(plist::Value::as_boolean).unwrap_or(false),
                        subtables,
                        gpos: d.get("gpos").and_then(plist::Value::as_boolean).unwrap_or(false),
                    })
                })
                .collect()
        })
}

/// Lookup names in feature code (declared with `lookup NAME {`), of
/// substitution or positioning lookups.
pub fn fea_lookups(fea: &str, gpos: bool) -> Vec<String> {
    let kind = if gpos { "pos " } else { "sub " };
    strip(fea)
        .split("lookup ")
        .skip(1)
        .filter_map(|r| {
            let name = r.split_whitespace().next()?;
            let body = r.split('}').next().unwrap_or("");
            (!name.ends_with(';') && r.trim_start()[name.len()..].trim_start().starts_with('{') && (body.contains(kind) || (!gpos && body.contains("rsub ")))).then(|| name.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookups_compile_to_feature_code_and_round_trip() {
        let lk = Lookup {
            name: "ligs".into(),
            kind: "gsub_ligature".into(),
            flags: vec!["ignore_marks".into()],
            features: vec![("liga".into(), vec![("latn".into(), vec!["dflt".into()])])],
            store_in_afm: false,
            subtables: vec![Subtable { name: "ligs-1".into(), rules: vec![Rule::Ligature { glyph: "f_i".into(), parts: vec!["f".into(), "i".into()] }], ..Default::default() }],
            gpos: false,
        };
        let kern = Lookup {
            name: "kern classes".into(),
            kind: "gpos_pair".into(),
            features: vec![("kern".into(), vec![("DFLT".into(), vec!["dflt".into()])])],
            subtables: vec![Subtable {
                name: "k1".into(),
                kern_class: Some(KernClass { first: vec![vec![], vec!["A".into()]], second: vec![vec![], vec!["V".into(), "W".into()]], offsets: vec![0, 0, 0, -80] }),
                ..Default::default()
            }],
            ..Default::default()
        };
        let ctx = Lookup {
            name: "ctx".into(),
            kind: "gsub_contextchain".into(),
            features: vec![("calt".into(), vec![("latn".into(), vec!["dflt".into()])])],
            subtables: vec![Subtable { name: "c1".into(), context: Some(Context { format: "glyph".into(), rule: "a | b @<ligs> | c".into(), ..Default::default() }), ..Default::default() }],
            ..Default::default()
        };
        let all = vec![lk, kern, ctx];
        let fea = to_fea(&all, &[], &[], &|_| true);
        assert!(fea.contains("lookupflag IgnoreMarks;") && fea.contains("sub \\f \\i by \\f_i;"), "{fea}");
        assert!(fea.contains("@k1_l1 = [\\A];") && fea.contains("pos @k1_l1 @k1_r1 -80;"), "{fea}");
        assert!(fea.contains("sub \\a \\b' lookup ligs \\c;"), "{fea}");
        assert!(fea.contains("feature liga {\n    script latn;\n    language dflt;\n    lookup ligs;\n} liga;"), "{fea}");
        // fea-rs accepts it.
        let glyphs = ["a", "b", "c", "f", "i", "f_i", "A", "V", "W"];
        let mut font = crate::Font::blank("t.ufo".into());
        glyphs.iter().for_each(|g| drop(font.add_glyph(g, None, 500.0)));
        font.lookups = all.clone();
        sync(&mut font);
        let compiled = crate::layout::compile(&font);
        assert!(compiled.problems.iter().all(|p| !p.error), "{:?}\n{}", compiled.problems, font.features);
        assert!(compiled.features.iter().any(|f| f.tag == "liga") && compiled.features.iter().any(|f| f.tag == "kern"), "{:?}", compiled.features);
        assert_eq!(from_plist(&to_plist(&all)), all);
        sync(&mut font);
        assert_eq!(font.features.matches(BEGIN).count(), 1);
        assert_eq!(fea_lookups(&font.features, false), Vec::<String>::new());
    }
}
