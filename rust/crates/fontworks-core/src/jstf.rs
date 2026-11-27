//! JSTF, the justification table: per script, extender glyphs, and per
//! language system a list of priorities, each naming GSUB and GPOS lookups
//! to turn on or off when a line must shrink or extend, plus optional
//! JstfMax lookups of its own. read-fonts and write-fonts have no JSTF
//! support, so the table is read and written here by hand. JstfMax lookups
//! are kept as self-contained GPOS lookup bytes.
//!
//! Lookup indices point into the font's own GSUB and GPOS, so JSTF is only
//! written back into the binary it came from (a TrueType save); a UFO keeps
//! it in its lib but a fontc export renumbers lookups and leaves it out.

use read_fonts::FontRef;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct JstfScript {
    pub tag: String,
    pub extenders: Vec<String>,
    /// Language systems; `dflt` is the default one.
    pub langs: Vec<(String, Vec<Priority>)>,
}

/// One justification step. `lists` are the eight lookup-index lists in
/// table order ([`LISTS`]); `max` the shrink and extend JstfMax lookups.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Priority {
    pub lists: [Vec<u16>; 8],
    pub max: [Vec<Vec<u8>>; 2],
}

/// The JstfPriority mod lists, in offset order, as written in the text.
pub const LISTS: [&str; 8] = [
    "shrink enable GSUB",
    "shrink disable GSUB",
    "shrink enable GPOS",
    "shrink disable GPOS",
    "extend enable GSUB",
    "extend disable GSUB",
    "extend enable GPOS",
    "extend disable GPOS",
];

pub const LIB_KEY: &str = "com.fontworks.jstf";

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

fn tag_at(b: &[u8], at: usize) -> Option<String> {
    b.get(at..at + 4).map(|t| String::from_utf8_lossy(t).trim_end().to_string())
}

/// The length of a GPOS lookup starting at `at`: its header, then the
/// furthest end of any subtable, measured by parsing it.
fn lookup_bytes(b: &[u8], at: usize) -> Option<Vec<u8>> {
    use read_fonts::{FontData, FontRead};
    let data = FontData::new(b.get(at..)?);
    let lookup = read_fonts::tables::gpos::PositionLookup::read(data).ok()?;
    let owned: write_fonts::tables::gpos::PositionLookup = write_fonts::from_obj::ToOwnedTable::to_owned_table(&lookup);
    write_fonts::dump_table(&owned).ok()
}

/// Reads JSTF; glyph ids become names from `names`.
pub fn read(font: &FontRef, names: &[String]) -> Vec<JstfScript> {
    let Some(data) = font.table_data(read_fonts::types::Tag::new(b"JSTF")) else { return Vec::new() };
    let b = data.as_bytes();
    let off = |base: usize, at: usize| u16_at(b, base + at).filter(|o| *o != 0).map(|o| base + o as usize);
    let list = |at: usize| -> Vec<u16> { (0..u16_at(b, at).unwrap_or(0) as usize).filter_map(|i| u16_at(b, at + 2 + 2 * i)).collect() };
    let priority = |at: usize| -> Priority {
        let mut p = Priority::default();
        // Offsets: 4 shrink lists, shrink max, 4 extend lists, extend max.
        [0, 1, 2, 3, 5, 6, 7, 8].iter().enumerate().for_each(|(i, slot)| {
            if let Some(l) = off(at, slot * 2) {
                p.lists[i] = list(l);
            }
        });
        [4, 9].iter().enumerate().for_each(|(i, slot)| {
            if let Some(m) = off(at, slot * 2) {
                p.max[i] = (0..u16_at(b, m).unwrap_or(0) as usize).filter_map(|k| off(m, 2 + 2 * k)).filter_map(|l| lookup_bytes(b, l)).collect();
            }
        });
        p
    };
    let lang = |at: usize| -> Vec<Priority> { (0..u16_at(b, at).unwrap_or(0) as usize).filter_map(|i| off(at, 2 + 2 * i)).map(priority).collect() };
    (0..u16_at(b, 4).unwrap_or(0) as usize)
        .filter_map(|i| {
            let rec = 6 + 6 * i;
            let tag = tag_at(b, rec)?;
            let script = off(0, rec + 4)?;
            let extenders = off(script, 0).map_or(Vec::new(), |e| (0..u16_at(b, e).unwrap_or(0) as usize).filter_map(|k| u16_at(b, e + 2 + 2 * k)).filter_map(|g| names.get(g as usize).cloned()).collect());
            let mut langs: Vec<(String, Vec<Priority>)> = off(script, 2).map(|d| ("dflt".to_string(), lang(d))).into_iter().collect();
            (0..u16_at(b, script + 4).unwrap_or(0) as usize).for_each(|k| {
                let r = script + 6 + 6 * k;
                if let (Some(t), Some(l)) = (tag_at(b, r), off(script, 6 + 6 * k + 4)) {
                    langs.push((t, lang(l)));
                }
            });
            Some(JstfScript { tag, extenders, langs })
        })
        .collect()
}

/// JSTF as text:
///
/// ```text
/// script arab extenders uni0640
/// arab dflt 1: shrink enable GSUB 3 4; extend disable GPOS 2; shrink max 2
/// ```
///
/// A `max N` clause stands for the priority's N JstfMax lookups, kept as
/// they are; leaving it out removes them.
pub fn text(scripts: &[JstfScript]) -> String {
    let mut out = String::new();
    scripts.iter().for_each(|s| {
        out += &format!("script {}{}\n", s.tag, if s.extenders.is_empty() { String::new() } else { format!(" extenders {}", s.extenders.join(" ")) });
        s.langs.iter().for_each(|(lang, ps)| {
            ps.iter().enumerate().for_each(|(i, p)| {
                let mut clauses: Vec<String> = p.lists.iter().zip(LISTS).filter(|(l, _)| !l.is_empty()).map(|(l, name)| format!("{name} {}", l.iter().map(u16::to_string).collect::<Vec<_>>().join(" "))).collect();
                p.max.iter().zip(["shrink", "extend"]).filter(|(m, _)| !m.is_empty()).for_each(|(m, w)| clauses.push(format!("{w} max {}", m.len())));
                out += &format!("{} {lang} {}: {}\n", s.tag, i + 1, clauses.join("; "));
            });
        });
    });
    out
}

/// Reads [`text`] back against the scripts it was made from (for kept
/// JstfMax lookups); `known` says whether a glyph name exists.
pub fn parse(src: &str, old: &[JstfScript], known: &dyn Fn(&str) -> bool) -> Result<Vec<JstfScript>, String> {
    let mut out: Vec<JstfScript> = Vec::new();
    src.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#')).try_for_each(|(n, l)| {
        let at = |m: String| format!("Line {}: {m}", n + 1);
        let t: Vec<&str> = l.split_whitespace().collect();
        if t.first() == Some(&"script") {
            let tag = t.get(1).filter(|t| t.len() <= 4).ok_or_else(|| at("write script TAG".into()))?;
            let extenders = match t.get(2) {
                None => Vec::new(),
                Some(&"extenders") => t[3..].iter().map(|g| if known(g) { Ok(g.to_string()) } else { Err(at(format!("the font has no glyph {g}"))) }).collect::<Result<_, _>>()?,
                Some(w) => return Err(at(format!("{w}: only extenders may follow the script tag"))),
            };
            out.push(JstfScript { tag: tag.to_string(), extenders, langs: Vec::new() });
            return Ok(());
        }
        let (head, body) = l.split_once(':').ok_or_else(|| at("write SCRIPT LANG N: clauses, or script TAG".into()))?;
        let [script, lang, number] = head.split_whitespace().collect::<Vec<_>>()[..] else { return Err(at("write SCRIPT LANG N before the colon".into())) };
        let s = out.iter_mut().find(|s| s.tag == script).ok_or_else(|| at(format!("script {script} is not declared above")))?;
        if s.langs.last().is_none_or(|(l, _)| l != lang) {
            if s.langs.iter().any(|(l, _)| l == lang) {
                return Err(at(format!("{lang}'s priorities must be on consecutive lines")));
            }
            s.langs.push((lang.to_string(), Vec::new()));
        }
        let priorities = &mut s.langs.last_mut().unwrap().1;
        if number.parse::<usize>().ok() != Some(priorities.len() + 1) {
            return Err(at(format!("priority {number} should be {}", priorities.len() + 1)));
        }
        let kept = old.iter().find(|o| o.tag == script).and_then(|o| o.langs.iter().find(|(l, _)| l == lang)).and_then(|(_, ps)| ps.get(priorities.len()));
        let mut p = Priority::default();
        body.split(';').map(str::trim).filter(|c| !c.is_empty()).try_for_each(|clause| {
            let words: Vec<&str> = clause.split_whitespace().collect();
            if let [w @ ("shrink" | "extend"), "max", count] = words[..] {
                let i = if w == "shrink" { 0 } else { 1 };
                let have = kept.map_or(0, |k| k.max[i].len());
                if count.parse::<usize>().ok() != Some(have) || have == 0 {
                    return Err(at(format!("{w} max keeps the {have} JstfMax lookups already there; it cannot add any")));
                }
                p.max[i] = kept.unwrap().max[i].clone();
                return Ok(());
            }
            let i = LISTS.iter().position(|name| words.len() >= 3 && words[..3].join(" ").eq_ignore_ascii_case(name)).ok_or_else(|| at(format!("{clause}: start with shrink or extend, enable or disable, GSUB or GPOS")))?;
            p.lists[i] = words[3..].iter().map(|v| v.parse::<u16>().map_err(|_| at(format!("{v} is not a lookup index")))).collect::<Result<_, _>>()?;
            Ok(())
        })?;
        priorities.push(p);
        Ok(())
    })?;
    Ok(out)
}

/// Serializes JSTF. Subtables are laid out after their parents, each
/// offset relative to its parent's start, as the format wants.
pub fn write(scripts: &[JstfScript], gid: &dyn Fn(&str) -> Option<u16>) -> Vec<u8> {
    fn be(v: u16) -> [u8; 2] {
        v.to_be_bytes()
    }
    fn u16s(v: &[u16]) -> Vec<u8> {
        std::iter::once(v.len() as u16).chain(v.iter().copied()).flat_map(be).collect()
    }
    /// A table of 16-bit offsets followed by its children, each placed at
    /// the end; `head` is the fixed part, `slots` where its offsets go.
    fn with_children(mut head: Vec<u8>, children: Vec<(usize, Option<Vec<u8>>)>) -> Vec<u8> {
        children.into_iter().for_each(|(slot, child)| {
            if let Some(c) = child {
                let at = head.len() as u16;
                head[slot..slot + 2].copy_from_slice(&be(at));
                head.extend(c);
                if head.len() % 2 == 1 {
                    head.push(0);
                }
            }
        });
        head
    }
    let priority = |p: &Priority| {
        let slots = [0, 1, 2, 3, 5, 6, 7, 8];
        let mut children: Vec<(usize, Option<Vec<u8>>)> = p.lists.iter().zip(slots).map(|(l, s)| (s * 2, (!l.is_empty()).then(|| u16s(l)))).collect();
        p.max.iter().zip([4, 9]).for_each(|(m, s)| {
            let max = (!m.is_empty()).then(|| with_children(std::iter::once(m.len() as u16).chain(m.iter().map(|_| 0)).flat_map(be).collect(), m.iter().enumerate().map(|(k, l)| (2 + 2 * k, Some(l.clone()))).collect()));
            children.push((s * 2, max));
        });
        with_children(vec![0; 20], children)
    };
    let lang = |ps: &[Priority]| with_children(std::iter::once(ps.len() as u16).chain(ps.iter().map(|_| 0)).flat_map(be).collect(), ps.iter().enumerate().map(|(k, p)| (2 + 2 * k, Some(priority(p)))).collect());
    let script = |s: &JstfScript| {
        let others: Vec<&(String, Vec<Priority>)> = s.langs.iter().filter(|(l, _)| l != "dflt").collect();
        let mut head: Vec<u8> = vec![0; 6];
        head[4..6].copy_from_slice(&be(others.len() as u16));
        others.iter().for_each(|(t, _)| {
            head.extend(format!("{t:<4}").as_bytes()[..4].iter());
            head.extend([0, 0]);
        });
        let extenders: Vec<u16> = s.extenders.iter().filter_map(|g| gid(g)).collect();
        let mut children = vec![(0, (!extenders.is_empty()).then(|| u16s(&extenders))), (2, s.langs.iter().find(|(l, _)| l == "dflt").map(|(_, ps)| lang(ps)))];
        others.iter().enumerate().for_each(|(k, (_, ps))| children.push((6 + 6 * k + 4, Some(lang(ps)))));
        with_children(head, children)
    };
    let mut sorted: Vec<&JstfScript> = scripts.iter().collect();
    sorted.sort_by(|a, b| a.tag.cmp(&b.tag));
    let mut head: Vec<u8> = [be(1), be(0), be(sorted.len() as u16)].concat();
    sorted.iter().for_each(|s| {
        head.extend(format!("{:<4}", s.tag).as_bytes()[..4].iter());
        head.extend([0, 0]);
    });
    with_children(head, sorted.iter().enumerate().map(|(k, s)| (6 + 6 * k + 4, Some(script(s)))).collect())
}

/// The UFO lib form: the text, and the JstfMax lookups it refers to.
pub fn to_plist(scripts: &[JstfScript]) -> plist::Value {
    let max: Vec<plist::Value> = scripts.iter().flat_map(|s| s.langs.iter().flat_map(|(_, ps)| ps.iter().flat_map(|p| p.max.iter().flatten()))).map(|l| plist::Value::Data(l.clone())).collect();
    plist::Value::Dictionary(plist::Dictionary::from_iter([("text", plist::Value::String(text(scripts))), ("max", plist::Value::Array(max))]))
}

pub fn from_plist(v: &plist::Value) -> Vec<JstfScript> {
    let Some(d) = v.as_dictionary() else { return Vec::new() };
    let text = d.get("text").and_then(plist::Value::as_string).unwrap_or("");
    // `max` clauses refer to the stored lookups: parse without them, then
    // hand the lookups out to priorities in line order.
    let max_count = |clause: &str, w: &str| match clause.split_whitespace().collect::<Vec<_>>()[..] {
        [a, "max", n] if a == w => n.parse().ok(),
        _ => None,
    };
    let priority_lines: Vec<&str> = text.lines().filter(|l| !l.starts_with("script") && l.contains(':')).collect();
    let counts: Vec<[usize; 2]> = priority_lines
        .iter()
        .map(|l| {
            let body = l.split_once(':').map_or("", |b| b.1);
            ["shrink", "extend"].map(|w| body.split(';').find_map(|c| max_count(c, w)).unwrap_or(0))
        })
        .collect();
    let stripped: String = text
        .lines()
        .map(|l| match l.split_once(':') {
            Some((h, b)) if !l.starts_with("script") => format!("{h}: {}\n", b.split(';').filter(|c| max_count(c, "shrink").is_none() && max_count(c, "extend").is_none()).collect::<Vec<_>>().join(";")),
            _ => format!("{l}\n"),
        })
        .collect();
    let Ok(mut scripts) = parse(&stripped, &[], &|_| true) else { return Vec::new() };
    let mut blobs = d.get("max").and_then(plist::Value::as_array).into_iter().flatten().filter_map(|b| b.as_data().map(<[u8]>::to_vec));
    scripts.iter_mut().flat_map(|s| s.langs.iter_mut().flat_map(|(_, ps)| ps.iter_mut())).zip(counts).for_each(|(p, c)| {
        (0..2).for_each(|i| p.max[i] = blobs.by_ref().take(c[i]).collect());
    });
    scripts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jstf_reads_edits_writes_and_round_trips() {
        let times = crate::open("/System/Library/Fonts/Supplemental/Times New Roman.ttf").unwrap();
        assert!(!times.jstf.is_empty());
        let known = |n: &str| times.index_of(n).is_some();
        let t = text(&times.jstf);
        assert_eq!(parse(&t, &times.jstf, &known).unwrap(), times.jstf);
        // Bytes written read back the same.
        let gid = |n: &str| times.index_of(n).map(|i| i as u16);
        let bytes = write(&times.jstf, &gid);
        let mut b = write_fonts::FontBuilder::new();
        b.add_raw(read_fonts::types::Tag::new(b"JSTF"), bytes);
        let font = b.build();
        let names: Vec<String> = times.glyphs.iter().map(|g| g.name.clone()).collect();
        assert_eq!(read(&FontRef::new(&font).unwrap(), &names), times.jstf);
        // An edit: a new script with an extender and two priorities.
        let edited = parse(&format!("{t}script latn extenders hyphen\nlatn dflt 1: extend enable GPOS 0 1\nlatn dflt 2: shrink disable GSUB 3\n"), &times.jstf, &known).unwrap();
        let latn = edited.iter().find(|s| s.tag == "latn").unwrap();
        assert_eq!((latn.extenders.as_slice(), latn.langs[0].1.len(), &latn.langs[0].1[0].lists[6]), (["hyphen".to_string()].as_slice(), 2, &vec![0, 1]));
        assert!(parse("latn dflt 1: shrink enable GSUB 1", &[], &known).unwrap_err().contains("not declared"));
        assert!(parse("script latn\nlatn dflt 2: shrink enable GSUB 1", &[], &known).unwrap_err().contains("should be 1"));
        assert_eq!(from_plist(&to_plist(&edited)), edited);
        // A TrueType save writes the edit into the font.
        let mut saved = times.clone();
        saved.jstf = edited.clone();
        assert_eq!(crate::open_bytes(&crate::binary::save(&saved).unwrap()).unwrap().jstf, edited);
    }
}
