//! A binary font's GSUB and GPOS lookups as FontForge's lookup model
//! (parsettfatt.c's reading of OpenType layout): each lookup with its
//! type, flags and feature/script/language list, and its subtables'
//! rules. Kerning (`kern`/`vkrn` pair lookups) and mark attachment stay
//! in the font's kerning and anchors, which the binary loader reads; their
//! subtables are kept as kerning- or anchor-backed so they list but are
//! not written twice.

use std::collections::BTreeMap;

use read_fonts::tables::gpos::{PairPos, PositionLookup, PositionSubtables, SinglePos};
use read_fonts::tables::gsub::{AlternateSubst, LigatureSubst, MultipleSubst, ReverseChainSingleSubst, SingleSubst, SubstitutionSubtables};
use read_fonts::tables::layout::{ChainedSequenceContext, ClassDef, CoverageTable, FeatureList, LookupFlag, ScriptList, SequenceContext};
use read_fonts::{FontRef, TableProvider};

use crate::font::Font;
use crate::lookups::{Context, Lookup, Rule, Subtable};

type Features = BTreeMap<u16, Vec<(String, Vec<(String, Vec<String>)>)>>;

/// For each lookup index, the features (with scripts and languages) that use it.
fn lookup_features(scripts: &ScriptList, features: &FeatureList) -> Features {
    let tag = |t: read_fonts::types::Tag| String::from_utf8_lossy(&t.to_be_bytes()).into_owned();
    let mut out: Features = BTreeMap::new();
    let mut add = |lookup: u16, feature: &str, script: &str, lang: &str| {
        let fl = out.entry(lookup).or_default();
        let entry = match fl.iter_mut().position(|(f, _)| f == feature) {
            Some(i) => &mut fl[i],
            None => {
                fl.push((feature.to_string(), Vec::new()));
                fl.last_mut().unwrap()
            }
        };
        let sc = match entry.1.iter_mut().position(|(s, _)| s == script) {
            Some(i) => &mut entry.1[i],
            None => {
                entry.1.push((script.to_string(), Vec::new()));
                entry.1.last_mut().unwrap()
            }
        };
        if !sc.1.iter().any(|l| l == lang) {
            sc.1.push(lang.to_string());
        }
    };
    let records = features.feature_records();
    for sr in scripts.script_records() {
        let Ok(script) = sr.script(scripts.offset_data()) else { continue };
        let stag = tag(sr.script_tag());
        let mut systems: Vec<(String, read_fonts::tables::layout::LangSys)> = Vec::new();
        if let Some(Ok(d)) = script.default_lang_sys() {
            systems.push(("dflt".into(), d));
        }
        for lr in script.lang_sys_records() {
            if let Ok(ls) = lr.lang_sys(script.offset_data()) {
                systems.push((tag(lr.lang_sys_tag()), ls));
            }
        }
        for (lang, ls) in systems {
            for fi in ls.feature_indices() {
                let Some(fr) = records.get(fi.get() as usize) else { continue };
                let Ok(f) = fr.feature(features.offset_data()) else { continue };
                let ftag = tag(fr.feature_tag());
                f.lookup_list_indices().iter().for_each(|li| add(li.get(), &ftag, &stag, &lang));
            }
        }
    }
    out
}

fn flags(f: LookupFlag, mark_set: Option<u16>) -> Vec<String> {
    let bits = f.to_bits();
    let mut v: Vec<String> = crate::lookups::FLAGS.iter().zip([0x1, 0x2, 0x4, 0x8]).filter(|(_, b)| bits & b != 0).map(|(n, _)| n.to_string()).collect();
    // GDEF's classes and sets have no names; FontForge numbers them.
    if let Some(c) = f.mark_attachment_class().filter(|c| *c != 0) {
        v.push(format!("MarkClass-{c}"));
    }
    if let Some(s) = mark_set.filter(|_| bits & 0x10 != 0) {
        v.push(format!("MarkSet-{s}"));
    }
    v
}

fn glyphs(cov: &CoverageTable, names: &[String]) -> Vec<String> {
    cov.iter().filter_map(|g| names.get(g.to_u32() as usize).cloned()).collect()
}

fn value(v: &read_fonts::tables::gpos::ValueRecord) -> [i32; 4] {
    [v.x_placement().unwrap_or(0) as i32, v.y_placement().unwrap_or(0) as i32, v.x_advance().unwrap_or(0) as i32, v.y_advance().unwrap_or(0) as i32]
}

/// A context rule in FontForge's coverage text form.
fn coverage_rule(back: &[Vec<String>], input: &[Vec<String>], ahead: &[Vec<String>], lookups: &[(u16, u16)], lookup_names: &[String]) -> String {
    let class = |g: &Vec<String>| format!("[{}]", g.join(" "));
    let mut mid = Vec::new();
    input.iter().enumerate().for_each(|(i, g)| {
        mid.push(class(g));
        lookups.iter().filter(|(seq, _)| *seq as usize == i).for_each(|(_, li)| mid.push(format!("@<{}>", lookup_names.get(*li as usize).cloned().unwrap_or_default())));
    });
    let b: Vec<String> = back.iter().rev().map(class).collect();
    let a: Vec<String> = ahead.iter().map(class).collect();
    format!("{} | {} | {}", b.join(" "), mid.join(" "), a.join(" "))
}

/// Context rules: every format as coverage rules over the glyphs each
/// position allows, as FontForge can convert them.
fn context_rules(sub: &SequenceContext, names: &[String], lookup_names: &[String]) -> Vec<String> {
    let class_members = |cd: &ClassDef, cov: Option<&CoverageTable>, c: u16| -> Vec<String> {
        let mut v: Vec<String> = cd.iter().filter(|(_, k)| *k == c as u32).filter_map(|(g, _)| names.get(g.to_u32() as usize).cloned()).collect();
        if c == 0 {
            if let Some(cov) = cov {
                v = glyphs(cov, names).into_iter().filter(|n| cd.iter().all(|(g, _)| names.get(g.to_u32() as usize) != Some(n))).collect();
            }
        }
        v
    };
    match sub {
        SequenceContext::Format1(f) => {
            let Ok(cov) = f.coverage() else { return Vec::new() };
            cov.iter().zip(f.seq_rule_sets().iter()).flat_map(|(first, set)| {
                let Some(Ok(set)) = set else { return Vec::new() };
                set.seq_rules().iter().flatten().map(|r| {
                    let mut input = vec![vec![names.get(first.to_u32() as usize).cloned().unwrap_or_default()]];
                    r.input_sequence().iter().for_each(|g| input.push(vec![names.get(g.get().to_u32() as usize).cloned().unwrap_or_default()]));
                    let lk: Vec<(u16, u16)> = r.seq_lookup_records().iter().map(|l| (l.sequence_index(), l.lookup_list_index())).collect();
                    coverage_rule(&[], &input, &[], &lk, lookup_names)
                }).collect()
            }).collect()
        }
        SequenceContext::Format2(f) => {
            let (Ok(cov), Ok(cd)) = (f.coverage(), f.class_def()) else { return Vec::new() };
            f.class_seq_rule_sets().iter().enumerate().flat_map(|(c0, set)| {
                let Some(Ok(set)) = set else { return Vec::new() };
                let first = class_members(&cd, Some(&cov), c0 as u16);
                set.class_seq_rules().iter().flatten().map(|r| {
                    let mut input = vec![first.clone()];
                    r.input_sequence().iter().for_each(|c| input.push(class_members(&cd, None, c.get())));
                    let lk: Vec<(u16, u16)> = r.seq_lookup_records().iter().map(|l| (l.sequence_index(), l.lookup_list_index())).collect();
                    coverage_rule(&[], &input, &[], &lk, lookup_names)
                }).collect::<Vec<_>>()
            }).collect()
        }
        SequenceContext::Format3(f) => {
            let input: Vec<Vec<String>> = f.coverages().iter().flatten().map(|c| glyphs(&c, names)).collect();
            let lk: Vec<(u16, u16)> = f.seq_lookup_records().iter().map(|l| (l.sequence_index(), l.lookup_list_index())).collect();
            vec![coverage_rule(&[], &input, &[], &lk, lookup_names)]
        }
        // The 24-bit glyph id forms.
        _ => Vec::new(),
    }
}

fn chain_rules(sub: &ChainedSequenceContext, names: &[String], lookup_names: &[String]) -> Vec<String> {
    let members = |cd: &ClassDef, c: u16| -> Vec<String> { cd.iter().filter(|(_, k)| *k == c as u32).filter_map(|(g, _)| names.get(g.to_u32() as usize).cloned()).collect() };
    let one = |g: read_fonts::types::GlyphId| vec![names.get(g.to_u32() as usize).cloned().unwrap_or_default()];
    match sub {
        ChainedSequenceContext::Format1(f) => {
            let Ok(cov) = f.coverage() else { return Vec::new() };
            cov.iter().zip(f.chained_seq_rule_sets().iter()).flat_map(|(first, set)| {
                let Some(Ok(set)) = set else { return Vec::new() };
                set.chained_seq_rules().iter().flatten().map(|r| {
                    let back: Vec<Vec<String>> = r.backtrack_sequence().iter().map(|g| one(g.get().into())).collect();
                    let mut input = vec![one(first)];
                    r.input_sequence().iter().for_each(|g| input.push(one(g.get().into())));
                    let ahead: Vec<Vec<String>> = r.lookahead_sequence().iter().map(|g| one(g.get().into())).collect();
                    let lk: Vec<(u16, u16)> = r.seq_lookup_records().iter().map(|l| (l.sequence_index(), l.lookup_list_index())).collect();
                    coverage_rule(&back, &input, &ahead, &lk, lookup_names)
                }).collect()
            }).collect()
        }
        ChainedSequenceContext::Format2(f) => {
            let (Ok(cov), Ok(bcd), Ok(icd), Ok(acd)) = (f.coverage(), f.backtrack_class_def(), f.input_class_def(), f.lookahead_class_def()) else { return Vec::new() };
            let covered = glyphs(&cov, names);
            f.chained_class_seq_rule_sets().iter().enumerate().flat_map(|(c0, set)| {
                let Some(Ok(set)) = set else { return Vec::new() };
                let first: Vec<String> = if c0 == 0 { covered.iter().filter(|n| !icd.iter().any(|(g, _)| names.get(g.to_u32() as usize) == Some(*n))).cloned().collect() } else { members(&icd, c0 as u16).into_iter().filter(|n| covered.contains(n)).collect() };
                set.chained_class_seq_rules().iter().flatten().map(|r| {
                    let back: Vec<Vec<String>> = r.backtrack_sequence().iter().map(|c| members(&bcd, c.get())).collect();
                    let mut input = vec![first.clone()];
                    r.input_sequence().iter().for_each(|c| input.push(members(&icd, c.get())));
                    let ahead: Vec<Vec<String>> = r.lookahead_sequence().iter().map(|c| members(&acd, c.get())).collect();
                    let lk: Vec<(u16, u16)> = r.seq_lookup_records().iter().map(|l| (l.sequence_index(), l.lookup_list_index())).collect();
                    coverage_rule(&back, &input, &ahead, &lk, lookup_names)
                }).collect::<Vec<_>>()
            }).collect()
        }
        ChainedSequenceContext::Format3(f) => {
            let back: Vec<Vec<String>> = f.backtrack_coverages().iter().flatten().map(|c| glyphs(&c, names)).collect();
            let input: Vec<Vec<String>> = f.input_coverages().iter().flatten().map(|c| glyphs(&c, names)).collect();
            let ahead: Vec<Vec<String>> = f.lookahead_coverages().iter().flatten().map(|c| glyphs(&c, names)).collect();
            let lk: Vec<(u16, u16)> = f.seq_lookup_records().iter().map(|l| (l.sequence_index(), l.lookup_list_index())).collect();
            vec![coverage_rule(&back, &input, &ahead, &lk, lookup_names)]
        }
        _ => Vec::new(),
    }
}

/// FontForge's subtable names (NameOTLookup) and its AFM flag for
/// ligature lookups under `liga` or `rlig`.
fn name_subtables(lk: &mut Lookup) {
    // Rules an earlier one shadows stay, as FontForge reads them; the
    // feature code written for compiling leaves them out (lookup_body).
    let (name, only) = (lk.name.clone(), lk.subtables.len() == 1);
    lk.subtables.iter_mut().enumerate().for_each(|(i, s)| {
        s.name = if only {
            format!("{name} subtable")
        } else if s.context.is_some() {
            format!("{name} contextual {i}")
        } else if s.kern_class.is_some() {
            format!("{name} kerning class {i}")
        } else if lk.kind.starts_with("gpos_mark") || lk.kind == "gpos_cursive" {
            format!("{name} anchor {i}")
        } else {
            format!("{name} per glyph data {i}")
        };
    });
    lk.store_in_afm = lk.kind == "gsub_ligature" && lk.features.iter().any(|(t, _)| t == "liga" || t == "rlig");
}

/// The font's GSUB then GPOS lookups in FontForge's model.
pub fn lookups(font: &FontRef, names: &[String]) -> Vec<Lookup> {
    let mut out = Vec::new();
    let name = |g: u32| names.get(g as usize).cloned();
    if let Ok(gsub) = font.gsub() {
        if let (Ok(list), Ok(scripts), Ok(features)) = (gsub.lookup_list(), gsub.script_list(), gsub.feature_list()) {
            let fmap = lookup_features(&scripts, &features);
            let kinds: Vec<&str> = list.lookups().iter().map(|l| match l.ok().and_then(|l| l.subtables().ok()) {
                Some(SubstitutionSubtables::Single(_)) => "gsub_single",
                Some(SubstitutionSubtables::Multiple(_)) => "gsub_multiple",
                Some(SubstitutionSubtables::Alternate(_)) => "gsub_alternate",
                Some(SubstitutionSubtables::Ligature(_)) => "gsub_ligature",
                Some(SubstitutionSubtables::Contextual(_)) => "gsub_context",
                Some(SubstitutionSubtables::ChainContextual(_)) => "gsub_contextchain",
                Some(SubstitutionSubtables::Reverse(_)) => "gsub_reversecchain",
                _ => "gsub_single",
            }).collect();
            let lnames: Vec<String> = kinds.iter().enumerate().map(|(i, k)| crate::lookups::lookup_name(k, fmap.get(&(i as u16)).map_or(&[][..], |v| v), i)).collect();
            for (i, l) in list.lookups().iter().enumerate() {
                let Ok(l) = l else { continue };
                let mut lk = Lookup { name: lnames[i].clone(), kind: kinds[i].into(), flags: flags(l.lookup_flag(), l.mark_filtering_set()), features: fmap.get(&(i as u16)).cloned().unwrap_or_default(), ..Default::default() };
                let mut subs: Vec<Subtable> = Vec::new();
                let mut push = |rules: Vec<Rule>, context: Option<Context>| {
                    let n = subs.len();
                    subs.push(Subtable { name: format!("{}-{n}", lnames[i]), rules, context, ..Default::default() });
                };
                match l.subtables() {
                    Ok(SubstitutionSubtables::Single(s)) => s.iter().flatten().for_each(|t| {
                        let rules = match t {
                            SingleSubst::Format1(f) => f.coverage().map_or(Vec::new(), |c| c.iter().filter_map(|g| Some(Rule::Single { glyph: name(g.to_u32())?, by: name((g.to_u32() as i32 + f.delta_glyph_id() as i32).rem_euclid(65536) as u32)? })).collect()),
                            SingleSubst::Format2(f) => f.coverage().map_or(Vec::new(), |c| c.iter().zip(f.substitute_glyph_ids()).filter_map(|(g, b)| Some(Rule::Single { glyph: name(g.to_u32())?, by: name(b.get().to_u32())? })).collect()),
                            _ => Vec::new(),
                        };
                        push(rules, None);
                    }),
                    Ok(SubstitutionSubtables::Multiple(s)) => s.iter().flatten().for_each(|t: MultipleSubst| {
                        // Format 2 is the 24-bit glyph id form FontForge does not read.
                        let MultipleSubst::Format1(t) = t else { return };
                        let rules = t.coverage().map_or(Vec::new(), |c| c.iter().zip(t.sequences().iter()).filter_map(|(g, seq)| Some(Rule::Multiple { glyph: name(g.to_u32())?, by: seq.ok()?.substitute_glyph_ids().iter().map(|b| name(b.get().to_u32())).collect::<Option<Vec<_>>>()? })).collect());
                        push(rules, None);
                    }),
                    Ok(SubstitutionSubtables::Alternate(s)) => s.iter().flatten().for_each(|t: AlternateSubst| {
                        // Format 2 is the 24-bit glyph id form FontForge does not read.
                        let AlternateSubst::Format1(t) = t else { return };
                        let rules = t.coverage().map_or(Vec::new(), |c| c.iter().zip(t.alternate_sets().iter()).filter_map(|(g, set)| Some(Rule::Alternate { glyph: name(g.to_u32())?, alternates: set.ok()?.alternate_glyph_ids().iter().filter_map(|b| name(b.get().to_u32())).collect() })).collect());
                        push(rules, None);
                    }),
                    Ok(SubstitutionSubtables::Ligature(s)) => s.iter().flatten().for_each(|t: LigatureSubst| {
                        // Format 2 is the 24-bit glyph id form FontForge does not read.
                        let LigatureSubst::Format1(t) = t else { return };
                        let mut rules = Vec::new();
                        if let Ok(c) = t.coverage() {
                            c.iter().zip(t.ligature_sets().iter()).for_each(|(first, set)| {
                                let Ok(set) = set else { return };
                                set.ligatures().iter().flatten().for_each(|lig| {
                                    let parts: Option<Vec<String>> = std::iter::once(first).chain(lig.component_glyph_ids().iter().map(|g| g.get().into())).map(|g| name(g.to_u32())).collect();
                                    if let (Some(glyph), Some(parts)) = (name(lig.ligature_glyph().to_u32()), parts) {
                                        rules.push(Rule::Ligature { glyph, parts });
                                    }
                                });
                            });
                        }
                        push(rules, None);
                    }),
                    Ok(SubstitutionSubtables::Contextual(s)) => s.iter().flatten().for_each(|t| {
                        let rule = context_rules(&t, names, &lnames).join(";\n");
                        push(Vec::new(), Some(Context { format: "coverage".into(), rule, ..Default::default() }));
                    }),
                    Ok(SubstitutionSubtables::ChainContextual(s)) => s.iter().flatten().for_each(|t| {
                        let rule = chain_rules(&t, names, &lnames).join(";\n");
                        push(Vec::new(), Some(Context { format: "coverage".into(), rule, ..Default::default() }));
                    }),
                    Ok(SubstitutionSubtables::Reverse(s)) => s.iter().flatten().for_each(|t| {
                        let ReverseChainSingleSubst::Format1(t) = t else { return };
                        let input = t.coverage().map(|c| glyphs(&c, names)).unwrap_or_default();
                        let subst: Vec<String> = t.substitute_glyph_ids().iter().filter_map(|g| name(g.get().to_u32())).collect();
                        let back: Vec<String> = t.backtrack_coverages().iter().flatten().map(|c| format!("[{}]", glyphs(&c, names).join(" "))).collect();
                        let ahead: Vec<String> = t.lookahead_coverages().iter().flatten().map(|c| format!("[{}]", glyphs(&c, names).join(" "))).collect();
                        let rule = format!("{} | [{}] => [{}] | {}", back.iter().rev().cloned().collect::<Vec<_>>().join(" "), input.join(" "), subst.join(" "), ahead.join(" "));
                        push(Vec::new(), Some(Context { format: "reversecoverage".into(), rule, ..Default::default() }));
                    }),
                    _ => {}
                }
                lk.subtables = subs;
                name_subtables(&mut lk);
                out.push(lk);
            }
        }
    }
    if let Ok(gpos) = font.gpos() {
        if let (Ok(list), Ok(scripts), Ok(features)) = (gpos.lookup_list(), gpos.script_list(), gpos.feature_list()) {
            let fmap = lookup_features(&scripts, &features);
            let kinds: Vec<&str> = list.lookups().iter().map(|l| match l.ok().and_then(|l| l.subtables().ok()) {
                Some(PositionSubtables::Single(_)) => "gpos_single",
                Some(PositionSubtables::Pair(_)) => "gpos_pair",
                Some(PositionSubtables::Cursive(_)) => "gpos_cursive",
                Some(PositionSubtables::MarkToBase(_)) => "gpos_mark2base",
                Some(PositionSubtables::MarkToLig(_)) => "gpos_mark2ligature",
                Some(PositionSubtables::MarkToMark(_)) => "gpos_mark2mark",
                Some(PositionSubtables::Contextual(_)) => "gpos_context",
                Some(PositionSubtables::ChainContextual(_)) => "gpos_contextchain",
                _ => "gpos_single",
            }).collect();
            let lnames: Vec<String> = kinds.iter().enumerate().map(|(i, k)| crate::lookups::lookup_name(k, fmap.get(&(i as u16)).map_or(&[][..], |v| v), i)).collect();
            for (i, l) in list.lookups().iter().enumerate() {
                let Ok(l): Result<PositionLookup, _> = l else { continue };
                let feats = fmap.get(&(i as u16)).cloned().unwrap_or_default();
                // The binary loader keeps kern/vkrn pairs in the font's kerning.
                let kerning = feats.iter().any(|(t, _)| t.trim() == "kern" || t.trim() == "vkrn");
                let vertical = feats.iter().any(|(t, _)| t.trim() == "vkrn");
                let mut lk = Lookup { name: lnames[i].clone(), kind: kinds[i].into(), flags: flags(l.lookup_flag(), l.mark_filtering_set()), features: feats, ..Default::default() };
                let mut subs: Vec<Subtable> = Vec::new();
                match l.subtables() {
                    Ok(PositionSubtables::Single(s)) => s.iter().flatten().for_each(|t| {
                        let rules: Vec<Rule> = match t {
                            SinglePos::Format1(f) => f.coverage().map_or(Vec::new(), |c| c.iter().filter_map(|g| Some(Rule::Position { glyph: name(g.to_u32())?, value: value(&f.value_record()) })).collect()),
                            SinglePos::Format2(f) => f.coverage().map_or(Vec::new(), |c| c.iter().zip(f.value_records().iter()).filter_map(|(g, v)| Some(Rule::Position { glyph: name(g.to_u32())?, value: value(&v.ok()?) })).collect()),
                            _ => Vec::new(),
                        };
                        let n = subs.len();
                        subs.push(Subtable { name: format!("{}-{n}", lnames[i]), rules, ..Default::default() });
                    }),
                    Ok(PositionSubtables::Pair(s)) => s.iter().flatten().for_each(|t| {
                        let mut rules = Vec::new();
                        if let PairPos::Format1(f) = &t {
                            if let Ok(cov) = f.coverage() {
                                cov.iter().zip(f.pair_sets().iter()).for_each(|(first, set)| {
                                    let (Some(g), Ok(set)) = (name(first.to_u32()), set) else { return };
                                    set.pair_value_records().iter().flatten().for_each(|rec| {
                                        if let Some(o) = name(rec.second_glyph().to_u32()) {
                                            rules.push(Rule::Pair { glyph: g.clone(), other: o, first: value(&rec.value_record1()), second: value(&rec.value_record2()) });
                                        }
                                    });
                                });
                            }
                        }
                        // Class pairs: class 0 of the first glyphs is the
                        // coverage's glyphs no class names.
                        let kern_class = match &t {
                            PairPos::Format2(f) => (|| {
                                let (cov, cd1, cd2) = (f.coverage().ok()?, f.class_def1().ok()?, f.class_def2().ok()?);
                                let members = |cd: &ClassDef, c: u32| -> Vec<String> { cd.iter().filter(|(_, k)| *k == c).filter_map(|(g, _)| name(g.to_u32())).collect() };
                                let named: std::collections::HashSet<u32> = cd1.iter().map(|(g, _)| g.to_u32()).collect();
                                let mut first: Vec<Vec<String>> = vec![cov.iter().filter(|g| !named.contains(&g.to_u32())).filter_map(|g| name(g.to_u32())).collect()];
                                first.extend((1..f.class1_count() as u32).map(|c| members(&cd1, c)));
                                let mut second = vec![Vec::new()];
                                second.extend((1..f.class2_count() as u32).map(|c| members(&cd2, c)));
                                let offsets = f.class1_records().iter().flat_map(|r| {
                                    r.ok().map(|r| r.class2_records().iter().map(|c2| c2.ok().map_or(0, |c2| { let v = value(c2.value_record1()); if vertical { v[3] } else { v[2] } })).collect::<Vec<_>>()).unwrap_or_default()
                                }).collect();
                                Some(crate::lookups::KernClass { first, second, offsets })
                            })(),
                            _ => None,
                        };
                        // FontForge keeps a subtable as kerning only when its
                        // value formats hold just the first glyph's advance
                        // (gposKernSubTable); any other format stays rules.
                        let (vf1, vf2) = match &t {
                            PairPos::Format1(f) => (f.value_format1().bits(), f.value_format2().bits()),
                            PairPos::Format2(f) => (f.value_format1().bits(), f.value_format2().bits()),
                            _ => (0, 0),
                        };
                        let plain = vf2 == 0 && [if vertical { 0x8 } else { 0x4 }, if vertical { 0x88 } else { 0x44 }].contains(&vf1);
                        let n = subs.len();
                        subs.push(Subtable { name: format!("{}-{n}", lnames[i]), rules, kern_class, kerning: kerning && plain, vertical, ..Default::default() });
                    }),
                    Ok(PositionSubtables::Contextual(s)) => s.iter().flatten().for_each(|t| {
                        let n = subs.len();
                        subs.push(Subtable { name: format!("{}-{n}", lnames[i]), context: Some(Context { format: "coverage".into(), rule: context_rules(&t, names, &lnames).join(";\n"), ..Default::default() }), ..Default::default() });
                    }),
                    Ok(PositionSubtables::ChainContextual(s)) => s.iter().flatten().for_each(|t| {
                        let n = subs.len();
                        subs.push(Subtable { name: format!("{}-{n}", lnames[i]), context: Some(Context { format: "coverage".into(), rule: chain_rules(&t, names, &lnames).join(";\n"), ..Default::default() }), ..Default::default() });
                    }),
                    // Mark and cursive attachment live in the glyphs' anchors.
                    Ok(other) => {
                        let n = match &other {
                            PositionSubtables::MarkToBase(s) => s.len(),
                            PositionSubtables::MarkToLig(s) => s.len(),
                            PositionSubtables::MarkToMark(s) => s.len(),
                            PositionSubtables::Cursive(s) => s.len(),
                            _ => 1,
                        };
                        (0..n).for_each(|n| subs.push(Subtable { name: format!("{}-{n}", lnames[i]), ..Default::default() }));
                    }
                    Err(_) => {}
                }
                lk.subtables = subs;
                name_subtables(&mut lk);
                out.push(lk);
            }
        }
    }
    out
}

/// Merges a feature file into the font's lookups, as FontForge's
/// mergeFeature (featurefile.c) does: the file is compiled on its own
/// against the font's glyphs, and each lookup it makes is added under the
/// name the file gives it. GDEF glyph classes become the glyphs' classes,
/// and mark filtering sets keep their class names. Other tables the file
/// sets (name, OS/2, hhea, BASE...) stay in the feature code.
pub fn merge_feature(font: &mut Font, fea: &str, ignore_invalid: bool) -> Result<(), String> {
    use fea_rs::compile::{NopFeatureProvider, NopVariationInfo, Opts};
    let first_error = |set: &fea_rs::DiagnosticSet| set.diagnostics().iter().find(|d| d.level == fea_rs::Level::Error).map(|d| d.message.text.clone());
    let text: std::sync::Arc<str> = fea.into();
    // Parsing needs the glyph names: a hyphenated name is otherwise read
    // as a range. Included files are read from disk.
    let parse = |glyph_map: &fea_rs::GlyphMap| {
        let root = text.clone();
        let resolver = move |p: &std::path::Path| -> Result<std::sync::Arc<str>, fea_rs::parse::SourceLoadError> {
            if p == std::path::Path::new("mergeFeature") {
                Ok(root.clone())
            } else {
                std::fs::read_to_string(p).map(Into::into).map_err(|e| fea_rs::parse::SourceLoadError::new(p.to_path_buf(), e))
            }
        };
        fea_rs::parse::parse_root("mergeFeature".into(), Some(glyph_map), Box::new(resolver)).map_err(|e| e.to_string())
    };
    // With ignore_invalid, glyphs the font lacks get placeholder ids past
    // its own, and rules using them are dropped when read back.
    let mut glyph_names: Vec<String> = font.glyphs.iter().map(|g| g.name.clone()).collect();
    let (tree, validation) = loop {
        let glyph_map = fea_rs::GlyphMap::new(glyph_names.iter().map(String::as_str)).map_err(|_| "glyph names repeat".to_string())?;
        let (tree, diags) = parse(&glyph_map)?;
        if let Some(e) = first_error(&diags) {
            return Err(e);
        }
        let validation = fea_rs::compile::validate::<NopVariationInfo>(&tree, &glyph_map, None);
        let missing: Vec<String> = validation
            .diagnostics()
            .iter()
            .filter(|d| d.level == fea_rs::Level::Error && d.message.text.contains("not in font"))
            .filter_map(|d| text.get(d.message.span.range()).map(|t| t.trim_start_matches('\\').to_string()))
            .filter(|n| !glyph_names.contains(n))
            .collect();
        if !ignore_invalid || missing.is_empty() {
            break (tree, validation);
        }
        missing.into_iter().for_each(|n| {
            if !glyph_names.contains(&n) {
                glyph_names.push(n);
            }
        });
    };
    if let Some(e) = first_error(&validation) {
        return Err(e);
    }
    let glyph_map = fea_rs::GlyphMap::new(glyph_names.iter().map(String::as_str)).map_err(|_| "glyph names repeat".to_string())?;
    // fea-rs panics on some trees it validated; that is a failed merge.
    let compiled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fea_rs::compile::compile::<NopVariationInfo, NopFeatureProvider>(&tree, &glyph_map, None, None, Opts::new().compile_debg(true))));
    let (compilation, _) = compiled.map_err(|_| "feature file failed to compile".to_string())?.map_err(|e| first_error(&e).unwrap_or_else(|| "feature file failed to compile".into()))?;
    let debg = compilation.debg.clone().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let bytes = compilation.to_binary(&glyph_map).map_err(|e| e.to_string())?;
    let built = FontRef::new(&bytes).map_err(|e| e.to_string())?;
    let names: Vec<String> = font.glyphs.iter().map(|g| g.name.clone()).collect();
    let mut merged = lookups(&built, &names);
    // Lookup names from the Debg table: {"GSUB": {"0": [loc, name, null]}}.
    let debug_name = |table: &str, index: usize| -> Option<String> {
        let start = debg.find(&format!("\"{table}\":{{"))?;
        let section = &debg[start..];
        let section = &section[..section.find('}').unwrap_or(section.len())];
        let key = format!("\"{index}\":[\"");
        let entry = &section[section.find(&key)? + key.len()..];
        // Past the quoted location, then the name or null.
        let name = entry[entry.find("\",")? + 2..].strip_prefix('"')?;
        name.find('"').map(|e| name[..e].to_string())
    };
    let gsub_count = merged.iter().filter(|l| !l.is_gpos()).count();
    // GDEF mark filtering sets by index, named after the classes the file
    // uses them with, in the order it first does.
    let mut set_names: Vec<String> = Vec::new();
    fea.split("UseMarkFilteringSet").skip(1).filter_map(|r| r.trim_start().strip_prefix('@')).map(|r| r.split(|c: char| c == ';' || c.is_whitespace()).next().unwrap_or("").to_string()).for_each(|n| {
        if !set_names.contains(&n) {
            set_names.push(n);
        }
    });
    let gdef = built.gdef().ok();
    let set_glyphs = |i: usize| -> Vec<String> {
        gdef.as_ref().and_then(|g| g.mark_glyph_sets_def()).and_then(|m| m.ok()).and_then(|m| m.coverages().get(i).ok()).map(|c| glyphs(&c, &names)).unwrap_or_default()
    };
    let existing: std::collections::HashSet<String> = font.lookups.iter().map(|l| l.name.clone()).collect();
    let mut sets = crate::lookups::mark_sets(font);
    let mut renamed: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    merged.iter_mut().enumerate().for_each(|(i, lk)| {
        let (table, index) = if i < gsub_count { ("GSUB", i) } else { ("GPOS", i - gsub_count) };
        let before = lk.name.clone();
        if let Some(n) = debug_name(table, index) {
            lk.name = n;
        } else if existing.contains(&lk.name) {
            lk.name = format!("{}-{}", lk.name, existing.len() + i);
        }
        lk.flags.iter_mut().for_each(|f| {
            let Some(k) = f.strip_prefix("MarkSet-").and_then(|k| k.parse::<usize>().ok()) else { return };
            let name = set_names.get(k).cloned().unwrap_or_else(|| f.clone());
            if !sets.iter().any(|(n, _)| *n == name) {
                sets.push((name.clone(), set_glyphs(k)));
            }
            *f = name;
        });
        renamed.insert(before, lk.name.clone());
        // The font's kerning does not hold the file's pairs.
        lk.subtables.iter_mut().for_each(|s| s.kerning = false);
        name_subtables(lk);
    });
    // Contextual rules call lookups by the names they were read with.
    merged.iter_mut().flat_map(|lk| lk.subtables.iter_mut()).filter_map(|s| s.context.as_mut()).for_each(|c| {
        let mut out = String::new();
        let mut rest = c.rule.as_str();
        while let Some(at) = rest.find("@<") {
            let Some(end) = rest[at..].find('>') else { break };
            let name = &rest[at + 2..at + end];
            out += &format!("{}@<{}>", &rest[..at], renamed.get(name).map_or(name, String::as_str));
            rest = &rest[at + end + 1..];
        }
        c.rule = out + rest;
    });
    if !sets.is_empty() {
        let list = sets.iter().map(|(n, g)| plist::Value::Array(vec![plist::Value::String(n.clone()), plist::Value::Array(g.iter().cloned().map(plist::Value::String).collect())])).collect();
        font.extra.lib.insert(format!("{}markSets", crate::ufo::ATTR_PREFIX), plist::Value::Array(list));
    }
    // GDEF glyph classes become the glyphs' classes.
    if let Some(cd) = gdef.as_ref().and_then(|g| g.glyph_class_def()).and_then(|c| c.ok()) {
        let mut cats = font.extra.lib.get("public.openTypeCategories").and_then(|v| v.as_dictionary().cloned()).unwrap_or_default();
        cd.iter().for_each(|(g, c)| {
            let kind = match c {
                1 => "base",
                2 => "ligature",
                3 => "mark",
                4 => "component",
                _ => return,
            };
            if let Some(n) = names.get(g.to_u32() as usize) {
                cats.insert(n.clone(), plist::Value::String(kind.into()));
            }
        });
        font.extra.lib.insert("public.openTypeCategories".into(), plist::Value::Dictionary(cats));
    }
    // GSUB lookups go after the font's GSUB lookups, GPOS after its GPOS.
    let (gsub, gpos): (Vec<Lookup>, Vec<Lookup>) = merged.into_iter().partition(|l| !l.is_gpos());
    let at = font.lookups.iter().rposition(|l| !l.is_gpos()).map_or(0, |i| i + 1);
    font.lookups.splice(at..at, gsub);
    font.lookups.extend(gpos);
    // Table blocks other than GDEF are left for the compiler.
    let tables: String = fea
        .split("table ")
        .skip(1)
        .filter_map(|r| {
            let tag = r.split_whitespace().next()?;
            let end = r.find(&format!("}} {tag};"))? + tag.len() + 3;
            (tag != "GDEF").then(|| format!("table {}\n", &r[..end]))
        })
        .collect();
    if !tables.is_empty() {
        font.features = format!("{}{tables}", crate::lookups::strip(&font.features));
    }
    crate::lookups::sync(font);
    Ok(())
}

/// The glyphs a face of a TrueType collection uses, which are all
/// FontForge reads of it (readttfglyphs without of_all_glyphs_in_ttc):
/// every glyph a cmap maps or a variation sequence names, every glyph of
/// a GSUB single, multiple, alternate or ligature rule, the replacements
/// of reverse chaining rules, and MATH variants and parts. AAT outputs and
/// references are added by the caller.
pub fn ttc_glyphs_in_use(font: &FontRef, count: usize) -> Vec<bool> {
    let mut used = vec![false; count];
    let mut mark = |g: u32| {
        if let Some(u) = used.get_mut(g as usize) {
            *u = true;
        }
    };
    if let Ok(cmap) = font.cmap() {
        cmap.encoding_records().iter().filter_map(|r| r.subtable(cmap.offset_data()).ok()).for_each(|t| match &t {
            read_fonts::tables::cmap::CmapSubtable::Format14(f) => f.var_selector().iter().for_each(|vs| {
                if let Some(Ok(n)) = vs.non_default_uvs(f.offset_data()) {
                    n.uvs_mapping().iter().for_each(|m| mark(u32::from(m.glyph_id())));
                }
            }),
            // Format 4's closing 0xFFFF segment is passed over.
            read_fonts::tables::cmap::CmapSubtable::Format4(_) => t.iter().filter(|(c, _)| *c != 0xffff).for_each(|(_, g)| mark(g.to_u32())),
            _ => t.iter().for_each(|(_, g)| mark(g.to_u32())),
        });
    }
    if let Ok(list) = font.gsub().and_then(|g| g.lookup_list()) {
        list.lookups().iter().flatten().for_each(|l| match l.subtables() {
            Ok(SubstitutionSubtables::Single(s)) => s.iter().flatten().for_each(|t| match t {
                SingleSubst::Format1(f) => f.coverage().iter().flat_map(|c| c.iter()).for_each(|g| {
                    mark(g.to_u32());
                    mark((g.to_u32() as i32 + f.delta_glyph_id() as i32).rem_euclid(65536) as u32);
                }),
                SingleSubst::Format2(f) => {
                    f.coverage().iter().flat_map(|c| c.iter()).for_each(|g| mark(g.to_u32()));
                    f.substitute_glyph_ids().iter().for_each(|g| mark(g.get().to_u32()));
                }
                // The 24-bit glyph id forms FontForge does not read.
                _ => {}
            }),
            Ok(SubstitutionSubtables::Multiple(s)) => s.iter().flatten().for_each(|t| {
                let MultipleSubst::Format1(t) = t else { return };
                t.coverage().iter().flat_map(|c| c.iter()).zip(t.sequences().iter()).for_each(|(g, seq)| {
                    mark(g.to_u32());
                    seq.iter().flat_map(|q| q.substitute_glyph_ids().iter()).for_each(|b| mark(b.get().to_u32()));
                });
            }),
            Ok(SubstitutionSubtables::Alternate(s)) => s.iter().flatten().for_each(|t| {
                let AlternateSubst::Format1(t) = t else { return };
                t.coverage().iter().flat_map(|c| c.iter()).zip(t.alternate_sets().iter()).for_each(|(g, set)| {
                    mark(g.to_u32());
                    set.iter().flat_map(|q| q.alternate_glyph_ids().iter()).for_each(|b| mark(b.get().to_u32()));
                });
            }),
            Ok(SubstitutionSubtables::Ligature(s)) => s.iter().flatten().for_each(|t| {
                let LigatureSubst::Format1(t) = t else { return };
                t.coverage().iter().flat_map(|c| c.iter()).zip(t.ligature_sets().iter()).for_each(|(first, set)| {
                    set.iter().flat_map(|q| q.ligatures().iter().flatten()).for_each(|lig| {
                        mark(lig.ligature_glyph().to_u32());
                        mark(first.to_u32());
                        lig.component_glyph_ids().iter().for_each(|g| mark(g.get().to_u32()));
                    })
                });
            }),
            Ok(SubstitutionSubtables::Reverse(s)) => s.iter().flatten().for_each(|t| {
                let ReverseChainSingleSubst::Format1(t) = t else { return };
                t.substitute_glyph_ids().iter().for_each(|g| mark(g.get().to_u32()));
            }),
            _ => {}
        });
    }
    if let Ok(math) = font.math() {
        if let Ok(v) = math.math_variants() {
            let constructions = v.vert_glyph_constructions().iter().chain(v.horiz_glyph_constructions().iter());
            constructions.flatten().for_each(|c| {
                c.math_glyph_variant_records().iter().for_each(|r| mark(r.variant_glyph().to_u32()));
                if let Some(Ok(a)) = c.glyph_assembly() {
                    a.part_records().iter().for_each(|p| mark(p.glyph_id().to_u32()));
                }
            });
        }
    }
    used
}
