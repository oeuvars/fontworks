//! FontForge's style changes from `scstyles.c`, on the [`Splines`] arena.
//!
//! Condense/Extend (`SCCondenseExtend`): counters found from the glyph's
//! vertical stems (autohinted when it has none) and the flat edges at the
//! baseline and x- or cap-height are scaled, stems keep their width, and
//! the side bearings are scaled on their own.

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
        // The autohinter sees the background layer's outlines.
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
