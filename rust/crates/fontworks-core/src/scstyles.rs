//! FontForge's style changes from `scstyles.c`, on the [`Splines`] arena.
//!
//! Condense/Extend (`SCCondenseExtend`): counters found from the glyph's
//! vertical stems (autohinted when it has none) and the flat edges at the
//! baseline and x- or cap-height are scaled, stems keep their width, and
//! the side bearings are scaled on their own.

#[path = "scstyles_italic.rs"]
pub mod italic;
#[path = "scstyles_change.rs"]
pub mod change;

use super::stemdb::{quick_blues_layer, BlueData};
use super::{Bp, Pid, Splines, Ss};
use crate::font::{Font, Glyph};

// baseviews.h: the top zone comes first.
const TOP_Z: usize = 0;
const BOT_Z: usize = 1;

#[derive(Clone, Copy, Debug, Default)]
struct CiZone {
    start: f64,
    width: f64,
    moveto: f64,
    newwidth: f64,
}

/// `struct counterinfo`. Factors are percentages, as in FontForge.
#[derive(Clone, Debug, Default)]
pub struct CounterInfo {
    pub c_factor: f64,
    pub c_add: f64,
    pub sb_factor: f64,
    pub sb_add: f64,
    pub correct_italic: bool,
    /// `ci->layer` is the background: what `font.condenseExtend` leaves it
    /// at (its memset), so QuickBlues and the first glyph's autohint read
    /// the background layer.
    pub background: bool,
    bd: BlueData,
    stdvw: f64,
    top_y: f64,
    bottom_y: f64,
    boundary: f64,
    has_two_zones: bool,
    zones: [Vec<CiZone>; 2],
    bb: super::DBounds,
}

/// `SFStdVW`: the Private dict's StdVW, else the em over 12.5.
pub fn std_vw(font: &Font) -> f64 {
    let entries = crate::psdict::entries(font);
    let mut stdvw = entries.iter().find(|(k, _)| k == "StdVW").map_or(0.0, |(_, v)| strtod(v));
    if stdvw <= 0.0 {
        stdvw = (crate::pfminfo::ascent(font) + crate::pfminfo::descent(font)) as f64 / 12.5;
    }
    stdvw
}

/// `strtod`: the longest number prefix after white space, 0 when there is
/// none. A PostScript array such as `[52.5]` reads as 0, so FontForge
/// falls back to the em for it.
fn strtod(s: &str) -> f64 {
    let s = s.trim_start();
    let end = s.char_indices().take_while(|(_, c)| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')).map(|(i, c)| i + c.len_utf8()).last().unwrap_or(0);
    (0..=end).rev().find_map(|e| s[..e].parse::<f64>().ok()).unwrap_or(0.0)
}

impl CounterInfo {
    /// The caller's part of a counter info (percent factors).
    pub fn new(c_factor: f64, c_add: f64, sb_factor: f64, sb_add: f64, correct_italic: bool, background: bool) -> CounterInfo {
        CounterInfo { c_factor, c_add, sb_factor, sb_add, correct_italic, background, ..Default::default() }
    }

    /// `CI_Init`: the font's blues (on the background layer when that is
    /// the info's layer) and its StdVW.
    pub fn init(&mut self, font: &Font) {
        self.bd = quick_blues_layer(font, self.background);
        self.stdvw = std_vw(font);
    }

    /// `CIAdd`.
    fn add(&mut self, z: usize, mut start: f64, mut width: f64) {
        if width < 0.0 {
            start += width;
            width = -width;
        }
        let zs = &mut self.zones[z];
        let mut i = 0;
        while i < zs.len() {
            if start + width < zs[i].start {
                break;
            }
            if start < zs[i].start + zs[i].width {
                return;
            }
            i += 1;
        }
        zs.insert(i, CiZone { start, width, moveto: start, newwidth: width });
    }

    /// `BPAdjustCEZ`.
    fn adjust_z(&self, bp: &mut Bp, z: usize) {
        let zs = &self.zones[z];
        if zs.len() < 2 {
            return;
        }
        if bp.x < zs[0].start + zs[0].width {
            if bp.x < zs[0].start || zs[0].width == zs[0].newwidth {
                bp.x += zs[0].moveto - zs[0].start;
            } else {
                bp.x = zs[0].moveto + zs[0].newwidth * (bp.x - zs[0].start) / zs[0].width;
            }
            return;
        }
        let mut i = 1;
        while i < zs.len() {
            if bp.x < zs[i].start + zs[i].width {
                if bp.x < zs[i].start {
                    let base = zs[i - 1].moveto + zs[i - 1].newwidth;
                    let oldbase = zs[i - 1].start + zs[i - 1].width;
                    bp.x = base + (bp.x - oldbase) * (zs[i].moveto - base) / (zs[i].start - oldbase);
                } else {
                    bp.x = zs[i].moveto + zs[i].newwidth * (bp.x - zs[i].start) / zs[i].width;
                }
                return;
            }
            i += 1;
        }
        bp.x += zs[i - 1].moveto + zs[i - 1].newwidth - (zs[i - 1].start + zs[i - 1].width);
    }

    /// `BPAdjustCE`.
    fn adjust(&self, bp: &mut Bp) {
        let (nb, nt) = (self.zones[BOT_Z].len(), self.zones[TOP_Z].len());
        if !self.has_two_zones {
            self.adjust_z(bp, 0);
        } else if nb < 2 && nt >= 2 {
            self.adjust_z(bp, TOP_Z);
        } else if nt < 2 && nb >= 2 {
            self.adjust_z(bp, BOT_Z);
        } else if bp.y > self.boundary {
            self.adjust_z(bp, TOP_Z);
        } else {
            self.adjust_z(bp, BOT_Z);
        }
    }
}

impl Splines {
    /// `SpOnEdge`.
    fn sp_on_edge(&self, sp: Pid, y: f64, dir: i32, ci: &mut CounterInfo, z: usize) -> bool {
        let me = self.p[sp].me;
        if me.y <= y - 1.0 || me.y > y + 1.0 {
            return false;
        }
        let psp = self.pfrom(sp);
        let py = self.p[psp].me.y;
        if (py > y - 1.0 && py <= y + 1.0) || (dir > 0 && py <= y) || (dir < 0 && py >= y) {
            return true;
        }
        let mut nsp = self.nto(sp);
        while nsp != sp && {
            let ny = self.p[nsp].me.y;
            (dir > 0 && ny > y + 1.0 && ny < y + 10.0) || (dir < 0 && ny < y - 1.0 && ny > y - 10.0)
        } {
            nsp = self.nto(nsp);
        }
        if nsp == sp {
            return true;
        }
        let n = self.p[nsp].me;
        if n.y <= y - 1.0 || n.y > y + 1.0 {
            return true;
        }
        let nny = self.p[self.nto(nsp)].me.y;
        if (nny > y - 1.0 && nny <= y + 1.0) || (dir > 0 && nny <= y) || (dir < 0 && nny >= y) {
            return true;
        }
        if n.x - me.x > 3.5 * ci.stdvw || n.x - me.x < -3.5 * ci.stdvw {
            return true;
        }
        ci.add(z, me.x, n.x - me.x);
        true
    }
}

/// `HintActiveAt`.
fn hint_active_at(h: &crate::splinesave::Stem, y: f64) -> bool {
    h.r#where.iter().any(|&(b, e)| y >= b && y <= e)
}

/// FontForge's `isupper` (utype): an uppercase letter.
fn is_upper(g: &Glyph) -> bool {
    g.unicode().is_some_and(char::is_uppercase)
}

/// `PerGlyphFindCounters`.
fn find_counters(ci: &mut CounterInfo, sp: &Splines, sets: &[Ss], vstem: &[crate::splinesave::Stem], upper: bool, ascent: i32) {
    ci.bottom_y = 0.0;
    ci.top_y = if upper {
        if ci.bd.caph > 0.0 { ci.bd.caph } else { (4 * ascent / 5) as f64 }
    } else if ci.bd.xheight > 0.0 {
        ci.bd.xheight
    } else {
        (ascent / 2) as f64
    };
    ci.boundary = ci.top_y / 2.0;
    ci.has_two_zones = false;
    ci.zones = [Vec::new(), Vec::new()];

    let diff = (ci.top_y - ci.bottom_y) / 16.0;
    for h in vstem {
        let mut i = 1;
        let mut y = ci.bottom_y + diff;
        while i < 16 {
            if hint_active_at(h, y) {
                if i < 8 {
                    ci.add(BOT_Z, h.start, h.width);
                    y += (7 - i) as f64 * diff;
                    i = 7;
                } else if i == 8 {
                    ci.add(BOT_Z, h.start, h.width);
                    ci.add(TOP_Z, h.start, h.width);
                    break;
                } else {
                    ci.add(TOP_Z, h.start, h.width);
                    break;
                }
            }
            i += 1;
            y += diff;
        }
    }

    for &ss in sets {
        if sp.p[ss.first].prev.is_none() {
            continue;
        }
        let mut p = ss.first;
        loop {
            let (bottom_y, top_y) = (ci.bottom_y, ci.top_y);
            if !sp.sp_on_edge(p, bottom_y, 1, ci, BOT_Z) {
                sp.sp_on_edge(p, top_y, -1, ci, TOP_Z);
            }
            p = sp.nto(p);
            if p == ss.first {
                break;
            }
        }
    }

    let b = sp.sets_find_bounds(sets);
    ci.bb = b;
    if ci.zones[0].len() < 2 && ci.zones[1].len() < 2 && b.maxx - b.minx > 4.0 * ci.stdvw {
        for i in 0..2 {
            ci.add(i, b.minx, 1.5 * ci.stdvw);
            ci.add(i, b.maxx - 1.5 * ci.stdvw, 1.5 * ci.stdvw);
        }
    }

    if ci.zones[0].len() != ci.zones[1].len() {
        ci.has_two_zones = true;
    } else {
        for i in 0..ci.zones[0].len() {
            let (a, b) = (ci.zones[0][i], ci.zones[1][i]);
            if (a.start <= b.start && a.start + a.width >= b.start + b.width) || (b.start <= a.start && b.start + b.width >= a.start + a.width) {
                continue;
            }
            ci.has_two_zones = true;
            break;
        }
    }

    for z in 0..2 {
        for i in 1..ci.zones[z].len() {
            let prev = ci.zones[z][i - 1];
            let cur = ci.zones[z][i];
            // Fused as clang contracts the C.
            ci.zones[z][i].moveto = (ci.c_factor / 100.0).mul_add(cur.start - (prev.start + prev.width), prev.moveto + prev.newwidth) + ci.c_add;
        }
    }

    if ci.has_two_zones {
        // Common stems go to the same place in both zones. FontForge moves
        // only the matching stem (its loop counter is unused), repeatedly.
        for i in 0..ci.zones[0].len() {
            for j in 0..ci.zones[1].len() {
                if ci.zones[0][i].start == ci.zones[1][j].start && ci.zones[0][i].moveto != ci.zones[1][j].moveto {
                    if ci.zones[0][i].moveto > ci.zones[1][j].moveto {
                        let d = ci.zones[0][i].moveto - ci.zones[1][j].moveto;
                        for _ in j..ci.zones[1].len() {
                            ci.zones[1][j].moveto += d;
                        }
                    } else {
                        let d = ci.zones[1][j].moveto - ci.zones[0][i].moveto;
                        for _ in j..ci.zones[0].len() {
                            ci.zones[0][i].moveto += d;
                        }
                    }
                }
            }
        }
    }
}

/// Removes a glyph's PostScript hints (StemInfosFree on h, v and d).
pub(crate) fn clear_hints(g: &mut Glyph) {
    crate::splinesave::edit_stem_lists(g, |h, v| {
        h.clear();
        v.clear();
    });
    for k in ["dhints", crate::sfd::DHINT_WHERE] {
        g.lib.remove(&format!("{}{k}", crate::ufo::ATTR_PREFIX));
    }
}

/// The glyph's vertical stems with their instances, autohinted first when
/// it has none (`_SplineCharAutoHint` on the info's layer).
fn vstems(font: &mut Font, index: usize, background: bool) -> Vec<crate::splinesave::Stem> {
    let (_, v) = crate::splinesave::glyph_stem_lists(&font.glyphs[index]);
    if !v.is_empty() {
        return v;
    }
    if background {
        // The autohinter sees the background layer's outlines: with none,
        // the glyph is left with no stems at all.
        if font.glyphs[index].background.is_empty() {
            crate::splinesave::edit_stem_lists(&mut font.glyphs[index], |h, v| {
                h.clear();
                v.clear();
            });
            return Vec::new();
        }
        let mut tmp = font.clone();
        let bg = std::mem::take(&mut tmp.glyphs[index].background);
        tmp.glyphs[index].contours = bg;
        tmp.glyphs[index].components.clear();
        crate::splinesave::autohint_glyph(&mut tmp, index);
        let (h, v) = crate::splinesave::glyph_stem_lists(&tmp.glyphs[index]);
        crate::splinesave::edit_stem_lists(&mut font.glyphs[index], |hh, vv| {
            *hh = h;
            *vv = v.clone();
        });
        return v;
    }
    crate::splinesave::autohint_glyph(font, index);
    crate::splinesave::glyph_stem_lists(&font.glyphs[index]).1
}

/// `SCCondenseExtend` on a glyph's foreground. `ci` has been through
/// [`CounterInfo::init`].
pub fn condense_extend(font: &mut Font, index: usize, ci: &mut CounterInfo) {
    let order2 = crate::order2::is_quadratic_font(font);
    let italic = font.info.italic_angle;
    let skew = |g: &mut Glyph, k: f64| {
        let t = [1.0, 0.0, k, 1.0, 0.0, 0.0];
        g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| (p.x, p.y) = crate::fvtrans::apply(&t, p.x, p.y));
    };
    let skewed = ci.correct_italic && italic != 0.0;
    if skewed {
        skew(&mut font.glyphs[index], (italic * std::f64::consts::PI / 180.0).tan());
        crate::splinesave::edit_stem_lists(&mut font.glyphs[index], |_, v| v.clear());
    }
    let vstem = vstems(font, index, ci.background);
    // PerGlyphFindCounters sets `ci->layer` to the layer being changed: only
    // the first glyph of a font-wide call autohints the background.
    ci.background = false;
    let upper = is_upper(&font.glyphs[index]);
    let name = font.glyphs[index].name.clone();
    let ascent = crate::pfminfo::ascent(font);

    let (mut b, mut bb) = (super::DBounds::default(), super::DBounds::default());
    super::run(&mut font.glyphs[index], order2, |sp| {
        let sets: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
        find_counters(ci, sp, &sets, &vstem, upper, ascent);
        if std::env::var_os("FONTWORKS_CE_DEBUG").is_some() {
            eprintln!("CE {} two{} bb {:?} {:?} top {}", name, i32::from(ci.has_two_zones), ci.bb.minx, ci.bb.maxx, ci.top_y);
            for h in &vstem {
                eprintln!(" V {} {}: {:?}", h.start, h.width, h.r#where);
            }
            for z in 0..2 {
                for c in &ci.zones[z] {
                    eprintln!(" Z{z} {:?} {:?} -> {:?} {:?}", c.start, c.width, c.moveto, c.newwidth);
                }
            }
        }
        for &ss in &sets {
            for p in sp.set_points(ss) {
                let mut n = sp.p[p].nextcp;
                ci.adjust(&mut n);
                sp.p[p].nextcp = n;
                let mut pv = sp.p[p].prevcp;
                ci.adjust(&mut pv);
                sp.p[p].prevcp = pv;
                if sp.p[p].implied && order2 {
                    let (n, pv) = (sp.p[p].nextcp, sp.p[p].prevcp);
                    sp.p[p].me = Bp::new((n.x + pv.x) / 2.0, (n.y + pv.y) / 2.0);
                } else {
                    let mut me = sp.p[p].me;
                    ci.adjust(&mut me);
                    sp.p[p].me = me;
                }
            }
            for s in sp.set_splines(ss) {
                sp.refigure(s);
            }
        }
        b = sp.sets_find_bounds(&sets);
        bb = ci.bb;
        let dx = bb.minx * ci.sb_factor / 100.0 + ci.sb_add - b.minx;
        if dx != 0.0 {
            sp.transform_trim(&sets, &[1.0, 0.0, 0.0, 1.0, dx, 0.0]);
        }
    });

    // `int width` in FontForge: truncated.
    let old = font.glyphs[index].advance;
    let width = (b.maxx + (old - bb.maxx) * ci.sb_factor / 100.0 + ci.sb_add) as i32 as f64;
    if std::env::var_os("FONTWORKS_CE_DEBUG").is_some() {
        eprintln!("CEW {name} b {:?} {:?} w {width}", b.minx, b.maxx);
    }
    crate::autowidth::synchronize_width(font, index, width, old, &[], 0);
    let offset = (b.maxx - b.minx) / 2.0 - (bb.maxx - bb.minx) / 2.0;
    crate::splinesave::shift_hints_lbearing(&mut font.glyphs[index], offset);
    crate::autowidth::synchronize_lbearing(font, index, offset, 0);

    let g = &mut font.glyphs[index];
    if skewed {
        skew(g, -(italic * std::f64::consts::PI / 180.0).tan());
    }
    clear_hints(g);
    g.mark_changed();
}

// ================================================================ Embolden

/// `enum embolden_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmboldenType {
    Lcg,
    Cjk,
    Auto,
    Custom,
}

/// `enum counter_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CounterType {
    Squish,
    Retain,
    Auto,
}

/// `struct lcg_zones`. The four zone values are ints in FontForge.
#[derive(Clone, Debug)]
pub struct LcgZones {
    pub top_zone: i32,
    pub bottom_zone: i32,
    pub top_bound: i32,
    pub bottom_bound: i32,
    pub counter_type: CounterType,
    /// The embolden hook is LCG_HintedEmboldenHook (else none).
    hinted: bool,
    wants_hints: bool,
    pub serif_height: f64,
    pub serif_fuzz: f64,
    pub stroke_width: f64,
    pub removeoverlap: bool,
    bd: BlueData,
    stdvw: f64,
}

impl LcgZones {
    pub fn new(stroke_width: f64, counter_type: CounterType, serif_height: f64, serif_fuzz: f64, removeoverlap: bool) -> LcgZones {
        LcgZones { top_zone: 0, bottom_zone: 0, top_bound: 0, bottom_bound: 0, counter_type, hinted: false, wants_hints: false, serif_height, serif_fuzz, stroke_width, removeoverlap, bd: BlueData::default(), stdvw: 0.0 }
    }

    /// `LCG_ZoneInit`.
    pub fn init(&mut self, font: &Font, ty: EmboldenType) {
        self.hinted = matches!(ty, EmboldenType::Lcg | EmboldenType::Custom);
        self.bd = quick_blues_layer(font, false);
        self.stdvw = std_vw(font);
    }

    /// `PerGlyphInit`.
    fn per_glyph_init(&mut self, font: &Font, index: usize, ty: EmboldenType) {
        let g = &font.glyphs[index];
        let u = g.unicode();
        if ty == EmboldenType::Auto {
            self.hinted = u.is_some_and(|c| ('0'..='9').contains(&c) || ('$'..='%').contains(&c))
                || matches!(crate::lookups::glyph_script(&g.name, u.map(|c| c as u32)), "latn" | "cyrl" | "grek" | "hebr");
        }
        if matches!(ty, EmboldenType::Lcg | EmboldenType::Auto) {
            let ascent = crate::pfminfo::ascent(font);
            self.bottom_bound = 0;
            let hebrew = crate::lookups::glyph_script(&g.name, u.map(|c| c as u32)) == "hebr";
            let final_nun = font.index_of_char('\u{05df}');
            if let (true, Some(h)) = (hebrew, final_nun) {
                let (_, _, _, maxy) = font.exact_bounds(h).unwrap_or_default();
                self.bottom_zone = (maxy / 3.0) as i32;
                self.top_zone = (2.0 * maxy / 3.0) as i32;
                self.top_bound = maxy as i32;
            } else if u.is_some_and(char::is_lowercase) {
                if self.bd.xheight <= 0.0 {
                    self.bd.xheight = search_blues(font, 'x', 0.0);
                }
                let (x, c) = (self.bd.xheight, self.bd.caph);
                self.bottom_zone = if x > 0.0 { (x / 3.0) as i32 } else if c > 0.0 { (c / 3.0) as i32 } else { ascent / 4 };
                self.top_zone = if x > 0.0 { (2.0 * x / 3.0) as i32 } else if c > 0.0 { (c / 2.0) as i32 } else { ascent / 3 };
                self.top_bound = if x > 0.0 { x as i32 } else if c > 0.0 { (2.0 * c / 3.0) as i32 } else { ascent / 2 };
            } else if u.is_some_and(char::is_uppercase) {
                if self.bd.caph < 0.0 {
                    self.bd.caph = search_blues(font, 'I', 0.0);
                }
                let c = self.bd.caph;
                self.bottom_zone = if c > 0.0 { (c / 3.0) as i32 } else { ascent / 4 };
                self.top_zone = if c > 0.0 { (2.0 * c / 3.0) as i32 } else { ascent / 2 };
                self.top_bound = if c > 0.0 { c as i32 } else { 4 * ascent / 5 };
            } else {
                let (_, miny, _, maxy) = font.exact_bounds(index).unwrap_or_default();
                self.top_bound = search_blues(font, '\0', maxy) as i32;
                self.bottom_bound = search_blues(font, '-', miny) as i32;
                self.top_zone = self.bottom_bound + 3 * (self.top_bound - self.bottom_bound) / 4;
                self.bottom_zone = self.bottom_bound + (self.top_bound - self.bottom_bound) / 4;
            }
        }
        self.wants_hints = self.hinted;
    }
}

/// The longest number prefix of `s` (no white space skipped), with its
/// length; `None` where C's `strtod` would read nothing.
fn number_prefix(s: &str) -> Option<(f64, usize)> {
    let end = s.char_indices().take_while(|(i, c)| c.is_ascii_digit() || *c == '.' || ((*c == '-' || *c == '+') && *i == 0) || matches!(c, 'e' | 'E')).map(|(i, c)| i + c.len_utf8()).last()?;
    (1..=end).rev().find_map(|e| s[..e].parse::<f64>().ok().map(|v| (v, e)))
}

/// `BlueSearch`: of the zone bottoms in a blue string, the one closest to
/// `value`, if closer than `bestvalue`.
fn blue_search(s: &str, value: f64, mut bestvalue: f64) -> f64 {
    let mut rest = s.strip_prefix('[').unwrap_or(s);
    let mut bestdiff = (bestvalue - value).abs();
    loop {
        let t = rest.trim_start();
        let Some((tr, len)) = number_prefix(t) else { return bestvalue };
        let diff = (tr - value).abs();
        if diff < bestdiff {
            bestdiff = diff;
            bestvalue = tr;
        }
        rest = &t[len..];
        // Skip the zone's top.
        let t = rest.trim_start();
        rest = match number_prefix(t) {
            Some((_, len)) => &t[len..],
            None => t,
        };
    }
}

/// `SearchBlues`: `'x'` and `'I'` guess the x- and cap-height from the
/// ascent first.
fn search_blues(font: &Font, ty: char, mut value: f64) -> f64 {
    let ascent = crate::pfminfo::ascent(font);
    if ty == 'x' {
        value = (ascent / 2) as f64;
    }
    if ty == 'I' {
        value = (4 * ascent / 5) as f64;
    }
    let entries = crate::psdict::entries(font);
    let get = |k: &str| entries.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let mut best = 0x100000 as f64;
    if let Some(b) = get("BlueValues") {
        best = blue_search(&b, value, best);
    }
    if let Some(o) = get("OtherBlues") {
        best = blue_search(&o, value, best);
    }
    if best == 0x100000 as f64 { value } else { best }
}

/// `struct ptmoves`.
#[derive(Clone, Copy, Debug, Default)]
struct PtMove {
    sp: Pid,
    pdir: Bp,
    ndir: Bp,
    factor: f64,
    newpos: Bp,
    touched: bool,
}

/// `OnHint`: the stem with an edge at `searchy` (exactly, then within 2),
/// and its other edge.
fn on_hint(stems: &[(f64, f64)], searchy: f64) -> Option<((f64, f64), f64)> {
    for &h in stems {
        if h.0 == searchy {
            return Some((h, h.0 + h.1));
        } else if h.0 + h.1 == searchy {
            return Some((h, h.0));
        }
    }
    for &h in stems {
        if searchy >= h.0 - 2.0 && searchy <= h.0 + 2.0 {
            return Some((h, h.0 + h.1));
        } else if searchy >= h.0 + h.1 - 2.0 && searchy <= h.0 + h.1 + 2.0 {
            return Some((h, h.0));
        }
    }
    None
}

/// `RealWithin`.
fn real_within(a: f64, b: f64, fudge: f64) -> bool {
    b >= a - fudge && b <= a + fudge
}

impl Splines {
    /// `SplineSetIntersect`: whether any two splines of the sets cross
    /// (neighbours only away from their shared end).
    fn sets_intersect(&self, sets: &[Ss]) -> bool {
        for (ti, &test) in sets.iter().enumerate() {
            let splines = self.set_splines(test);
            for (k, &spline) in splines.iter().enumerate() {
                for &test2 in &sets[ti..] {
                    let list: Vec<usize> = if test2.first == test.first { splines[k..].to_vec() } else { self.set_splines(test2) };
                    for spline2 in list {
                        let c = self.splines_intersect(spline, spline2);
                        if c.found == 0 {
                            continue;
                        }
                        if self.p[self.s[spline].to].next != Some(spline2) && self.p[self.s[spline].from].prev != Some(spline2) {
                            return true;
                        }
                        for i in 0..10 {
                            if c.t1s[i] == -1.0 {
                                break;
                            }
                            if (c.t1s[i] < 0.999 && c.t1s[i] > 0.001) || (c.t2s[i] < 0.999 && c.t2s[i] > 0.001) {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        false
    }

    /// `PtMovesInitToContour`: one more entry than points, a copy of the
    /// first.
    fn pt_moves_init(&self, ss: Ss) -> Vec<PtMove> {
        let unit = |v: Bp| {
            let len = v.x.mul_add(v.x, v.y * v.y);
            if len != 0.0 {
                let len = len.sqrt();
                Bp::new(v.x / len, v.y / len)
            } else {
                v
            }
        };
        let mut out = Vec::new();
        let mut sp = ss.first;
        loop {
            let p = &self.p[sp];
            let d1 = unit(if p.nonextcp { self.p[self.nto(sp)].me.sub(p.me) } else { p.nextcp.sub(p.me) });
            let d2 = unit(if p.noprevcp { self.p[self.pfrom(sp)].me.sub(p.me) } else { p.prevcp.sub(p.me) });
            let (a1, a2) = (d1.x.abs(), d2.x.abs());
            out.push(PtMove { sp, pdir: d2, ndir: d1, factor: if a1 > a2 { a1 } else { a2 }, newpos: p.me, touched: false });
            sp = self.nto(sp);
            if sp == ss.first {
                break;
            }
        }
        out.push(out[0]);
        out
    }

    /// `InterpolateControlPointsAndSet`.
    fn interpolate_cps_and_set(&mut self, pm: &mut [PtMove]) {
        let cnt = pm.len() - 1;
        let order2 = self.p[pm[0].sp].next.is_some_and(|s| self.s[s].order2);
        pm[cnt].newpos = pm[0].newpos;
        for i in 0..cnt {
            let (sp, nsp) = (pm[i].sp, pm[i + 1].sp);
            if self.p[sp].nonextcp {
                self.p[sp].nextcp = pm[i].newpos;
            }
            if self.p[nsp].noprevcp {
                self.p[nsp].prevcp = pm[i + 1].newpos;
            }
            let (sme, nme) = (self.p[sp].me, self.p[nsp].me);
            if sme.y != nme.y {
                self.p[sp].nextcp.y = pm[i].newpos.y + (self.p[sp].nextcp.y - sme.y) * (pm[i + 1].newpos.y - pm[i].newpos.y) / (nme.y - sme.y);
                self.p[nsp].prevcp.y = pm[i].newpos.y + (self.p[nsp].prevcp.y - sme.y) * (pm[i + 1].newpos.y - pm[i].newpos.y) / (nme.y - sme.y);
                if sme.x != nme.x {
                    self.p[sp].nextcp.x = pm[i].newpos.x + (self.p[sp].nextcp.x - sme.x) * (pm[i + 1].newpos.x - pm[i].newpos.x) / (nme.x - sme.x);
                    self.p[nsp].prevcp.x = pm[i].newpos.x + (self.p[nsp].prevcp.x - sme.x) * (pm[i + 1].newpos.x - pm[i].newpos.x) / (nme.x - sme.x);
                }
            }
        }
        for m in pm.iter().take(cnt) {
            self.p[m.sp].me = m.newpos;
        }
        if order2 {
            for m in pm.iter().take(cnt) {
                if self.p[m.sp].implied {
                    let (n, pv) = (self.p[m.sp].nextcp, self.p[m.sp].prevcp);
                    self.p[m.sp].me = Bp::new((n.x + pv.x) / 2.0, (n.y + pv.y) / 2.0);
                }
            }
        }
        for m in pm.iter().take(cnt) {
            let s = self.p[m.sp].next;
            self.refigure_opt(s);
        }
    }

    /// The "improve diagonal stems" step both hooks share: a point between
    /// two lines whose neighbour is level with it also moves in x.
    fn diagonal_fix(&self, pm: &mut [PtMove], i: usize, p: usize, mut sign: i32, sw: f64) {
        let cnt = pm.len() - 1;
        let _ = cnt;
        let (sp, nsp, psp) = (pm[i].sp, pm[i + 1].sp, pm[p].sp);
        let lin = |s: Option<usize>| s.is_some_and(|s| self.s[s].islinear);
        let dot = |a: Bp, b: Bp| a.x.mul_add(b.x, a.y * b.y);
        if lin(self.p[sp].next) && lin(self.p[sp].prev) && lin(self.p[nsp].next) && self.p[nsp].me.y == self.p[sp].me.y && dot(pm[i].pdir, pm[i + 1].ndir) < -0.999 {
            if pm[i].pdir.y < 0.0 {
                sign = -sign;
            }
            pm[i].newpos.x = (sign as f64 * sw).mul_add(pm[i].pdir.x, pm[i].newpos.x);
        } else if lin(self.p[sp].next) && lin(self.p[sp].prev) && lin(self.p[psp].next) && self.p[psp].me.y == self.p[sp].me.y && dot(pm[i].ndir, pm[p].pdir) < -0.999 {
            if pm[i].ndir.y < 0.0 {
                sign = -sign;
            }
            pm[i].newpos.x = (sign as f64 * sw).mul_add(pm[i].ndir.x, pm[i].newpos.x);
        }
    }

    /// `LCG_EmboldenHook` on the stroked contours.
    fn lcg_embolden_hook(&mut self, sets: &[Ss], z: &LcgZones) {
        let sw = z.stroke_width;
        for &ss in sets {
            if self.p[ss.first].prev.is_none() {
                continue;
            }
            let mut pm = self.pt_moves_init(ss);
            let cnt = pm.len() - 1;
            for i in 0..cnt {
                let p = if i == 0 { cnt - 1 } else { i - 1 };
                let y = self.p[pm[i].sp].me.y;
                let mut sign = 0;
                if y >= z.top_zone as f64 {
                    sign = -1;
                } else if y < z.bottom_zone as f64 {
                    sign = 1;
                }
                if z.serif_height > 0.0 && real_within(y, z.bottom_bound as f64 + z.serif_height + sw / 2.0, z.serif_fuzz) {
                    pm[i].newpos.y = z.bottom_bound as f64 + z.serif_height;
                } else if z.serif_height > 0.0 && real_within(y, z.top_bound as f64 - z.serif_height - sw / 2.0, z.serif_fuzz) {
                    pm[i].newpos.y = z.top_bound as f64 - z.serif_height;
                } else if sign != 0 {
                    pm[i].newpos.y += sign as f64 * sw * pm[i].factor / 2.0;
                    self.diagonal_fix(&mut pm, i, p, sign, sw);
                }
            }
            self.interpolate_cps_and_set(&mut pm);
        }
    }

    /// `LCG_HintedEmboldenHook` on the stroked contours (whose points the
    /// stroker made, so none matches an original point by number).
    fn lcg_hinted_embolden_hook(&mut self, sets: &mut [Ss], z: &LcgZones, hstem: &[(f64, f64)]) {
        if hstem.is_empty() {
            self.lcg_embolden_hook(sets, z);
            return;
        }
        // FindStartPoint: with no original start point found, each closed
        // contour starts one point back.
        for ss in sets.iter_mut() {
            if self.p[ss.first].prev.is_none() {
                continue;
            }
            let f = self.pfrom(ss.first);
            ss.first = f;
            ss.last = f;
        }
        let sw = z.stroke_width;
        let (tb, bb, tz, bz) = (z.top_bound as f64, z.bottom_bound as f64, z.top_zone as f64, z.bottom_zone as f64);
        for &ss in sets.iter() {
            if self.p[ss.first].prev.is_none() {
                continue;
            }
            let mut pm = self.pt_moves_init(ss);
            let cnt = pm.len() - 1;
            for i in 0..cnt {
                let y = self.p[pm[i].sp].me.y;
                // MightBeOnHint.
                let pt = pm[i];
                let h = if pt.ndir.y != 0.0 && pt.pdir.y != 0.0 {
                    None
                } else {
                    let offset = if (pt.ndir.y == 0.0 && pt.ndir.x > 0.0) || (pt.pdir.y == 0.0 && pt.pdir.x < 0.0) { sw / 2.0 } else { -sw / 2.0 };
                    on_hint(hstem, y - offset)
                };
                let mut sign = 0;
                if z.serif_height > 0.0 && real_within(y, bb + z.serif_height + sw / 2.0, z.serif_fuzz) {
                    pm[i].touched = true;
                    pm[i].newpos.y = bb + z.serif_height;
                } else if z.serif_height > 0.0 && real_within(y, tb - z.serif_height - sw / 2.0, z.serif_fuzz) {
                    pm[i].touched = true;
                    pm[i].newpos.y = tb - z.serif_height;
                } else if y >= tb || h.is_some_and(|(_, other)| other + sw / 2.0 >= tb) {
                    sign = -1;
                } else if y <= bb || h.is_some_and(|(_, other)| other - sw / 2.0 <= bb) {
                    sign = 1;
                } else if let Some(((start, width), _)) = h {
                    if (start >= bz && start <= tz) || (start + width >= bz && start + width <= tz) {
                        pm[i].touched = true;
                    }
                }
                if sign != 0 {
                    pm[i].touched = true;
                    pm[i].newpos.y += sign as f64 * sw / 2.0;
                }
            }
            // Untouched points follow their touched neighbours.
            'outer: for i in 0..cnt {
                if pm[i].touched {
                    continue;
                }
                let mut p = i as isize - 1;
                while p != i as isize {
                    if p < 0 {
                        p = cnt as isize - 1;
                        if p == i as isize {
                            break;
                        }
                    }
                    if pm[p as usize].touched {
                        break;
                    }
                    p -= 1;
                }
                if p == i as isize {
                    break 'outer;
                }
                let mut n = i + 1;
                while n != i {
                    if n >= cnt {
                        n = 0;
                        if n == i {
                            break;
                        }
                    }
                    if pm[n].touched {
                        break;
                    }
                    n += 1;
                }
                let p = p as usize;
                let (nsp, psp) = (self.p[pm[n].sp].me, self.p[pm[p].sp].me);
                let mut j = p + 1;
                while j != n {
                    if j == cnt {
                        j = 0;
                        if n == 0 {
                            break;
                        }
                    }
                    let sp = self.p[pm[j].sp].me;
                    if (sp.y > nsp.y && sp.y > psp.y) || (sp.y < nsp.y && sp.y < psp.y) {
                        if (sp.y > nsp.y && nsp.y > psp.y) || (sp.y < nsp.y && nsp.y < psp.y) {
                            pm[j].newpos.y += pm[n].newpos.y - nsp.y;
                            pm[j].newpos.x += pm[n].newpos.x - nsp.x;
                        } else {
                            pm[j].newpos.y += pm[p].newpos.y - psp.y;
                            pm[j].newpos.x += pm[p].newpos.x - psp.x;
                        }
                    } else {
                        let diff = nsp.y - psp.y;
                        if diff != 0.0 {
                            pm[j].newpos.y += (pm[p].newpos.y - psp.y) + (sp.y - psp.y) * (pm[n].newpos.y - nsp.y - (pm[p].newpos.y - psp.y)) / diff;
                            pm[j].newpos.x += (pm[p].newpos.x - psp.x) + (sp.y - psp.y) * (pm[n].newpos.x - nsp.x - (pm[p].newpos.x - psp.x)) / diff;
                        } else {
                            let diff = nsp.x - psp.x;
                            if diff != 0.0 {
                                pm[j].newpos.x += (pm[p].newpos.x - psp.x) + (sp.x - psp.x) * (pm[n].newpos.x - nsp.x - (pm[p].newpos.x - psp.x)) / diff;
                                pm[j].newpos.y += (pm[p].newpos.y - psp.y) + (sp.x - psp.x) * (pm[n].newpos.y - nsp.y - (pm[p].newpos.y - psp.y)) / diff;
                            }
                        }
                    }
                    pm[j].touched = true;
                    j += 1;
                }
            }
            self.interpolate_cps_and_set(&mut pm);
        }
    }
}

/// Whether the glyph has PostScript hints (h, v or diagonal).
fn has_hints(g: &Glyph) -> bool {
    !g.stems.h.is_empty() || !g.stems.v.is_empty() || g.lib.get(&format!("{}dhints", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_array).is_some_and(|a| !a.is_empty())
}

/// `SCEmbolden` on a glyph's foreground (FVEmbolden's all-layers pass and
/// a glyph's own are the same for a font without extra foreground
/// layers). `zones` has been through [`LcgZones::init`].
pub fn embolden(font: &mut Font, index: usize, ty: EmboldenType, zones: &mut LcgZones) {
    zones.per_glyph_init(font, index, ty);
    let order2 = crate::order2::is_quadratic_font(font);
    let sw = zones.stroke_width;
    let mut si = super::splinestroke::StrokeInfo { stroke_type: super::splinestroke::StrokeType::Round, rmov: super::splinestroke::Rmov::Contour, ..Default::default() };
    si.translate_ps_args(super::splinestroke::Join::Miter, super::splinestroke::Cap::Square);
    if sw >= 0.0 {
        si.width = sw;
        si.removeinternal = true;
    } else {
        si.width = -sw;
        si.removeexternal = true;
    }
    if zones.wants_hints && !has_hints(&font.glyphs[index]) {
        crate::splinesave::autohint_glyph(font, index);
    }
    let width = font.glyphs[index].advance;
    let adjust_counters = zones.counter_type == CounterType::Retain || (zones.counter_type == CounterType::Auto && zones.hinted && width > 0.0);
    let correct_lsb = zones.counter_type == CounterType::Retain || (width != 0.0 && zones.counter_type == CounterType::Auto);
    let hstem = crate::splinesave::glyph_hint_tuples(&font.glyphs[index]).0;
    let mut lsb_shift = 0.0;
    let z = zones.clone();
    super::run(&mut font.glyphs[index], order2, |sp| {
        let orig: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
        let old = sp.sets_find_bounds(&orig);
        let mut temp = sp.stroke_sets(orig, &si, order2);
        if z.removeoverlap && !temp.is_empty() && sp.sets_intersect(&temp) {
            temp = sp.with_sets(temp, |sp| sp.remove_overlap(super::splineoverlap::Overlap::Remove));
        }
        if z.hinted {
            sp.lcg_hinted_embolden_hook(&mut temp, &z, &hstem);
            if correct_lsb {
                // CorrectLeftSideBearing.
                let new = sp.sets_find_bounds(&temp);
                let dx = old.minx - new.minx;
                if dx != 0.0 {
                    sp.transform_trim(&temp, &[1.0, 0.0, 0.0, 1.0, dx, 0.0]);
                    lsb_shift = dx;
                }
            }
        }
        sp.sets = temp.into_iter().map(Some).collect();
    });
    if lsb_shift != 0.0 {
        crate::splinesave::shift_hints_lbearing(&mut font.glyphs[index], lsb_shift);
        crate::autowidth::synchronize_lbearing(font, index, lsb_shift, 0);
    }
    if adjust_counters {
        // AdjustCounters: the right side bearing first, then the counters
        // by condense/extend (its info's layer left at 0 by the memset).
        let w = font.glyphs[index].advance;
        crate::autowidth::synchronize_width(font, index, w + sw.round_ties_even(), w, &[], 0);
        let mut ci = CounterInfo::new(100.0, sw, 100.0, 0.0, false, true);
        ci.bd = zones.bd;
        ci.stdvw = zones.stdvw;
        crate::splinesave::edit_stem_lists(&mut font.glyphs[index], |_, v| v.clear());
        condense_extend(font, index, &mut ci);
    }
    let g = &mut font.glyphs[index];
    clear_hints(g);
    g.mark_changed();
}
