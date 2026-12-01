//! FontForge's composite building, ported from fvcomposite.cpp on the
//! outlines: Build Accented and Build Composite (`FVBuildAccent`,
//! `SCBuildComposit`), Python's `glyph.build()` and `glyph.appendAccent()`
//! (`SCAppendAccent`), and the builds small capitals and sub/superscripts
//! make of decomposable glyphs. The bitmap side (BDF strikes) is not
//! ported.
//!
//! The functions keep FontForge's names in their doc comments and its
//! quirks: references are prepended (the accent is listed before its
//! base), `int` positions and widths truncate, a ligature name's parts
//! are read into one static buffer that keeps a longer earlier name's
//! tail, and the capital accent lookup appends `.(null)` (it indexes the
//! suffix list past its end). Where FontForge would dereference a null
//! glyph (an upper case base whose accent is missing, an absent
//! component in SCPutRefAfter) the port goes on without that glyph.

use std::cell::RefCell;
use std::collections::HashMap;

use super::{DBounds, Splines, Ss};
use crate::autowidth::find_extrema;
use crate::font::{Component, Font, Glyph};
use crate::outline::{Contour, Point, PointType};
use crate::utype::{self, ABOVE, BELOW, CENTERLEFT, CENTERRIGHT, LEFT, LEFTEDGE, NOPOSDATAGIVEN, OVERSTRIKE, RIGHT, RIGHTEDGE, TOUCHING};

const BOTTOM_ACCENT: i64 = 0x300;
const TOP_ACCENT: i64 = 0x345;
/// SCStemCheck's "no stem" answer.
const NO_STEM: f64 = 0x70000000 as f64;

/// `uc_accent_names`.
const UC_ACCENT_NAMES: [Option<&str>; 13] = [Some("Grave"), Some("Acute"), Some("Circumflex"), Some("Tilde"), Some("Macron"), Some("Overline"), Some("Breve"), Some("Dotaccent"), Some("Diaeresis"), None, Some("Ring"), Some("Hungarumlaut"), Some("Caron")];

/// A glyph a build looks at: one of the font's, or FontForge's dummy for
/// an empty encoding slot (SCBuildDummy), which has no index.
#[derive(Clone, Debug)]
pub struct Sc {
    pub name: String,
    pub uni: i64,
    pub idx: Option<usize>,
}

impl Sc {
    pub fn of(font: &Font, idx: usize) -> Sc {
        let g = &font.glyphs[idx];
        Sc { name: g.name.clone(), uni: g.unicode().map_or(-1, |c| c as i64), idx: Some(idx) }
    }
}

fn attr(key: &str) -> String {
    format!("{}{key}", crate::ufo::ATTR_PREFIX)
}

fn lib_flag(g: &Glyph, key: &str) -> bool {
    g.lib.get(&attr(key)).and_then(plist::Value::as_boolean) == Some(true)
}

fn pref_int(name: &str, default: i64) -> i64 {
    match crate::prefs::get(name) {
        Some(crate::prefs::Pref::Int(v)) => v,
        _ => default,
    }
}

/// `sc->width = v` for a `real` v: SplineChar widths are int16.
fn int16(v: f64) -> f64 {
    v as i16 as f64
}

/// `isaccent`.
pub fn is_accent(uni: i64) -> bool {
    if utype::is_combining(uni) || (0x2b0..0x2ff).contains(&uni) {
        return true;
    }
    [b'.' as i64, b',' as i64, 0x60, 0x5e, 0x7e, 0xa8, 0xaf, 0xb8, 0x384, 0x385].contains(&uni) || (0x1fbd..=0x1fc1).contains(&uni) || (0x1fcd..=0x1fcf).contains(&uni) || (0x1fed..=0x1fef).contains(&uni) || (0x1ffd..=0x1fff).contains(&uni)
}

/// `CanonicalCombiner`: a spacing accent as its combining mark.
pub fn canonical_combiner(uni: i64) -> i64 {
    if [b',', b'\'', b'"', b'~', b'^', b'-', b'+', b'.'].iter().any(|c| *c as i64 == uni) {
        return uni;
    }
    let mut uni = uni;
    for (j, row) in ACCENTS.iter().enumerate().take_while(|(_, r)| r[0] != 0xffff) {
        for &k in row.iter().take_while(|k| **k != 0) {
            if uni == k as i64 {
                uni = 0x300 + j as i64;
                break;
            }
        }
        if (0x300..0x370).contains(&uni) {
            break;
        }
    }
    uni
}

/// `StdGlyphName` with the font's names for new glyphs.
fn std_glyph_name(uni: i64) -> String {
    crate::namelist::name(crate::namelist::FOR_NEW_FONTS, uni as u32)
}

/// `UniFromName`.
fn uni_from_name(name: &str) -> i64 {
    crate::agl::unicode(name).map_or(-1, |c| c as i64)
}

/// `compoundCodepointsToUniString` for the first `n` bytes of `name`.
fn compound_codepoints(name: &str, n: usize) -> Option<Vec<i64>> {
    let n = if n == 0 { name.len() } else { n };
    let b = name.as_bytes();
    if !name.starts_with("uni") || n % 4 != 3 {
        return None;
    }
    let charnum = (n - 3) / 4;
    if !(2..=4).contains(&charnum) {
        return None;
    }
    // sscanf "%04x": up to four hex digits, none is a failure.
    (0..charnum)
        .map(|i| {
            let s = &b[3 + 4 * i..(3 + 4 * i + 4).min(b.len())];
            let digits: String = s.iter().take_while(|c| c.is_ascii_hexdigit()).map(|c| *c as char).collect();
            i64::from_str_radix(&digits, 16).ok()
        })
        .collect()
}

/// SFGetAlternate's `greekalts`, SFAlternateFromLigature's `space`,
/// arabicfixup's `arabicalts` and SFGetComponentsFromLigatureName's
/// `characterComponents`: static buffers the answers point into. A later
/// call writes over an answer still being read (SCBuildComposit reads its
/// string as _SCCenterAccent looks up the base's), and some writers leave
/// an earlier, longer answer's tail in place.
const GREEKALTS: usize = 0;
const SPACE: usize = 1;
const ARABICALTS: usize = 2;
const COMPONENTS: usize = 3;

thread_local! {
    static BUFS: RefCell<[Vec<i64>; 4]> = RefCell::new([vec![0; 5], vec![0; 30], vec![0; 20], vec![0; 5]]);
}

fn buf_get(b: usize, k: usize) -> i64 {
    BUFS.with(|x| x.borrow()[b].get(k).copied().unwrap_or(0))
}

fn buf_set(b: usize, k: usize, v: i64) {
    BUFS.with(|x| {
        if let Some(e) = x.borrow_mut()[b].get_mut(k) {
            *e = v;
        }
    });
}

/// What SFGetAlternate answers: a string of constant data, or one of the
/// static buffers, read as it is when read.
#[derive(Clone, Debug)]
enum Alt {
    Data(Vec<i64>),
    Buf(usize),
}

impl Alt {
    fn at(&self, k: usize) -> i64 {
        match self {
            Alt::Data(v) => v.get(k).copied().unwrap_or(0),
            Alt::Buf(b) => buf_get(*b, k),
        }
    }

    /// The string up to its end.
    fn to_vec(&self) -> Vec<i64> {
        (0..).map(|k| self.at(k)).take_while(|c| *c != 0).collect()
    }
}

/// `compoundNamesToUniString` into [`COMPONENTS`]: `foo_bar` as foo, bar.
fn compound_names(name: &str, n: usize) -> bool {
    let bytes = name.as_bytes();
    let n = if n == 0 { name.len() } else { n }.min(63);
    let endptr = n;
    let find_us = |from: usize| bytes[from.min(bytes.len())..].iter().position(|c| *c == b'_').map(|p| p + from);
    let Some(mut strptr) = find_us(0).filter(|p| *p < endptr) else { return false };
    let mut start = 0usize;
    let mut uni = [0i64; 8];
    let mut cnt = 0;
    let mut n: isize;
    loop {
        let len = strptr as isize - start as isize;
        if !(0 < len && len < 64) {
            return false;
        }
        let component = String::from_utf8_lossy(&bytes[start..strptr.min(bytes.len())]).into_owned();
        uni[cnt] = uni_from_name(&component);
        if uni[cnt] == -1 {
            return false;
        }
        start = strptr + 1;
        n = endptr as isize - start as isize;
        if n > 0 {
            // `if ( !strptr && strptr < endptr )`: an underscore past the
            // end still counts.
            strptr = find_us(start).unwrap_or(endptr);
        }
        cnt += 1;
        if cnt >= 4 || n <= 0 {
            break;
        }
    }
    (0..cnt).for_each(|i| buf_set(COMPONENTS, i, uni[i]));
    true
}

/// `SFGetComponentsFromLigatureName`: `uniXXXXYYYY` or `foo_bar`.
fn components_from_ligature_name(sc: &Sc, usebasename: bool) -> Option<Alt> {
    let n = if usebasename { sc.name.find('.').unwrap_or(0) } else { 0 };
    if let Some(v) = compound_codepoints(&sc.name, n) {
        v.iter().enumerate().for_each(|(i, c)| buf_set(COMPONENTS, i, *c));
        buf_set(COMPONENTS, v.len(), 0);
    } else if !compound_names(&sc.name, n) {
        return None;
    }
    Some(Alt::Buf(COMPONENTS))
}

/// The splines FontForge's references hold (`ref->layers[0].splines`):
/// made when the reference is made (or the font read) and never again
/// without a window, so a reference to a glyph changed since keeps the old
/// outline. `snapshot` holds the referenced glyphs as the font was read,
/// `inst` the splines of references builds made since, by glyph.
#[derive(Clone, Debug, Default)]
pub struct RefCache {
    snapshot: HashMap<String, Glyph>,
    inst: HashMap<String, Vec<Vec<Contour>>>,
}

impl RefCache {
    /// The referenced glyphs as they are now.
    pub fn of(font: &Font) -> RefCache {
        let snapshot = font.glyphs.iter().flat_map(|g| &g.components).filter_map(|c| font.glyph(&c.base)).map(|g| (g.name.clone(), g.clone())).collect();
        RefCache { snapshot, inst: HashMap::new() }
    }
}

/// What `SCBuildComposit` does with a glyph, as the build loop and the
/// Python wrappers see it.
struct Ctx<'a> {
    font: &'a mut Font,
    /// SFFindGID by code point: the first glyph with it.
    chars: HashMap<i64, usize>,
    /// How many references each glyph has (`sc->dependents`).
    deps: HashMap<String, usize>,
    order2: bool,
    /// The referenced glyphs as the font was read ([`RefCache`]).
    snapshot: HashMap<String, Glyph>,
    /// The reference splines of the glyphs whose references builds
    /// changed, per reference.
    inst: HashMap<usize, Vec<Vec<Contour>>>,
    /// The same for the other glyphs, from the snapshot.
    orig: RefCell<HashMap<usize, Vec<Vec<Contour>>>>,
}

/// A glyph's layer in an arena: its contours, and each reference's
/// splines as SCReinstanciateRefChar makes them with their bounds
/// (RefCharFindBounds).
struct Geo {
    sp: Splines,
    own: Vec<Ss>,
    refs: Vec<(Vec<Ss>, DBounds)>,
}

fn zero(b: &DBounds) -> bool {
    b.minx == 0.0 && b.maxx == 0.0 && b.miny == 0.0 && b.maxy == 0.0
}

/// Merges `t` into `b` the way the bounds functions do: an all-zero box
/// is empty.
fn merge0(b: &mut DBounds, t: DBounds) {
    if zero(b) {
        *b = t;
    } else if !zero(&t) {
        b.minx = b.minx.min(t.minx);
        b.miny = b.miny.min(t.miny);
        b.maxx = b.maxx.max(t.maxx);
        b.maxy = b.maxy.max(t.maxy);
    }
}

/// An anchor point: class, type and position.
struct Ap {
    class: String,
    kind: String,
    x: f64,
    y: f64,
}

impl<'a> Ctx<'a> {
    fn new(font: &'a mut Font) -> Ctx<'a> {
        let cache = RefCache::of(font);
        Ctx::cached(font, cache)
    }

    fn cached(font: &'a mut Font, cache: RefCache) -> Ctx<'a> {
        let mut chars = HashMap::new();
        let mut deps = HashMap::new();
        for (i, g) in font.glyphs.iter().enumerate() {
            for c in &g.unicodes {
                chars.entry(*c as i64).or_insert(i);
            }
            for c in &g.components {
                *deps.entry(c.base.clone()).or_insert(0) += 1;
            }
        }
        let order2 = crate::order2::is_quadratic_font(font);
        let inst = cache.inst.into_iter().filter_map(|(n, l)| font.index_of(&n).filter(|i| font.glyphs[*i].components.len() == l.len()).map(|i| (i, l))).collect();
        Ctx { font, chars, deps, order2, snapshot: cache.snapshot, inst, orig: RefCell::new(HashMap::new()) }
    }

    /// The cache back, with the references this build made.
    fn into_cache(self) -> RefCache {
        let inst = self.inst.into_iter().map(|(i, l)| (self.font.glyphs[i].name.clone(), l)).collect();
        RefCache { snapshot: self.snapshot, inst }
    }

    fn uni(&self, i: usize) -> i64 {
        self.font.glyphs[i].unicode().map_or(-1, |c| c as i64)
    }

    fn width(&self, i: usize) -> f64 {
        self.font.glyphs[i].advance
    }

    fn em(&self) -> i32 {
        crate::pfminfo::ascent(self.font) + crate::pfminfo::descent(self.font)
    }

    /// `SFGetChar(sf, unienc, NULL)`.
    fn get_char(&self, uni: i64) -> Option<usize> {
        if uni == -1 {
            return None;
        }
        self.chars.get(&uni).copied()
    }

    /// `SFGetChar(sf, -1, name)`.
    fn get_named(&self, name: &str) -> Option<usize> {
        self.font.index_of(name)
    }

    /// The reference's glyph splines exist (`ref->layers[0].splines`).
    fn ref_draws(&self, base: &str, depth: usize) -> bool {
        let Some(b) = self.font.index_of(base).filter(|_| depth < 16) else { return false };
        let g = &self.font.glyphs[b];
        !g.contours.is_empty() || g.components.iter().any(|c| self.ref_draws(&c.base, depth + 1))
    }

    /// `SCWorthOutputting`.
    fn worth(&self, i: usize) -> bool {
        let g = &self.font.glyphs[i];
        // SCDrawsSomething: the foreground (background layers and images
        // do not count).
        let draws = !g.contours.is_empty() || g.components.iter().any(|c| self.ref_draws(&c.base, 0));
        let widthset = g.lib.get(&attr("widthset")).and_then(plist::Value::as_boolean) != Some(false);
        draws || widthset || g.anchors.iter().any(|a| !a.name.starts_with("caret_")) || self.deps.get(&g.name).is_some_and(|n| *n > 0)
    }

    /// `GetChar`: with a suffix (`.sc`), the suffixed glyph; accents fall
    /// back to the plain one unless `strict`.
    fn get_char_dot(&self, ch: i64, dot: Option<&str>, strict: bool) -> Option<usize> {
        let Some(dot) = dot.filter(|_| ch != -1) else { return self.get_char(ch) };
        if let Some(sc) = self.get_named(&format!("{}{dot}", std_glyph_name(ch))) {
            return Some(sc);
        }
        if let Some(sc) = self.get_char(ch)
            && let Some(s) = self.get_named(&format!("{}{dot}", self.font.glyphs[sc].name))
        {
            return Some(s);
        }
        if !strict && is_accent(ch) { self.get_char(ch) } else { None }
    }

    /// `haschar`.
    fn haschar(&self, ch: i64, dot: Option<&str>, strict: bool) -> bool {
        self.get_char_dot(ch, dot, strict).is_some_and(|i| self.worth(i))
    }

    /// `SCDependsOnSC`: `parent` is `child` or refers to it.
    fn depends_on(&self, parent: usize, child: Option<usize>, depth: usize) -> bool {
        let Some(child) = child else { return false };
        if parent == child {
            return true;
        }
        depth < 32 && self.font.glyphs[parent].components.iter().any(|r| self.font.index_of(&r.base).is_some_and(|b| self.depends_on(b, Some(child), depth + 1)))
    }

    // ------------------------------------------------------ alternates

    /// `arabicfixup`: Arabic letters as their initial, medial and final
    /// forms (in `arabicalts`), or the string as it was when the font
    /// lacks one.
    fn arabic_fixup(&self, upt: Alt, mut ini: bool, fin: bool) -> Alt {
        let mut k = 0;
        loop {
            let c = upt.at(k);
            if c == 0 {
                buf_set(ARABICALTS, k, 0);
                return Alt::Buf(ARABICALTS);
            }
            let a = if c == b' ' as i64 {
                ini = true;
                c
            } else if !(0x600..=0x6ff).contains(&c) {
                c
            } else {
                let f = utype::arabic_form(c).unwrap_or_default();
                let next = upt.at(k + 1);
                if ini {
                    ini = false;
                    f.initial as i64
                } else if next == b' ' as i64 || (next == 0 && fin) {
                    f.final_ as i64
                } else {
                    f.medial as i64
                }
            };
            buf_set(ARABICALTS, k, a);
            if !self.haschar(a, None, false) {
                return upt;
            }
            k += 1;
        }
    }

    /// `SFAlternateFromLigature`: a glyph's first ligature's parts (in
    /// `space`).
    fn alternate_from_ligature(&self, base: i64, sc: Option<&Sc>) -> Option<Alt> {
        let idx = match sc {
            Some(s) => s.idx,
            None if base >= 0 => self.get_char(base),
            None => None,
        };
        let g = &self.font.glyphs[idx?];
        // The glyph's own PST order (sc->possub) where the file gave one.
        let order: Vec<String> = g.lib.get(&attr("pstorder")).and_then(plist::Value::as_array).map_or(Vec::new(), |a| a.iter().filter_map(|v| v.as_string().map(str::to_string)).collect());
        let mut ligs: Vec<(usize, Vec<String>)> = self
            .font
            .lookups
            .iter()
            .flat_map(|l| &l.subtables)
            .flat_map(|st| st.rules.iter().map(move |r| (st, r)))
            .filter_map(|(st, r)| match r {
                crate::lookups::Rule::Ligature { glyph, parts } if *glyph == g.name => Some((order.iter().position(|o| *o == st.name).unwrap_or(usize::MAX), parts.clone())),
                _ => None,
            })
            .collect();
        ligs.sort_by_key(|l| l.0);
        let parts = ligs.into_iter().next()?.1;
        let mut dpt: Option<String> = None;
        let mut spt = 0;
        for (k, part) in parts.iter().enumerate() {
            dpt = None;
            let mut j = self.font.glyphs.iter().position(|g| g.name == *part);
            if j.is_none() {
                // strchr from the part on, through the later parts.
                let after = parts[k..].join(" ");
                if let Some(d) = after.find('.') {
                    dpt = Some(after[d..].to_string());
                    if d < part.len() {
                        j = self.font.glyphs.iter().position(|g| g.name == part[..d]);
                    }
                }
            }
            let j = j?;
            let u = self.uni(j);
            if u == -1 || spt >= 29 {
                return None;
            }
            buf_set(SPACE, spt, u);
            spt += 1;
        }
        buf_set(SPACE, spt, 0);
        if (0x600..=0x6ff).contains(&buf_get(SPACE, 0)) {
            let (mut ini, mut fin) = (false, false);
            match dpt.as_deref() {
                None => (ini, fin) = (true, true),
                Some(d) if d.starts_with(".isolated") => (ini, fin) = (true, true),
                Some(d) if d.starts_with(".initial") => ini = true,
                Some(d) if d.starts_with(".final") => fin = true,
                _ => {}
            }
            return Some(self.arabic_fixup(Alt::Buf(SPACE), ini, fin));
        }
        Some(Alt::Buf(SPACE))
    }

    /// `SFGetAlternate`: what FontForge builds `base` (or `sc`) from.
    fn get_alternate(&self, base: i64, sc: Option<&Sc>, nocheck: bool) -> Option<Alt> {
        let mut base = base;
        let mut dot: Option<String> = None;
        if let Some(sc) = sc {
            if let Some(ud) = sc.idx.and_then(|i| self.font.glyphs[i].lib.get(&attr("user_decomp"))).and_then(plist::Value::as_string) {
                return Some(Alt::Data(ud.chars().map(|c| c as i64).collect()));
            }
            if let Some(p) = sc.name.find('.') {
                // agrave.sc is built from a.sc and grave or grave.sc.
                dot = Some(sc.name[p..].to_string());
                base = uni_from_name(&sc.name[..p]);
            }
            if base == -1
                && let Some(pt) = components_from_ligature_name(sc, true)
            {
                return Some(pt);
            }
        }
        let dot = dot.as_deref();
        let greek = |v: &[i64]| v.iter().enumerate().for_each(|(i, c)| buf_set(GREEKALTS, i, *c));
        if (0xac00..=0xd7a3).contains(&base) {
            let s = base - 0xac00;
            greek(&[s / (21 * 28) + 0x1100, (s / 28) % 21 + 0x1161, if s % 28 == 0 { 0 } else { s % 28 - 1 + 0x11a8 }, 0]);
            return Some(Alt::Buf(GREEKALTS));
        }
        if base == 'i' as i64 || base == 'j' as i64 {
            let first = if base == 'i' as i64 {
                0x131
            } else if self.haschar(0x237, None, false) {
                0x237
            } else {
                0xf6be
            };
            greek(&[first, 0x307, 0]);
            return Some(Alt::Buf(GREEKALTS));
        }
        let Some(upt) = utype::unialt(base) else { return self.alternate_from_ligature(base, sc) };
        let upt: Vec<i64> = upt.iter().map(|c| *c as i64).collect();
        if (0x1f00..0x2000).contains(&base) {
            let gpt: Vec<i64> = GREEK_ALTS[(base - 0x1f00) as usize].iter().map(|c| *c as i64).collect();
            if gpt[0] != 0 && (nocheck || (self.haschar(gpt[0], dot, false) && (gpt[1] == 0 || self.haschar(gpt[1], dot, false)))) {
                return Some(Alt::Data(gpt));
            }
        } else if (0x1176..=0x117e).contains(&base) || (0x119a..=0x119c).contains(&base) {
            greek(&[upt.get(1).copied().unwrap_or(0), upt[0], 0]);
            return Some(Alt::Buf(GREEKALTS));
        } else if (0x380..=0x3ff).contains(&base) {
            // Precombined accents where the font has them.
            if base == 0x390 || base == 0x3b0 {
                greek(&[if base == 0x390 { 0x3b9 } else { 0x3c5 }, 0x385, 0]);
                if nocheck || self.haschar(0x385, dot, false) {
                    return Some(Alt::Buf(GREEKALTS));
                }
            }
            // Unicode 3's tonos is an acute, which it does not look like.
            // (The copy is not ended.)
            if upt.contains(&0x301) {
                greek(&upt.iter().map(|c| if *c == 0x301 { 0x384 } else { *c }).collect::<Vec<_>>());
                return Some(Alt::Buf(GREEKALTS));
            }
        } else if (0xfb50..=0xfdff).contains(&base) || (0xfe70..0xfeff).contains(&base) {
            return Some(self.arabic_fixup(Alt::Data(upt), utype::is_arab_isolated(base) || utype::is_arab_initial(base), utype::is_arab_isolated(base) || utype::is_arab_final(base)));
        } else if [0x122, 0x136, 0x137, 0x13b, 0x13c, 0x145, 0x146, 0x156, 0x157].contains(&base) {
            // Unicode says cedilla; it looks like a comma below.
            let b = match base {
                0x122 => 'G',
                0x136 => 'K',
                0x137 => 'k',
                0x13b => 'L',
                0x13c => 'l',
                0x145 => 'N',
                0x146 => 'n',
                0x156 => 'R',
                _ => 'r',
            };
            greek(&[b as i64, 0x326, 0]);
            return Some(Alt::Buf(GREEKALTS));
        } else if base == 0x123 {
            greek(&['g' as i64, 0x312, 0]);
            return Some(Alt::Buf(GREEKALTS));
        } else if [0x10f, 0x13d, 0x13e, 0x165].contains(&base) {
            // Unicode says caron; it looks like a comma above right.
            let b = match base {
                0x10f => 'd',
                0x13d => 'L',
                0x13e => 'l',
                _ => 't',
            };
            greek(&[b as i64, 0x315, 0]);
            return Some(Alt::Buf(GREEKALTS));
        } else if utype::is_decomp_circle(base) && upt.len() < 4 {
            let mut v = upt.clone();
            v.extend([0x20dd, 0]);
            greek(&v);
            return Some(Alt::Buf(GREEKALTS));
        }
        Some(Alt::Data(upt))
    }

    // ------------------------------------------------------ buildable

    /// `SFIsCompositBuildable`.
    fn is_composit_buildable(&self, unicodeenc: i64, sc: &Sc) -> bool {
        if [0x131, 0x237, 0xf6be].contains(&unicodeenc) {
            // SFGetOrMakeChar: the dotless glyph itself, made if missing.
            return self.make_dotless_check(unicodeenc);
        }
        let mut unicodeenc = unicodeenc;
        let dot = sc.name.find('.').map(|p| {
            unicodeenc = uni_from_name(&sc.name[..p]);
            sc.name[p..].to_string()
        });
        let dot = dot.as_deref();
        let Some(all) = self.get_alternate(unicodeenc, Some(sc), false).map(|a| a.to_vec()) else { return false };
        let one = sc.idx;
        let basech = all.first().copied().unwrap_or(0);
        for (k, &ch) in all.iter().enumerate() {
            let two = if k != 0 && is_accent(ch) {
                self.good_accent_glyph(ch, basech, dot, one).0
            } else if !self.haschar(ch, dot, false) {
                return false;
            } else {
                self.get_char_dot(ch, dot, false)
            };
            // No recursive references.
            match two {
                None => return false,
                Some(t) if self.depends_on(t, one, 0) => return false,
                _ => {}
            }
        }
        true
    }

    /// `SFIsRotatable`, outside CID-keyed fonts.
    fn is_rotatable(&self, sc: &Sc) -> bool {
        self.rotation_base(sc).is_some()
    }

    /// The glyph DoRotation turns: `vertuniXXXX`, `uniXXXX.vert`,
    /// `uXXXX.vert` or `name.vert`/`name.vrt2`.
    fn rotation_base(&self, sc: &Sc) -> Option<usize> {
        let name = &sc.name;
        let existing = |u: i64| self.font.glyphs.iter().rposition(|g| g.unicodes.iter().any(|c| *c as i64 == u)).filter(|i| self.worth(*i));
        // strtol: leading hex digits, then the character that stopped it.
        let hex = |s: &str| {
            let d: String = s.chars().take_while(char::is_ascii_hexdigit).collect();
            let v = i64::from_str_radix(&d, 16).unwrap_or(0);
            (v, s[d.len()..].chars().next())
        };
        if let Some(rest) = name.strip_prefix("vertuni").filter(|_| name.len() == 11) {
            let (u, end) = hex(rest);
            return if end.is_none() { existing(u) } else { None };
        }
        if name.contains(".vert") {
            if let Some(rest) = name.strip_prefix("uni") {
                let (u, end) = hex(rest);
                return if end == Some('.') { existing(u) } else { None };
            }
            if let Some(rest) = name.strip_prefix('u') {
                let (u, end) = hex(rest);
                return if end == Some('.') { existing(u) } else { None };
            }
        }
        if name.contains(".vert") || name.contains(".vrt2") {
            let base = &name[..name.find('.')?];
            return self.font.index_of(base).filter(|i| self.worth(*i));
        }
        None
    }

    /// `hascomposing`.
    fn has_composing(&self, u: i64, sc: &Sc) -> bool {
        let Some(upt) = self.get_alternate(u, Some(sc), false).map(|a| a.to_vec()) else { return false };
        for (k, &c) in upt.iter().enumerate() {
            if (u == 0x13f || u == 0x140) && c == 0xb7 {
                return true;
            }
            if utype::is_combining(c) || c == 0x384 || c == 0x385 || [0x1ffe, 0x1fbf, 0x1fcf, 0x1fdf, 0x1fbd, 0x1fef, 0x1fc0, 0x1fc1, 0x1fee, 0x1ffd, 0x1fbe, 0x1fed, 0x1fcd, 0x1fdd, 0x1fce, 0x1fde].contains(&c) {
                return true;
            }
            // Jongsung from chosung only for Build Composite.
            if (0x1100..0x11c7).contains(&c) && k + 1 < upt.len() {
                return true;
            }
        }
        (0x1f70..0x1f80).contains(&u) || u == 0x149
    }

    /// `SFIsSomethingBuildable`.
    fn is_something_buildable(&self, sc: &Sc, onlyaccents: bool) -> bool {
        let u = sc.uni;
        if sc.idx.is_some_and(|i| self.font.glyphs[i].lib.contains_key(&attr("user_decomp"))) {
            return true;
        }
        // Greek accents are not built from Latin ones.
        if onlyaccents && [0x1fbd, 0x1fbe, 0x1fbf, 0x1fef, 0x1ffd, 0x1ffe].contains(&u) {
            return false;
        }
        if (u <= 0xffff && utype::is_zero_width(u)) || (0x2000..=0x2015).contains(&u) {
            return !onlyaccents;
        }
        if self.is_composit_buildable(u, sc) {
            return !onlyaccents || self.has_composing(u, sc);
        }
        if !onlyaccents && [0x131, 0xf6be, 0x237].contains(&u) && self.make_dotless_check(u) {
            return true;
        }
        self.is_rotatable(sc)
    }

    // ------------------------------------------------------ geometry

    fn add_contours(&self, sp: &mut Splines, cs: &[Contour]) -> Vec<Ss> {
        let start = sp.sets.len();
        cs.iter().for_each(|c| sp.add_contour(c, &[], false, None, &[], None, &[]));
        sp.sets[start..].iter().flatten().copied().collect()
    }

    /// SplinePointListTransform(tpt_AllPoints) of contours and reference
    /// splines: moved and trimmed to 1/1024.
    fn instance(&self, contours: &[Contour], subs: &[Vec<Contour>], t: &[f64; 6]) -> Vec<Contour> {
        let mut sp = Splines { p: Vec::new(), s: Vec::new(), sets: Vec::new(), order2: self.order2 };
        let mut sets = self.add_contours(&mut sp, contours);
        subs.iter().for_each(|l| sets.extend(self.add_contours(&mut sp, l)));
        sp.transform_trim(&sets, t);
        sets.iter().map(|ss| sp.set_contour(*ss)).collect()
    }

    /// SCReinstanciateRefChar from the snapshot: the glyph's contours and
    /// its references' splines, as they were when the build began.
    fn snap_instance(&self, c: &Component, depth: usize) -> Vec<Contour> {
        let Some(base) = self.snapshot.get(&c.base).or_else(|| self.font.glyph(&c.base)).filter(|_| depth < 16) else { return Vec::new() };
        let subs: Vec<Vec<Contour>> = base.components.iter().map(|s| self.snap_instance(s, depth + 1)).collect();
        self.instance(&base.contours, &subs, &c.transform)
    }

    /// The splines each of a glyph's references holds.
    fn ref_layers(&self, i: usize) -> Vec<Vec<Contour>> {
        if let Some(l) = self.inst.get(&i) {
            return l.clone();
        }
        if let Some(l) = self.orig.borrow().get(&i) {
            return l.clone();
        }
        let l: Vec<Vec<Contour>> = self.font.glyphs[i].components.iter().map(|c| self.snap_instance(c, 0)).collect();
        self.orig.borrow_mut().insert(i, l.clone());
        l
    }

    fn geo(&self, i: usize) -> Geo {
        let mut sp = Splines { p: Vec::new(), s: Vec::new(), sets: Vec::new(), order2: self.order2 };
        let own = self.add_contours(&mut sp, &self.font.glyphs[i].contours);
        let refs = self
            .ref_layers(i)
            .iter()
            .map(|l| {
                let sets = self.add_contours(&mut sp, l);
                let bb = sp.sets_find_bounds(&sets);
                (sets, bb)
            })
            .collect();
        Geo { sp, own, refs }
    }

    /// `SplineCharFindBounds` (the foreground).
    fn find_bounds(&self, i: usize) -> DBounds {
        let geo = self.geo(i);
        let mut b = DBounds::default();
        geo.refs.iter().for_each(|(_, bb)| merge0(&mut b, *bb));
        merge0(&mut b, geo.sp.sets_find_bounds(&geo.own));
        b
    }

    /// `SplineCharQuickBounds`: points and controls of the contours, the
    /// references' boxes.
    fn quick_bounds(&self, i: usize) -> DBounds {
        let geo = self.geo(i);
        let mut b = DBounds { minx: 1e10, miny: 1e10, maxx: -1e10, maxy: -1e10 };
        let temp = set_quick_bounds(&geo.sp, &geo.own);
        if !zero(&temp) {
            b.minx = b.minx.min(temp.minx);
            b.miny = b.miny.min(temp.miny);
            b.maxx = b.maxx.max(temp.maxx);
            b.maxy = b.maxy.max(temp.maxy);
        }
        geo.refs.iter().for_each(|(_, bb)| merge0(&mut b, *bb));
        if b.minx > 1e9 { DBounds::default() } else { b }
    }

    /// `SplineCharQuickTop`.
    fn quick_top(&self, i: usize) -> f64 {
        let geo = self.geo(i);
        let mut max = quick_top(&geo.sp, &geo.own);
        for (sets, _) in &geo.refs {
            let t = quick_top(&geo.sp, sets);
            if t > max {
                max = t;
            }
        }
        max
    }

    /// `SplineCharFindSlantedBounds`: the bounds, the x range taken along
    /// the italic angle. Returns ymin.
    fn slanted_bounds(&self, i: usize, bounds: &mut DBounds, ia: f64) -> f64 {
        *bounds = self.find_bounds(i);
        let ymin = (bounds.miny - 1.0) as i32 as f64;
        let ymax = (bounds.maxy + 1.0) as i32 as f64;
        if ia != 0.0 {
            bounds.minx = 0.0;
            bounds.maxx = 0.0;
            let geo = self.geo(i);
            for (sets, _) in &geo.refs {
                find_x_range(&geo.sp, sets, bounds, ymin, ymax, ia);
            }
            find_x_range(&geo.sp, &geo.own, bounds, ymin, ymax, ia);
        }
        ymin
    }

    /// `SCFindTopBounds`: the x range of the top twentieth (where a
    /// cedilla or ogonek joins).
    fn find_top_bounds(&self, i: usize, bounds: &mut DBounds, ia: f64) -> f64 {
        let ymax = (bounds.maxy + 1.0) as i32;
        let ymin = (ymax as f64 - (bounds.maxy - bounds.miny) / 20.0) as i32;
        self.x_range_between(i, bounds, ymin as f64, ymax as f64, ia);
        ymin as f64
    }

    /// `SCFindBottomBounds`: the same for the bottom twentieth.
    fn find_bottom_bounds(&self, i: usize, bounds: &mut DBounds, ia: f64) -> f64 {
        let ymin = (bounds.miny - 1.0) as i32;
        let ymax = (ymin as f64 + (bounds.maxy - bounds.miny) / 20.0) as i32;
        self.x_range_between(i, bounds, ymin as f64, ymax as f64, ia);
        ymin as f64
    }

    fn x_range_between(&self, i: usize, bounds: &mut DBounds, ymin: f64, ymax: f64, ia: f64) {
        bounds.minx = 0.0;
        bounds.maxx = 0.0;
        let geo = self.geo(i);
        for (sets, _) in &geo.refs {
            find_x_range(&geo.sp, sets, bounds, ymin, ymax, ia);
        }
        find_x_range(&geo.sp, &geo.own, bounds, ymin, ymax, ia);
    }

    /// `SCFindTopXRange` (and `SCFindBottomXRange`): the x range at the
    /// highest (lowest) point. Returns that y.
    fn find_xrange_at_extremum(&self, i: usize, bounds: &mut DBounds, findymax: bool) -> f64 {
        let start = if findymax { -524288.0 } else { 524288.0 };
        let mut yextreme = start;
        bounds.minx = 0.0;
        bounds.maxx = 0.0;
        let geo = self.geo(i);
        for (sets, _) in &geo.refs {
            yextreme = x_range_at_y_extremum(&geo.sp, sets, bounds, findymax, yextreme);
        }
        yextreme = x_range_at_y_extremum(&geo.sp, &geo.own, bounds, findymax, yextreme);
        if yextreme == start { 0.0 } else { yextreme }
    }

    // ------------------------------------------------------ hints

    /// `SCStemCheck`: where an accent centres under (or over) the left,
    /// right or longest stem of `basech` (an `int`), or [`NO_STEM`].
    fn stem_check(&mut self, basech: i64, bb: &DBounds, rbb: &DBounds, pos: u32) -> f64 {
        let Some(sc) = self.get_char(basech) else { return NO_STEM };
        let g = &self.font.glyphs[sc];
        if pref_int("AutoHint", 1) != 0 && lib_flag(g, "changedsincelasthinted") && !lib_flag(g, "manualHints") {
            crate::splinesave::autohint_glyph(self.font, sc);
        }
        let g = &self.font.glyphs[sc];
        let (_, v) = crate::splinesave::glyph_stem_lists(g);
        let hilen = |h: &crate::splinesave::Stem| h.r#where.iter().map(|w| w.1 - w.0).sum::<f64>();
        if !v.is_empty() {
            let best = if pos & CENTERLEFT != 0 {
                let mut b = 0;
                let mut h = 1;
                while h < v.len() && v[h].start < v[b].start + v[b].width {
                    if v[h].start + v[h].width < v[b].start + v[b].width {
                        b = h;
                    }
                    h += 1;
                }
                (v[b].start + v[b].width / 2.0 <= (bb.maxx + bb.minx) / 2.0).then_some(b)
            } else if pos & CENTERRIGHT != 0 {
                let b = v.len() - 1;
                (v[b].start + v[b].width / 2.0 >= (bb.maxx + bb.minx) / 2.0).then_some(b)
            } else {
                let mut b = 0;
                for h in 1..v.len() {
                    if hilen(&v[h]) > hilen(&v[b]) {
                        b = h;
                    }
                }
                Some(b)
            };
            if let Some(b) = best {
                return (v[b].start + v[b].width / 2.0 - (rbb.maxx - rbb.minx) / 2.0 - rbb.minx) as i32 as f64;
            }
        }
        let ds = crate::splinesave::glyph_dstems(g);
        if !ds.is_empty() {
            let (mut lbx, mut rbx) = (0.0f64, 0.0f64);
            for (k, d) in ds.iter().enumerate() {
                let Some(first) = d.r#where.first() else { continue };
                let (mut himin, mut himax) = if first.0 < first.1 { (first.0, first.1) } else { (first.1, first.0) };
                for hi in &d.r#where[1..] {
                    if hi.0 < himin {
                        himin = hi.0;
                    }
                    if hi.1 < himin {
                        himin = hi.1;
                    }
                    if hi.1 > himax {
                        himax = hi.1;
                    }
                    if hi.0 > himax {
                        himax = hi.0;
                    }
                }
                let hibase = if d.unit.1 > 0.0 { himin } else { himax };
                let roff = (d.right.0 - d.left.0).mul_add(d.unit.0, (d.right.1 - d.left.1) * d.unit.1);
                let mut lbxtest = d.unit.0.mul_add(hibase, d.left.0);
                let mut rbxtest = d.unit.0.mul_add(hibase - roff, d.right.0);
                if rbxtest < lbxtest {
                    std::mem::swap(&mut lbxtest, &mut rbxtest);
                }
                if k == 0 || (pos & CENTERLEFT != 0 && rbxtest < rbx) || (pos & CENTERRIGHT != 0 && lbxtest > lbx) {
                    lbx = lbxtest;
                    rbx = rbxtest;
                }
            }
            if lbx < rbx && ((pos & CENTERLEFT != 0 && (lbx + rbx) / 2.0 <= (bb.maxx + bb.minx) / 2.0) || (pos & CENTERRIGHT != 0 && (lbx + rbx) / 2.0 >= (bb.maxx + bb.minx) / 2.0)) {
                return ((lbx + rbx) / 2.0 - (rbb.maxx - rbb.minx) / 2.0 - rbb.minx) as i32 as f64;
            }
        }
        NO_STEM
    }

    // ------------------------------------------------------ references

    /// The glyph's per-reference SFD state lists, one entry per component.
    fn ref_lists(g: &Glyph) -> (Vec<plist::Value>, Vec<plist::Value>) {
        let n = g.components.len();
        let get = |k: &str, def: plist::Value| {
            let mut l = g.lib.get(&attr(k)).and_then(plist::Value::as_array).cloned().unwrap_or_default();
            l.resize(n, def);
            l
        };
        (get("refselected", plist::Value::Boolean(false)), get("refflags", plist::Value::Array(Vec::new())))
    }

    fn set_ref_lists(g: &mut Glyph, sel: Vec<plist::Value>, flags: Vec<plist::Value>) {
        g.lib.insert(attr("refselected"), plist::Value::Array(sel));
        g.lib.insert(attr("refflags"), plist::Value::Array(flags));
    }

    /// A reference's flags: 1 use my metrics, 2 round to grid, 4 point
    /// matching (RefCharCreate rounds).
    fn ref_flags(v: &plist::Value) -> i64 {
        v.as_array().and_then(|a| a.first()).and_then(plist::Value::as_signed_integer).unwrap_or(2)
    }

    fn set_use_my_metrics(&mut self, i: usize, k: usize, on: bool) {
        let g = &mut self.font.glyphs[i];
        let (sel, mut flags) = Self::ref_lists(g);
        let f = Self::ref_flags(&flags[k]);
        let f = if on { f | 1 } else { f & !1 };
        let mut a = flags[k].as_array().cloned().unwrap_or_default();
        if a.is_empty() {
            a.push(plist::Value::Integer(f.into()));
        } else {
            a[0] = plist::Value::Integer(f.into());
        }
        flags[k] = plist::Value::Array(a);
        Self::set_ref_lists(g, sel, flags);
    }

    /// `HasUseMyMetrics`: the reference whose glyph gives the width.
    fn has_use_my_metrics(&self, i: usize) -> Option<usize> {
        let g = &self.font.glyphs[i];
        let (_, flags) = Self::ref_lists(g);
        flags.iter().position(|f| Self::ref_flags(f) & 1 != 0).and_then(|k| self.font.index_of(&g.components[k].base))
    }

    /// `TurnOffUseMyMetrics`.
    fn turn_off_use_my_metrics(&mut self, i: usize) {
        for k in 0..self.font.glyphs[i].components.len() {
            self.set_use_my_metrics(i, k, false);
        }
    }

    /// `_SCAddRef`: the reference goes first in the list.
    fn add_ref_first(&mut self, sc: usize, rsc: usize, transform: [f64; 6]) {
        let layer = self.instance(&self.font.glyphs[rsc].contours, &self.ref_layers(rsc), &transform);
        let mut layers = self.ref_layers(sc);
        layers.insert(0, layer);
        self.inst.insert(sc, layers);
        let base = self.font.glyphs[rsc].name.clone();
        *self.deps.entry(base.clone()).or_insert(0) += 1;
        let g = &mut self.font.glyphs[sc];
        let (mut sel, mut flags) = Self::ref_lists(g);
        sel.insert(0, plist::Value::Boolean(false));
        flags.insert(0, plist::Value::Array(vec![plist::Value::Integer(2.into())]));
        g.components.insert(0, Component { base, transform });
        Self::set_ref_lists(g, sel, flags);
    }

    /// `SCAddRef`.
    fn add_ref_at(&mut self, sc: usize, rsc: usize, xoff: f64, yoff: f64) {
        self.add_ref_first(sc, rsc, [1.0, 0.0, 0.0, 1.0, xoff, yoff]);
    }

    /// `SCRemoveLayerDependents`.
    fn remove_refs(&mut self, sc: usize) {
        self.inst.insert(sc, Vec::new());
        let g = &mut self.font.glyphs[sc];
        for c in std::mem::take(&mut g.components) {
            if let Some(n) = self.deps.get_mut(&c.base) {
                *n = n.saturating_sub(1);
            }
        }
        for k in ["refselected", "refflags"] {
            g.lib.remove(&attr(k));
        }
    }

    /// `SCSynchronizeWidth` with no font view: a base letter's dependents
    /// that had its width follow it.
    fn synchronize_width(&mut self, sc: usize, newwidth: f64, oldwidth: f64, depth: usize) {
        let mut newwidth = newwidth;
        let r = self.has_use_my_metrics(sc);
        self.font.glyphs[sc].lib.remove(&attr("widthset"));
        if let Some(r) = r {
            let rw = self.width(r);
            if oldwidth == rw {
                self.font.glyphs[sc].advance = rw;
                return;
            }
            newwidth = rw;
        }
        if newwidth == oldwidth {
            return;
        }
        self.font.glyphs[sc].advance = int16(newwidth);
        if pref_int("AutoWidthSync", 1) == 0 || depth > 16 {
            return;
        }
        let u = self.uni(sc);
        let isprobablybase = utype::is_alpha(u) && !utype::is_combining(u);
        let name = self.font.glyphs[sc].name.clone();
        let mut dependents: Vec<usize> = Vec::new();
        for (d, g) in self.font.glyphs.iter().enumerate() {
            if g.components.iter().any(|c| c.base == name) && !dependents.contains(&d) {
                dependents.push(d);
            }
        }
        for d in dependents {
            let metrics = self.has_use_my_metrics(d);
            if metrics.is_some_and(|m| m != sc) || (metrics.is_none() && !isprobablybase) {
                continue;
            }
            if self.width(d) == oldwidth {
                self.synchronize_width(d, newwidth, oldwidth, depth + 1);
                self.font.glyphs[d].edited = true;
            }
        }
    }

    // ------------------------------------------------------ accents

    /// `GetGoodAccentGlyph`: the glyph to use for accent `uni` over
    /// `basech`, and whether to turn it upside down.
    fn good_accent_glyph(&self, uni: i64, basech: i64, dot: Option<&str>, destination: Option<usize>) -> (Option<usize>, bool) {
        let mut uni = uni;
        let mut invert = false;
        let mut ach: i64 = -1;
        // A cedilla on g becomes a turned comma above it.
        if uni == 0x327 && basech == 'g' as i64 && self.haschar(0x312, dot, false) {
            uni = 0x312;
        }
        let free = |c: i64| self.get_char_dot(c, dot, false).is_none_or(|g| !self.depends_on(g, destination, 0));
        if self.haschar(uni, dot, true) && free(uni) {
            ach = uni;
        } else if (BOTTOM_ACCENT..=TOP_ACCENT).contains(&uni) && !self.haschar(uni, None, false) {
            let apt = ACCENTS[(uni - BOTTOM_ACCENT) as usize];
            for strict in [true, false] {
                for &it in &apt {
                    if ach != -1 {
                        break;
                    }
                    if self.haschar(it as i64, dot, strict) && free(it as i64) {
                        ach = it as i64;
                    }
                }
            }
        } else {
            ach = uni;
        }
        if ach == -1 {
            if self.haschar(uni, dot, false) && free(uni) {
                ach = uni;
            } else {
                // Inverted accents as a last resort.
                let inverse: &[i64] = match uni {
                    0x30c | 0x32c => &[0x302, 0x2c6, '^' as i64],
                    0x311 | 0x32f => &[0x306, 0x2d8],
                    _ => &[],
                };
                if let Some(&inv) = inverse.iter().find(|&&inv| self.haschar(inv, dot, false) || self.haschar(inv, None, false)) {
                    invert = true;
                    ach = inv;
                }
            }
        }
        let mut rsc = self.get_char_dot(ach, dot, false);
        // Upper case variants of the accent.
        if dot.is_none() && (utype::is_upper(basech) || (0x400..=0x52f).contains(&basech)) {
            let uc_accent = rsc.map(|r| self.font.glyphs[r].name.clone());
            let mut suffixes: Vec<&str> = Vec::new();
            if (0x400..=0x52f).contains(&basech) {
                if utype::is_upper(basech) {
                    suffixes.push("cyrcap");
                }
                suffixes.push("cyr");
            }
            if utype::is_upper(basech) {
                suffixes.push("cap");
            }
            let mut test = None;
            for s in &suffixes {
                if test.is_some() {
                    break;
                }
                // (FontForge dereferences the missing glyph here.)
                if let Some(r) = rsc {
                    test = self.get_named(&format!("{}.{s}", self.font.glyphs[r].name));
                    if test.is_some() {
                        rsc = test;
                    }
                }
                if test.is_none() {
                    test = self.get_named(&format!("uni{:04X}.{s}", ach as u32));
                    if test.is_some() {
                        rsc = test;
                    }
                }
            }
            if test.is_none() && (BOTTOM_ACCENT..=TOP_ACCENT).contains(&uni) && utype::is_upper(basech) {
                // The suffix index has run past the list: "%s" of NULL.
                for &a in &ACCENTS[(uni - BOTTOM_ACCENT) as usize] {
                    if test.is_some() {
                        break;
                    }
                    let acc = if a != 0 { a as i64 } else { uni };
                    let n = crate::namelist::name("Adobe Glyph List", acc as u32);
                    let mut buffer = format!("{}.(null)", n.chars().take(70).collect::<String>());
                    let first = buffer.as_bytes()[0] as i64;
                    if utype::is_lower(first) {
                        let up = char::from_u32(utype::to_upper(first) as u32).unwrap_or('?');
                        buffer.replace_range(..1, &up.to_string());
                        test = self.get_named(&buffer);
                        if test.is_some() {
                            rsc = test;
                        }
                    }
                    if a == 0 {
                        break;
                    }
                }
            }
            if test.is_none()
                && (BOTTOM_ACCENT..BOTTOM_ACCENT + UC_ACCENT_NAMES.len() as i64).contains(&uni)
                && utype::is_upper(basech)
                && let Some(n) = UC_ACCENT_NAMES[(uni - BOTTOM_ACCENT) as usize]
            {
                test = self.get_named(n);
                if test.is_some() {
                    rsc = test;
                }
            }
            if test.is_none()
                && let Some(u) = uc_accent
                && utype::is_lower(u.as_bytes()[0] as i64)
                && utype::is_upper(basech)
            {
                let up = char::from_u32(utype::to_upper(u.as_bytes()[0] as i64) as u32).unwrap_or('?');
                let mut name = u.clone();
                name.replace_range(..1, &up.to_string());
                if let Some(t) = self.get_named(&name) {
                    rsc = Some(t);
                }
            }
        }
        if rsc.is_some_and(|r| self.depends_on(r, destination, 0)) {
            rsc = None;
        }
        (rsc, invert)
    }

    /// A glyph's anchor points with their classes and types.
    fn anchors(&self, i: usize) -> Vec<Ap> {
        let g = &self.font.glyphs[i];
        let kinds = crate::font::anchor_kinds(g);
        g.anchors
            .iter()
            .zip(kinds)
            .filter(|(a, _)| !a.name.starts_with("caret_"))
            .map(|(a, (kind, _))| Ap { class: if kind == "mark" { a.name.strip_prefix('_').unwrap_or(&a.name).to_string() } else { a.name.clone() }, kind, x: a.x, y: a.y })
            .collect()
    }

    /// `AnchorClassMatch` (any class), `AnchorClassMkMkMatch` or
    /// `AnchorClassCursMatch`: the first pair of points that attach.
    fn anchor_match(&self, sc1: usize, sc2: usize, ok: impl Fn(&str, &str) -> bool) -> Option<(Ap, Ap)> {
        let (a1, a2) = (self.anchors(sc1), self.anchors(sc2));
        for p1 in a1 {
            if let Some(k) = a2.iter().position(|p2| p1.class == p2.class && ok(&p1.kind, &p2.kind)) {
                let p2 = a2.into_iter().nth(k)?;
                return Some((p1, p2));
            }
        }
        None
    }

    /// `_SCCenterAccent`: places accent `rsc` (for mark `ch`) on `sc`.
    #[allow(clippy::too_many_arguments)]
    fn center_accent_(&mut self, sc: usize, basersc: Option<usize>, ch: i64, rsc: Option<usize>, ia: f64, basech: i64, invert: bool, pos: u32) {
        let Some(rsc) = rsc else { return };
        let mut pos = pos;
        let mut basersc = basersc;
        let spacing = ((self.em() as i64 * pref_int("AccentOffsetPercent", 6)) / 100) as f64;
        // Accents on Uhorn centre on U; on Ø on O.
        let mut baserch = basech;
        if let Some(temp) = self.get_alternate(basech, None, false) {
            let t = temp.at(0);
            if self.haschar(t, None, false) {
                baserch = t;
            }
        }
        if baserch == 0xf8 {
            baserch = 'o' as i64;
        } else if baserch == 0xd8 {
            baserch = 'O' as i64;
        }
        let mut rbb = DBounds::default();
        self.slanted_bounds(rsc, &mut rbb, ia);
        if ch == 0x328 || ch == 0x327 {
            self.find_top_bounds(rsc, &mut rbb, ia);
            // Should overlap a tiny bit.
            rbb.maxy -= (rbb.maxy - rbb.miny) / 30.0;
        } else if ch == 0x345 {
            self.find_top_bounds(rsc, &mut rbb, ia);
        } else if (pref_int("AccentCenterLowest", 1) != 0 && [0x300, 0x301, 0x30b, 0x30f].contains(&ch)) || ch == 0x309 {
            self.find_bottom_bounds(rsc, &mut rbb, ia);
        } else if basech == 'A' as i64 && ch == 0x30a {
            rbb.miny += (rbb.maxy - rbb.miny) / 30.0;
        }
        let mut bb = DBounds::default();
        let mut ybase = self.slanted_bounds(sc, &mut bb, ia);
        if basersc.is_none() {
            basersc = if baserch != basech && let Some(b) = self.get_char(baserch) { Some(b) } else { Some(sc) };
        }
        if ia == 0.0 && baserch != basech && let Some(b) = basersc {
            let mut bbb = DBounds::default();
            ybase = self.slanted_bounds(b, &mut bbb, ia);
            if utype::pose(ch) & (ABOVE | BELOW) != 0 {
                bbb.maxy = bb.maxy;
                bbb.miny = bb.miny;
            }
            if utype::pose(ch) & (RIGHT | LEFT) != 0 {
                bbb.maxx = bb.maxx;
                bbb.minx = bb.minx;
            }
            bb = bbb;
        }
        let mut transform = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let (xoff, yoff);
        let refs = &self.font.glyphs[sc].components;
        let last_added = if refs.len() >= 2 { self.font.index_of(&refs[0].base).map(|r| (r, refs[0].transform)) } else { None };
        let mkmk = last_added.and_then(|(r, t)| self.anchor_match(r, rsc, |a, b| a == "basemark" && b == "mark").or_else(|| self.anchor_match(r, rsc, |a, b| a == "exit" && b == "entry")).map(|m| (m, t)));
        let based = || basersc.and_then(|b| self.anchor_match(b, rsc, |a, b| (["base", "ligature", "basemark"].contains(&a) && b == "mark") || (a == "exit" && b == "entry"))).filter(|(_, ap2)| ap2.kind == "mark");
        if let Some(((ap1, ap2), t)) = mkmk {
            // Mark to mark on the last accent added (or cursive exit to entry).
            xoff = ap1.x - ap2.x + t[4];
            yoff = ap1.y - ap2.y + t[5];
            pos = utype::pose(ch);
        } else if let Some((ap1, ap2)) = based() {
            xoff = ap1.x - ap2.x;
            yoff = ap1.y - ap2.y;
            pos = utype::pose(ch);
        } else {
            let mut xo;
            let mut yo;
            // A common line for accents over a, e, o and i, u alike.
            if utype::is_lower(basech) || utype::is_upper(basech) {
                let common = self.get_char(if utype::is_lower(basech) { 'o' as i64 } else { 'O' as i64 });
                if let Some(common) = common {
                    let top = self.quick_top(common);
                    if bb.maxy < top {
                        bb.maxx = ia.tan().mul_add(top - bb.maxy, bb.maxx);
                        bb.maxy = top;
                    }
                }
            }
            let mut eta = false;
            if ((0x1f20..=0x1f27).contains(&basech) || [0x1f74, 0x1f75, 0x1fc6, 0x3b7, 0x3ae].contains(&basech)) && ch == 0x345 {
                // Ypogegrammeni rides below the baseline, under the left stem.
                bb.miny = 0.0;
                eta = true;
                let vstem = basersc.and_then(|b| crate::splinesave::glyph_stem_lists(&self.font.glyphs[b]).1.into_iter().next());
                match vstem {
                    Some(v) => {
                        bb.minx = v.start;
                        bb.maxx = bb.minx + v.width;
                    }
                    None => bb.maxx -= (bb.maxx - bb.minx) / 3.0,
                }
            }
            if invert {
                // Turns the accent about its centre.
                transform[0] = -1.0;
                transform[3] = -1.0;
                transform[4] = rbb.maxx + rbb.minx;
                transform[5] = rbb.maxy + rbb.miny;
            }
            if pos == NOPOSDATAGIVEN {
                pos = utype::pose(ch);
                let upper = utype::is_upper(basech);
                if (0x390..=0x3ff).contains(&basech) || (0x1f00..=0x1fff).contains(&basech) {
                    // Psili and friends centre over lower case, kern left of capitals.
                    if [0x1fbf, 0x1fef, 0x1ffe].contains(&basech) && [0x1fbf, 0x1fef, 0x1ffe, 0x1fbd, 0x1ffd].contains(&ch) {
                        pos = ABOVE | RIGHT;
                    } else if upper && [0x313, 0x314, 0x301, 0x300, 0x30d, 0x1ffe, 0x1fbf, 0x1fcf, 0x1fdf, 0x1fbd, 0x1fef, 0x1ffd, 0x1fcd, 0x1fdd, 0x1fce, 0x1fde].contains(&ch) {
                        pos = ABOVE | LEFT;
                    } else if upper && ch == 0x1fbe {
                        pos = RIGHT;
                    } else if [0x1fcd, 0x1fdd, 0x1fce, 0x1fde, 0x1ffe, 0x1fbf, 0x1fcf, 0x1fdf, 0x384].contains(&ch) {
                        pos = ABOVE;
                    }
                } else if (basech == 0x1ffe || basech == 0x1fbf) && (ch == 0x301 || ch == 0x300) {
                    pos = RIGHT;
                } else if self.uni(sc) == 0x1fbe && ch == 0x345 {
                    pos = RIGHT;
                } else if basech == 'l' as i64 && ch == 0xb7 {
                    pos = RIGHT | OVERSTRIKE;
                } else if basech == 'L' as i64 && ch == 0xb7 {
                    pos = OVERSTRIKE;
                } else if ch == 0xb7 {
                    pos = RIGHT;
                } else if basech == 'A' as i64 && ch == 0x30a {
                    // Aring usually touches.
                    pos = ABOVE | TOUCHING;
                } else if ['A', 'a', 'E', 'u'].iter().any(|c| *c as i64 == basech) && ch == 0x328 {
                    // Polish ogonek off to the right.
                    pos = BELOW | CENTERRIGHT | TOUCHING;
                } else if ['N', 'n', 'K', 'k', 'R', 'r', 'H', 'h'].iter().any(|c| *c as i64 == basech) && ch == 0x327 {
                    // Cedilla under the left stem.
                    pos = BELOW | CENTERLEFT | TOUCHING;
                }
                if basech == 0x391 && pos == (ABOVE | LEFT) {
                    bb.minx += (bb.maxx - bb.minx) / 4.0;
                }
            }
            let scu = self.uni(sc);
            if scu == 0x149 {
                pos = ABOVE | LEFT;
            } else if scu == 0x13d || scu == 0x13e || [0x10f, 0x13d, 0x13e, 0x165].contains(&scu) {
                pos = ABOVE | RIGHT;
            } else if [0x1fbd, 0x1fbf, 0x1ffe, 0x1fc0].contains(&scu) && bb.maxy == 0.0 && bb.miny == 0.0 {
                // Accents built on top of space.
                bb.maxy = (7 * crate::pfminfo::ascent(self.font) / 10) as f64;
            }
            if pos & ABOVE != 0 && pos & (LEFT | RIGHT) != 0 {
                yo = bb.maxy - rbb.maxy;
            } else if pos & ABOVE != 0 {
                yo = bb.maxy - rbb.miny;
                if pos & TOUCHING == 0 {
                    yo += spacing;
                }
            } else if pos & BELOW != 0 {
                yo = bb.miny - rbb.maxy;
                if pos & TOUCHING == 0 {
                    yo -= spacing;
                }
            } else if pos & OVERSTRIKE != 0 {
                yo = bb.miny - rbb.miny + ((bb.maxy - bb.miny) - (rbb.maxy - rbb.miny)) / 2.0;
            } else {
                yo = bb.miny - rbb.miny;
            }
            if pos & (ABOVE | BELOW) != 0 {
                // Over an asymmetric letter like C centre on its highest point.
                if pos & ABOVE != 0 {
                    if pref_int("CharCenterHighest", 1) != 0 {
                        if !['b', 'd', 'h', 'n', 'r', '\u{f8}', 'B', 'D', 'L', '\u{d8}'].iter().any(|c| *c as i64 == basech) {
                            ybase = self.find_xrange_at_extremum(sc, &mut bb, true);
                        }
                        let stemmed = (basech == 'h' as i64 && ch == 0x307)
                            || ['i' as i64, 'j' as i64, 0x131, 0xf6be, 0x237].contains(&basech)
                            || (basech == 'k' as i64 && ch == 0x301)
                            || (baserch == 'L' as i64 && (ch == 0x301 || ch == 0x304))
                            || basech == 'l' as i64
                            || basech == 't' as i64;
                        if stemmed {
                            let x = self.stem_check(basech, &bb, &DBounds::default(), pos);
                            if x != NO_STEM {
                                // Over the stem of t.
                                bb.minx = x;
                                bb.maxx = x;
                            }
                        }
                    }
                } else if pos & BELOW != 0 && !eta && pref_int("CharCenterHighest", 1) != 0 {
                    ybase = self.find_xrange_at_extremum(sc, &mut bb, false);
                }
            }
            if utype::is_upper(basech) && ch == 0x342 {
                // Rides above the psili on the left.
                xo = bb.minx - rbb.minx;
            } else if pos & LEFT != 0 {
                xo = bb.minx - spacing - rbb.maxx;
            } else if pos & RIGHT != 0 {
                xo = bb.maxx - rbb.minx + spacing / 2.0;
                if pos & TOUCHING == 0 {
                    xo += spacing;
                }
            } else {
                let stem = if pos & (CENTERLEFT | CENTERRIGHT) != 0 { self.stem_check(basech, &bb, &rbb, pos) } else { NO_STEM };
                xo = if stem != NO_STEM {
                    stem
                } else if pos & CENTERLEFT != 0 {
                    bb.minx + (bb.maxx - bb.minx) / 2.0 - rbb.maxx
                } else if pos & LEFTEDGE != 0 {
                    bb.minx - rbb.minx
                } else if pos & CENTERRIGHT != 0 {
                    bb.minx + (bb.maxx - bb.minx) / 2.0 - rbb.minx
                } else if pos & RIGHTEDGE != 0 {
                    bb.maxx - rbb.maxx
                } else {
                    bb.minx - rbb.minx + ((bb.maxx - bb.minx) - (rbb.maxx - rbb.minx)) / 2.0
                };
            }
            if ia != 0.0 {
                let italicoff = (-ia).tan() * (rbb.miny + yo - ybase);
                xo += italicoff;
            }
            xoff = xo;
            yoff = yo;
        }
        transform[4] += xoff;
        transform[5] += yoff;
        if std::env::var("FONTWORKS_FVC_DEBUG").is_ok() {
            eprintln!("CA {} ch={ch:x} basech={basech:x} rsc={} pos={pos:x} ia={ia} bb=({},{},{},{}) rbb=({},{},{},{}) off=({xoff},{yoff})", self.font.glyphs[sc].name, self.font.glyphs[rsc].name, bb.minx, bb.miny, bb.maxx, bb.maxy, rbb.minx, rbb.miny, rbb.maxx, rbb.maxy);
        }
        self.add_ref_first(sc, rsc, transform);
        if pos != NOPOSDATAGIVEN && pos & RIGHT != 0 {
            let w = self.width(sc);
            self.synchronize_width(sc, w + rbb.maxx - rbb.minx + spacing, w, 0);
        }
        if pos != NOPOSDATAGIVEN && pos & (LEFT | RIGHT | CENTERLEFT | LEFTEDGE | CENTERRIGHT | RIGHTEDGE) != 0 {
            self.turn_off_use_my_metrics(sc);
        }
    }

    /// `SCCenterAccent`.
    fn center_accent(&mut self, sc: usize, basersc: Option<usize>, ch: i64, ia: f64, basech: i64, dot: Option<&str>) {
        let (rsc, invert) = self.good_accent_glyph(ch, basech, dot, Some(sc));
        self.center_accent_(sc, basersc, ch, rsc, ia, basech, invert, NOPOSDATAGIVEN);
    }

    /// `SCPutRefAfter`: the next part of a ligature (or Hangul jamo).
    fn put_ref_after(&mut self, sc: usize, ch: i64, dot: Option<&str>) {
        let mut rsc = self.get_char(ch);
        if let Some(dot) = dot {
            rsc = match rsc {
                Some(r) => self.get_named(&format!("{}{dot}", self.font.glyphs[r].name)),
                None => self.get_named(&format!("{}{dot}", std_glyph_name(ch))),
            };
        }
        // (FontForge dereferences the missing glyph.)
        let Some(rsc) = rsc else { return };
        let full = self.uni(sc);
        let spacing = ((self.em() as i64 * pref_int("AccentOffsetPercent", 6)) / 100) as f64;
        if !(0x1100..=0x11ff).contains(&full) {
            let w = self.width(sc);
            self.add_ref_at(sc, rsc, w, 0.0);
            self.font.glyphs[sc].advance = int16(w + self.width(rsc));
        } else if (ch == 0x110b && ![0x1135, 0x1147, 0x114d].contains(&full)) || (ch == 0x11bc && full != 0x11ee) || [0x1182, 0x1183, 0x1187].contains(&full) || (full == 0x118b && ch == 0x1173) || full == 0x118d || full == 0x1193 || (0x1195..=0x1197).contains(&full) || full == 0x119d || full == 0x11a0 {
            // These jamo ride underneath.
            let (bb, rbb) = (self.quick_bounds(sc), self.quick_bounds(rsc));
            self.add_ref_at(sc, rsc, (bb.maxx + bb.minx) / 2.0 - (rbb.maxx + rbb.minx) / 2.0, bb.miny - spacing - rbb.maxy);
        } else {
            // Jamo snuggle up to one another, ignoring the width.
            let (bb, rbb) = (self.quick_bounds(sc), self.quick_bounds(rsc));
            self.add_ref_at(sc, rsc, bb.maxx + spacing - rbb.minx, 0.0);
        }
    }

    /// `SCMakeBaseReference`: the base glyph's reference and width.
    fn make_base_reference(&mut self, sc: usize, ch: i64) -> bool {
        let name = self.font.glyphs[sc].name.clone();
        let dot = name.find('.').map(|p| name[p..].to_string());
        let user_decomp = self.font.glyphs[sc].lib.contains_key(&attr("user_decomp"));
        let mut rsc = match (&dot, user_decomp) {
            (Some(d), false) => self.get_named(&format!("{}{d}", std_glyph_name(ch))),
            _ => self.get_char(ch),
        };
        if rsc.is_none() && dot.is_none() && [0x131, 0xf6be, 0x237].contains(&ch) {
            let c = if ch == 0x131 { 'i' } else { 'j' };
            rsc = self.get_char(c as i64);
            if rsc.is_some() && !self.font.extra.lib.contains_key(&attr("dotlesswarn")) {
                eprintln!("{}", if c == 'i' { "Your font is missing the dotlessi glyph,\nplease add it and remake your accented glyphs" } else { "Your font is missing the uni0237 glyph,\nand the deprecated dotlessj glyph,\nplease add the former and remake your accented glyphs" });
                self.font.extra.lib.insert(attr("dotlesswarn"), plist::Value::Boolean(true));
            }
        }
        let Some(rsc) = rsc else { return false };
        self.font.glyphs[sc].advance = self.width(rsc);
        // A reference to space would be invisible.
        if ch != ' ' as i64 {
            self.add_ref_at(sc, rsc, 0.0, 0.0);
        }
        true
    }

    /// `DoSpaces`.
    fn do_spaces(&mut self, sc: usize) {
        let uni = self.uni(sc);
        let em = self.em();
        let drawn_width = |c: char| self.get_char(c as i64).filter(|t| !self.font.glyphs[*t].contours.is_empty() || !self.font.glyphs[*t].components.is_empty()).map(|t| self.width(t));
        let width = if utype::is_zero_width(uni) {
            0.0
        } else {
            match uni {
                0x2000 | 0x2002 => (em / 2) as f64,
                0x2001 | 0x2003 => em as f64,
                0x2004 => (em / 3) as f64,
                0x2005 => (em / 4) as f64,
                0x2006 => (em / 6) as f64,
                0x2009 => (em / 10) as f64,
                0x200a => (em / 100) as f64,
                0x2007 => drawn_width('0').unwrap_or((em / 2) as f64),
                0x2008 => drawn_width('.').unwrap_or((em / 4) as f64),
                0x20 => drawn_width('I').unwrap_or((em / 4) as f64),
                _ => (em / 3) as f64,
            }
        };
        let g = &mut self.font.glyphs[sc];
        g.advance = width;
        g.lib.remove(&attr("widthset"));
        g.mark_changed();
    }

    /// `DoRules`: dashes as a bar the hyphen's height.
    fn do_rules(&mut self, sc: usize) {
        let uni = self.uni(sc);
        let em = self.em();
        let drawn = |c: char| self.get_char(c as i64).filter(|t| !self.font.glyphs[*t].contours.is_empty() || !self.font.glyphs[*t].components.is_empty());
        let width: i32 = match uni {
            0x2d => em / 3,
            0x2010 | 0x2011 => drawn('-').map_or((4 * em) / 10, |t| self.width(t) as i32),
            0x2012 => drawn('0').map_or(em / 2, |t| self.width(t) as i32),
            0x2013 => em / 2,
            0x2014 | 0x30fc => em,
            // French quotation dash.
            0x2015 => 2 * em,
            _ => em / 3,
        };
        let (height, lbearing, rbearing, ypos) = match drawn('-') {
            None => {
                let mut lb = (em / 10) as f64;
                if lb + lb > (2 * width / 3) as f64 {
                    lb = (width / 4) as f64;
                }
                ((em / 10) as f64, lb, lb, (em / 4) as f64)
            }
            Some(t) => {
                let b = self.find_bounds(t);
                (b.maxy - b.miny, b.minx, self.width(t) - b.maxx, b.miny)
            }
        };
        let w = width as f64;
        let p = |x: f64, y: f64| Point::new(x, y, PointType::Line);
        let g = &mut self.font.glyphs[sc];
        g.contours = vec![Contour { points: vec![p(lbearing, ypos), p(lbearing, ypos + height), p(w - rbearing, ypos + height), p(w - rbearing, ypos)] }];
        g.advance = w;
        g.lib.remove(&attr("widthset"));
        g.mark_changed();
    }

    /// `DoRotation`: the glyph turned a quarter for vertical writing.
    fn do_rotation(&mut self, sc: usize) {
        let Some(base) = self.rotation_base(&Sc::of(self.font, sc)) else { return };
        let (asc, desc) = (crate::pfminfo::ascent(self.font) as f64, crate::pfminfo::descent(self.font) as f64);
        let t = [0.0, -1.0, 1.0, 0.0, desc, asc];
        let contours = self.instance(&self.font.glyphs[base].contours, &self.ref_layers(base), &t);
        let em = self.em() as f64;
        let g = &mut self.font.glyphs[sc];
        g.contours = contours;
        g.advance = em;
        g.mark_changed();
    }

    /// `SCMakeRightToLeftLig`: the last letter first, in final, medial and
    /// initial forms.
    fn make_right_to_left_lig(&mut self, sc: usize, start: &[i64]) -> bool {
        let Some(&last) = start.last() else { return false };
        let mut ch = last;
        if (0x621..=0x6ff).contains(&ch)
            && let Some(f) = utype::arabic_form(ch)
            && f.final_ != 0
            && self.haschar(f.final_ as i64, None, false)
        {
            ch = f.final_ as i64;
        }
        if !self.make_base_reference(sc, ch) {
            return false;
        }
        for k in (0..start.len() - 1).rev() {
            let mut ch = start[k];
            if (0x621..=0x6ff).contains(&ch)
                && let Some(f) = utype::arabic_form(ch)
            {
                let alt = if k == 0 { f.initial } else { f.medial } as i64;
                if alt != 0 && self.haschar(alt, None, false) {
                    ch = alt;
                }
            }
            self.put_ref_after(sc, ch, None);
        }
        true
    }

    /// `SCBuildHangul`: the jamo on top of each other, the widest's width.
    fn build_hangul(&mut self, sc: usize, pt: &[i64]) {
        self.font.glyphs[sc].advance = 0.0;
        for &c in pt {
            if let Some(rsc) = self.get_char(c) {
                self.add_ref_at(sc, rsc, 0.0, 0.0);
                if self.width(rsc) > self.width(sc) {
                    self.font.glyphs[sc].advance = self.width(rsc);
                }
            }
        }
    }

    /// `_SCMakeDotless` without doing it: whether i (j) has contours below
    /// the x-height.
    fn make_dotless_check(&self, uni: i64) -> bool {
        self.dotless_parts(uni).is_some_and(|p| !p.is_empty())
    }

    /// The contours of i (j) that start below the x-height, or None when
    /// there is nothing to work from.
    fn dotless_parts(&self, uni: i64) -> Option<Vec<Contour>> {
        if ![0x131, 0xf6be, 0x237].contains(&uni) {
            return None;
        }
        let sc = self.get_char(if uni == 0x131 { 'i' } else { 'j' } as i64)?;
        let xsc = self.get_char('x' as i64);
        let g = &self.font.glyphs[sc];
        if g.contours.is_empty() || !g.components.is_empty() || xsc.is_none() {
            return None;
        }
        let bd = super::stemdb::quick_blues(self.font);
        if bd.xheight == 0.0 {
            return None;
        }
        let mut sp = Splines { p: Vec::new(), s: Vec::new(), sets: Vec::new(), order2: self.order2 };
        let mut out = Vec::new();
        for c in &g.contours {
            let sets = self.add_contours(&mut sp, std::slice::from_ref(c));
            if set_quick_bounds(&sp, &sets).miny < bd.xheight {
                out.push(c.clone());
            }
        }
        Some(out)
    }

    /// `SCMakeDotless`: dotless i (j) from i's (j's) contours below the
    /// x-height.
    fn make_dotless(&mut self, dotless: usize) {
        let uni = self.uni(dotless);
        let Some(head) = self.dotless_parts(uni).filter(|h| !h.is_empty()) else { return };
        let src = self.get_char(if uni == 0x131 { 'i' } else { 'j' } as i64).expect("checked");
        self.remove_refs(dotless);
        let w = self.width(src);
        let g = &mut self.font.glyphs[dotless];
        g.contours = head;
        g.advance = w;
        g.mark_changed();
    }

    /// `SCBuildComposit` on the foreground.
    fn build_composit(&mut self, sc: usize, accent_hint: bool) {
        let me = Sc::of(self.font, sc);
        if !self.is_something_buildable(&me, false) {
            return;
        }
        self.font.glyphs[sc].contours.clear();
        self.remove_refs(sc);
        self.font.glyphs[sc].advance = 0.0;
        let u = me.uni;
        if utype::is_zero_width(u) || (0x2000..=0x200f).contains(&u) {
            self.do_spaces(sc);
            return;
        } else if (0x2010..=0x2015).contains(&u) {
            self.do_rules(sc);
            return;
        } else if self.is_rotatable(&me) {
            self.do_rotation(sc);
            return;
        } else if [0x131, 0x237, 0xf6be].contains(&u) {
            self.make_dotless(sc);
            return;
        }
        let mut ia = self.font.info.italic_angle;
        if ia == 0.0 {
            let bounds = |i: usize| {
                let b = self.find_bounds(i);
                (b.miny, b.maxy)
            };
            ia = crate::autowidth::guess_italic_angle(self.font, bounds);
        }
        let ia = ia * std::f64::consts::PI / 180.0;
        let dot = me.name.find('.').map(|p| me.name[p..].to_string());
        let dot = dot.as_deref();
        let Some(all) = self.get_alternate(u, Some(&me), false) else { return };
        let mut ch = all.at(0);
        let mut pt = 1;
        if dot.is_none() && (ch == 'i' as i64 || ch == 'j' as i64 || ch == 0x456) {
            // An accent above takes the dot off i and j.
            if all.to_vec().iter().skip(1).any(|c| utype::pose(*c) == ABOVE) {
                if ch == 'i' as i64 || ch == 0x456 {
                    ch = 0x131;
                } else if ch == 'j' as i64 {
                    ch = if self.haschar(0x237, None, false) { 0x237 } else { 0xf6be };
                }
            }
        }
        if (0xac00..=0xd7a3).contains(&u) {
            self.build_hangul(sc, &all.to_vec());
        } else if utype::is_right_to_left(ch) && !utype::is_combining(all.at(1)) {
            self.make_right_to_left_lig(sc, &all.to_vec());
        } else {
            if !self.make_base_reference(sc, ch) {
                return;
            }
            // The base reference, kept last as accents go in front.
            let base = self.font.glyphs[sc].components.first().map(|_| self.font.glyphs[sc].components.len() - 1);
            let base_sc = base.and_then(|k| self.font.index_of(&self.font.glyphs[sc].components[k].base));
            if let (Some(k), Some(b)) = (base, base_sc)
                && self.width(sc) == self.width(b)
            {
                self.set_use_my_metrics(sc, k, true);
            }
            let ud = self.font.glyphs[sc].lib.contains_key(&attr("user_decomp"));
            // The string is read as it is now: placing an accent looks up
            // the base's own alternates, which can write over it.
            loop {
                let c = all.at(pt);
                // B7, the centred dot, is an accent for L·, a ligature for l·.
                let accent = utype::is_combining(c) || (ud && c != 0 && accent_hint) || (ch == 'L' as i64 && c == 0xb7) || c == 0x384 || c == 0x385 || (0x1fbd..=0x1fff).contains(&c);
                if !accent {
                    break;
                }
                self.center_accent(sc, base_sc, c, ia, ch, dot);
                pt += 1;
            }
            while all.at(pt) != 0 {
                if base.is_some() {
                    // The base is still last.
                    let k = self.font.glyphs[sc].components.len() - 1;
                    self.set_use_my_metrics(sc, k, false);
                }
                self.put_ref_after(sc, all.at(pt), dot);
                pt += 1;
            }
        }
        self.font.glyphs[sc].mark_changed();
    }
}

/// `SplineSetQuickBounds`: points, and controls that exist.
fn set_quick_bounds(sp: &Splines, sets: &[Ss]) -> DBounds {
    let mut b = DBounds { minx: 1e10, miny: 1e10, maxx: -1e10, maxy: -1e10 };
    for &ss in sets {
        for p in sp.set_points(ss) {
            let p = &sp.p[p];
            let mut pts = vec![p.me];
            if !p.noprevcp {
                pts.push(p.prevcp);
            }
            if !p.nonextcp {
                pts.push(p.nextcp);
            }
            for q in pts {
                if q.y < b.miny {
                    b.miny = q.y;
                }
                if q.x < b.minx {
                    b.minx = q.x;
                }
                if q.y > b.maxy {
                    b.maxy = q.y;
                }
                if q.x > b.maxx {
                    b.maxx = q.x;
                }
            }
        }
    }
    if b.minx > 65536.0 {
        b.minx = 0.0;
    }
    if b.miny > 65536.0 {
        b.miny = 0.0;
    }
    if b.maxx < -65536.0 {
        b.maxx = 0.0;
    }
    if b.maxy < -65536.0 {
        b.maxy = 0.0;
    }
    b
}

/// `SplineSetQuickTop`.
fn quick_top(sp: &Splines, sets: &[Ss]) -> f64 {
    let mut max = -1e10f64;
    for &ss in sets {
        for p in sp.set_points(ss) {
            if sp.p[p].me.y > max {
                max = sp.p[p].me.y;
            }
        }
    }
    // An empty glyph's top is 0.
    if max < -65536.0 { 0.0 } else { max }
}

/// `_SplineSetFindXRange`: the x range of the points between ymin and
/// ymax, each moved back along the italic angle.
fn find_x_range(sp: &Splines, sets: &[Ss], bounds: &mut DBounds, ymin: f64, ymax: f64, ia: f64) {
    let tia = ia.tan();
    for &ss in sets {
        for p in sp.set_points(ss) {
            let me = sp.p[p].me;
            if me.y >= ymin && me.y <= ymax {
                let xadjust = tia.mul_add(me.y - ymin, me.x);
                if bounds.minx == 0.0 && bounds.maxx == 0.0 {
                    bounds.minx = xadjust;
                    bounds.maxx = xadjust;
                } else {
                    if xadjust < bounds.minx {
                        bounds.minx = xadjust;
                    }
                    if xadjust > bounds.maxx {
                        bounds.maxx = xadjust;
                    }
                }
            }
        }
    }
}

/// `_SplineSetFindXRangeAtYExtremum`.
fn x_range_at_y_extremum(sp: &Splines, sets: &[Ss], bounds: &mut DBounds, findymax: bool, yextreme: f64) -> f64 {
    let mut yextreme = yextreme;
    let at = |s: &crate::autowidth::Spline1, t: f64| s.a.mul_add(t, s.b).mul_add(t, s.c).mul_add(t, s.d);
    for &ss in sets {
        for s in sp.set_splines(ss) {
            let sl = &sp.s[s];
            let (from, to) = (&sp.p[sl.from], &sp.p[sl.to]);
            let ys = [from.me.y, from.nextcp.y, to.me.y, to.prevcp.y];
            let skip = if findymax { ys.iter().all(|y| yextreme > *y) } else { ys.iter().all(|y| yextreme < *y) };
            if skip {
                continue;
            }
            // This spline might pass the extreme so far.
            let (t1, t2) = find_extrema(&sl.s[1]);
            let (mut y0, mut t0) = (from.me.y, 0.0);
            let (mut y3, mut t3) = (to.me.y, 1.0);
            if t1 != -1.0 {
                let y1 = at(&sl.s[1], t1);
                if y1 > y0 {
                    y0 = y1;
                    t0 = t1;
                }
            }
            if t2 != -1.0 {
                let y2 = at(&sl.s[1], t2);
                if y2 > y3 {
                    y3 = y2;
                    t3 = t2;
                }
            }
            for (y, t) in [(y0, t0), (y3, t3)] {
                if (findymax && y > yextreme + 0.1) || (!findymax && y < yextreme - 0.1) {
                    bounds.miny = y;
                    bounds.maxy = y;
                    yextreme = y;
                    let x = at(&sl.s[0], t);
                    bounds.minx = x;
                    bounds.maxx = x;
                } else if (findymax && y >= yextreme - 0.1) || (!findymax && y <= yextreme + 1.0) {
                    let x = at(&sl.s[0], t);
                    if x > bounds.maxx {
                        bounds.maxx = x;
                    } else if x < bounds.minx {
                        bounds.minx = x;
                    }
                }
            }
        }
    }
    yextreme
}

// ------------------------------------------------------------ entry points

/// `SFIsSomethingBuildable`.
pub fn is_something_buildable(font: &mut Font, sc: &Sc, onlyaccents: bool) -> bool {
    Ctx::new(font).is_something_buildable(sc, onlyaccents)
}

/// `SFGetAlternate`: what the glyph (or code point) is built from.
pub fn get_alternate(font: &mut Font, base: i64, sc: Option<&Sc>, nocheck: bool) -> Option<Vec<i64>> {
    Ctx::new(font).get_alternate(base, sc, nocheck).map(|a| a.to_vec())
}

/// Python's `glyph.build()`: `SCBuildComposit` when the glyph is
/// buildable. `cache` carries the references' splines between calls.
pub fn glyph_build(font: &mut Font, idx: usize, accent_hint: bool, cache: &mut RefCache) {
    let mut cx = Ctx::cached(font, std::mem::take(cache));
    if cx.is_something_buildable(&Sc::of(cx.font, idx), false) {
        cx.build_composit(idx, accent_hint);
    }
    *cache = cx.into_cache();
}

/// `SCBuildComposit` alone (small capitals and sub/superscripts call it
/// on a `.sc` glyph).
pub fn build_composit(font: &mut Font, idx: usize, accent_hint: bool) {
    Ctx::new(font).build_composit(idx, accent_hint);
}

/// `FVBuildAccent`: builds each selected encoding slot that can be built,
/// in slot order, making the glyph of an empty slot (SFMakeChar) when it
/// can be. `slots` are the selected slots with their glyph, if any; for
/// an empty slot, the dummy's code point and name. Returns the glyphs
/// made, with their slots.
pub fn build_accent(font: &mut Font, slots: &[(i64, Option<usize>, i64, String)], onlyaccents: bool, cache: &mut RefCache) -> Vec<(usize, i64)> {
    let mut cx = Ctx::cached(font, std::mem::take(cache));
    let mut ticked = vec![false; cx.font.glyphs.len()];
    let mut made = Vec::new();
    for (slot, gid, uni, name) in slots {
        let sc = match gid {
            Some(g) if ticked.get(*g).copied().unwrap_or(false) => continue,
            Some(g) => Sc::of(cx.font, *g),
            None => Sc { name: name.clone(), uni: *uni, idx: None },
        };
        if !cx.is_something_buildable(&sc, onlyaccents) {
            continue;
        }
        let idx = match sc.idx {
            Some(i) => i,
            None => {
                // SFMakeChar: an em wide (a mark none), its width not set.
                let width = if utype::is_combining(*uni) { 0.0 } else { cx.em() as f64 };
                let c = u32::try_from(*uni).ok().and_then(char::from_u32);
                let Ok(i) = cx.font.add_glyph(name, c, width) else { continue };
                let g = &mut cx.font.glyphs[i];
                g.lib.insert(attr("widthset"), plist::Value::Boolean(false));
                g.lib.insert(attr("slot"), plist::Value::Integer((*slot).into()));
                if *uni != -1 {
                    cx.chars.entry(*uni).or_insert(i);
                }
                ticked.resize(cx.font.glyphs.len(), false);
                made.push((i, *slot));
                i
            }
        };
        ticked[idx] = true;
        cx.build_composit(idx, onlyaccents);
    }
    *cache = cx.into_cache();
    made
}

/// `SCBuildDummy`: the code point and name of an empty encoding slot.
pub fn dummy_for_slot(font: &Font, slot: i64) -> (i64, String) {
    let uni = crate::encoding::slot_unicode(font, slot);
    if uni != -1 {
        return (uni, std_glyph_name(uni));
    }
    let mut name = format!("NameMe.{slot}");
    let mut j = 0;
    while font.index_of(&name).is_some() {
        j += 1;
        name = format!("NameMe.{slot}.{j}");
    }
    (uni, name)
}

/// `SCAppendAccent`: adds accent `name` (or code point `uni`) to a glyph
/// built of a base reference, as Build Accented would place it. Errors as
/// FontForge's: 1 no base reference, 2 no such accent.
pub fn append_accent(font: &mut Font, idx: usize, name: Option<&str>, uni: i64, pos: u32, cache: &mut RefCache) -> Result<(), i32> {
    let mut cx = Ctx::cached(font, std::mem::take(cache));
    let r = cx.append_accent(idx, name, uni, pos);
    *cache = cx.into_cache();
    r
}

impl Ctx<'_> {
    fn append_accent(&mut self, idx: usize, name: Option<&str>, uni: i64, pos: u32) -> Result<(), i32> {
        let cx = self;
    let Some(last) = cx.font.glyphs[idx].components.last().and_then(|c| cx.font.index_of(&c.base)) else { return Err(1) };
    let basech = cx.uni(last);
    let mut ia = cx.font.info.italic_angle;
    if ia == 0.0 {
        let bounds = |i: usize| {
            let b = cx.find_bounds(i);
            (b.miny, b.maxy)
        };
        ia = crate::autowidth::guess_italic_angle(cx.font, bounds);
    }
    let ia = ia * std::f64::consts::PI / 180.0;
    let mut uni = uni;
    let mut invert = false;
    let mut asc = cx.get_char(uni).or_else(|| name.and_then(|n| cx.get_named(n)));
    if asc.is_some() && uni == -1 {
        uni = cx.uni(asc.unwrap_or(0));
    } else if asc.is_none() && uni != -1 {
        (asc, invert) = cx.good_accent_glyph(uni, basech, None, Some(idx));
    }
    let Some(asc) = asc else { return Err(2) };
    let aname = cx.font.glyphs[asc].name.clone();
    if uni == -1
        && let Some(p) = aname.find('.').filter(|p| *p < 100)
    {
        uni = uni_from_name(&aname[..p]);
    }
    if uni <= BOTTOM_ACCENT || uni >= TOP_ACCENT {
        // The combining mark this glyph stands for keeps the positioning.
        if let Some(i) = (BOTTOM_ACCENT..=TOP_ACCENT).find(|i| ACCENTS[(i - BOTTOM_ACCENT) as usize].iter().any(|a| *a as i64 == uni)) {
            uni = i;
        }
    }
    cx.center_accent_(idx, Some(last), uni, Some(asc), ia, basech, invert, pos);
    cx.font.glyphs[idx].mark_changed();
    Ok(())
    }
}

// ------------------------------------------------------------ tables

/// `accents`: per combining mark U+0300..=U+0345 the glyphs that can stand
/// in for it, best first (FontForge pads each row with 0 and ends the table
/// with 0xffff).
const ACCENTS: [[u32; 4]; 71] = [
    [0x2cb, 0x300, 0x60, 0x0], [0x2ca, 0x301, 0xb4, 0x0], [0x2c6, 0x302, 0x5e, 0x0], [0x2dc, 0x303, 0x7e, 0x0], [0x2c9, 0x304, 0xaf, 0x0], [0x305, 0xaf, 0x0, 0x0],
    [0x2d8, 0x306, 0x0, 0x0], [0x2d9, 0x307, 0x2e, 0x0], [0xa8, 0x308, 0x0, 0x0], [0x2c0, 0x0, 0x0, 0x0], [0x2da, 0xb0, 0x0, 0x0], [0x2dd, 0x0, 0x0, 0x0],
    [0x2c7, 0x0, 0x0, 0x0], [0x2c8, 0x384, 0x30d, 0x27], [0x30e, 0x22, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0],
    [0x2bb, 0x0, 0x0, 0x0], [0x2bc, 0x313, 0x2c, 0x0], [0x2bd, 0x0, 0x0, 0x0], [0x2bc, 0x315, 0x2c, 0x0], [0x316, 0x60, 0x2cb, 0x0], [0x317, 0xb4, 0x2ca, 0x0],
    [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x31b, 0x2c, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x2d4, 0x0, 0x0, 0x0],
    [0x2d5, 0x0, 0x0, 0x0], [0x2d6, 0x31f, 0x2b, 0x0], [0x2d7, 0x320, 0x2d, 0x0], [0x2b2, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x323, 0x2d9, 0x2e, 0x0],
    [0x324, 0xa8, 0x0, 0x0], [0x325, 0x2da, 0xb0, 0x0], [0x326, 0x2bc, 0x2c, 0x0], [0xb8, 0x0, 0x0, 0x0], [0x2db, 0x0, 0x0, 0x0], [0x329, 0x2c8, 0x384, 0x27],
    [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x32c, 0x2c7, 0x0, 0x0], [0x32d, 0x2c6, 0x52, 0x0], [0x32e, 0x2d8, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0],
    [0x330, 0x2dc, 0x7e, 0x0], [0x331, 0xaf, 0x2c9, 0x0], [0x332, 0x5f, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x334, 0x2dc, 0x7e, 0x0], [0x335, 0x2d, 0x0, 0x0],
    [0x336, 0x5f, 0x0, 0x0], [0x337, 0x2f, 0x0, 0x0], [0x338, 0x2f, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0],
    [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x0, 0x0, 0x0, 0x0], [0x340, 0x60, 0x2cb, 0x0], [0x341, 0xb4, 0x2ca, 0x0],
    [0x342, 0x2dc, 0x7e, 0x0], [0x343, 0x2bc, 0x2c, 0x0], [0x0, 0x0, 0x0, 0x0], [0x37a, 0x0, 0x0, 0x0], [0xffff, 0x0, 0x0, 0x0],
];

/// `unicode_greekalts`: U+1F00..=U+1FFF from the spacing Greek accents
/// FontForge places, not the Latin combining marks Unicode decomposes to.
const GREEK_ALTS: [[u32; 3]; 256] = [
    [0x3b1, 0x1fbf, 0x0], [0x3b1, 0x1ffe, 0x0], [0x3b1, 0x1fcd, 0x0], [0x3b1, 0x1fdd, 0x0], [0x3b1, 0x1fce, 0x0], [0x3b1, 0x1fde, 0x0], [0x3b1, 0x1fcf, 0x0], [0x3b1, 0x1fdf, 0x0],
    [0x391, 0x1fbf, 0x0], [0x391, 0x1ffe, 0x0], [0x391, 0x1fcd, 0x0], [0x391, 0x1fdd, 0x0], [0x391, 0x1fce, 0x0], [0x391, 0x1fde, 0x0], [0x391, 0x1fcf, 0x0], [0x391, 0x1fdf, 0x0],
    [0x3b5, 0x1fbf, 0x0], [0x3b5, 0x1ffe, 0x0], [0x3b5, 0x1fcd, 0x0], [0x3b5, 0x1fdd, 0x0], [0x3b5, 0x1fce, 0x0], [0x3b5, 0x1fde, 0x0], [0x0, 0x0, 0x0], [0x0, 0x0, 0x0],
    [0x395, 0x1fbf, 0x0], [0x395, 0x1ffe, 0x0], [0x395, 0x1fcd, 0x0], [0x395, 0x1fdd, 0x0], [0x395, 0x1fce, 0x0], [0x395, 0x1fde, 0x0], [0x0, 0x0, 0x0], [0x0, 0x0, 0x0],
    [0x3b7, 0x1fbf, 0x0], [0x3b7, 0x1ffe, 0x0], [0x3b7, 0x1fcd, 0x0], [0x3b7, 0x1fdd, 0x0], [0x3b7, 0x1fce, 0x0], [0x3b7, 0x1fde, 0x0], [0x3b7, 0x1fcf, 0x0], [0x3b7, 0x1fdf, 0x0],
    [0x397, 0x1fbf, 0x0], [0x397, 0x1ffe, 0x0], [0x397, 0x1fcd, 0x0], [0x397, 0x1fdd, 0x0], [0x397, 0x1fce, 0x0], [0x397, 0x1fde, 0x0], [0x397, 0x1fcf, 0x0], [0x397, 0x1fdf, 0x0],
    [0x3b9, 0x1fbf, 0x0], [0x3b9, 0x1ffe, 0x0], [0x3b9, 0x1fcd, 0x0], [0x3b9, 0x1fdd, 0x0], [0x3b9, 0x1fce, 0x0], [0x3b9, 0x1fde, 0x0], [0x3b9, 0x1fcf, 0x0], [0x3b9, 0x1fdf, 0x0],
    [0x399, 0x1fbf, 0x0], [0x399, 0x1ffe, 0x0], [0x399, 0x1fcd, 0x0], [0x399, 0x1fdd, 0x0], [0x399, 0x1fce, 0x0], [0x399, 0x1fde, 0x0], [0x399, 0x1fcf, 0x0], [0x399, 0x1fdf, 0x0],
    [0x3bf, 0x1fbf, 0x0], [0x3bf, 0x1ffe, 0x0], [0x3bf, 0x1fcd, 0x0], [0x3bf, 0x1fdd, 0x0], [0x3bf, 0x1fce, 0x0], [0x3bf, 0x1fde, 0x0], [0x0, 0x0, 0x0], [0x0, 0x0, 0x0],
    [0x39f, 0x1fbf, 0x0], [0x39f, 0x1ffe, 0x0], [0x39f, 0x1fcd, 0x0], [0x39f, 0x1fdd, 0x0], [0x39f, 0x1fce, 0x0], [0x39f, 0x1fde, 0x0], [0x0, 0x0, 0x0], [0x0, 0x0, 0x0],
    [0x3c5, 0x1fbf, 0x0], [0x3c5, 0x1ffe, 0x0], [0x3c5, 0x1fcd, 0x0], [0x3c5, 0x1fdd, 0x0], [0x3c5, 0x1fce, 0x0], [0x3c5, 0x1fde, 0x0], [0x3c5, 0x1fcf, 0x0], [0x3c5, 0x1fdf, 0x0],
    [0x0, 0x0, 0x0], [0x3a5, 0x1ffe, 0x0], [0x0, 0x0, 0x0], [0x3a5, 0x1fdd, 0x0], [0x0, 0x0, 0x0], [0x3a5, 0x1fde, 0x0], [0x0, 0x0, 0x0], [0x3a5, 0x1fdf, 0x0],
    [0x3c9, 0x1fbf, 0x0], [0x3c9, 0x1ffe, 0x0], [0x3c9, 0x1fcd, 0x0], [0x3c9, 0x1fdd, 0x0], [0x3c9, 0x1fce, 0x0], [0x3c9, 0x1fde, 0x0], [0x3c9, 0x1fcf, 0x0], [0x3c9, 0x1fdf, 0x0],
    [0x3a9, 0x1fbf, 0x0], [0x3a9, 0x1ffe, 0x0], [0x3a9, 0x1fcd, 0x0], [0x3a9, 0x1fdd, 0x0], [0x3a9, 0x1fce, 0x0], [0x3a9, 0x1fde, 0x0], [0x3a9, 0x1fcf, 0x0], [0x3a9, 0x1fdf, 0x0],
    [0x3b1, 0x1fef, 0x0], [0x3b1, 0x1ffd, 0x0], [0x3b5, 0x1fef, 0x0], [0x3b5, 0x1ffd, 0x0], [0x3b7, 0x1fef, 0x0], [0x3b7, 0x1ffd, 0x0], [0x3b9, 0x1fef, 0x0], [0x3b9, 0x1ffd, 0x0],
    [0x3bf, 0x1fef, 0x0], [0x3bf, 0x1ffd, 0x0], [0x3c5, 0x1fef, 0x0], [0x3c5, 0x1ffd, 0x0], [0x3c9, 0x1fef, 0x0], [0x3c9, 0x1ffd, 0x0], [0x0, 0x0, 0x0], [0x0, 0x0, 0x0],
    [0x1f00, 0x345, 0x0], [0x1f01, 0x345, 0x0], [0x1f02, 0x345, 0x0], [0x1f03, 0x345, 0x0], [0x1f04, 0x345, 0x0], [0x1f05, 0x345, 0x0], [0x1f06, 0x345, 0x0], [0x1f07, 0x345, 0x0],
    [0x1f08, 0x1fbe, 0x0], [0x1f09, 0x1fbe, 0x0], [0x1f0a, 0x1fbe, 0x0], [0x1f0b, 0x1fbe, 0x0], [0x1f0c, 0x1fbe, 0x0], [0x1f0d, 0x1fbe, 0x0], [0x1f0e, 0x1fbe, 0x0], [0x1f0f, 0x1fbe, 0x0],
    [0x1f20, 0x345, 0x0], [0x1f21, 0x345, 0x0], [0x1f22, 0x345, 0x0], [0x1f23, 0x345, 0x0], [0x1f24, 0x345, 0x0], [0x1f25, 0x345, 0x0], [0x1f26, 0x345, 0x0], [0x1f27, 0x345, 0x0],
    [0x1f28, 0x1fbe, 0x0], [0x1f29, 0x1fbe, 0x0], [0x1f2a, 0x1fbe, 0x0], [0x1f2b, 0x1fbe, 0x0], [0x1f2c, 0x1fbe, 0x0], [0x1f2d, 0x1fbe, 0x0], [0x1f2e, 0x1fbe, 0x0], [0x1f2f, 0x1fbe, 0x0],
    [0x1f60, 0x345, 0x0], [0x1f61, 0x345, 0x0], [0x1f62, 0x345, 0x0], [0x1f63, 0x345, 0x0], [0x1f64, 0x345, 0x0], [0x1f65, 0x345, 0x0], [0x1f66, 0x345, 0x0], [0x1f67, 0x345, 0x0],
    [0x1f68, 0x1fbe, 0x0], [0x1f69, 0x1fbe, 0x0], [0x1f6a, 0x1fbe, 0x0], [0x1f6b, 0x1fbe, 0x0], [0x1f6c, 0x1fbe, 0x0], [0x1f6d, 0x1fbe, 0x0], [0x1f6e, 0x1fbe, 0x0], [0x1f6f, 0x1fbe, 0x0],
    [0x3b1, 0x306, 0x0], [0x3b1, 0x304, 0x0], [0x1f70, 0x345, 0x0], [0x3b1, 0x345, 0x0], [0x1f71, 0x345, 0x0], [0x0, 0x0, 0x0], [0x3b1, 0x1fc0, 0x0], [0x1fb6, 0x345, 0x0],
    [0x391, 0x306, 0x0], [0x391, 0x304, 0x0], [0x391, 0x1fef, 0x0], [0x391, 0x1ffd, 0x0], [0x391, 0x1fbe, 0x0], [0x20, 0x313, 0x0], [0x20, 0x345, 0x0], [0x20, 0x313, 0x0],
    [0x20, 0x342, 0x0], [0xa8, 0x1fc0, 0x0], [0x1f74, 0x345, 0x0], [0x3b7, 0x345, 0x0], [0x1f75, 0x345, 0x0], [0x0, 0x0, 0x0], [0x3b7, 0x1fc0, 0x0], [0x1fc6, 0x345, 0x0],
    [0x395, 0x1fef, 0x0], [0x395, 0x1ffd, 0x0], [0x397, 0x1fef, 0x0], [0x397, 0x1ffd, 0x0], [0x397, 0x1fbe, 0x0], [0x1fbf, 0x1fef, 0x0], [0x1fbf, 0x1ffd, 0x0], [0x1fbf, 0x1fc0, 0x0],
    [0x3b9, 0x306, 0x0], [0x3b9, 0x304, 0x0], [0x3b9, 0x1fed, 0x0], [0x3b9, 0x1fee, 0x0], [0x0, 0x0, 0x0], [0x0, 0x0, 0x0], [0x3b9, 0x1fc0, 0x0], [0x3b9, 0x1fc1, 0x0],
    [0x399, 0x306, 0x0], [0x399, 0x304, 0x0], [0x399, 0x1fef, 0x0], [0x399, 0x1ffd, 0x0], [0x0, 0x0, 0x0], [0x1ffe, 0x1fef, 0x0], [0x1ffe, 0x1ffd, 0x0], [0x1ffe, 0x1fc0, 0x0],
    [0x3c5, 0x306, 0x0], [0x3c5, 0x304, 0x0], [0x3c5, 0x1fed, 0x0], [0x3c5, 0x1fee, 0x0], [0x3c1, 0x1fbf, 0x0], [0x3c1, 0x1ffe, 0x0], [0x3c5, 0x1fc0, 0x0], [0x3c5, 0x1fc1, 0x0],
    [0x3a5, 0x306, 0x0], [0x3a5, 0x304, 0x0], [0x3a5, 0x1fef, 0x0], [0x3a5, 0x1ffd, 0x0], [0x3a1, 0x1ffe, 0x0], [0xa8, 0x1fef, 0x0], [0x385, 0x0, 0x0], [0x60, 0x0, 0x0],
    [0x0, 0x0, 0x0], [0x0, 0x0, 0x0], [0x1f7c, 0x345, 0x0], [0x3c9, 0x345, 0x0], [0x3ce, 0x345, 0x0], [0x0, 0x0, 0x0], [0x3c9, 0x1fc0, 0x0], [0x1ff6, 0x345, 0x0],
    [0x39f, 0x1fef, 0x0], [0x39f, 0x1ffd, 0x0], [0x3a9, 0x1fef, 0x0], [0x3a9, 0x1ffd, 0x0], [0x3a9, 0x1fbe, 0x0], [0xb4, 0x0, 0x0], [0x20, 0x314, 0x0], [0x0, 0x0, 0x0],
];
