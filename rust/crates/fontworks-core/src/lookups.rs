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
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subtable {
    pub name: String,
    pub rules: Vec<Rule>,
    pub kern_class: Option<KernClass>,
    pub anchor_classes: Vec<String>,
    pub context: Option<Context>,
    pub vertical: bool,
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
        self.kind.starts_with("gpos") || self.kind.starts_with("kern")
    }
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

/// A contextual rule as fea statements.
fn context_fea(gpos: bool, sub: &Subtable, c: &Context, out: &mut String) {
    let kw = if gpos { "pos" } else { "sub" };
    let class_name = |side: &str, i: usize| format!("@{}_{side}{i}", fea_name(&sub.name));
    [("b", &c.back), ("m", &c.classes), ("f", &c.ahead)].iter().for_each(|(side, classes)| {
        classes.iter().enumerate().filter(|(_, g)| !g.is_empty()).for_each(|(i, g)| out.push_str(&format!("    {} = [{}];\n", class_name(side, i), g.join(" "))))
    });
    for rule in c.rule.split(';').map(str::trim).filter(|r| !r.is_empty()) {
        // "back | match @<lookup> ... | ahead"; a reverse rule ends "=> replacement".
        let (rule, replace) = match rule.split_once("=>") {
            Some((r, rep)) => (r.trim(), Some(rep.trim())),
            None => (rule, None),
        };
        let parts: Vec<&str> = rule.split('|').collect();
        let (back, mid, ahead) = match parts.as_slice() {
            [m] => ("", *m, ""),
            [b, m] => (*b, *m, ""),
            [b, m, a, ..] => (*b, *m, *a),
            [] => continue,
        };
        let item = |tok: &str, side: &str| -> String {
            match c.format.as_str() {
                "class" => tok.parse::<usize>().map_or(tok.to_string(), |i| class_name(side, i)),
                _ => tok.to_string(),
            }
        };
        let tokens = |s: &str| -> Vec<String> {
            // Coverage tables are written as [a b] groups; keep groups whole.
            let mut v = Vec::new();
            let mut cur = String::new();
            let mut depth = 0;
            s.chars().for_each(|ch| match ch {
                '[' => {
                    depth += 1;
                    cur.push(ch);
                }
                ']' => {
                    depth -= 1;
                    cur.push(ch);
                }
                c if c.is_whitespace() && depth == 0 => {
                    if !cur.is_empty() {
                        v.push(std::mem::take(&mut cur));
                    }
                }
                c => cur.push(c),
            });
            if !cur.is_empty() {
                v.push(cur);
            }
            v
        };
        let mut text = String::new();
        tokens(back).iter().for_each(|t| text += &format!("{} ", item(t, "b")));
        let mid = tokens(mid);
        let mut k = 0;
        while k < mid.len() {
            text += &format!("{}'", item(&mid[k], "m"));
            while let Some(lk) = mid.get(k + 1).and_then(|t| t.strip_prefix("@<")).and_then(|t| t.strip_suffix('>')) {
                text += &format!(" lookup {}", fea_name(lk));
                k += 1;
            }
            text.push(' ');
            k += 1;
        }
        tokens(ahead).iter().for_each(|t| text += &format!("{} ", item(t, "f")));
        match replace {
            Some(r) => out.push_str(&format!("    rsub {}by {r};\n", text)),
            None => out.push_str(&format!("    {kw} {};\n", text.trim_end())),
        }
    }
}

/// The lookups as feature code: mark classes, lookups, then feature blocks.
pub fn to_fea(lookups: &[Lookup], mark_classes: &[(String, Vec<String>)]) -> String {
    let mut out = String::new();
    mark_classes.iter().filter(|(_, g)| !g.is_empty()).for_each(|(n, g)| out.push_str(&format!("@{} = [{}];\n", fea_name(n), g.join(" "))));
    let mut written = Vec::new();
    // `aalt` takes its rules inline and comes before every other feature.
    let is_aalt = |lk: &Lookup| lk.features.iter().any(|(t, _)| t.trim() == "aalt");
    let aalt: String = lookups
        .iter()
        .filter(|lk| is_aalt(lk))
        .flat_map(|lk| lk.subtables.iter().flat_map(|s| s.rules.iter()))
        .filter_map(|r| match r {
            Rule::Single { glyph, by } => Some(format!("    sub {glyph} by {by};\n")),
            Rule::Alternate { glyph, alternates } => Some(format!("    sub {glyph} from [{}];\n", alternates.join(" "))),
            _ => None,
        })
        .collect();
    let mut features_out = String::new();
    if !aalt.is_empty() {
        features_out.push_str(&format!("feature aalt {{\n{aalt}}} aalt;\n"));
    }
    for lk in lookups.iter().filter(|lk| !is_aalt(lk)) {
        let gpos = lk.is_gpos();
        let mut body = String::new();
        let first_kept = body.len();
        for (i, sub) in lk.subtables.iter().enumerate() {
            let mut s = String::new();
            sub.rules.iter().for_each(|r| {
                s += &match r {
                    Rule::Single { glyph, by } => format!("    sub {glyph} by {by};\n"),
                    Rule::Multiple { glyph, by } => format!("    sub {glyph} by {};\n", by.join(" ")),
                    Rule::Alternate { glyph, alternates } => format!("    sub {glyph} from [{}];\n", alternates.join(" ")),
                    Rule::Ligature { glyph, parts } => format!("    sub {} by {glyph};\n", parts.join(" ")),
                    Rule::Position { glyph, value } => format!("    pos {glyph} {};\n", value_record(value)),
                    Rule::Pair { glyph, other, first, second } if *second == [0; 4] => format!("    pos {glyph} {other} {};\n", value_record(first)),
                    Rule::Pair { glyph, other, first, second } => format!("    pos {glyph} {other} {} {};\n", value_record(first), value_record(second)),
                }
            });
            if let Some(kc) = &sub.kern_class {
                let class = |side: &str, i: usize| format!("@{}_{side}{i}", fea_name(&sub.name));
                kc.first.iter().enumerate().filter(|(_, g)| !g.is_empty()).for_each(|(i, g)| s += &format!("    {} = [{}];\n", class("l", i), g.join(" ")));
                kc.second.iter().enumerate().filter(|(_, g)| !g.is_empty()).for_each(|(j, g)| s += &format!("    {} = [{}];\n", class("r", j), g.join(" ")));
                let cols = kc.second.len().max(1);
                kc.offsets.iter().enumerate().filter(|(_, v)| **v != 0).for_each(|(k, v)| {
                    let (i, j) = (k / cols, k % cols);
                    if kc.first.get(i).is_some_and(|g| !g.is_empty()) && kc.second.get(j).is_some_and(|g| !g.is_empty()) {
                        let v = if sub.vertical { format!("<0 0 0 {v}>") } else { v.to_string() };
                        s += &format!("    pos {} {} {v};\n", class("l", i), class("r", j));
                    }
                });
            }
            if let Some(c) = &sub.context {
                context_fea(gpos, sub, c, &mut s);
            }
            if s.is_empty() {
                continue;
            }
            if body.len() > first_kept && i > 0 {
                body.push_str("    subtable;\n");
            }
            body.push_str(&s);
        }
        if body.is_empty() {
            continue;
        }
        let name = fea_name(&lk.name);
        out.push_str(&format!("lookup {name} {{\n"));
        let flags: Vec<String> = lk
            .flags
            .iter()
            .map(|f| match f.as_str() {
                "right_to_left" => "RightToLeft".to_string(),
                "ignore_bases" => "IgnoreBaseGlyphs".to_string(),
                "ignore_ligatures" => "IgnoreLigatures".to_string(),
                "ignore_marks" => "IgnoreMarks".to_string(),
                class => format!("MarkAttachmentType @{}", fea_name(class)),
            })
            .collect();
        if !flags.is_empty() {
            out.push_str(&format!("    lookupflag {};\n", flags.join(" ")));
        }
        out.push_str(&body);
        out.push_str(&format!("}} {name};\n"));
        written.push(lk);
    }
    // Feature blocks: per tag, per script and language, the lookups in order.
    let mut tags: Vec<&str> = Vec::new();
    written.iter().flat_map(|lk| lk.features.iter()).for_each(|(t, _)| {
        if !tags.contains(&t.as_str()) {
            tags.push(t);
        }
    });
    out.push_str(&features_out);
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
                .for_each(|lk| out.push_str(&format!("    lookup {};\n", fea_name(&lk.name))));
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
    let marks = mark_classes(font);
    let text = to_fea(&font.lookups, &marks) + size_feature(font).as_str() + style_set_names(font).as_str();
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
    font.extra
        .lib
        .get(&format!("{}markClasses", crate::ufo::ATTR_PREFIX))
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
                                Value::Dictionary(e)
                            })
                            .collect(),
                    ),
                );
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
                                Some(Subtable {
                                    name: text(e.get("name")),
                                    rules,
                                    kern_class,
                                    anchor_classes: get_strs(e.get("anchorClasses")),
                                    context,
                                    vertical: e.get("vertical").and_then(plist::Value::as_boolean).unwrap_or(false),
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
        let fea = to_fea(&all, &[]);
        assert!(fea.contains("lookupflag IgnoreMarks;") && fea.contains("sub f i by f_i;"), "{fea}");
        assert!(fea.contains("@k1_l1 = [A];") && fea.contains("pos @k1_l1 @k1_r1 -80;"), "{fea}");
        assert!(fea.contains("sub a b' lookup ligs c;"), "{fea}");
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
