//! Apple Advanced Typography tables as FontForge reads them
//! (parsettfatt.c, with the naming of macenc.c and lookups.c): the `feat`
//! table's feature and setting names, the `mort`/`morx` metamorphosis
//! chains (rearrangement, contextual, ligature, noncontextual and
//! insertion subtables), `prop` mirroring, `lcar` ligature carets, `opbd`
//! optical bounds and the `kern` table (pairs, classes and state
//! machines), as lookups in FontForge's model. Out-of-range glyph ids the
//! metamorphosis subtables use become "Out-Of-Range-GID-N" glyphs.

use std::collections::{HashMap, HashSet};

use crate::lookups::{KernClass, Lookup, Rule, StateMachine, Subtable, Transition};

/// The glyph a substitution to glyph 0xffff makes (MAC_DELETED_GLYPH_NAME).
const DELETED: &str = "<Delete>";
/// Ligature components a state machine can stack (MAX_LIG_COMP).
const MAX_LIG_COMP: usize = 16;

/// FontForge's built-in Apple feature and setting names (`fs_features`
/// in macenc.c), in English.
const DEFAULT_FEATURES: &[(u16, &str, &[(u16, &str)])] = &[
    (0, "All Typographic Features", &[(0, "All Type Features")]),
    (1, "Ligatures", &[(0, "Required Ligatures"), (2, "Common Ligatures"), (4, "Rare Ligatures"), (6, "Logo Ligatures"), (8, "Rebus Ligatures"), (10, "Diphthong Ligatures"), (12, "Squared Ligatures"), (14, "Abbreviated Squared Ligatures")]),
    (2, "Cursive connection", &[(0, "Unconnected"), (1, "Partially connected"), (2, "Cursive")]),
    (3, "Letter Case", &[(0, "Upper & Lower Case"), (1, "All Capitals"), (2, "All Lower Case"), (3, "Small Caps"), (4, "Initial Caps"), (5, "Initial and Small Caps")]),
    (4, "Vertical Substitution", &[(0, "Vertical Substitution"), (1, "No Vertical Substitution")]),
    (5, "Linguistic Rearrangement", &[(0, "Linguistic Rearrangement"), (1, "No Linguistic Rearrangement")]),
    (6, "Number Spacing", &[(0, "Monospaced Numbers"), (1, "Proportional Numbers")]),
    (8, "Smart Swashes", &[(0, "Word Initial Swashes"), (2, "Word Final Swashes"), (4, "Line Initial Swashes"), (6, "Line Final Swashes"), (8, "Non-Final Swashes")]),
    (9, "Diacritics", &[(0, "Show Diacritics"), (1, "Hide Diacritics"), (2, "Decompose Diacritics")]),
    (10, "Vertical Position", &[(0, "Normal Vertical Position"), (1, "Superiors"), (2, "Inferiors"), (3, "Ordinals")]),
    (11, "Fractions", &[(0, "No Fractions"), (1, "Vertical Fractions"), (2, "Diagonal Fractions")]),
    (13, "Overlapping Characters", &[(0, "Prevent Overlap"), (1, "Allow Overlap")]),
    (14, "Typographic Extras", &[(0, "Hyphens to Em-dash"), (2, "Hyphen to En-dash"), (4, "Unslashed Zero"), (6, "Form Interrobang"), (8, "Smart Quotes"), (10, "Periods to Ellipsis")]),
    (15, "Mathematical Extras", &[(0, "Hyphen to Minus"), (2, "Asterisk to Multiply"), (4, "Slash to Divide"), (6, "Inequality Ligatures"), (8, "Exponents")]),
    (16, "Ornament Sets", &[(0, "No Ornaments"), (1, "Dingbats"), (2, "Pi Characters"), (3, "Fleurons"), (4, "Decorative Borders"), (5, "International Symbols"), (6, "Math Symbols")]),
    (17, "Character Alternates", &[(0, "No Alternates"), (1, "Alternate Characters"), (2, "Other Alternates")]),
    (18, "Design Complexity", &[(0, "Design Level 1"), (1, "Design Level 2"), (2, "Design Level 3"), (3, "Design Level 4"), (4, "Design Level 5")]),
    (19, "Style Options", &[(0, "No Style Options"), (1, "Display Text"), (2, "Engraved Text"), (3, "Illuminated Caps"), (4, "Titling Caps"), (5, "Tall Caps")]),
    (20, "Character Shape", &[(0, "Traditional"), (1, "Simplified"), (2, "jis 1978"), (3, "jis 1983"), (4, "jis 1990"), (5, "Traditional Alt 1"), (6, "Traditional Alt 2"), (7, "Traditional Alt 3"), (8, "Traditional Alt 4"), (9, "Traditional Alt 5"), (10, "Expert")]),
    (21, "Number Case", &[(0, "Lower Case Numbers"), (1, "Upper Case Numbers")]),
    (22, "Text Spacing", &[(0, "Proportional"), (1, "Monospace"), (2, "Half-Width")]),
    (23, "Transliteration", &[(0, "No Transliteration"), (1, "Hanja To Hangul"), (2, "Hiragana to Katakana"), (3, "Katakana to Hiragana"), (4, "Katakana to Roman"), (5, "Roman to Hiragana"), (6, "Roman to Katakana"), (7, "Hanja To Hangul Alt 1"), (8, "Hanja To Hangul Alt 2"), (9, "Hanja To Hangul Alt 3")]),
    (24, "Annotation", &[(0, "No Annotation"), (1, "Box Annotation"), (2, "Rounded Box Annotation"), (3, "Circle Annotation"), (4, "Inverted Circle Annotation"), (5, "Parenthesized Annotation"), (6, "Period Annotation"), (7, "Roman Numeral Annotation"), (8, "Diamond Annotation")]),
    (25, "Kana Spacing", &[(0, "Full-Width"), (1, "Proportional")]),
    (26, "Ideographic Spacing", &[(0, "Full-Width"), (1, "Proportional")]),
    (27, "Unicode Decomposition", &[(0, "Canonical Decomposition")]),
    (103, "CJK Roman Spacing", &[(0, "Half-Width"), (1, "Proportional"), (2, "Default"), (3, "Full-Width")]),
];

/// Apple feature settings FontForge maps to OpenType tags
/// (`macfeat_otftag`); the first match wins.
const MAC_OT: &[(u16, u16, &str)] = &[
    (1, 0, "rlig"), (1, 2, "liga"), (1, 4, "dlig"), (2, 2, "isol"), (2, 2, "calt"), (3, 3, "smcp"), (4, 0, "vrt2"), (6, 0, "tnum"), (10, 1, "sups"), (10, 2, "subs"),
    (11, 1, "afrc"), (11, 2, "frac"), (16, 1, "ornm"), (20, 0, "trad"), (20, 1, "smpl"), (20, 2, "jp78"), (20, 3, "jp83"), (20, 4, "jp90"), (21, 0, "onum"), (22, 0, "pwid"),
    (22, 1, "fwid"), (22, 2, "hwid"), (25, 0, "fwid"), (25, 1, "pkna"), (26, 0, "fwid"), (26, 1, "pwid"), (103, 0, "hwid"), (103, 1, "pwid"), (103, 3, "fwid"),
];

/// The feature and setting of an Apple feature tag written `<1,2>`.
pub fn parse_mac_tag(tag: &str) -> Option<(u16, u16)> {
    let (f, s) = tag.strip_prefix('<')?.strip_suffix('>')?.split_once(',')?;
    Some((f.trim().parse().ok()?, s.trim().parse().ok()?))
}

/// FontForge's built-in name for an Apple feature setting.
pub fn default_setting_name(feature: u16, setting: u16) -> Option<String> {
    DEFAULT_FEATURES.iter().find(|f| f.0 == feature)?.2.iter().find(|s| s.0 == setting).map(|s| s.1.to_string())
}

/// `MacFeatureToOTTag`.
fn mac_to_ot(feature: u16, setting: u16) -> Option<&'static str> {
    MAC_OT.iter().find(|m| m.0 == feature && m.1 == setting).map(|m| m.2)
}

fn tag_u32(t: &str) -> u32 {
    let b = t.as_bytes();
    (0..4).fold(0, |v, i| (v << 8) | u32::from(*b.get(i).unwrap_or(&b' ')))
}

/// A file read the way FontForge reads it: big-endian values, -1 once the
/// end is passed (`getushort`, `getlong`).
pub(crate) struct Cur<'a> {
    pub(crate) d: &'a [u8],
    pub(crate) pos: i64,
    pub(crate) eof: bool,
}

impl Cur<'_> {
    pub(crate) fn seek(&mut self, pos: i64) {
        self.pos = pos;
        self.eof = false;
    }
    pub(crate) fn byte(&mut self) -> i64 {
        let v = match usize::try_from(self.pos).ok().and_then(|p| self.d.get(p)) {
            Some(b) => i64::from(*b),
            None => {
                self.eof |= self.pos >= self.d.len() as i64;
                -1
            }
        };
        self.pos += 1;
        v
    }
    pub(crate) fn u16(&mut self) -> i64 {
        let (a, b) = (self.byte(), self.byte());
        if b < 0 { -1 } else { (a << 8) | b }
    }
    /// `getlong`: a signed 32-bit value.
    pub(crate) fn u32(&mut self) -> i64 {
        let v = [self.byte(), self.byte(), self.byte(), self.byte()];
        if v[3] < 0 { -1 } else { i64::from((((v[0] as u32) << 24) | ((v[1] as u32) << 16) | ((v[2] as u32) << 8) | v[3] as u32) as i32) }
    }
}

/// `memushort`: 0 outside the data.
fn mem16(d: &[u8], off: i64) -> i64 {
    match usize::try_from(off).ok().filter(|o| o + 1 < d.len()) {
        Some(o) => i64::from(u16::from_be_bytes([d[o], d[o + 1]])),
        None => 0,
    }
}

/// `memlong`: 0 outside the data.
fn mem32(d: &[u8], off: i64) -> u32 {
    match usize::try_from(off).ok().filter(|o| o + 3 < d.len()) {
        Some(o) => u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]),
        None => 0,
    }
}

/// A Mac string in a `name` record (`MacStrToUtf8`), up to its first NUL.
pub(crate) fn mac_string(bytes: &[u8], enc: i64) -> String {
    let bytes = bytes.split(|b| *b == 0).next().unwrap_or_default();
    codec_for(enc).decode_without_bom_handling(bytes).0.into_owned()
}

/// The reverse of [`mac_string`], for writing a Mac name record back out.
pub(crate) fn mac_encode(s: &str, enc: u16) -> Vec<u8> {
    codec_for(i64::from(enc)).encode(s).0.into_owned()
}

fn codec_for(enc: i64) -> &'static encoding_rs::Encoding {
    match enc {
        1 => encoding_rs::SHIFT_JIS,
        2 => encoding_rs::BIG5,
        3 => encoding_rs::EUC_KR,
        25 => encoding_rs::GBK,
        7 => encoding_rs::X_MAC_CYRILLIC,
        _ => encoding_rs::MACINTOSH,
    }
}

/// A font's own Apple feature (`MacFeat`): names as (Mac language, text)
/// in file order.
struct MacFeat {
    feature: u16,
    strid: u16,
    names: Vec<(i64, String)>,
    settings: Vec<MacSetting>,
}

struct MacSetting {
    setting: u16,
    strid: u16,
    names: Vec<(i64, String)>,
}

/// `PickNameFromMacName` in an English locale.
fn pick(names: &[(i64, String)]) -> Option<String> {
    names.iter().find(|(l, _)| *l == 0).or(names.first()).map(|(_, n)| n.clone())
}

/// `FindMacSettingName`: the font's name for the setting, else FontForge's.
fn setting_name(feats: &[MacFeat], feature: u16, setting: u16) -> Option<String> {
    let own = feats.iter().find(|f| f.feature == feature).and_then(|f| f.settings.iter().find(|s| s.setting == setting)).filter(|s| !s.names.is_empty());
    match own {
        Some(s) => pick(&s.names),
        None => default_setting_name(feature, setting),
    }
}

/// `readmacfeaturemap`, then the names `MacFeatureAdd` gives the
/// features and settings from the `name` table's Mac records.
fn read_feat(c: &mut Cur, feat: i64, name: Option<i64>) -> Vec<MacFeat> {
    let mut feats: Vec<MacFeat> = Vec::new();
    c.seek(feat);
    c.u32();
    let count = c.u16();
    c.u16();
    c.u32();
    if c.eof {
        return feats;
    }
    let mut at: Vec<(i64, i64)> = Vec::new();
    'read: {
        for _ in 0..count.max(0) {
            let feature = c.u16() as u16;
            let n = c.u16();
            let off = c.u32();
            c.u16();
            let strid = c.u16() as u16;
            feats.push(MacFeat { feature, strid, names: Vec::new(), settings: Vec::new() });
            at.push((n, off));
            if c.eof {
                break 'read;
            }
        }
        for (f, (n, off)) in at.iter().enumerate() {
            c.seek(feat + off);
            for _ in 0..(*n).max(0) {
                let (setting, strid) = (c.u16() as u16, c.u16() as u16);
                feats[f].settings.push(MacSetting { setting, strid, names: Vec::new() });
                if c.eof {
                    break 'read;
                }
            }
        }
    }
    let Some(name) = name.filter(|_| !feats.is_empty()) else { return feats };
    c.seek(name);
    c.u16();
    let count = c.u16();
    let strings = name + c.u16();
    for _ in 0..count.max(0) {
        let (platform, enc, lang, id, len, off) = (c.u16(), c.u16(), c.u16(), c.u16(), c.u16(), c.u16());
        if platform != 1 || id < 256 {
            continue;
        }
        let start = (strings + off).max(0) as usize;
        let text = mac_string(c.d.get(start..(start + len.max(0) as usize).min(c.d.len())).unwrap_or_default(), enc);
        let id = id as u16;
        for f in feats.iter_mut() {
            if f.strid == id {
                f.names.push((lang, text));
                break;
            }
            if let Some(s) = f.settings.iter_mut().find(|s| s.strid == id) {
                s.names.push((lang, text));
                break;
            }
        }
    }
    feats
}

/// A feature of a lookup being read: its tag (Apple ones `feature << 16 |
/// setting`) and the scripts in the order they were added (FontForge
/// prepends them).
struct Feat {
    tag: u32,
    mac: bool,
    scripts: Vec<&'static str>,
}

impl Feat {
    fn tag(&self) -> String {
        if self.mac { format!("<{},{}>", self.tag >> 16, self.tag & 0xffff) } else { self.tag.to_be_bytes().iter().map(|b| char::from(*b)).collect() }
    }
}

/// A lookup being read.
#[derive(Default)]
struct Lk {
    kind: &'static str,
    gpos: bool,
    features: Vec<Feat>,
    index: usize,
    name: String,
    subtable: String,
    rules: Vec<Rule>,
    state_machine: Option<StateMachine>,
    kern_class: Option<KernClass>,
    kerning: bool,
    vertical: bool,
    /// The reader's count when each rule was added.
    created: Vec<u32>,
}

/// A lookup: in GPOS or GSUB, and its place in that list.
type Handle = (bool, usize);

/// A `mort`/`morx` state table (`struct statetable`).
struct StateTable {
    nclasses: i64,
    nstates: i64,
    state_offset: i64,
    entry_size: i64,
    first_glyph: i64,
    nglyphs: i64,
    /// `mort` classes from `first_glyph`, `morx` classes of every glyph id.
    classes: Vec<u16>,
    states: Vec<u16>,
    transitions: Vec<u8>,
    extra_offsets: [i64; 3],
}

#[derive(Clone, Copy, PartialEq)]
enum Asm {
    Indic,
    Context,
    Insert,
    Kern,
}

/// What a lookup table (`readttf_applelookup`) hands its reader.
enum Apply {
    /// One value per glyph of the range, at the file position.
    Values(i64, i64),
    /// One value for every glyph of the range.
    Value(i64, i64),
    /// The range takes the default value.
    Default(i64, i64),
}

/// The AAT tables' share of a font's FontForge model.
#[derive(Default)]
pub(crate) struct Aat {
    /// Lookups added after the font's GSUB lookups, then after its GPOS ones.
    pub gsub: Vec<Lookup>,
    pub gpos: Vec<Lookup>,
    /// Glyphs added after the font's own for out-of-range glyph ids.
    pub placeholders: Vec<String>,
    /// Ligature carets (`lcar`) by glyph.
    pub carets: Vec<(usize, Vec<i32>)>,
    /// The `kern` table's pairs (left, right, value, vertical), when
    /// FontForge reads that table.
    pub kern_pairs: Option<Vec<(String, String, i32, bool)>>,
    /// The horizontal baselines a `bsln` table gives, when the font has
    /// no `BASE` table (readttfbsln).
    pub base: Option<crate::tables::BaseAxis>,
    /// Single substitutions (subtable, glyph, by) of a `prop` lookup that
    /// reading GSUB then dropped from the font's list: FontForge's glyphs
    /// keep them all the same.
    pub orphans: Vec<(String, String, String)>,
}

struct Reader<'a> {
    c: Cur<'a>,
    names: &'a [String],
    scripts: Vec<&'static str>,
    n: usize,
    feats: Vec<MacFeat>,
    ot: &'a [Lookup],
    has_gsub: bool,
    /// Rules made so far.
    made: u32,
    /// Which of the font's glyphs were read: a collection face reads only
    /// those it uses, and FontForge passes over the others (NULL chars).
    present: Vec<bool>,
    lists: [Vec<Lk>; 2],
    bases: [usize; 2],
    bad: Vec<i64>,
    /// `mort_subs_lookup`: the lookup substitutions go to.
    cur: Option<Handle>,
    mort_feat: u16,
    mort_setting: u16,
    out: Aat,
}

impl Reader<'_> {
    fn lk(&mut self, h: Handle) -> &mut Lk {
        &mut self.lists[usize::from(h.0)][h.1]
    }

    /// `OTLAppend`: the lookup's index is its place in the whole list.
    fn append(&mut self, gpos: bool, mut lk: Lk) -> Handle {
        let list = &mut self.lists[usize::from(gpos)];
        lk.index = self.bases[usize::from(gpos)] + list.len();
        lk.gpos = gpos;
        list.push(lk);
        (gpos, list.len() - 1)
    }

    /// `NewMacLookup`.
    fn new_mac_lookup(&mut self, gpos: bool) -> Handle {
        let feature = if gpos { Feat { tag: tag_u32("kern"), mac: false, scripts: Vec::new() } } else { Feat { tag: (u32::from(self.mort_feat) << 16) | u32::from(self.mort_setting), mac: true, scripts: Vec::new() } };
        self.append(gpos, Lk { kind: if gpos { "kern_statemachine" } else { "morx_context" }, features: vec![feature], ..Default::default() })
    }

    /// Adds a rule, numbered in the order rules are made.
    fn push_rule(&mut self, h: Handle, rule: Rule) {
        let n = self.made;
        self.made += 1;
        let lk = self.lk(h);
        lk.rules.push(rule);
        lk.created.push(n);
    }

    /// `NewMacSubsLookup`: the `index`th lookup a state machine nests.
    fn nested(&mut self, parent: Handle, index: usize, subs: &mut HashMap<usize, Handle>) -> Handle {
        if let Some(h) = subs.get(&index) {
            return *h;
        }
        let name = format!("{} nested-substitutions {index}", self.lk(parent).name);
        let h = self.append(false, Lk { kind: "gsub_single", subtable: format!("{name} subtable"), name, ..Default::default() });
        subs.insert(index, h);
        h
    }

    /// `InfoNameOTLookup`: NameOTLookup with the font's Apple names.
    fn name(&mut self, h: Handle) {
        let lk = &self.lists[usize::from(h.0)][h.1];
        let features: Vec<(String, Vec<(String, Vec<String>)>)> = lk.features.iter().map(|f| (f.tag(), f.scripts.iter().rev().map(|s| (s.to_string(), vec!["dflt".to_string()])).collect())).collect();
        let feats = &self.feats;
        let name = crate::lookups::lookup_name_with(lk.kind, &features, lk.index, &|f, s| setting_name(feats, f, s));
        let lk = self.lk(h);
        lk.subtable = format!("{name} subtable");
        lk.name = name;
    }

    fn glyph_name(&self, g: usize) -> String {
        match g.checked_sub(self.n) {
            Some(b) => format!("Out-Of-Range-GID-{}", self.bad[b]),
            None => self.names[g].clone(),
        }
    }

    fn script(&self, g: usize) -> &'static str {
        if g < self.n { self.scripts[g] } else { crate::lookups::glyph_script(&self.glyph_name(g), None) }
    }

    /// `FListsAppendScriptLang` with the glyph's script and `dflt`.
    fn tag_script(&mut self, h: Handle, g: usize) {
        if !self.read_glyph(g) {
            return;
        }
        let script = self.script(g);
        self.lk(h).features.iter_mut().filter(|f| !f.scripts.contains(&script)).for_each(|f| f.scripts.push(script));
    }

    /// Whether glyph `g` was read (placeholders past the font always are).
    fn read_glyph(&self, g: usize) -> bool {
        self.present.get(g).copied().unwrap_or(true)
    }

    /// `CreateBadGid`: the placeholder glyph for an out-of-range id.
    fn bad_gid(&mut self, gid: i64) -> Option<usize> {
        if !(0..0xffff).contains(&gid) {
            return None;
        }
        let at = match self.bad.iter().position(|b| *b == gid) {
            Some(i) => i,
            None => {
                self.bad.push(gid);
                self.bad.len() - 1
            }
        };
        Some(self.n + at)
    }

    /// `TTF_SetMortSubs`.
    fn mort_subs(&mut self, gnum: i64, gsubs: i64) {
        if gsubs == 0 {
            return;
        }
        let sc = if gnum < 0 || gnum >= self.n as i64 { self.bad_gid(gnum) } else { Some(gnum as usize) };
        let ssc = if gsubs < 0 || (gsubs >= self.n as i64 && gsubs != 0xffff) { self.bad_gid(gsubs) } else if gsubs != 0xffff { Some(gsubs as usize) } else { None };
        let (Some(sc), Some(h)) = (sc, self.cur) else { return };
        if !self.read_glyph(sc) || ssc.is_some_and(|g| !self.read_glyph(g)) {
            return;
        }
        if gsubs != 0xffff && ssc.is_none() {
            return;
        }
        self.tag_script(h, sc);
        let rule = Rule::Single { glyph: self.glyph_name(sc), by: ssc.map_or_else(|| DELETED.to_string(), |g| self.glyph_name(g)) };
        self.push_rule(h, rule);
    }

    /// `readttf_applelookup`: the file is at the lookup table.
    fn apple_lookup(&mut self, allow_oob: bool, with_default: bool, f: &mut dyn FnMut(&mut Self, Apply)) {
        let base = self.c.pos;
        let n = self.n as i64;
        let bad = |first: i64, last: i64| last < first || last >= 0xffff || (!allow_oob && last >= n);
        match self.c.u16() {
            0 => f(self, Apply::Values(0, n - 1)),
            format @ (2 | 4) => {
                self.c.u16();
                let cnt = self.c.u16();
                (0..3).for_each(|_| {
                    self.c.u16();
                });
                let mut prev = 0;
                for _ in 0..cnt.max(0) {
                    let (last, first) = (self.c.u16(), self.c.u16());
                    if format == 4 {
                        let data = self.c.u16();
                        if bad(first, last) {
                            continue;
                        }
                        let here = self.c.pos;
                        if with_default {
                            f(self, Apply::Default(prev, first - 1));
                        }
                        self.c.seek(base + data);
                        f(self, Apply::Values(first, last));
                        self.c.seek(here);
                    } else {
                        // A bad segment's value is not read (FontForge's way).
                        if bad(first, last) {
                            continue;
                        }
                        if with_default {
                            f(self, Apply::Default(prev, first - 1));
                        }
                        f(self, Apply::Value(first, last));
                    }
                    prev = last + 1;
                }
            }
            6 => {
                self.c.u16();
                let cnt = self.c.u16();
                (0..3).for_each(|_| {
                    self.c.u16();
                });
                let mut prev = 0;
                for _ in 0..cnt.max(0) {
                    let first = self.c.u16();
                    if first >= 0xffff || (!allow_oob && first >= n) {
                        continue;
                    }
                    if with_default {
                        f(self, Apply::Default(prev, first - 1));
                    }
                    f(self, Apply::Value(first, first));
                    prev = first + 1;
                }
            }
            8 => {
                let (first, cnt) = (self.c.u16(), self.c.u16());
                if first + cnt >= 0xffff || (!allow_oob && first + cnt >= n) {
                    return;
                }
                if with_default {
                    f(self, Apply::Default(0, first - 1));
                    f(self, Apply::Default(first + cnt, n - 1));
                }
                f(self, Apply::Values(first, first + cnt - 1));
            }
            _ => {}
        }
    }

    /// Glyph substitutions from a lookup table (`mort_apply_values`).
    fn subs_table(&mut self) {
        self.apple_lookup(true, false, &mut |r, a| match a {
            Apply::Values(first, last) => (first..=last).for_each(|i| {
                let g = r.c.u16() as u16;
                r.mort_subs(i, i64::from(g));
            }),
            Apply::Value(first, last) => {
                let g = r.c.u16() as u16;
                (first..=last).for_each(|i| r.mort_subs(i, i64::from(g)));
            }
            Apply::Default(..) => {}
        });
    }

    /// A class lookup table (`mortclass_apply_values`) over all 65536 ids.
    fn class_table(&mut self, classes: &mut [u16]) {
        self.apple_lookup(true, false, &mut |r, a| match a {
            Apply::Values(first, last) => (first..=last).for_each(|i| {
                let v = r.c.u16() as u16;
                if let Some(c) = usize::try_from(i).ok().and_then(|i| classes.get_mut(i)) {
                    *c = v;
                }
            }),
            Apply::Value(first, last) => {
                let v = r.c.u16() as u16;
                (first..=last).filter_map(|i| usize::try_from(i).ok()).for_each(|i| {
                    if let Some(c) = classes.get_mut(i) {
                        *c = v;
                    }
                });
            }
            Apply::Default(..) => {}
        });
    }

    // ------------------------------------------------------------ prop, lcar, opbd

    /// `readttfprop`: mirrored glyphs as an `rtla` substitution.
    fn prop(&mut self, start: i64) {
        self.c.seek(start);
        self.c.u32();
        self.c.u16();
        let def = self.c.u16();
        let h = self.new_mac_lookup(false);
        let lk = self.lk(h);
        lk.kind = "gsub_single";
        lk.features = vec![Feat { tag: tag_u32("rtla"), mac: false, scripts: Vec::new() }];
        let set = |r: &mut Self, g: i64, prop: i64| {
            if g < 0 || g >= r.n as i64 || prop & 0x1000 == 0 {
                return;
            }
            let offset = (((prop as i32) << 20) >> 28) as i64;
            let other = g + offset;
            if other < 0 || other >= r.n as i64 {
                return;
            }
            r.tag_script(h, g as usize);
            let rule = Rule::Single { glyph: r.names[g as usize].clone(), by: r.names[other as usize].clone() };
            r.push_rule(h, rule);
        };
        self.apple_lookup(false, true, &mut |r, a| match a {
            Apply::Values(first, last) => (first..=last).for_each(|i| {
                let p = r.c.u16();
                set(r, i, p);
            }),
            Apply::Value(first, last) => {
                let p = r.c.u16();
                (first..=last).for_each(|i| set(r, i, p));
            }
            Apply::Default(first, last) => (first..=last).for_each(|i| set(r, i, def)),
        });
        self.name(h);
    }

    /// `readttfbsln`: Apple's baselines as OpenType ones, the scripts in
    /// the order FontForge lists them.
    fn bsln(&mut self, start: i64) -> Option<crate::tables::BaseAxis> {
        self.c.seek(start);
        if self.c.u32() != 0x0001_0000 {
            return None;
        }
        let format = self.c.u16();
        let def = self.c.u16();
        let offsets: Vec<i64> = match format {
            0 | 1 => (0..32).map(|_| self.c.u16() as u16 as i16 as i64).collect(),
            // Formats 2 and 3 give the baselines as points of a standard
            // glyph; FontForge returns once it finds the first one (and
            // reads unset positions when it does not), so it never keeps them.
            _ => return None,
        };
        let mut values = vec![0i64; self.n];
        if format & 1 != 0 {
            self.apple_lookup(false, true, &mut |r, a| match a {
                Apply::Values(first, last) => (first..=last).for_each(|i| {
                    let v = r.c.u16();
                    values[i as usize] = v;
                }),
                Apply::Value(first, last) => {
                    let v = r.c.u16();
                    (first..=last).for_each(|i| values[i as usize] = v);
                }
                Apply::Default(first, last) => (first..=last).for_each(|i| values[i as usize] = def),
            });
        }
        let mut mapping = [3usize; 32];
        let ideo = offsets[1] != offsets[2];
        let tags: Vec<String> = if ideo { ["hang", "ideo", "math", "romn"] } else { ["hang", "math", "romn", ""] }.iter().filter(|t| !t.is_empty()).map(|t| t.to_string()).collect();
        if ideo {
            (mapping[3], mapping[2], mapping[4], mapping[0]) = (0, 1, 2, 3);
        } else {
            (mapping[3], mapping[4], mapping[0]) = (0, 1, 2);
        }
        let mut scripts: Vec<(String, String, Vec<i32>)> = Vec::new();
        let mut i = 0;
        while i < self.n {
            let script = self.scripts[i];
            if script != "DFLT" && !scripts.iter().any(|s| s.0 == script) {
                let ap_def = if format & 1 != 0 { values[i] } else { def } as usize;
                let mut pos = vec![0i32; tags.len().max(5)];
                [0usize, 2, 3, 4].iter().for_each(|&k| pos[mapping[k]] = (offsets[k] - offsets.get(ap_def).copied().unwrap_or(0)) as i32);
                pos.truncate(tags.len());
                let dflt = tags.get(mapping.get(ap_def).copied().unwrap_or(3)).cloned().unwrap_or_default();
                // Prepended, as FontForge links them.
                scripts.insert(0, (script.to_string(), dflt, pos));
                // The position loop reuses the glyph counter, so the scan
                // goes on from glyph 6.
                i = 5;
            }
            i += 1;
        }
        Some(crate::tables::BaseAxis { tags, scripts })
    }

    /// `readttflcar`: format 0 carets (distances).
    fn lcar(&mut self, start: i64) {
        self.c.seek(start);
        self.c.u32();
        if self.c.u16() != 0 {
            return;
        }
        let set = |r: &mut Self, g: i64, offset: i64| {
            if g < 0 || g >= r.n as i64 {
                return;
            }
            let here = r.c.pos;
            r.c.seek(start + offset);
            let cnt = r.c.u16();
            let carets = (0..cnt.max(0)).map(|_| i32::from(r.c.u16() as u16 as i16)).collect();
            r.out.carets.push((g as usize, carets));
            r.c.seek(here);
        };
        self.apple_lookup(false, false, &mut |r, a| match a {
            Apply::Values(first, last) => (first..=last).for_each(|i| {
                let o = r.c.u16();
                set(r, i, o);
            }),
            Apply::Value(first, last) => {
                let o = r.c.u16();
                (first..=last).for_each(|i| set(r, i, o));
            }
            Apply::Default(..) => {}
        });
    }

    /// `readttfopbd`: left and right optical bounds as `lfbd` and `rtbd`
    /// positionings.
    fn opbd(&mut self, start: i64) {
        self.c.seek(start);
        self.c.u32();
        if self.c.u16() != 0 {
            return;
        }
        let make = |r: &mut Self, tag: &str| {
            let h = r.new_mac_lookup(true);
            let lk = r.lk(h);
            lk.kind = "gpos_single";
            lk.features = vec![Feat { tag: tag_u32(tag), mac: false, scripts: Vec::new() }];
            h
        };
        let (left, right) = (make(self, "lfbd"), make(self, "rtbd"));
        let set = |r: &mut Self, g: i64, l: i64, rt: i64| {
            if (l == 0 && rt == 0) || g < 0 || g >= r.n as i64 {
                return;
            }
            let name = r.names[g as usize].clone();
            if l != 0 {
                r.tag_script(left, g as usize);
                r.push_rule(left, Rule::Position { glyph: name.clone(), value: [l as i32, 0, l as i32, 0] });
            }
            if rt != 0 {
                r.tag_script(right, g as usize);
                r.push_rule(right, Rule::Position { glyph: name, value: [0, 0, -rt as i32, 0] });
            }
        };
        let bounds = |r: &mut Self, at: i64| {
            let here = r.c.pos;
            r.c.seek(at);
            let l = r.c.u16() as u16 as i16;
            r.c.u16();
            let rt = r.c.u16() as u16 as i16;
            r.c.seek(here);
            (i64::from(l), i64::from(rt))
        };
        self.apple_lookup(false, false, &mut |r, a| match a {
            // FontForge offsets per-glyph values from the end of the
            // header but single values from the table's start.
            Apply::Values(first, last) => (first..=last).for_each(|i| {
                let off = r.c.u16();
                let (l, rt) = bounds(r, start + 6 + off);
                set(r, i, l, rt);
            }),
            Apply::Value(first, last) => {
                let off = r.c.u16();
                let (l, rt) = bounds(r, start + off);
                (first..=last).for_each(|i| set(r, i, l, rt));
            }
            Apply::Default(..) => {}
        });
        self.name(left);
        self.name(right);
    }

    // ------------------------------------------------------------ kern

    /// `readttfkerns`. `tuples` is how many variation tuples FontForge
    /// reads for the font.
    fn kern(&mut self, start: i64, tuples: Option<i64>) {
        let mut pairs = Vec::new();
        self.c.seek(start);
        let mut version = self.c.u16();
        let mut count = self.c.u16();
        if version != 0 {
            self.c.seek(start);
            version = self.c.u32();
            count = self.c.u32();
            if version != 0x10000 {
                return;
            }
        }
        for _ in 0..count.clamp(0, 0x10000) {
            let begin = self.c.pos;
            let (len, format, mut good, vertical, mut tuple, header) = if version == 0 {
                self.c.u16();
                let len = self.c.u16();
                let coverage = self.c.u16();
                (len, coverage >> 8, coverage & 7 <= 1, coverage & 1 == 0, -1, 6)
            } else {
                let len = self.c.u32();
                let coverage = self.c.u16();
                let tuple = self.c.u16();
                let good = coverage & 0xdf00 == 0 || coverage & 0xdf00 == 0x8000;
                (len, coverage & 0xff, good, coverage & 0x8000 != 0, if coverage & 0x2000 != 0 { tuple } else { -1 }, 8)
            };
            if tuple >= 0 && !tuples.is_some_and(|t| tuple < t) {
                good = false;
            }
            if !good {
                tuple = -1;
            }
            let h = good.then(|| {
                let h = self.new_mac_lookup(true);
                let lk = self.lk(h);
                lk.kind = "gpos_pair";
                if vertical {
                    lk.features[0].tag = tag_u32("vkrn");
                }
                lk.vertical = vertical;
                h
            });
            match (h, format) {
                (Some(h), 0) => {
                    let npairs = self.c.u16();
                    (0..3).for_each(|_| {
                    self.c.u16();
                });
                    let mut rules = Vec::new();
                    for _ in 0..npairs.max(0) {
                        let (left, right, value) = (self.c.u16(), self.c.u16(), self.c.u16() as u16 as i16);
                        if left < 0 || right < 0 || left >= self.n as i64 || right >= self.n as i64 || !self.read_glyph(left as usize) || !self.read_glyph(right as usize) {
                            continue;
                        }
                        self.tag_script(h, left as usize);
                        // Pairs a variation tuple holds belong to that instance.
                        if tuple < 0 {
                            let (l, r) = (self.names[left as usize].clone(), self.names[right as usize].clone());
                            pairs.push((l.clone(), r.clone(), i32::from(value), vertical));
                            rules.push(Rule::Pair { glyph: l, other: r, first: if vertical { [0, 0, 0, value.into()] } else { [0, 0, value.into(), 0] }, second: [0; 4] });
                        }
                    }
                    let lk = self.lk(h);
                    lk.rules = rules;
                    lk.kerning = true;
                    self.name(h);
                }
                (Some(h), 1) => {
                    self.lk(h).kind = "kern_statemachine";
                    self.asm(false, len - header, Asm::Kern, 0, if vertical { 0x8000_0000 } else { 0 }, Some(h));
                    self.c.seek(begin + len);
                }
                (Some(h), 2 | 3) => {
                    let n = self.n;
                    let (first_cnt, second_cnt, class1, class2, offsets) = if format == 2 {
                        let row = self.c.u16();
                        let (left, right, array) = (self.c.u16(), self.c.u16(), self.c.u16());
                        let class1 = self.apple_classes(begin + left, n, array, row);
                        let class2 = self.apple_classes(begin + right, n, 0, 2);
                        let first_cnt = class1.iter().copied().max().unwrap_or(0) as usize + 1;
                        let second_cnt = (row / 2).max(0) as usize;
                        self.c.seek(begin + array);
                        let offsets = (0..first_cnt * second_cnt).map(|_| i32::from(self.c.u16() as u16 as i16)).collect();
                        (first_cnt, second_cnt, class1, class2, offsets)
                    } else {
                        let gc = self.c.u16();
                        let kv = self.c.byte();
                        let (first_cnt, second_cnt) = (self.c.byte().max(0) as usize, self.c.byte().max(0) as usize);
                        self.c.byte();
                        let size = (gc.max(0) as usize).max(n);
                        let values: Vec<i16> = (0..kv.max(0)).map(|_| self.c.u16() as u16 as i16).collect();
                        let mut class1 = vec![0u16; size];
                        let mut class2 = vec![0u16; size];
                        (0..gc.max(0) as usize).for_each(|i| class1[i] = self.c.byte() as u16);
                        (0..gc.max(0) as usize).for_each(|i| class2[i] = self.c.byte() as u16);
                        let offsets = (0..first_cnt * second_cnt).map(|_| i32::from(usize::try_from(self.c.byte()).ok().and_then(|k| values.get(k)).copied().unwrap_or(0))).collect();
                        (first_cnt, second_cnt, class1, class2, offsets)
                    };
                    let first = self.class_names(first_cnt, &class1);
                    let second = self.class_names(second_cnt, &class2);
                    (0..n).filter(|&i| class1.get(i).is_some_and(|c| *c >= 4)).for_each(|i| self.tag_script(h, i));
                    self.c.seek(begin + len);
                    self.lk(h).kern_class = Some(KernClass { first, second, offsets });
                    self.name(h);
                }
                _ => {
                    // FontForge gives up on the rest of the table.
                    if let Some(h) = h {
                        self.lists[1].remove(h.1);
                    }
                    break;
                }
            }
        }
        self.out.kern_pairs = Some(pairs);
    }

    /// `getAppleClassTable`: offsets turned into class indices.
    fn apple_classes(&mut self, at: i64, cnt: usize, sub: i64, div: i64) -> Vec<u16> {
        let mut class = vec![0u16; cnt];
        self.c.seek(at);
        let (first, n) = (self.c.u16(), self.c.u16());
        for i in 0..n.max(0) {
            let Some(slot) = usize::try_from(first + i).ok().filter(|s| *s < cnt) else { break };
            let v = self.c.u16();
            class[slot] = if div == 0 { 0 } else { ((v - sub) / div) as u16 };
        }
        class
    }

    /// `ClassToNames`: class 0 has no glyph list.
    fn class_names(&self, count: usize, class: &[u16]) -> Vec<Vec<String>> {
        let mut out = vec![Vec::new(); count];
        (0..self.n).for_each(|i| {
            if let Some(c) = class.get(i).map(|c| *c as usize).filter(|c| *c != 0 && *c < count) {
                out[c].push(self.names[i].clone());
            }
        });
        out
    }

    // ------------------------------------------------------------ mort, morx

    /// `_readttfmort`.
    fn mort(&mut self, base: i64) {
        self.c.seek(base);
        let version = self.c.u32();
        let morx = version == 0x20000;
        if version != 0x10000 && !morx {
            return;
        }
        let chains = self.c.u32();
        if self.c.eof {
            return;
        }
        for _ in 0..chains.max(0) {
            let here = self.c.pos;
            let len = self.chain(morx);
            if self.c.eof {
                break;
            }
            self.c.seek(here + len);
        }
    }

    /// `readmortchain`: the chain's length.
    fn chain(&mut self, morx: bool) -> i64 {
        struct Tmf {
            tag: u32,
            mac: bool,
            enable: u32,
            feat: u16,
            set: u16,
        }
        let default_flags = self.c.u32() as u32;
        let chain_len = self.c.u32() as u32 as i64;
        let (nfeatures, nsubtables) = if morx { (self.c.u32() as u32 as i64, self.c.u32() as u32 as i64) } else { (self.c.u16(), self.c.u16()) };
        let _ = default_flags;
        let mut tmf: Vec<Tmf> = Vec::new();
        for _ in 0..nfeatures.max(0) {
            let (feat, set) = (self.c.u16() as u16, self.c.u16() as u16);
            let enable = self.c.u32() as u32;
            self.c.u32();
            if self.c.eof {
                return chain_len;
            }
            if enable != 0 && tmf.len() < 32 {
                let (tag, mac) = match mac_to_ot(feat, set) {
                    Some(t) => (tag_u32(t), false),
                    None => ((u32::from(feat) << 16) | u32::from(set), true),
                };
                tmf.push(Tmf { tag, mac, enable, feat, set });
            }
        }
        if tmf.is_empty() {
            return chain_len;
        }
        for _ in 0..nsubtables.max(0) {
            let here = self.c.pos;
            let (length, coverage) = if morx {
                (self.c.u32() as u32 as i64, self.c.u32() as u32)
            } else {
                let (l, c) = (self.c.u16(), self.c.u16() as u32);
                (l, ((c & 0xe000) << 16) | (c & 7))
            };
            let flags = self.c.u32() as u32;
            let j = (0..tmf.len()).rev().find(|&j| flags & tmf[j].enable != 0 && tmf[j].enable & !flags == 0).or_else(|| (0..tmf.len()).rev().find(|&j| flags & tmf[j].enable != 0 && tmf[j].feat != 0));
            if let Some(j) = j {
                let kind = coverage & 0xff;
                // Types OpenType cannot hold keep the Apple tag, and that
                // sticks for the rest of the chain.
                if !tmf[j].mac && matches!(kind, 0 | 1 | 5) {
                    tmf[j].mac = true;
                    tmf[j].tag = (u32::from(tmf[j].feat) << 16) | u32::from(tmf[j].set);
                }
                self.mort_feat = tmf[j].feat;
                self.mort_setting = tmf[j].set;
                let duplicate = self.has_gsub && mac_to_ot(tmf[j].feat, tmf[j].set).is_some_and(|t| self.has_gsub_tag(t, kind));
                if !duplicate {
                    match kind {
                        0 => {
                            self.asm(morx, length, Asm::Indic, 0, coverage, None);
                        }
                        1 => {
                            self.asm(morx, length, Asm::Context, 2, coverage, None);
                        }
                        2 | 4 => {
                            let h = self.new_mac_lookup(false);
                            let lk = self.lk(h);
                            lk.kind = if kind == 2 { "gsub_ligature" } else { "gsub_single" };
                            if !tmf[j].mac {
                                lk.features.push(Feat { tag: tmf[j].tag, mac: false, scripts: Vec::new() });
                            }
                            self.cur = Some(h);
                            if kind == 2 {
                                self.ligatures(morx, here, length);
                            } else {
                                self.subs_table();
                            }
                            self.name(h);
                        }
                        5 => {
                            self.asm(morx, length, Asm::Insert, 2, coverage, None);
                        }
                        _ => {}
                    }
                }
            }
            self.c.seek(here + length);
        }
        chain_len
    }

    /// `InfoHasGSUBTag`: whether a GSUB lookup (or one read from the
    /// chains so far) already does what the subtable does.
    fn has_gsub_tag(&self, tag: &str, kind: u32) -> bool {
        if matches!(kind, 0 | 1 | 5) {
            return false;
        }
        // Macable: single and ligature lookups whose tag has an Apple form.
        let macable = |k: &str, tags: Vec<(String, bool)>| match k {
            "kern_statemachine" | "morx_indic" | "morx_context" | "morx_insert" => true,
            "gsub_single" | "gsub_ligature" | "gpos_pair" => tags.iter().any(|(t, mac)| *mac || MAC_OT.iter().any(|m| m.2 == t)),
            _ => false,
        };
        let ot = self.ot.iter().filter(|l| !l.is_gpos()).any(|l| l.features.iter().any(|(t, _)| t == tag) && macable(&l.kind, l.features.iter().map(|(t, _)| (t.clone(), t.starts_with('<'))).collect()));
        ot || self.lists[0].iter().any(|l| l.features.iter().any(|f| !f.mac && f.tag == tag_u32(tag)) && macable(l.kind, l.features.iter().map(|f| (f.tag(), f.mac)).collect()))
    }

    /// `readttf_mortx_lig`: the ligatures a ligature state machine can
    /// make, followed from the start state.
    fn ligatures(&mut self, morx: bool, base: i64, length: i64) {
        let here = self.c.pos;
        let length = length - (here - base);
        let Some(data) = usize::try_from(here).ok().zip(usize::try_from(length).ok()).and_then(|(h, l)| self.c.d.get(h..h.checked_add(l)?)) else { return };
        let data = data.to_vec();
        let len = data.len() as i64;
        let mut sm = Lig { data, len, ..Default::default() };
        if morx {
            let v: Vec<i64> = (0..7).map(|i| i64::from(mem32(&sm.data, 4 * i))).collect();
            (sm.nclasses, sm.state_offset, sm.entry_offset, sm.lig_act, sm.comp, sm.lig) = (v[0], v[2], v[3], v[4], v[5], v[6]);
            let mut classes = vec![1u16; 65536];
            self.c.seek(here + v[1]);
            self.class_table(&mut classes);
            classes.truncate(self.n);
            sm.classes = classes;
            if sm.nclasses == 0 {
                return;
            }
            sm.smax = len / (2 * sm.nclasses);
        } else {
            let v: Vec<i64> = (0..7).map(|i| mem16(&sm.data, 2 * i)).collect();
            (sm.nclasses, sm.state_offset, sm.entry_offset, sm.lig_act, sm.comp, sm.lig) = (v[0], v[2], v[3], v[4], v[5], v[6]);
            let mut classes = vec![1u16; self.n];
            let (first, cnt) = (mem16(&sm.data, v[1]), mem16(&sm.data, v[1] + 2));
            (0..cnt).for_each(|i| {
                let v = sm.data.get((v[1] + 4 + i) as usize).copied();
                if let (Some(slot), Some(v)) = (classes.get_mut((first + i) as usize), v) {
                    *slot = u16::from(v);
                }
            });
            sm.classes = classes;
            if sm.nclasses == 0 {
                return;
            }
            sm.smax = len / sm.nclasses;
        }
        sm.classes.iter().enumerate().for_each(|(g, c)| sm.members.entry(*c).or_default().push(g));
        sm.in_use = vec![false; sm.smax.max(0) as usize];
        if morx {
            self.follow_morx(&mut sm, 0, -1);
        } else {
            let start = sm.state_offset;
            self.follow_mort(&mut sm, start, -1);
        }
    }

    /// A ligature a state machine makes from the stacked components.
    fn add_ligature(&mut self, sm: &mut Lig, lcp: usize, lig: i64) {
        if lig >= self.n as i64 {
            return;
        }
        let comps: Vec<usize> = sm.comp_glyphs[lcp..sm.lcp].to_vec();
        if !self.read_glyph(lig as usize) || comps.iter().any(|g| *g >= self.n || !self.read_glyph(*g)) || !sm.seen.insert((lig as usize, comps.clone())) {
            return;
        }
        let Some(h) = self.cur else { return };
        self.tag_script(h, lig as usize);
        let rule = Rule::Ligature { glyph: self.names[lig as usize].clone(), parts: comps.iter().map(|g| self.names[*g].clone()).collect() };
        self.push_rule(h, rule);
    }

    /// `mort_figure_ligatures`.
    fn mort_ligs(&mut self, sm: &mut Lig, lcp: i64, off: i64, mut lig_offset: i64) {
        if lcp < 0 || off + 3 > sm.len {
            return;
        }
        let lig = mem32(&sm.data, off);
        let off = off + 4;
        let sext = i64::from(((lig as i32) << 2) >> 2);
        let members = sm.members.get(&sm.comp_classes[lcp as usize]).cloned().unwrap_or_default();
        for i in members {
            sm.comp_glyphs[lcp as usize] = i;
            let step = mem16(&sm.data, 2 * (sext + i as i64));
            lig_offset += step;
            if lig & 0xc000_0000 != 0 {
                if lig_offset + 1 > sm.len {
                    break;
                }
                let g = mem16(&sm.data, lig_offset);
                self.add_ligature(sm, lcp as usize, g);
            } else {
                self.mort_ligs(sm, lcp - 1, off, lig_offset);
            }
            lig_offset -= step;
        }
    }

    /// `follow_mort_state`.
    fn follow_mort(&mut self, sm: &mut Lig, offset: i64, class: i64) {
        if offset < sm.state_offset {
            return;
        }
        let state = (offset - sm.state_offset) / sm.nclasses;
        if state >= sm.smax || sm.in_use[state as usize] || sm.lcp >= MAX_LIG_COMP {
            return;
        }
        sm.cnt += 1;
        if sm.cnt >= 10000 {
            return;
        }
        sm.in_use[state as usize] = true;
        let classes = if class == -1 { 0..sm.nclasses } else { class..class + 1 };
        let byte = |sm: &Lig, at: i64| usize::try_from(at).ok().and_then(|a| sm.data.get(a)).map_or(-1, |b| i64::from(*b));
        for class in classes {
            let ent = byte(sm, offset + class);
            let new_state = mem16(&sm.data, sm.entry_offset + 4 * ent);
            let flags = mem16(&sm.data, sm.entry_offset + 4 * ent + 2);
            // An entry the start states share starts a new ligature.
            if (state != 0 && byte(sm, sm.state_offset + class) == ent) || (state > 1 && byte(sm, sm.state_offset + sm.nclasses + class) == ent) {
                continue;
            }
            if flags & 0x8000 != 0 {
                sm.comp_classes[sm.lcp] = class as u16;
                sm.lcp += 1;
            }
            if flags & 0x3fff != 0 {
                let lcp = sm.lcp as i64 - 1;
                self.mort_ligs(sm, lcp, flags & 0x3fff, 0);
            } else if flags & 0x8000 != 0 {
                self.follow_mort(sm, new_state, if flags & 0x4000 != 0 { class } else { -1 });
            }
            if flags & 0x8000 != 0 {
                sm.lcp -= 1;
            }
        }
        sm.in_use[state as usize] = false;
    }

    /// `morx_figure_ligatures`.
    fn morx_ligs(&mut self, sm: &mut Lig, lcp: i64, index: i64, mut lig_offset: i64) {
        // FontForge compares unsigned.
        let wrap = |v: i64| v as u32;
        if lcp < 0 || wrap(sm.lig_act + 4 * index + 3) > wrap(sm.len) {
            return;
        }
        let lig = mem32(&sm.data, sm.lig_act + 4 * index);
        let index = index + 1;
        let sext = i64::from(((lig as i32) << 2) >> 2);
        let members = sm.members.get(&sm.comp_classes[lcp as usize]).cloned().unwrap_or_default();
        for i in members {
            sm.comp_glyphs[lcp as usize] = i;
            let step = mem16(&sm.data, i64::from(wrap(sm.comp + 2 * (sext + i as i64)) as i32));
            lig_offset += step;
            if lig & 0xc000_0000 != 0 {
                if wrap(sm.lig + 2 * lig_offset + 1) > wrap(sm.len) {
                    break;
                }
                let g = mem16(&sm.data, i64::from(wrap(sm.lig + 2 * lig_offset) as i32));
                self.add_ligature(sm, lcp as usize, g);
            } else {
                self.morx_ligs(sm, lcp - 1, index, lig_offset);
            }
            lig_offset -= step;
        }
    }

    /// `follow_morx_state`.
    fn follow_morx(&mut self, sm: &mut Lig, state: i64, class: i64) {
        if state < 0 || state >= sm.smax || sm.in_use[state as usize] || sm.lcp >= MAX_LIG_COMP {
            return;
        }
        sm.cnt += 1;
        if sm.cnt >= 10000 {
            return;
        }
        sm.in_use[state as usize] = true;
        let classes = if class == -1 { 0..sm.nclasses } else { class..class + 1 };
        for class in classes {
            let ent = mem16(&sm.data, sm.state_offset + 2 * (state * sm.nclasses + class));
            let new_state = mem16(&sm.data, sm.entry_offset + 6 * ent);
            let flags = mem16(&sm.data, sm.entry_offset + 6 * ent + 2);
            let index = mem16(&sm.data, sm.entry_offset + 6 * ent + 4);
            if (state != 0 && mem16(&sm.data, sm.state_offset + 2 * class) == ent) || (state > 1 && mem16(&sm.data, sm.state_offset + 2 * (sm.nclasses + class)) == ent) {
                continue;
            }
            if flags & 0x8000 != 0 {
                sm.comp_classes[sm.lcp] = class as u16;
                sm.lcp += 1;
            }
            if flags & 0x2000 != 0 {
                let lcp = sm.lcp as i64 - 1;
                self.morx_ligs(sm, lcp, index, 0);
            } else if flags & 0x8000 != 0 {
                self.follow_morx(sm, new_state, if flags & 0x4000 != 0 { class } else { -1 });
            }
            if flags & 0x8000 != 0 {
                sm.lcp -= 1;
            }
        }
        sm.in_use[state as usize] = false;
    }

    /// `read_statetable`: `None` for a table FontForge rejects.
    fn state_table(&mut self, extras: i64, morx: bool) -> Option<StateTable> {
        let here = self.c.pos;
        let mut v = [0i64; 7];
        v.iter_mut().for_each(|x| *x = if morx { self.c.u32() } else { self.c.u16() });
        let [nclasses, class_off, state_off, entry_off, e0, e1, e2] = v;
        if nclasses <= 0 {
            return None;
        }
        self.c.seek(here + class_off);
        let (mut first_glyph, mut nglyphs) = (0, 0);
        let classes = if morx {
            let mut classes = vec![1u16; 65536];
            self.class_table(&mut classes);
            classes.iter_mut().filter(|c| i64::from(**c) >= nclasses).for_each(|c| *c = 1);
            classes
        } else {
            first_glyph = self.c.u16();
            nglyphs = self.c.u16();
            if self.c.eof {
                nglyphs = 0;
            }
            (0..nglyphs.max(0))
                .map(|_| {
                    let c = self.c.byte();
                    if c < 0 || c >= nclasses { 1 } else { c as u16 }
                })
                .collect()
        };
        let ent_size = 4 + 2 * extras;
        // Apple gives neither table's size: read states and entries until
        // neither grows.
        let (mut old_state_max, mut old_ent_max, mut state_max, mut ent_max) = (0, 0, 2, 0);
        while old_state_max != state_max {
            let i = old_state_max * nclasses;
            self.c.seek(here + state_off + if morx { 2 * i } else { i });
            old_state_max = state_max;
            for _ in i..state_max * nclasses {
                let ent = if morx { self.c.u16() } else { self.c.byte() };
                ent_max = ent_max.max(ent + 1);
            }
            if ent_max == old_ent_max {
                break;
            }
            if ent_max > 1000 {
                return None;
            }
            self.c.seek(here + entry_off + old_ent_max * ent_size);
            let i = old_ent_max;
            old_ent_max = ent_max;
            for _ in i..ent_max {
                let mut new_state = self.c.u16();
                if !morx {
                    new_state = (new_state - state_off) / nclasses;
                }
                self.c.u16();
                (0..extras).for_each(|_| {
                    self.c.u16();
                });
                state_max = state_max.max(new_state + 1);
            }
            if state_max > 1000 {
                return None;
            }
        }
        self.c.seek(here + state_off);
        // Past the end FontForge reads -1 into the table's unsigned entries.
        let states = (0..state_max * nclasses).map(|_| if morx { self.c.u16() as u16 } else { u16::from(self.c.byte() as u8) }).collect();
        self.c.seek(here + entry_off);
        let transitions = (0..ent_max * ent_size).map(|_| self.c.byte().max(0) as u8).collect();
        Some(StateTable { nclasses, nstates: state_max, state_offset: state_off, entry_size: ent_size, first_glyph, nglyphs, classes, states, transitions, extra_offsets: [e0, e1, e2] })
    }

    /// The class of glyph `g` in a state table, if it has one.
    fn class_of(st: &StateTable, morx: bool, g: usize) -> Option<u16> {
        if morx {
            st.classes.get(g).copied()
        } else {
            usize::try_from(g as i64 - st.first_glyph).ok().filter(|i| (*i as i64) < st.nglyphs).and_then(|i| st.classes.get(i).copied())
        }
    }

    /// `readttf_mortx_asm`: a state machine lookup, with the lookups a
    /// contextual one nests.
    fn asm(&mut self, morx: bool, subtab_len: i64, kind: Asm, extras: i64, coverage: u32, otl: Option<Handle>) -> Option<Handle> {
        let here = self.c.pos;
        let st = self.state_table(extras, morx)?;
        // ClassesFromStateTable: Apple's four fixed classes stay empty.
        let mut classes: Vec<Vec<String>> = vec![Vec::new(); st.nclasses as usize];
        (0..self.n).for_each(|g| {
            if let Some(c) = Self::class_of(&st, morx, g).filter(|c| *c >= 4) {
                classes[c as usize].push(self.names[g].clone());
            }
        });
        if morx {
            self.bad.clone().iter().enumerate().for_each(|(b, gid)| {
                if let Some(c) = st.classes.get(*gid as usize).filter(|c| **c >= 4) {
                    classes[*c as usize].push(self.glyph_name(self.n + b));
                }
            });
        }
        let h = otl.unwrap_or_else(|| self.new_mac_lookup(false));
        // FontForge types the kern table's state machines as insertions.
        self.lk(h).kind = match kind {
            Asm::Indic => "morx_indic",
            Asm::Context => "morx_context",
            _ => "morx_insert",
        };
        // tagSMWithScriptLang
        (0..self.n).filter(|&g| if morx { Self::class_of(&st, true, g).is_some_and(|c| c >= 4) } else { Self::class_of(&st, false, g).is_some() }).collect::<Vec<_>>().into_iter().for_each(|g| self.tag_script(h, g));
        self.name(h);
        let entry = |t: i64, at: i64| mem16(&st.transitions, t * st.entry_size + at);
        let mut states: Vec<(i64, i64, i64, i64)> = st
            .states
            .iter()
            .map(|&t| {
                let t = i64::from(t);
                let next = if morx { entry(t, 0) } else { (entry(t, 0) - st.state_offset) / st.nclasses };
                (next, entry(t, 2), if extras > 0 { entry(t, 4) } else { 0 }, if extras > 1 { entry(t, 6) } else { 0 })
            })
            .collect();
        let mut transitions: Vec<Transition> = states.iter().map(|(next, flags, ..)| Transition { next_state: *next as u16, flags: *flags as u16, ..Default::default() }).collect();
        match kind {
            Asm::Insert => {
                for (t, (_, flags, first, second)) in transitions.iter_mut().zip(&states) {
                    let at = |i: i64| if morx { here + st.extra_offsets[0] + 2 * i } else { here + i };
                    let none = if morx { 0xffff } else { 0 };
                    if flags & 0x3e0 != 0 && *first != none {
                        t.current = self.names_of_list(at(*first), (flags & 0x3e0) >> 5);
                    }
                    if flags & 0x1f != 0 && *second != none {
                        t.mark = self.names_of_list(at(*second), flags & 0x1f);
                    }
                }
            }
            Asm::Context if !morx => self.mort_context(here, subtab_len, &st, h, &mut states, &mut transitions),
            Asm::Context => {
                let lookup_max = states.iter().flat_map(|s| [s.2, s.3]).filter(|v| *v != 0xffff).max().map_or(0, |m| m + 1);
                let mut subs = HashMap::new();
                for (t, s) in transitions.iter_mut().zip(&states) {
                    if s.2 != 0xffff {
                        let n = self.nested(h, s.2 as usize, &mut subs);
                        t.mark = Some(self.lk(n).name.clone());
                    }
                    if s.3 != 0xffff {
                        let n = self.nested(h, s.3 as usize, &mut subs);
                        t.current = Some(self.lk(n).name.clone());
                    }
                }
                self.c.seek(here + st.extra_offsets[0]);
                let tables: Vec<i64> = (0..lookup_max).map(|_| self.c.u32() + here + st.extra_offsets[0]).collect();
                for (i, at) in tables.into_iter().enumerate() {
                    self.c.seek(at);
                    self.cur = Some(self.nested(h, i, &mut subs));
                    self.subs_table();
                }
            }
            Asm::Kern => {
                for (t, (_, flags, ..)) in transitions.iter_mut().zip(&states) {
                    if flags & 0x3fff != 0 {
                        t.kerns = self.kern_list(here + (flags & 0x3fff));
                        t.flags &= !0x3fff;
                    }
                }
            }
            Asm::Indic => {}
        }
        self.lk(h).state_machine = Some(StateMachine { flags: (coverage >> 16) as u16, classes, transitions });
        Some(h)
    }

    /// The per-glyph substitutions of a `mort` contextual subtable, which
    /// omits most of each table: FontForge keeps the glyphs whose classes
    /// a state substitutes (`read_perglyph_subs`).
    fn mort_context(&mut self, here: i64, subtab_len: i64, st: &StateTable, h: Handle, states: &mut [(i64, i64, i64, i64)], transitions: &mut [Transition]) {
        let mut lookups: Vec<i64> = Vec::new();
        let find = |lookups: &mut Vec<i64>, off: i64| match lookups.iter().position(|l| *l == off) {
            Some(i) => i,
            None => {
                lookups.push(off);
                lookups.len() - 1
            }
        };
        let as_i16 = |v: i64| i64::from(v as u16 as i16);
        states.iter().for_each(|s| {
            if s.2 != 0 {
                find(&mut lookups, as_i16(s.2));
            }
            if s.3 != 0 {
                find(&mut lookups, as_i16(s.3));
            }
        });
        let mut evermarked = vec![false; lookups.len()];
        let mut subs = HashMap::new();
        let mut cur_of: Vec<Option<usize>> = vec![None; states.len()];
        for (k, (t, s)) in transitions.iter_mut().zip(states.iter()).enumerate() {
            if s.2 != 0 {
                let i = find(&mut lookups, as_i16(s.2));
                evermarked[i] = true;
                let n = self.nested(h, i, &mut subs);
                t.mark = Some(self.lk(n).name.clone());
            }
            if s.3 != 0 {
                let i = find(&mut lookups, as_i16(s.3));
                cur_of[k] = Some(i);
                let n = self.nested(h, i, &mut subs);
                t.current = Some(self.lk(n).name.clone());
            }
        }
        let (subs_base, subs_end) = (here + st.extra_offsets[0], here + subtab_len);
        let mut used = vec![false; ((subtab_len - st.extra_offsets[0] + 1) / 2).max(0) as usize];
        let mut classes_subbed = vec![false; st.nclasses as usize];
        // Substitutions only current glyphs take first, then those of
        // lookups marked glyphs take.
        for marked in [false, true] {
            for i in (0..lookups.len()).filter(|&i| evermarked[i] == marked) {
                self.cur = Some(self.nested(h, i, &mut subs));
                if !marked {
                    classes_subbed.iter_mut().for_each(|c| *c = false);
                    cur_of.iter().enumerate().filter(|(_, c)| **c == Some(i)).for_each(|(k, _)| classes_subbed[k % st.nclasses as usize] = true);
                }
                self.c.seek(here + lookups[i] * 2);
                for g in 0..self.n as i64 {
                    let at = self.c.pos;
                    let sub = self.c.u16();
                    if (sub >= self.n as i64 && sub != 0xffff) || sub == 0 || at < subs_base {
                        continue;
                    }
                    if at >= subs_end {
                        break;
                    }
                    let slot = ((at - subs_base) / 2) as usize;
                    if marked {
                        if used.get(slot).copied().unwrap_or(false) {
                            continue;
                        }
                    } else if g < st.first_glyph || g >= st.first_glyph + st.nglyphs {
                        if !classes_subbed.get(1).copied().unwrap_or(false) {
                            if g >= st.first_glyph + st.nglyphs {
                                break;
                            }
                            continue;
                        }
                    } else if !st.classes.get((g - st.first_glyph) as usize).is_some_and(|c| classes_subbed.get(*c as usize).copied().unwrap_or(false)) {
                        continue;
                    }
                    if !marked {
                        if let Some(u) = used.get_mut(slot) {
                            *u = true;
                        }
                    }
                    self.mort_subs(g, sub);
                }
            }
        }
    }

    /// `NamesOfList`: the glyphs an insertion inserts.
    fn names_of_list(&mut self, at: i64, cnt: i64) -> Option<String> {
        if cnt == 0 {
            return None;
        }
        self.c.seek(at);
        let names: Vec<&str> = (0..cnt).map(|_| self.c.u16()).filter(|g| (0..self.n as i64).contains(g)).map(|g| self.names[g as usize].as_str()).collect();
        (!names.is_empty()).then(|| names.join(" "))
    }

    /// `KernReadKernList`: kerning values to the first odd one (which ends
    /// the list), last pushed first.
    fn kern_list(&mut self, at: i64) -> Vec<i32> {
        self.c.seek(at);
        let mut v = Vec::new();
        for _ in 0..8 {
            let k = self.c.u16() as u16 as i16;
            if k & 1 != 0 {
                v.push(i32::from(k & !1));
                break;
            }
            v.push(i32::from(k));
        }
        v.reverse();
        v
    }

    fn finish(self) -> Aat {
        let Reader { lists: [gsub, gpos], mut out, bad, .. } = self;
        let convert = |lk: Lk| {
            // FLOrder: features by tag, Apple ones first, scripts by tag.
            let mut features: Vec<(u32, String, Vec<(String, Vec<String>)>)> = lk
                .features
                .iter()
                .map(|f| {
                    let mut scripts: Vec<&str> = f.scripts.clone();
                    scripts.sort_by_key(|s| tag_u32(s));
                    (f.tag, f.tag(), scripts.into_iter().map(|s| (s.to_string(), vec!["dflt".to_string()])).collect())
                })
                .collect();
            features.sort_by_key(|f| f.0);
            let features: Vec<(String, Vec<(String, Vec<String>)>)> = features.into_iter().map(|(_, t, s)| (t, s)).collect();
            let store_in_afm = lk.kind == "gsub_ligature" && features.iter().any(|(t, _)| t == "liga" || t == "rlig");
            Lookup {
                name: lk.name,
                kind: lk.kind.to_string(),
                flags: Vec::new(),
                features,
                store_in_afm,
                subtables: vec![Subtable { name: lk.subtable, rules: lk.rules, kern_class: lk.kern_class, vertical: lk.vertical, kerning: lk.kerning, state_machine: lk.state_machine, created: lk.created, ..Default::default() }],
                gpos: lk.gpos && !lk.kind.starts_with("gpos") && !lk.kind.starts_with("kern"),
            }
        };
        out.gsub = gsub.into_iter().map(convert).collect();
        out.gpos = gpos.into_iter().map(convert).collect();
        out.placeholders = bad.iter().map(|b| format!("Out-Of-Range-GID-{b}")).collect();
        out
    }
}

/// A ligature state machine being followed (`struct statemachine`).
#[derive(Default)]
struct Lig {
    data: Vec<u8>,
    len: i64,
    nclasses: i64,
    state_offset: i64,
    entry_offset: i64,
    lig_act: i64,
    comp: i64,
    lig: i64,
    /// Classes of the font's glyphs, and the glyphs of each class in
    /// glyph order.
    classes: Vec<u16>,
    members: HashMap<u16, Vec<usize>>,
    comp_classes: [u16; MAX_LIG_COMP],
    comp_glyphs: [usize; MAX_LIG_COMP],
    lcp: usize,
    in_use: Vec<bool>,
    smax: i64,
    cnt: usize,
    seen: HashSet<(usize, Vec<usize>)>,
}

/// The sfnt's tables: offset and length by tag.
pub(crate) fn table_directory(data: &[u8]) -> HashMap<[u8; 4], (i64, i64)> {
    let num = data.get(4..6).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as usize);
    (0..num)
        .filter_map(|i| {
            let r = data.get(12 + 16 * i..28 + 16 * i)?;
            let tag = [r[0], r[1], r[2], r[3]];
            Some((tag, (i64::from(u32::from_be_bytes([r[8], r[9], r[10], r[11]])), i64::from(u32::from_be_bytes([r[12], r[13], r[14], r[15]])))))
        })
        .collect()
}

/// How many variation tuples FontForge reads (`readttfvariations`, whose
/// tables it reads only for TrueType outlines): `None` when it reads none.
fn variation_tuples(c: &mut Cur, tables: &HashMap<[u8; 4], (i64, i64)>, glyphs: usize) -> Option<i64> {
    let (fvar, flen) = *tables.get(b"fvar").filter(|t| t.1 != 0)?;
    let gvar = tables.get(b"gvar").filter(|t| t.1 != 0)?.0;
    tables.get(b"glyf")?;
    c.seek(fvar);
    if c.u32() != 0x10000 {
        return None;
    }
    let data_off = c.u16();
    if c.u16() < 2 {
        return None;
    }
    let axes = c.u16();
    if !(1..=4).contains(&axes) || c.u16() != 20 {
        return None;
    }
    let instances = c.u16();
    if c.u16() != 4 + 4 * axes || data_off + axes * 20 + instances * (4 + 4 * axes) > flen {
        return None;
    }
    c.seek(gvar);
    if c.u32() != 0x10000 || c.u16() != axes {
        return None;
    }
    let tuples = c.u16();
    c.u32();
    let gc = c.u16();
    ((1..=26).contains(&tuples) && gc <= glyphs as i64).then_some(tuples)
}

/// The AAT tables of a font whose glyphs are `names` (with their code
/// points), read after its GSUB and GPOS lookups `ot`, as parsettf.c
/// orders them: `prop` and `lcar` without GDEF, the `kern` table when
/// GPOS has no `kern` feature, `opbd` when it has no `lfbd`, then the
/// metamorphosis chains, whose subtables GSUB already holds are skipped.
pub(crate) fn read(data: &[u8], names: &[String], unicodes: &[Option<u32>], ot: &[Lookup], present: Option<&[bool]>) -> Aat {
    let tables = table_directory(data);
    let at = |t: &[u8; 4]| tables.get(t).map(|t| t.0).filter(|o| *o != 0);
    let has = |t: &[u8; 4]| at(t).is_some();
    if !has(b"feat") && !has(b"morx") && !has(b"mort") && !has(b"prop") && !has(b"lcar") && !has(b"opbd") && !has(b"kern") && !has(b"bsln") {
        return Aat::default();
    }
    let mut c = Cur { d: data, pos: 0, eof: false };
    let feats = at(b"feat").map(|f| read_feat(&mut c, f, at(b"name"))).unwrap_or_default();
    let tuples = variation_tuples(&mut c, &tables, names.len());
    let gpos_has = |tag: &str| ot.iter().filter(|l| l.is_gpos()).any(|l| l.features.iter().any(|(t, _)| t == tag));
    let mut r = Reader {
        c,
        names,
        scripts: names.iter().zip(unicodes).map(|(n, u)| crate::lookups::glyph_script(n, *u)).collect(),
        n: names.len(),
        feats,
        ot,
        has_gsub: has(b"GSUB"),
        made: 0,
        present: present.map_or_else(|| vec![true; names.len()], <[bool]>::to_vec),
        lists: [Vec::new(), Vec::new()],
        bases: [ot.iter().filter(|l| !l.is_gpos()).count(), ot.iter().filter(|l| l.is_gpos()).count()],
        bad: Vec::new(),
        cur: None,
        mort_feat: 0,
        mort_setting: 0,
        out: Aat::default(),
    };
    if !has(b"GDEF") {
        if let Some(prop) = at(b"prop") {
            if r.has_gsub {
                // Reading GSUB later replaces the substitution lookups made
                // so far (readttfgpossub), so `prop`'s is numbered first and
                // then leaves the list; its rules stay on the glyphs.
                let base = std::mem::replace(&mut r.bases[0], 0);
                r.prop(prop);
                r.bases[0] = base;
                if let Some(lk) = r.lists[0].pop() {
                    r.out.orphans = lk.rules.into_iter().filter_map(|rule| match rule {
                        Rule::Single { glyph, by } => Some((lk.subtable.clone(), glyph, by)),
                        _ => None,
                    }).collect();
                }
            } else {
                r.prop(prop);
            }
        }
        if let Some(lcar) = at(b"lcar") {
            r.lcar(lcar);
        }
    }
    if let Some(bsln) = at(b"bsln").filter(|_| !has(b"BASE")) {
        r.out.base = r.bsln(bsln);
    }
    // FontForge reads GPOS between these and the `kern` table, and GSUB
    // before `morx`; each reading phase numbers its rules from its own
    // base so they sort among the OpenType ones (crate::lookups::PHASE).
    r.made = 2 * crate::lookups::PHASE;
    if let Some(kern) = at(b"kern").filter(|_| !gpos_has("kern")) {
        r.kern(kern, tuples);
    }
    if let Some(opbd) = at(b"opbd").filter(|_| !gpos_has("lfbd")) {
        r.opbd(opbd);
    }
    r.made = 4 * crate::lookups::PHASE;
    if let Some(mort) = at(b"morx").or(at(b"mort")) {
        r.mort(mort);
    }
    r.finish()
}
