//! FontForge's italic conversion and x-height change (`scstyles.c`
//! FigureGoodStems..ChangeXHeight) on the [`Splines`] arena.
//!
//! The C edits each glyph's contours through its point graph: serifs are
//! cut out between two points, the stem ends moved and FontForge's own
//! serif shapes spliced in. Here a glyph's contours are one arena, freed
//! points and splines stay in it unreachable, and a glyph is written back
//! to the model before anything (the autohinter, another glyph's search)
//! reads it from the font.

use crate::autowidth::{cubic_solve, find_extrema, real_near};
use super::super::{Bp, DBounds, Pid, Pt, Sid, Sp, Splines, Ss};
use crate::font::{Component, Font, Glyph};

const LC_BOTSERIF: [u32; 11] = ['i' as u32, 'k' as u32, 'l' as u32, 'm' as u32, 'f' as u32, 0x433, 0x43a, 0x43f, 0x442, 0x3c0, 0x3ba];
const LC_TOPSERIF: [u32; 5] = ['k' as u32, 'l' as u32, 'm' as u32, 0x444, 0x3b9];
const DESCENDER: [u32; 6] = ['p' as u32, 'q' as u32, 0x3b7, 0x3c1, 0x440, 0x444];
const FF_PI: f64 = 3.141_592_653_589_793_2;

/// `struct hsquash`: lsb, stem, counter and rsb factors.
#[derive(Clone, Copy, Debug)]
pub struct Squash {
    pub lsb: f64,
    pub stem: f64,
    pub counter: f64,
    pub rsb: f64,
}

impl Squash {
    pub fn all(v: f64) -> Squash {
        Squash { lsb: v, stem: v, counter: v, rsb: v }
    }
}

/// `enum serif_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SerifType {
    Flat,
    SimpleSlant,
    ComplexSlant,
}

/// A run of points copied out of the `f` (or `ff`) glyph, with the order
/// of the spline before each.
#[derive(Clone, Debug, Default)]
struct Chain {
    pts: Vec<Sp>,
    order2: Vec<bool>,
}

/// `ItalicInfo`, its user half as Python's `default_ii` sets it.
#[derive(Clone, Debug)]
pub struct ItalicInfo {
    pub italic_angle: f64,
    pub xheight_percent: f64,
    pub lc: Squash,
    pub uc: Squash,
    pub neither: Squash,
    pub secondary_serif: SerifType,
    pub transform_bottom_serifs: bool,
    pub transform_top_xh_serifs: bool,
    pub transform_top_as_serifs: bool,
    pub transform_diagon_serifs: bool,
    pub a_from_d: bool,
    pub f_long_tail: bool,
    pub f_rotate_top: bool,
    pub pq_deserif: bool,
    pub cyrl_phi: bool,
    pub cyrl_i: bool,
    pub cyrl_pi: bool,
    pub cyrl_te: bool,
    pub cyrl_sha: bool,
    pub cyrl_dje: bool,
    pub cyrl_dzhe: bool,
    tan_ia: f64,
    x_height: f64,
    pq_depth: f64,
    ascender_height: f64,
    emsize: f64,
    order2: bool,
    serif_extent: f64,
    f_height: f64,
    ff_height: f64,
    f: Option<Chain>,
    /// The two `ff` runs and whether they touch (start1 runs to end2).
    ff: Option<(Chain, Chain, bool)>,
}

impl Default for ItalicInfo {
    fn default() -> Self {
        ItalicInfo {
            italic_angle: -13.0,
            xheight_percent: 0.95,
            lc: Squash { lsb: 0.91, stem: 0.89, counter: 0.90, rsb: 0.91 },
            uc: Squash { lsb: 0.91, stem: 0.93, counter: 0.93, rsb: 0.91 },
            neither: Squash { lsb: 0.91, stem: 0.93, counter: 0.93, rsb: 0.91 },
            secondary_serif: SerifType::Flat,
            transform_bottom_serifs: true,
            transform_top_xh_serifs: true,
            transform_top_as_serifs: false,
            transform_diagon_serifs: true,
            a_from_d: true,
            f_long_tail: false,
            f_rotate_top: true,
            pq_deserif: true,
            cyrl_phi: true,
            cyrl_i: true,
            cyrl_pi: true,
            cyrl_te: true,
            cyrl_sha: true,
            cyrl_dje: true,
            cyrl_dzhe: true,
            tan_ia: 0.0,
            x_height: 0.0,
            pq_depth: 0.0,
            ascender_height: 0.0,
            emsize: 0.0,
            order2: false,
            serif_extent: 0.0,
            f_height: 0.0,
            ff_height: 0.0,
            f: None,
            ff: None,
        }
    }
}

// ------------------------------------------------------------------ hints

/// A StemInfo with the flags italic reads.
#[derive(Clone, Debug)]
struct H {
    start: f64,
    width: f64,
    ghost: bool,
    r#where: Vec<(f64, f64)>,
    hasconflicts: bool,
    tobeused: bool,
}

/// A DStemInfo.
#[derive(Clone, Debug)]
struct D {
    left: Bp,
    right: Bp,
    unit: Bp,
}

#[derive(Clone, Debug, Default)]
struct Hints {
    h: Vec<H>,
    v: Vec<H>,
    d: Vec<D>,
}

fn attr<'a>(g: &'a Glyph, key: &str) -> Option<&'a plist::Value> {
    g.lib.get(&format!("{}{key}", crate::ufo::ATTR_PREFIX))
}

fn read_hints(g: &Glyph) -> Hints {
    let (mut h, mut v) = crate::splinesave::glyph_stem_lists(g);
    crate::splinesave::mark_conflicts(&mut h);
    crate::splinesave::mark_conflicts(&mut v);
    let conv = |l: Vec<crate::splinesave::Stem>| l.into_iter().map(|s| H { start: s.start, width: s.width, ghost: s.ghost, r#where: s.r#where, hasconflicts: s.hasconflicts, tobeused: false }).collect();
    let n = |v: &plist::Value| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)).unwrap_or(0.0);
    let pt = |v: &plist::Value| v.as_array().map_or(Bp::new(0.0, 0.0), |a| Bp::new(a.first().map_or(0.0, n), a.get(1).map_or(0.0, n)));
    let d = attr(g, "dhints").and_then(plist::Value::as_array).map_or(Vec::new(), |l| {
        l.iter().filter_map(plist::Value::as_array).filter(|a| a.len() == 3).map(|a| D { left: pt(&a[0]), right: pt(&a[1]), unit: pt(&a[2]) }).collect()
    });
    Hints { h: conv(h), v: conv(v), d }
}

/// `HIlen`.
fn hi_len(h: &H) -> f64 {
    h.r#where.iter().map(|w| w.1 - w.0).sum()
}

/// `FigureGoodStems`.
fn figure_good_stems(v: &mut [H]) {
    let mut i = 0;
    while i < v.len() {
        v[i].tobeused = false;
        if 2.0 * hi_len(&v[i]) < v[i].width {
            i += 1;
            continue;
        }
        if !v[i].hasconflicts {
            v[i].tobeused = true;
            i += 1;
        } else {
            let mut max = v[i].start + v[i].width;
            let (mut best, mut best_len) = (i, hi_len(&v[i]));
            let mut t = i + 1;
            while t < v.len() {
                if v[t].start > max {
                    break;
                }
                if v[t].start + v[t].width > max {
                    max = v[t].start + v[t].width;
                }
                if hi_len(&v[t]) > best_len {
                    best = t;
                    best_len = hi_len(&v[t]);
                }
                t += 1;
            }
            v[best].tobeused = true;
            i = t;
        }
    }
}

/// `InHintRange`.
fn in_hint_range(h: &H, pos: f64) -> bool {
    h.r#where.iter().any(|w| pos >= w.0 && pos <= w.1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Lc,
    Uc,
    SmallCaps,
    Neither,
}

fn is_lower(u: u32) -> bool {
    char::from_u32(u).is_some_and(char::is_lowercase)
}
fn is_upper(u: u32) -> bool {
    char::from_u32(u).is_some_and(char::is_uppercase)
}

fn unicode_enc(g: &Glyph) -> i32 {
    g.unicode().map_or(-1, |c| c as i32)
}

/// `FigureCase`.
fn figure_case(g: &Glyph) -> Case {
    let uni = unicode_enc(g);
    if uni != -1 {
        let u = uni as u32;
        return if is_lower(u) { Case::Lc } else if is_upper(u) { Case::Uc } else { Case::Neither };
    }
    let name = &g.name;
    let under = name.find('_');
    let mut dot = name.find('.');
    let smallcaps = dot.is_some_and(|d| &name[d..] == ".sc" || &name[d..] == ".small");
    if under.is_some() && (dot.is_none() || dot > under) {
        dot = under;
    }
    let Some(d) = dot else { return Case::Neither };
    let Some(u) = crate::agl::unicode(&name[..d]).map(|c| c as u32) else { return Case::Neither };
    if smallcaps && (is_lower(u) || is_upper(u)) {
        return Case::SmallCaps;
    }
    if is_lower(u) {
        Case::Lc
    } else if is_upper(u) {
        Case::Uc
    } else {
        Case::Neither
    }
}

/// `LikeAnF`: 1 for an f-like glyph, 2 for ff-like ones.
fn like_an_f(g: &Glyph) -> i32 {
    let u = unicode_enc(g);
    // 0xfb is FontForge's (it means es-zet, 0xdf).
    if u == 'f' as i32 || u == 0x17f || u == 0xfb || u == 0xfb01 || u == 0xfb02 || u == 0xfb05 {
        return 1;
    }
    if u == 0xfb00 || u == 0xfb03 || u == 0xfb04 {
        return 2;
    }
    let mut cnt = 0;
    let mut start = g.name.as_str();
    while let Some(under) = start.find('_') {
        if start.starts_with('f') && under == 1 {
            cnt += 1;
        } else if under == 5 && start.starts_with("longs") {
            cnt += 1;
        } else {
            return cnt;
        }
        start = &start[under + 1..];
    }
    if start == "f" || start == "longs" {
        cnt += 1;
    }
    cnt
}

fn like_pq(g: &Glyph) -> bool {
    let u = unicode_enc(g);
    DESCENDER.iter().any(|&d| d as i32 == u)
}

// -------------------------------------------------------- the glyph state

/// The glyph being changed: its contours as an arena, its hints.
struct W {
    idx: usize,
    sp: Splines,
    hints: Hints,
    width: f64,
}

/// What every step reads: the font and the conversion's settings.
struct Ctx<'a> {
    font: &'a mut Font,
    ii: &'a mut ItalicInfo,
    order2: bool,
    ticked: Vec<bool>,
}

fn live_sets(sp: &Splines) -> Vec<Ss> {
    sp.sets.iter().flatten().copied().collect()
}

fn live_set_ids(sp: &Splines) -> Vec<usize> {
    (0..sp.sets.len()).filter(|&i| sp.sets[i].is_some()).collect()
}

fn dbounds_empty(b: &DBounds) -> bool {
    b.minx == 0.0 && b.maxx == 0.0 && b.miny == 0.0 && b.maxy == 0.0
}

fn dbounds_merge(b: &mut DBounds, t: DBounds) {
    if dbounds_empty(b) {
        *b = t;
    } else if !dbounds_empty(&t) {
        b.minx = b.minx.min(t.minx);
        b.maxx = b.maxx.max(t.maxx);
        b.miny = b.miny.min(t.miny);
        b.maxy = b.maxy.max(t.maxy);
    }
}

/// `SplineCharLayerFindBounds`: references, then the contours in `sp`.
fn char_bounds(font: &Font, idx: usize, sp: &Splines) -> DBounds {
    let mut b = DBounds::default();
    for c in &font.glyphs[idx].components {
        if let Some((x0, y0, x1, y1)) = crate::font::path_bounds(&font.ref_splines(c)) {
            dbounds_merge(&mut b, DBounds { minx: x0, maxx: x1, miny: y0, maxy: y1 });
        }
    }
    dbounds_merge(&mut b, sp.sets_find_bounds(&live_sets(sp)));
    b
}

fn glyph_flag(g: &Glyph, key: &str) -> bool {
    attr(g, key).and_then(plist::Value::as_boolean) == Some(true)
}

fn autohint_before_generate() -> bool {
    !matches!(crate::prefs::get("AutoHint"), Some(crate::prefs::Pref::Int(0)))
}

impl Ctx<'_> {
    fn load(&self, idx: usize) -> W {
        let g = &self.font.glyphs[idx];
        W { idx, sp: super::super::glyph_splines(g, self.order2), hints: read_hints(g), width: g.advance }
    }

    /// Writes the arena and width back to the model glyph.
    fn store(&mut self, w: &W) {
        let g = &mut self.font.glyphs[w.idx];
        if w.sp.sets.iter().any(Option::is_some) || !g.contours.is_empty() {
            super::super::set_glyph(g, &w.sp);
        }
        g.advance = w.width;
    }

    /// `SplineCharAutoHint` on `w`'s glyph: it comes back from the model.
    fn autohint(&mut self, w: &mut W) {
        self.store(w);
        crate::splinesave::autohint_glyph(self.font, w.idx);
        let g = &self.font.glyphs[w.idx];
        w.sp = super::super::glyph_splines(g, self.order2);
        w.hints = read_hints(g);
        // GlyphDataInit's SCNumberPoints: in an order 2 glyph without
        // references every point TrueType could imply becomes implied.
        if self.order2 && g.components.is_empty() {
            for ss in live_sets(&w.sp) {
                for p in w.sp.set_points(ss) {
                    w.sp.p[p].implied = w.sp.sp_interpolate(p);
                }
            }
        }
    }

    /// The autohint FontForge runs before reading a glyph's stems.
    fn autohint_if_stale(&mut self, w: &mut W) {
        let g = &self.font.glyphs[w.idx];
        if autohint_before_generate() && (glyph_flag(g, "changedsincelasthinted") || w.hints.v.is_empty()) && !glyph_flag(g, "manualHints") {
            self.autohint(w);
        }
    }

    fn bounds(&self, w: &W) -> DBounds {
        char_bounds(self.font, w.idx, &w.sp)
    }

    fn fuzz(&self) -> f64 {
        self.ii.emsize / 100.0
    }

    fn get_char(&self, u: u32) -> Option<usize> {
        char::from_u32(u).and_then(|c| self.font.index_of_char(c))
    }
}

// ------------------------------------------------------------ arena edits

impl Splines {
    fn create_pt(&mut self, x: f64, y: f64) -> Pid {
        self.p.push(Sp::create(Bp::new(x, y)));
        self.p.len() - 1
    }

    /// `SplineSetRefigure` on every set.
    fn refigure_sets(&mut self) {
        for ss in live_sets(self) {
            for s in self.set_splines(ss) {
                self.refigure(s);
            }
        }
    }

    /// `SerifRemove`: cuts the contour open between `start` and `end`.
    fn serif_remove(&mut self, start: Pid, end: Pid, si: Option<usize>) {
        let mut mid = start;
        while mid != end {
            let spnext = self.nto(mid);
            if mid != start {
                if let Some(si) = si {
                    if self.set(si).first == mid {
                        *self.set_mut(si) = Ss { first: start, last: start };
                    }
                }
            }
            mid = spnext;
        }
        self.p[start].next = None;
        self.p[end].prev = None;
        self.p[start].nextcp = self.p[start].me;
        self.p[start].nonextcp = true;
        self.p[end].noprevcp = true;
        self.p[end].prevcp = self.p[end].me;
    }

    /// `StemMoveBottomEndTo` and, with `top`, `StemMoveTopEndTo`.
    fn stem_move_end_to(&mut self, sp: Pid, y: f64, is_start: bool, top: bool) -> Pid {
        let me = self.p[sp].me;
        if is_start {
            let prev = self.p[sp].prev.expect("prev");
            if self.p[sp].noprevcp || if top { y <= me.y } else { y >= me.y } {
                self.p[sp].prevcp.y += y - me.y;
                let from = self.s[prev].from;
                if self.s[prev].order2 && !self.p[from].nonextcp {
                    self.p[from].nextcp = self.p[sp].prevcp;
                }
                self.p[sp].me.y = y;
                self.refigure(prev);
                sp
            } else {
                let other = self.create_pt(me.x, y);
                let o2 = self.s[prev].order2;
                self.make(sp, other, o2);
                other
            }
        } else {
            let next = self.p[sp].next.expect("next");
            if self.p[sp].nonextcp || if top { y <= me.y } else { y >= me.y } {
                self.p[sp].nextcp.y += y - me.y;
                let to = self.s[next].to;
                if self.s[next].order2 && !self.p[to].noprevcp {
                    self.p[to].prevcp = self.p[sp].nextcp;
                }
                self.p[sp].me.y = y;
                self.refigure(next);
                sp
            } else {
                let other = self.create_pt(me.x, y);
                if !top {
                    self.p[sp].noprevcp = true;
                }
                let o2 = self.s[next].order2;
                self.make(other, sp, o2);
                other
            }
        }
    }

    /// `StemMoveDBottomEndTo`.
    fn stem_move_d_bottom_end_to(&mut self, sp: Pid, y: f64, d: &D, is_start: bool) -> Pid {
        let me = self.p[sp].me;
        let xoff = (y - me.y) * d.unit.x / d.unit.y;
        if is_start {
            let prev = self.p[sp].prev.expect("prev");
            if self.p[sp].noprevcp || y >= me.y {
                self.p[sp].prevcp.y += y - me.y;
                self.p[sp].prevcp.x += xoff;
                let from = self.s[prev].from;
                if self.s[prev].order2 && !self.p[from].nonextcp {
                    self.p[from].nextcp = self.p[sp].prevcp;
                }
                self.p[sp].me.y = y;
                self.p[sp].me.x += xoff;
                self.refigure(prev);
                sp
            } else {
                let other = self.create_pt(me.x + xoff, y);
                let o2 = self.s[prev].order2;
                self.make(sp, other, o2);
                other
            }
        } else {
            let next = self.p[sp].next.expect("next");
            if self.p[sp].nonextcp || y >= me.y {
                self.p[sp].nextcp.y += y - me.y;
                self.p[sp].nextcp.x += xoff;
                let to = self.s[next].to;
                if self.s[next].order2 && !self.p[to].noprevcp {
                    self.p[to].prevcp = self.p[sp].nextcp;
                }
                self.p[sp].me.y = y;
                self.p[sp].me.x += xoff;
                self.refigure(next);
                sp
            } else {
                let other = self.create_pt(me.x + xoff, y);
                self.p[sp].noprevcp = true;
                let o2 = self.s[next].order2;
                self.make(other, sp, o2);
                other
            }
        }
    }

    /// `StemMoveDTopEndTo`.
    fn stem_move_d_top_end_to(&mut self, sp: Pid, y: f64, d: &D, is_start: bool) -> Pid {
        let me = self.p[sp].me;
        let xoff = (y - me.y) * d.unit.x / d.unit.y;
        let other = self.create_pt(me.x + xoff, y);
        if is_start {
            let o2 = self.s[self.p[sp].prev.expect("prev")].order2;
            self.make(sp, other, o2);
        } else {
            let o2 = self.s[self.p[sp].next.expect("next")].order2;
            self.make(other, sp, o2);
        }
        other
    }

    /// `StemMoveBottomEndCarefully` and (`top`) `StemMoveTopEndCarefully`.
    fn stem_move_end_carefully(&mut self, mut sp: Pid, oldss: Option<usize>, ss: &mut Ss, d: Option<&D>, is_start: bool, top: bool) -> Pid {
        let other = if is_start { ss.first } else { ss.last };
        let below = |a: f64, b: f64| if top { a > b } else { a < b };
        let (spy, oy) = (self.p[sp].me.y, self.p[other].me.y);
        if is_start {
            let turns = below(spy, oy) && ((self.p[sp].noprevcp && below(self.p[self.pfrom(sp)].me.y, oy)) || (!self.p[sp].noprevcp && below(self.p[sp].prevcp.y, oy)));
            if turns {
                let pf = self.pfrom(sp);
                if self.p[pf].me.x == self.p[sp].me.x {
                    if let Some(si) = oldss {
                        if self.set(si).first == sp {
                            *self.set_mut(si) = Ss { first: pf, last: pf };
                        }
                    }
                    sp = pf;
                }
                let on = self.p[other].next.expect("serif spline");
                let ts = cubic_solve(&self.s[on].s[1], self.p[sp].me.y);
                if ts[0] != -1.0 {
                    let newend = self.bisect(on, ts[0]);
                    self.p[newend].prev = None;
                    let dx = self.p[sp].me.x - self.p[newend].me.x;
                    self.p[newend].nextcp.x += dx;
                    let nn = self.p[newend].next.expect("next");
                    if self.s[nn].order2 && !self.p[newend].nonextcp {
                        let to = self.s[nn].to;
                        self.p[to].prevcp = self.p[newend].nextcp;
                    }
                    self.p[newend].me.x = self.p[sp].me.x;
                    ss.first = newend;
                    return sp;
                }
            }
        } else {
            let turns = below(spy, oy) && ((self.p[sp].nonextcp && below(self.p[self.nto(sp)].me.y, oy)) || (!self.p[sp].nonextcp && below(self.p[sp].nextcp.y, oy)));
            if turns {
                let nt = self.nto(sp);
                if self.p[nt].me.x == self.p[sp].me.x {
                    if let Some(si) = oldss {
                        if self.set(si).first == sp {
                            *self.set_mut(si) = Ss { first: nt, last: nt };
                        }
                    }
                    sp = nt;
                }
                let op = self.p[other].prev.expect("serif spline");
                let ts = cubic_solve(&self.s[op].s[1], self.p[sp].me.y);
                if ts[0] != -1.0 {
                    let newend = self.bisect(op, ts[0]);
                    self.p[newend].next = None;
                    let dx = self.p[sp].me.x - self.p[newend].me.x;
                    self.p[newend].prevcp.x += dx;
                    let pp = self.p[newend].prev.expect("prev");
                    if self.s[pp].order2 && !self.p[newend].noprevcp {
                        let from = self.s[pp].from;
                        self.p[from].nextcp = self.p[newend].prevcp;
                    }
                    self.p[newend].me.x = self.p[sp].me.x;
                    ss.last = newend;
                    return sp;
                }
            }
        }
        let y = self.p[other].me.y;
        match (d, top) {
            (None, _) => self.stem_move_end_to(sp, y, is_start, top),
            (Some(d), false) => self.stem_move_d_bottom_end_to(sp, y, d, is_start),
            (Some(d), true) => self.stem_move_d_top_end_to(sp, y, d, is_start),
        }
    }

    /// `SplineNextSplice`.
    fn next_splice(&mut self, start: Pid, newstuff: Pid) {
        let nn = self.p[newstuff].next.expect("next");
        self.p[start].next = Some(nn);
        self.s[nn].from = start;
        self.p[start].nextcp = self.p[newstuff].nextcp;
        self.p[start].nonextcp = self.p[newstuff].nonextcp;
        let (a, b) = (self.p[start].me, self.p[newstuff].me);
        if a.x != b.x || a.y != b.y {
            let (xdiff, ydiff) = (a.x - b.x, a.y - b.y);
            let nsp = self.s[nn].to;
            if self.s[nn].order2 {
                if !self.p[nsp].noprevcp {
                    self.p[start].nextcp.x += xdiff / 2.0;
                    self.p[start].nextcp.y += ydiff / 2.0;
                    self.p[nsp].prevcp = self.p[start].nextcp;
                } else {
                    self.p[start].nextcp.x += xdiff;
                    self.p[start].nextcp.y += ydiff;
                }
            } else {
                self.p[start].nextcp.x += xdiff;
                self.p[start].nextcp.y += ydiff;
                let n = &mut self.p[nsp];
                n.prevcp.x += xdiff / 2.0;
                n.prevcp.y += ydiff / 2.0;
                n.me.x += xdiff / 2.0;
                n.me.y += ydiff / 2.0;
                n.nextcp.x += xdiff / 2.0;
                n.nextcp.y += ydiff / 2.0;
                let nx = self.p[nsp].next;
                self.refigure_opt(nx);
            }
            let pv = self.p[nsp].prev;
            self.refigure_opt(pv);
        }
    }

    /// `SplinePrevSplice` (its cubic branch moves `end`'s next control).
    fn prev_splice(&mut self, end: Pid, newstuff: Pid) {
        let pp = self.p[newstuff].prev.expect("prev");
        self.p[end].prev = Some(pp);
        self.s[pp].to = end;
        self.p[end].prevcp = self.p[newstuff].prevcp;
        self.p[end].noprevcp = self.p[newstuff].noprevcp;
        let (a, b) = (self.p[end].me, self.p[newstuff].me);
        if a.x != b.x || a.y != b.y {
            let (xdiff, ydiff) = (a.x - b.x, a.y - b.y);
            let psp = self.s[pp].from;
            if self.s[pp].order2 {
                if !self.p[psp].noprevcp {
                    self.p[end].prevcp.x += xdiff / 2.0;
                    self.p[end].prevcp.y += ydiff / 2.0;
                    self.p[psp].nextcp = self.p[end].prevcp;
                } else {
                    self.p[end].nextcp.x += xdiff;
                    self.p[end].nextcp.y += ydiff;
                }
            } else {
                self.p[end].nextcp.x += xdiff;
                self.p[end].nextcp.y += ydiff;
                let n = &mut self.p[psp];
                n.prevcp.x += xdiff / 2.0;
                n.prevcp.y += ydiff / 2.0;
                n.me.x += xdiff / 2.0;
                n.me.y += ydiff / 2.0;
                n.nextcp.x += xdiff / 2.0;
                n.nextcp.y += ydiff / 2.0;
                let pv = self.p[psp].prev;
                self.refigure_opt(pv);
            }
            let nx = self.p[psp].next;
            self.refigure_opt(nx);
        }
    }

    /// Copies a chain into the arena under `t` (FCopyTrans's loop body).
    fn chain_copy(&mut self, c: &Chain, t: &[f64; 6]) -> (Pid, Pid) {
        let tr = |p: Bp| Bp::new(t[0] * p.x + t[2] * p.y + t[4], t[1] * p.x + t[3] * p.y + t[5]);
        let mut last: Option<Pid> = None;
        let mut first = 0;
        for (i, src) in c.pts.iter().enumerate() {
            let mut cur = src.clone();
            cur.next = None;
            cur.prev = None;
            cur.me = tr(src.me);
            cur.nextcp = tr(src.nextcp);
            cur.prevcp = tr(src.prevcp);
            self.p.push(cur);
            let id = self.p.len() - 1;
            match last {
                None => first = id,
                Some(l) => {
                    self.make(l, id, c.order2[i]);
                }
            }
            last = Some(id);
        }
        (first, last.unwrap_or(first))
    }

    /// The points from `from` along the contour to the first of `ends`, as
    /// a chain, and which end it reached.
    fn chain_from(&self, from: Pid, ends: &[Pid]) -> (Chain, usize) {
        let mut c = Chain::default();
        let mut sp = from;
        loop {
            c.order2.push(self.p[sp].prev.is_some_and(|s| self.s[s].order2));
            c.pts.push(self.p[sp].clone());
            if let Some(k) = ends.iter().position(|&e| e == sp) {
                return (c, k);
            }
            sp = self.nto(sp);
        }
    }
}

// ------------------------------------------------------------- serif data

#[derive(Clone, Copy, PartialEq, Eq)]
enum PtType {
    On,
    Off,
}

struct SerifData {
    stemwidth: f64,
    xheight: f64,
    points: &'static [(f64, f64, PtType)],
}

use PtType::{Off, On};

static NORMAL: SerifData = SerifData {
    stemwidth: 84.0,
    xheight: 450.0,
    points: &[
        (84.0, 116.0, On), (84.0, 97.0, Off), (85.19, 61.0, Off), (86.07, 51.0, On), (88.09, 44.0, Off), (98.86, 36.0, Off), (107.34, 36.0, On), (116.87, 36.0, Off), (133.42, 46.0, Off), (143.0, 63.0, On), (171.75, 114.0, On), (188.68, 103.0, On),
        (152.48, 19.0, Off), (121.92, -11.0, Off), (73.20, -11.0, On), (14.64, -11.0, Off), (0.0, 47.0, Off), (0.0, 123.0, On),
    ],
};
static BOLD: SerifData = SerifData {
    stemwidth: 139.0,
    xheight: 450.0,
    points: &[
        (139.0, 128.0, On), (139.0, 116.0, Off), (143.21, 82.0, Off), (145.17, 76.0, On), (147.78, 68.0, Off), (158.48, 61.0, Off), (168.09, 61.0, On), (186.12, 61.0, Off), (205.36, 82.0, Off), (225.43, 121.0, On), (235.72, 141.0, On), (266.74, 127.0, On),
        (216.89, 22.0, Off), (182.54, -9.0, Off), (110.42, -9.0, On), (0.74, -9.0, Off), (0.0, 80.0, Off), (0.0, 123.0, On),
    ],
};
static LEFT: SerifData = SerifData {
    stemwidth: 34.0,
    xheight: 450.0,
    points: &[
        (25.0, 111.0, On), (25.0, 91.0, Off), (19.0, 75.0, Off), (10.0, 59.0, Off), (-24.0, 1.0, Off), (-33.0, -11.0, Off), (-64.0, -11.0, On), (-94.0, -11.0, Off), (-118.0, 5.0, Off), (-125.0, 31.0, On), (-130.0, 51.0, Off), (-120.0, 66.0, Off), (-101.0, 66.0, On),
        (-93.0, 66.0, Off), (-81.0, 63.0, Off), (-66.0, 56.0, On), (-54.0, 50.0, Off), (-43.0, 47.0, Off), (-37.0, 47.0, On), (-28.0, 47.0, Off), (-18.0, 56.0, Off), (-8.0, 76.0, On), (-2.0, 89.0, Off), (0.0, 98.0, Off), (0.0, 111.0, On),
    ],
};
static BOLDLEFT: SerifData = SerifData {
    stemwidth: 60.0,
    xheight: 450.0,
    points: &[
        (39.0, 176.0, On), (39.0, 159.0, Off), (33.0, 131.0, Off), (24.0, 103.0, Off), (-8.0, 7.0, Off), (-25.0, -13.0, Off), (-75.0, -13.0, On), (-113.0, -13.0, Off), (-146.0, 11.0, Off), (-156.0, 46.0, On), (-164.0, 77.0, Off), (-147.0, 102.0, Off), (-116.0, 102.0, On),
        (-104.0, 102.0, Off), (-91.0, 98.0, Off), (-72.0, 89.0, On), (-61.0, 83.0, Off), (-55.0, 81.0, Off), (-49.0, 81.0, On), (-32.0, 81.0, Off), (-23.0, 90.0, Off), (-12.0, 122.0, On), (-4.0, 144.0, Off), (0.0, 162.0, Off), (0.0, 180.0, On),
    ],
};

fn serifs(seriftype: usize) -> (&'static SerifData, &'static SerifData) {
    if seriftype == 0 { (&NORMAL, &BOLD) } else { (&LEFT, &BOLDLEFT) }
}

/// `InterpBp`.
fn interp_bp(i: usize, xscale: f64, yscale: f64, interp: f64, endx: f64, n: &SerifData, b: &SerifData) -> Bp {
    let (nx, ny, _) = n.points[i];
    let (bx, by, _) = b.points[i];
    Bp::new(xscale.mul_add((1.0 - interp).mul_add(nx, interp * bx), endx), yscale * (1.0 - interp).mul_add(ny, interp * by))
}

impl Ctx<'_> {
    /// Rounds a detached set and refits it as quadratics (SSttfApprox).
    fn to_order2(&self, sp: &mut Splines, ss: Ss) -> Ss {
        for p in sp.set_points(ss) {
            sp.point_round(p, 1.0);
        }
        for s in sp.set_splines(ss) {
            sp.refigure(s);
        }
        let c = crate::order2::ss_ttf_approx(&sp.set_contour(ss), None);
        let before = sp.sets.len();
        sp.add_contour(&c, &[], false, None, &[], None, &[]);
        let out = sp.sets.get(before).copied().flatten();
        sp.sets.truncate(before);
        out.unwrap_or(ss)
    }

    /// `MakeBottomItalicSerif`: a detached open set.
    fn make_bottom_italic_serif(&self, sp: &mut Splines, stemwidth: f64, endx: f64, seriftype: usize, order2: bool) -> Ss {
        let (n, b) = serifs(seriftype);
        let stemwidth = stemwidth.abs();
        let xscale = self.ii.emsize / 1000.0;
        let interp = (stemwidth / xscale - n.stemwidth) / (b.stemwidth - n.stemwidth);
        let yscale = self.ii.x_height / n.xheight;
        let ib = |i: usize| interp_bp(i, xscale, yscale, interp, endx, n, b);
        let p0 = ib(0);
        let first = sp.create_pt(p0.x, p0.y);
        let mut last = first;
        let mut i = 1;
        while i < n.points.len() {
            let cur;
            if n.points[i].2 == On {
                let bp = ib(i);
                cur = sp.create_pt(bp.x, bp.y);
                sp.make3(last, cur);
                i += 1;
            } else {
                sp.p[last].nextcp = ib(i);
                i += 2;
                let bp = ib(i);
                cur = sp.create_pt(bp.x, bp.y);
                sp.p[cur].prevcp = ib(i - 1);
                sp.make3(last, cur);
                i += 1;
            }
            last = cur;
        }
        let ss = Ss { first, last };
        if order2 {
            self.to_order2(sp, ss)
        } else {
            sp.categorize_set(ss);
            ss
        }
    }

    /// `MakeTopItalicSerif`.
    fn make_top_italic_serif(&self, sp: &mut Splines, stemwidth: f64, endx: f64, at_xh: bool) -> Ss {
        let ss = self.make_bottom_italic_serif(sp, stemwidth, 0.0, 0, self.ii.order2);
        let y = if at_xh { self.ii.x_height } else { self.ii.ascender_height };
        sp.transform_trim(&[ss], &[-1.0, 0.0, 0.0, -1.0, endx, y]);
        ss
    }

    /// `MakeItalicDSerif`.
    fn make_italic_dserif(&self, sp: &mut Splines, d: &D, stemwidth: f64, endx: f64, seriftype: usize, top: i32) -> Ss {
        let mut ss = self.make_bottom_italic_serif(sp, stemwidth, 0.0, seriftype, false);
        let mut trans = [0.0f64; 6];
        if top != 0 {
            trans[0] = -1.0;
            trans[3] = -1.0;
            trans[4] = endx;
            trans[5] = if top == 1 { self.ii.x_height } else { self.ii.ascender_height };
            sp.transform_trim(&[ss], &trans);
        }
        let (ux, uy) = (d.unit.x, d.unit.y);
        if (seriftype == 0 && ux * uy > 0.0) || (seriftype != 0 && ux * uy < 0.0) {
            trans[0] = -1.0;
            trans[3] = 1.0;
            trans[4] = sp.p[ss.first].me.x + endx;
            trans[5] = 0.0;
            sp.transform_trim(&[ss], &trans);
            sp.reverse_set(&mut ss);
        }
        trans = [ux, -uy, uy, ux, 0.0, 0.0];
        sp.transform_trim(&[ss], &trans);

        let mut s = sp.p[ss.first].next.expect("serif");
        for _ in 0..2 {
            let (t1, _) = find_extrema(&sp.s[s].s[1]);
            if (0.0..=1.0).contains(&t1) {
                if Some(s) != sp.p[ss.first].next {
                    ss.first = sp.s[s].from;
                }
                if t1 >= 0.999 {
                    ss.first = sp.s[s].to;
                    sp.p[ss.first].prev = None;
                } else if t1 > 0.001 {
                    let m = sp.bisect(s, t1);
                    sp.p[m].prev = None;
                    ss.first = m;
                }
                break;
            }
            s = sp.p[sp.s[s].to].next.expect("serif");
        }
        let mut s = sp.p[ss.last].prev.expect("serif");
        for _ in 0..2 {
            let (t1, _) = find_extrema(&sp.s[s].s[1]);
            if (0.0..=1.0).contains(&t1) {
                if Some(s) != sp.p[ss.last].prev {
                    ss.last = sp.s[s].to;
                }
                if t1 <= 0.001 {
                    ss.last = sp.s[s].from;
                    sp.p[ss.last].next = None;
                } else if t1 < 0.999 {
                    let m = sp.bisect(s, t1);
                    sp.p[m].next = None;
                    ss.last = m;
                }
                break;
            }
            s = sp.p[sp.s[s].from].prev.expect("serif");
        }
        trans[2] = -trans[2];
        trans[1] = -trans[1];
        sp.transform_trim(&[ss], &trans);

        let (f, l) = (sp.p[ss.first].me, sp.p[ss.last].me);
        let cur_sw = (f.x - l.x).mul_add(uy, -((f.y - l.y) * ux)).abs();
        if cur_sw != stemwidth {
            let mut diff3 = (cur_sw - stemwidth) / 3.0;
            if f.x.mul_add(uy, -(f.y * ux)) < l.x.mul_add(uy, -(l.y * ux)) {
                diff3 = -diff3;
            }
            let p = &mut sp.p[ss.first];
            p.me.x = (-diff3).mul_add(uy, p.me.x);
            p.me.y = diff3.mul_add(ux, p.me.y);
            p.nextcp.x = (-diff3).mul_add(uy, p.nextcp.x);
            p.nextcp.y = diff3.mul_add(ux, p.nextcp.y);
            let nx = sp.p[ss.first].next;
            sp.refigure_opt(nx);
            let p = &mut sp.p[ss.last];
            p.me.x = (2.0 * diff3).mul_add(uy, p.me.x);
            p.me.y = (-2.0 * diff3).mul_add(ux, p.me.y);
            p.prevcp.x = (2.0 * diff3).mul_add(uy, p.prevcp.x);
            p.prevcp.y = (-2.0 * diff3).mul_add(ux, p.prevcp.y);
            let pv = sp.p[ss.last].prev;
            sp.refigure_opt(pv);
        }

        let (f, l) = (sp.p[ss.first].me, sp.p[ss.last].me);
        let spos = d.left.x + (f.y - d.left.y) * ux / uy;
        let epos = d.right.x + (f.y - d.right.y) * ux / uy;
        let dpos = f.x + (l.y - f.y) * ux / uy;
        let dx = if dpos > l.x {
            if spos > epos { spos - f.x } else { epos - f.x }
        } else if spos < epos {
            spos - f.x
        } else {
            epos - f.x
        };
        sp.transform_trim(&[ss], &[1.0, 0.0, 0.0, 1.0, dx, 0.0]);
        if self.ii.order2 {
            self.to_order2(sp, ss)
        } else {
            sp.categorize_set(ss);
            ss
        }
    }
}

// ----------------------------------------------------------- serif search

/// `ValidBottomSerif` / `ValidTopSerif` (`top`).
fn valid_serif(sp: &Splines, start: Pid, end: Pid, level: f64, fuzz: f64, minbound: f64, maxbound: f64, top: bool) -> bool {
    if start == end {
        return false;
    }
    let (a, b) = (sp.p[start].me.y, sp.p[end].me.y);
    let mut last: Option<Pid> = None;
    let (mut got_down, mut got_up) = (false, false);
    let mut p = start;
    loop {
        let me = sp.p[p].me;
        if me.x < minbound || me.x > maxbound {
            return false;
        }
        if top {
            let min = if a < b { a } else { b };
            if me.y < min - fuzz || me.y > level + 2.0 * fuzz {
                return false;
            }
            if me.y > level - fuzz / 2.0 {
                got_up = true;
            } else if got_up && me.y < level - fuzz / 2.0 - 1.0 {
                got_down = true;
            }
            if let Some(l) = last {
                if !got_up && me.y < sp.p[l].me.y - fuzz / 2.0 {
                    return false;
                } else if got_down && me.y > sp.p[l].me.y + fuzz / 2.0 {
                    return false;
                }
            }
        } else {
            let max = if a > b { a } else { b };
            if me.y > max + fuzz || me.y < level - fuzz {
                return false;
            }
            if me.y < level + fuzz / 2.0 + 1.0 {
                got_down = true;
            } else if got_down && me.y > level + fuzz / 2.0 {
                got_up = true;
            }
            if let Some(l) = last {
                if !got_down && me.y > sp.p[l].me.y + fuzz / 10.0 {
                    return false;
                } else if got_up && me.y < sp.p[l].me.y - fuzz / 10.0 {
                    return false;
                }
            }
        }
        last = Some(p);
        if p == end {
            return if top { got_up } else { got_down };
        }
        let Some(n) = sp.p[p].next else { return false };
        p = sp.s[n].to;
    }
}

/// `ValidBottomDSerif` / `ValidTopDSerif` (`top`).
fn valid_dserif(sp: &Splines, start: Pid, end: Pid, level: f64, fuzz: f64, serif_extent: f64, d: &D, top: bool) -> bool {
    if start == end {
        return false;
    }
    let (a, b) = (sp.p[start].me.y, sp.p[end].me.y);
    let mut last: Option<Pid> = None;
    let (mut got_down, mut got_up) = (false, false);
    let mut p = start;
    loop {
        let me = sp.p[p].me;
        let dlpos = (me.x - d.left.x).mul_add(d.unit.y, -((me.y - d.left.y) * d.unit.x));
        let drpos = (me.x - d.right.x).mul_add(d.unit.y, -((me.y - d.right.y) * d.unit.x));
        if dlpos < (-1.5f64).mul_add(serif_extent, -fuzz) || drpos > 1.5f64.mul_add(serif_extent, fuzz) {
            return false;
        }
        if top {
            let min = if a < b { a } else { b };
            if me.y < min - fuzz || me.y > level + 2.0 * fuzz {
                return false;
            }
            if me.y > level - fuzz / 2.0 {
                got_up = true;
            } else if got_up && me.y < level - fuzz / 2.0 - 1.0 {
                got_down = true;
            }
            if let Some(l) = last {
                if !got_up && me.y < sp.p[l].me.y - fuzz / 2.0 {
                    return false;
                } else if got_down && me.y > sp.p[l].me.y + fuzz / 2.0 {
                    return false;
                }
            }
        } else {
            let max = if a > b { a } else { b };
            if me.y > max + fuzz || me.y < level - fuzz {
                return false;
            }
            if me.y < level + fuzz / 2.0 + 1.0 {
                got_down = true;
            } else if got_down && me.y > level + fuzz / 2.0 {
                got_up = true;
            }
            if let Some(l) = last {
                if !got_down && me.y > sp.p[l].me.y + fuzz / 10.0 {
                    return false;
                } else if got_up && me.y < sp.p[l].me.y - fuzz / 10.0 {
                    return false;
                }
            }
        }
        last = Some(p);
        if p == end {
            return if top { got_up } else { got_down };
        }
        let Some(n) = sp.p[p].next else { return false };
        p = sp.s[n].to;
    }
}

/// `FindBottomSerifOnStem` / `FindTopSerifOnStem` (`top`): the serif's
/// ends and the set it is on.
fn find_serif_on_stem(sp: &Splines, h: &H, level: f64, fuzz: f64, serif_extent: f64, top: bool) -> (Option<Pid>, Option<Pid>, Option<usize>) {
    let (mut start, mut end): (Option<Pid>, Option<Pid>) = (None, None);
    let mut found: Option<usize> = None;
    let better = |y: f64, o: f64| if top { y > o } else { y < o };
    for si in live_set_ids(sp) {
        let ss = sp.set(si);
        start = None;
        end = None;
        let mut p = ss.first;
        loop {
            let me = sp.p[p].me;
            let sdiff = (me.x - h.start).abs();
            let ediff = (me.x - (h.start + h.width)).abs();
            if sdiff <= 3.0 && start.is_none_or(|s| better(me.y, sp.p[s].me.y) && (in_hint_range(h, me.y) || !in_hint_range(h, sp.p[s].me.y))) {
                start = Some(p);
            } else if ediff <= 3.0 && end.is_none_or(|e| better(me.y, sp.p[e].me.y) && (in_hint_range(h, me.y) || !in_hint_range(h, sp.p[e].me.y))) {
                end = Some(p);
            }
            let Some(n) = sp.p[p].next else { break };
            p = sp.s[n].to;
            if p == ss.first {
                break;
            }
        }
        if sp.p[p].next.is_none() {
            continue;
        }
        if let (Some(s), Some(e)) = (start, end) {
            let (lo, hi) = (h.start - serif_extent - fuzz, h.start + h.width + serif_extent + fuzz);
            if valid_serif(sp, s, e, level, fuzz, lo, hi, top) {
                found = Some(si);
                break;
            } else if valid_serif(sp, e, s, level, fuzz, lo, hi, top) {
                start = Some(e);
                end = Some(s);
                found = Some(si);
                break;
            } else {
                start = None;
            }
        }
    }
    if start.is_none() || end.is_none() {
        // FindTopSerifOnStem also forgets the set.
        return (None, None, if top { None } else { found });
    }
    (start, end, found)
}

/// `RoughlyParallel`.
fn roughly_parallel(sp: &Splines, p: Pid, unit: Bp) -> bool {
    let pt = &sp.p[p];
    let diff = if pt.nonextcp && pt.next.is_some() { sp.p[sp.nto(p)].me.sub(pt.me) } else { pt.nextcp.sub(pt.me) };
    let len = diff.x.mul_add(diff.x, diff.y * diff.y).sqrt();
    if len != 0.0 && (diff.x.mul_add(unit.y, -(diff.y * unit.x)) / len).abs() < 0.04 {
        return true;
    }
    let diff = if pt.noprevcp && pt.prev.is_some() { sp.p[sp.pfrom(p)].me.sub(pt.me) } else { pt.prevcp.sub(pt.me) };
    let len = diff.x.mul_add(diff.x, diff.y * diff.y).sqrt();
    len != 0.0 && (diff.x.mul_add(unit.y, -(diff.y * unit.x)) / len).abs() < 0.04
}

/// `FindBottomSerifOnDStem` / `FindTopSerifOnDStem` (`top`).
fn find_serif_on_dstem(sp: &Splines, d: &D, level: f64, fuzz: f64, serif_extent: f64, top: bool) -> (Option<Pid>, Option<Pid>, Option<usize>) {
    let (mut start, mut end): (Option<Pid>, Option<Pid>) = (None, None);
    let mut found: Option<usize> = None;
    let better = |y: f64, o: f64| if top { y > o } else { y < o };
    for si in live_set_ids(sp) {
        let ss = sp.set(si);
        start = None;
        end = None;
        let mut p = ss.first;
        loop {
            if roughly_parallel(sp, p, d.unit) {
                let me = sp.p[p].me;
                let sdiff = (me.x - d.left.x).mul_add(d.unit.y, -((me.y - d.left.y) * d.unit.x)).abs();
                let ediff = (me.x - d.right.x).mul_add(d.unit.y, -((me.y - d.right.y) * d.unit.x)).abs();
                if sdiff <= 10.0 && start.is_none_or(|s| better(me.y, sp.p[s].me.y)) {
                    start = Some(p);
                } else if ediff <= 10.0 && end.is_none_or(|e| better(me.y, sp.p[e].me.y)) {
                    end = Some(p);
                }
            }
            let Some(n) = sp.p[p].next else { break };
            p = sp.s[n].to;
            if p == ss.first {
                break;
            }
        }
        if sp.p[p].next.is_none() {
            continue;
        }
        if let (Some(s), Some(e)) = (start, end) {
            if valid_dserif(sp, s, e, level, fuzz, serif_extent, d, top) {
                found = Some(si);
                break;
            } else if valid_dserif(sp, e, s, level, fuzz, serif_extent, d, top) {
                start = Some(e);
                end = Some(s);
                found = Some(si);
                break;
            } else {
                start = None;
            }
        }
    }
    if start.is_none() || end.is_none() {
        return (None, None, found);
    }
    (start, end, found)
}

/// `IsLeftHalfSerif`.
fn is_left_half_serif(sp: &Splines, start: Pid, end: Pid, h: &H) -> bool {
    let mut wentleft = false;
    let mut p = start;
    while p != end {
        let x = sp.p[p].me.x;
        if x > h.start + h.width + 10.0 {
            return false;
        }
        if x < h.start {
            wentleft = true;
        }
        p = sp.nto(p);
    }
    wentleft
}

// ------------------------------------------------------- serif changes

impl Ctx<'_> {
    /// `DeSerifBottomStem`: the new ends.
    fn deserif_bottom_stem(&self, w: &mut W, h: &H, y: f64) -> Option<(Pid, Pid)> {
        let (start, end, ss) = find_serif_on_stem(&w.sp, h, y, self.fuzz(), self.ii.serif_extent, false);
        let (Some(mut start), Some(mut end)) = (start, end) else { return None };
        if start == end {
            return None;
        }
        let sp = &mut w.sp;
        sp.serif_remove(start, end, ss);
        let tan = self.ii.tan_ia;
        let o2 = self.order2;
        match self.ii.secondary_serif {
            SerifType::Flat => {
                start = sp.stem_move_end_to(start, y, true, false);
                end = sp.stem_move_end_to(end, y, false, false);
                sp.p[start].nextcp = sp.p[start].me;
                sp.p[end].prevcp = sp.p[end].me;
                sp.make(start, end, o2);
            }
            SerifType::SimpleSlant => {
                if tan < 0.0 {
                    let dx = sp.p[end].me.x - sp.p[start].me.x;
                    start = sp.stem_move_end_to(start, dx.mul_add(tan, y), true, false);
                    end = sp.stem_move_end_to(end, y, false, false);
                } else {
                    start = sp.stem_move_end_to(start, y, true, false);
                    let dx = sp.p[end].me.x - sp.p[start].me.x;
                    end = sp.stem_move_end_to(end, (-dx).mul_add(tan, y), false, false);
                }
                sp.p[start].nextcp = sp.p[start].me;
                sp.p[end].prevcp = sp.p[end].me;
                sp.make(start, end, o2);
            }
            SerifType::ComplexSlant => {
                let mid;
                if tan < 0.0 {
                    let dx = sp.p[end].me.x - sp.p[start].me.x;
                    start = sp.stem_move_end_to(start, (0.8 * dx).mul_add(tan, y), true, false);
                    let dx = sp.p[end].me.x - sp.p[start].me.x;
                    end = sp.stem_move_end_to(end, (0.2 * dx).mul_add(tan, y), false, false);
                    mid = sp.create_pt(0.2f64.mul_add(sp.p[start].me.x, 0.8 * sp.p[end].me.x), y);
                } else {
                    let dx = sp.p[end].me.x - sp.p[start].me.x;
                    start = sp.stem_move_end_to(start, (-(0.2 * dx)).mul_add(tan, y), true, false);
                    let dx = sp.p[end].me.x - sp.p[start].me.x;
                    end = sp.stem_move_end_to(end, (-(0.8 * dx)).mul_add(tan, y), false, false);
                    mid = sp.create_pt(0.2f64.mul_add(sp.p[end].me.x, 0.8 * sp.p[start].me.x), y);
                }
                sp.p[start].nextcp = sp.p[start].me;
                sp.p[end].prevcp = sp.p[end].me;
                sp.p[mid].pointtype = Pt::Corner;
                sp.make(start, mid, o2);
                sp.make(mid, end, o2);
            }
        }
        sp.p[start].pointtype = Pt::Corner;
        sp.p[end].pointtype = Pt::Corner;
        Some((start, end))
    }

    /// `DeSerifDescender`.
    fn deserif_descender(&self, w: &mut W) {
        let mut smallest: Option<usize> = None;
        for (i, h) in w.hints.v.iter().enumerate() {
            for hi in &h.r#where {
                if (hi.0 < 0.0 || hi.1 < 0.0) && smallest.is_none_or(|s| h.width < w.hints.v[s].width) {
                    smallest = Some(i);
                    break;
                }
            }
        }
        if let Some(s) = smallest {
            let h = w.hints.v[s].clone();
            self.deserif_bottom_stem(w, &h, self.ii.pq_depth);
        }
    }

    /// `ReSerifBottomStem`.
    fn reserif_bottom_stem(&self, w: &mut W, h: &H) {
        let (start, end, oldss) = find_serif_on_stem(&w.sp, h, 0.0, self.fuzz(), self.ii.serif_extent, false);
        let (Some(start), Some(end)) = (start, end) else { return };
        if start == end {
            return;
        }
        let sp = &mut w.sp;
        sp.serif_remove(start, end, oldss);
        let (sx, ex) = (sp.p[start].me.x, sp.p[end].me.x);
        let mut ss = self.make_bottom_italic_serif(sp, sx - ex, ex, 0, self.ii.order2);
        let start = sp.stem_move_end_carefully(start, oldss, &mut ss, None, true, false);
        let end = sp.stem_move_end_carefully(end, oldss, &mut ss, None, false, false);
        sp.next_splice(start, ss.first);
        sp.prev_splice(end, ss.last);
    }

    fn dserif_type(&self, d: &D) -> (f64, usize) {
        let stemwidth = (d.right.x - d.left.x).mul_add(d.unit.y, -((d.right.y - d.left.y) * d.unit.x)).abs();
        let seriftype = if d.unit.x * d.unit.y < 0.0 {
            0
        } else if stemwidth < BOLDLEFT.stemwidth * self.ii.emsize / 1000.0 + 5.0 {
            1
        } else {
            0
        };
        (stemwidth, seriftype)
    }

    /// `ReSerifBottomDStem` / `ReSerifXHeightDStem` (`top`).
    fn reserif_dstem(&self, w: &mut W, d: &D, top: bool) {
        let level = if top { self.ii.x_height } else { 0.0 };
        let (start, end, oldss) = find_serif_on_dstem(&w.sp, d, level, self.fuzz(), self.ii.serif_extent, top);
        let (Some(start), Some(end)) = (start, end) else { return };
        if start == end {
            return;
        }
        let sp = &mut w.sp;
        sp.serif_remove(start, end, oldss);
        let (stemwidth, seriftype) = self.dserif_type(d);
        let ex = sp.p[end].me.x;
        let mut ss = self.make_italic_dserif(sp, d, stemwidth, ex, seriftype, i32::from(top));
        let start = sp.stem_move_end_carefully(start, oldss, &mut ss, Some(d), true, top);
        let end = sp.stem_move_end_carefully(end, oldss, &mut ss, Some(d), false, top);
        sp.next_splice(start, ss.first);
        sp.prev_splice(end, ss.last);
    }

    /// `AddBottomItalicSerifs`.
    fn add_bottom_italic_serifs(&self, w: &mut W) {
        let b = self.bounds(w);
        let stems: Vec<H> = w.hints.v.iter().filter(|h| h.tobeused).cloned().collect();
        let cnt = stems.len();
        for (j, h) in stems.iter().enumerate() {
            if j + 1 == cnt && h.start + h.width + self.ii.serif_extent + 20.0 > b.maxx {
                self.reserif_bottom_stem(w, h);
            } else {
                self.deserif_bottom_stem(w, h, 0.0);
            }
        }
    }

    /// `DeSerifTopStem`.
    fn deserif_top_stem(&self, w: &mut W, h: &H, y: f64) {
        let (start, end, ss) = find_serif_on_stem(&w.sp, h, y, self.fuzz(), self.ii.serif_extent, true);
        let (Some(start), Some(end)) = (start, end) else { return };
        if start == end {
            return;
        }
        let sp = &mut w.sp;
        sp.serif_remove(start, end, ss);
        // StemMoveBottomEndTo, as FontForge has it here.
        let start = sp.stem_move_end_to(start, y, true, false);
        let end = sp.stem_move_end_to(end, y, false, false);
        sp.p[start].nextcp = sp.p[start].me;
        sp.p[end].prevcp = sp.p[end].me;
        sp.make(start, end, self.order2);
        sp.p[start].pointtype = Pt::Corner;
        sp.p[end].pointtype = Pt::Corner;
    }

    /// `ReSerifTopStem`.
    fn reserif_top_stem(&self, w: &mut W, h: &H) {
        let (mut start, mut end, mut oldss) = (None, None, None);
        let mut at_xh = true;
        let fuzz = self.fuzz();
        if self.ii.transform_top_xh_serifs {
            (start, end, oldss) = find_serif_on_stem(&w.sp, h, self.ii.x_height, fuzz, self.ii.serif_extent, true);
        }
        if start.is_none() && self.ii.transform_top_as_serifs {
            (start, end, oldss) = find_serif_on_stem(&w.sp, h, self.ii.ascender_height, fuzz, self.ii.serif_extent, true);
            at_xh = false;
        }
        let (Some(start), Some(end)) = (start, end) else { return };
        if start == end || !is_left_half_serif(&w.sp, start, end, h) {
            return;
        }
        let sp = &mut w.sp;
        sp.serif_remove(start, end, oldss);
        let (sx, ex) = (sp.p[start].me.x, sp.p[end].me.x);
        let mut ss = self.make_top_italic_serif(sp, sx - ex, ex, at_xh);
        let start = sp.stem_move_end_carefully(start, oldss, &mut ss, None, true, true);
        let end = sp.stem_move_end_carefully(end, oldss, &mut ss, None, false, true);
        sp.next_splice(start, ss.first);
        sp.prev_splice(end, ss.last);
    }

    /// `AddTopItalicSerifs`.
    fn add_top_italic_serifs(&self, w: &mut W) {
        let b = self.bounds(w);
        let uni = unicode_enc(&self.font.glyphs[w.idx]);
        let v = w.hints.v.clone();
        let mut hi = v.iter().position(|h| h.tobeused);
        if let Some(i) = hi {
            if v[i].start - self.ii.serif_extent - 20.0 < b.minx || uni == 'j' as i32 || uni == 0x237 {
                self.reserif_top_stem(w, &v[i]);
            }
        }
        if uni == 'u' as i32 || uni == 0x436 {
            if hi.is_some() && uni == 'u' as i32 {
                hi = hi.map(|i| i + 1);
            }
            if let Some(i) = hi {
                if let Some(h) = v[i.min(v.len())..].iter().find(|h| h.tobeused) {
                    self.deserif_top_stem(w, h, self.ii.x_height);
                }
            }
        }
    }

    /// `AddDiagonalItalicSerifs`.
    fn add_diagonal_italic_serifs(&self, w: &mut W) {
        let b = self.bounds(w);
        let se = self.ii.serif_extent;
        let xh = self.ii.x_height;
        let near = |d: &D, y0: f64, right: bool| {
            [d.left, d.right].iter().any(|p| {
                let x = p.x - (p.y - y0) * d.unit.x / d.unit.y;
                if right { 1.5f64.mul_add(se, x) + 30.0 > b.maxx } else { (-1.5f64).mul_add(se, x) - 30.0 < b.minx }
            })
        };
        // NearBottom*Side computes `left.x - left.y*unit.x/unit.y`.
        let near_bottom = |d: &D, right: bool| {
            [d.left, d.right].iter().any(|p| {
                let x = p.x - p.y * d.unit.x / d.unit.y;
                if right { 1.5f64.mul_add(se, x) + 30.0 > b.maxx } else { (-1.5f64).mul_add(se, x) - 30.0 < b.minx }
            })
        };
        for d in w.hints.d.clone() {
            let s = d.unit.x * d.unit.y;
            if s < 0.0 && near_bottom(&d, true) {
                self.reserif_dstem(w, &d, false);
            } else if s > 0.0 && near_bottom(&d, false) {
                self.reserif_dstem(w, &d, false);
            }
            if s > 0.0 && near(&d, xh, true) {
                self.reserif_dstem(w, &d, true);
            } else if s < 0.0 && near(&d, xh, false) {
                self.reserif_dstem(w, &d, true);
            }
        }
    }
}

// --------------------------------------------------------------------- f

impl Ctx<'_> {
    /// `FigureFFTop`.
    fn figure_ff_top(&mut self, w: &mut W) {
        if self.ii.ff.is_some() {
            return;
        }
        let ff = self.get_char(0xfb00).or_else(|| self.font.index_of("f_f")).or_else(|| self.font.index_of("longs_longs"));
        let Some(ff) = ff else { return };
        let mut other;
        let fw: &mut W = if ff == w.idx {
            w
        } else {
            other = self.load(ff);
            &mut other
        };
        self.autohint_if_stale(fw);
        figure_good_stems(&mut fw.hints.v);
        let sp = &fw.sp;
        let xh = self.ii.x_height;
        let mut bests: [[Option<Pid>; 2]; 2] = [[None; 2]; 2];
        for ss in live_sets(sp) {
            if sp.p[ss.first].prev.is_none() {
                continue;
            }
            let mut p = ss.first;
            loop {
                let me = sp.p[p].me;
                if me.y > 0.9 * xh {
                    for (i, h) in fw.hints.v.iter().filter(|h| h.tobeused).take(2).enumerate() {
                        let sdiff = (me.x - h.start).abs();
                        let ediff = (me.x - h.start - h.width).abs();
                        if sdiff < 3.0 && bests[i][0].is_none_or(|b| me.y > sp.p[b].me.y) {
                            bests[i][0] = Some(p);
                        } else if ediff < 3.0 && bests[i][1].is_none_or(|b| me.y > sp.p[b].me.y) {
                            bests[i][1] = Some(p);
                        }
                    }
                }
                p = sp.nto(p);
                if p == ss.first {
                    break;
                }
            }
        }
        let (Some(s1), Some(e1), Some(s2), Some(e2)) = (bests[0][0], bests[0][1], bests[1][0], bests[1][1]) else { return };
        let b = char_bounds(self.font, ff, sp);
        self.ii.ff_height = b.maxy - sp.p[s1].me.y;
        let (c1, k1) = sp.chain_from(s1, &[e1, e2]);
        let (c2, _) = sp.chain_from(s2, &[e1, e2]);
        self.ii.ff = Some((c1, c2, k1 == 1));
    }

    /// `FFBottomFromTop`.
    fn ff_bottom_from_top(&mut self, w: &mut W) {
        self.figure_ff_top(w);
        let Some((c1, c2, touches)) = self.ii.ff.clone() else { return };
        let mut found: Vec<(Pid, Pid, Option<usize>)> = Vec::new();
        for h in w.hints.v.clone() {
            if found.len() >= 2 {
                break;
            }
            if !h.tobeused {
                continue;
            }
            let (s, e, ss) = find_serif_on_stem(&w.sp, &h, 0.0, self.fuzz(), self.ii.serif_extent, false);
            let Some(s) = s else { continue };
            found.push((s, e.expect("end"), ss));
        }
        if found.len() != 2 {
            return;
        }
        let sp = &mut w.sp;
        sp.serif_remove(found[0].0, found[0].1, found[0].2);
        sp.serif_remove(found[1].0, found[1].1, found[1].2);
        let t = [-1.0, 0.0, 0.0, -1.0, sp.p[found[0].0].me.x + c2.pts[0].me.x, c1.pts[0].me.y + self.ii.pq_depth + self.ii.ff_height];
        let (a1, a_last) = sp.chain_copy(&c1, &t);
        let (b1, b_last) = sp.chain_copy(&c2, &t);
        // f_start[0] = start1, f_start[1] = start2; the ends by where each run stopped.
        let (f_start0, f_start1) = (a1, b1);
        let (f_end0, f_end1) = if touches { (b_last, a_last) } else { (a_last, b_last) };
        let (ss0, ss1) = (found[0].2, found[1].2);
        let y = sp.p[f_start1].me.y;
        let start0 = sp.stem_move_end_to(found[0].0, y, true, false);
        let y = sp.p[f_end1].me.y;
        let end0 = sp.stem_move_end_to(found[0].1, y, false, false);
        sp.next_splice(start0, f_start1);
        sp.prev_splice(end0, f_end1);
        let y = sp.p[f_start0].me.y;
        let start1 = sp.stem_move_end_to(found[1].0, y, true, false);
        let y = sp.p[f_end0].me.y;
        let end1 = sp.stem_move_end_to(found[1].1, y, false, false);
        sp.next_splice(start1, f_start0);
        sp.prev_splice(end1, f_end0);
        if touches {
            if ss0 == ss1 {
                let i0 = ss0.expect("set");
                *sp.set_mut(i0) = Ss { first: start0, last: start0 };
                sp.sets.insert(i0 + 1, Some(Ss { first: start1, last: start1 }));
            } else if let Some(i1) = ss1 {
                sp.sets.remove(i1);
            }
        }
        sp.refigure_sets();
    }

    /// `FigureFTop`.
    fn figure_f_top(&mut self, w: &mut W) {
        if self.ii.f.is_some() {
            return;
        }
        let f = self.get_char('f' as u32).or_else(|| self.get_char(0x17f));
        let Some(f) = f else { return };
        let mut other;
        let fw: &mut W = if f == w.idx {
            w
        } else {
            other = self.load(f);
            &mut other
        };
        self.autohint_if_stale(fw);
        figure_good_stems(&mut fw.hints.v);
        let sp = &fw.sp;
        let xh = self.ii.x_height;
        for h in fw.hints.v.iter().filter(|h| h.tobeused) {
            for ss in live_sets(sp) {
                let (mut bests, mut beste): (Option<Pid>, Option<Pid>) = (None, None);
                let mut p = ss.first;
                loop {
                    let me = sp.p[p].me;
                    if me.y > 0.9 * xh {
                        let sdiff = (me.x - h.start).abs();
                        let ediff = (me.x - h.start - h.width).abs();
                        if sdiff < 3.0 && bests.is_none_or(|b| me.y > sp.p[b].me.y) {
                            bests = Some(p);
                        } else if ediff < 3.0 && beste.is_none_or(|b| me.y > sp.p[b].me.y) {
                            beste = Some(p);
                        }
                    }
                    let Some(n) = sp.p[p].next else {
                        bests = None;
                        beste = None;
                        break;
                    };
                    p = sp.s[n].to;
                    if p == ss.first {
                        break;
                    }
                }
                if let (Some(s), Some(e)) = (bests, beste) {
                    let (start, end) = if sp.p[sp.nto(s)].me.y > sp.p[s].me.y { (s, e) } else { (e, s) };
                    let b = char_bounds(self.font, f, sp);
                    self.ii.f_height = b.maxy - sp.p[start].me.y;
                    self.ii.f = Some(sp.chain_from(start, &[end]).0);
                    return;
                }
            }
        }
    }

    /// `FBottomFromTop`.
    fn f_bottom_from_top(&mut self, w: &mut W) {
        let g = &self.font.glyphs[w.idx];
        let mut bottom_y = 0.0;
        let cnt = if unicode_enc(g) == 0x444 {
            bottom_y = self.bounds(w).miny;
            1
        } else {
            like_an_f(g)
        };
        if cnt == 2 {
            self.ff_bottom_from_top(w);
            return;
        } else if cnt != 1 {
            return;
        }
        self.figure_f_top(w);
        let Some(c) = self.ii.f.clone() else { return };
        for h in w.hints.v.clone() {
            if !h.tobeused {
                continue;
            }
            let (s, e, ss) = find_serif_on_stem(&w.sp, &h, bottom_y, self.fuzz(), self.ii.serif_extent, false);
            let Some(start) = s else { continue };
            let end = e.expect("end");
            let sp = &mut w.sp;
            sp.serif_remove(start, end, ss);
            let t = [-1.0, 0.0, 0.0, -1.0, sp.p[start].me.x + c.pts[0].me.x, c.pts[0].me.y + self.ii.pq_depth + self.ii.f_height];
            let (f_start, f_end) = sp.chain_copy(&c, &t);
            let y = sp.p[f_start].me.y;
            let start = sp.stem_move_end_to(start, y, true, false);
            let y = sp.p[f_end].me.y;
            let end = sp.stem_move_end_to(end, y, false, false);
            sp.next_splice(start, f_start);
            sp.prev_splice(end, f_end);
            break;
        }
    }

    /// `FBottomGrows`.
    fn f_bottom_grows(&self, w: &mut W) {
        let g = &self.font.glyphs[w.idx];
        let cnt = if unicode_enc(g) == 0x444 { 1 } else { like_an_f(g) };
        let pq = self.ii.pq_depth;
        let o2 = self.order2;
        let mut i = 0;
        for h in w.hints.v.clone() {
            if i >= cnt {
                break;
            }
            if !h.tobeused {
                continue;
            }
            let Some((mut start, mut end)) = self.deserif_bottom_stem(w, &h, 0.0) else { continue };
            let sp = &mut w.sp;
            if !sp.p[start].noprevcp {
                let me = sp.p[start].me;
                let n = sp.create_pt(me.x, me.y + pq);
                let nx = sp.p[start].next.expect("next");
                sp.p[n].next = Some(nx);
                sp.s[nx].from = n;
                sp.p[start].nextcp = sp.p[start].me;
                sp.make(start, n, o2);
                start = n;
            } else {
                let p = &mut sp.p[start];
                p.prevcp.y += pq;
                p.nextcp.y = p.prevcp.y;
                p.me.y = p.nextcp.y;
                let pv = sp.p[start].prev;
                sp.refigure_opt(pv);
            }
            if !sp.p[end].nonextcp {
                let me = sp.p[end].me;
                let n = sp.create_pt(me.x, me.y + pq);
                // FontForge takes start's previous spline here.
                let pv = sp.p[start].prev.expect("prev");
                sp.p[n].prev = Some(pv);
                sp.s[pv].to = n;
                sp.p[end].prevcp = sp.p[end].me;
                sp.make(n, end, o2);
                end = n;
            } else {
                let p = &mut sp.p[end];
                p.prevcp.y += pq;
                p.nextcp.y = p.prevcp.y;
                p.me.y = p.nextcp.y;
                let nx = sp.p[end].next;
                sp.refigure_opt(nx);
            }
            if sp.nto(start) == end {
                let nx = sp.p[start].next;
                sp.refigure_opt(nx);
            } else {
                let mid = sp.nto(start);
                let p = &mut sp.p[mid];
                p.prevcp.y += pq;
                p.nextcp.y = p.prevcp.y;
                p.me.y = p.nextcp.y;
                let (nx, pv) = (sp.p[mid].next, sp.p[mid].prev);
                sp.refigure_opt(nx);
                sp.refigure_opt(pv);
            }
            i += 1;
        }
    }

    /// `FBottomTransform`.
    fn f_bottom_transform(&mut self, w: &mut W) {
        if self.ii.f_rotate_top {
            self.f_bottom_from_top(w);
        } else {
            self.f_bottom_grows(w);
        }
    }

    /// `CyrilicPhiTop`.
    fn cyrillic_phi_top(&mut self, w: &mut W) {
        self.figure_f_top(w);
        let Some(c) = self.ii.f.clone() else { return };
        let b = self.bounds(w);
        for h in w.hints.v.clone() {
            if !h.tobeused {
                continue;
            }
            let (s, e, ss) = find_serif_on_stem(&w.sp, &h, b.maxy, self.fuzz(), self.ii.serif_extent, true);
            let Some(start) = s else { continue };
            let end = e.expect("end");
            let sp = &mut w.sp;
            sp.serif_remove(start, end, ss);
            let t = [1.0, 0.0, 0.0, 1.0, sp.p[start].me.x - c.pts[0].me.x, 0.0];
            let (f_start, f_end) = sp.chain_copy(&c, &t);
            let y = sp.p[f_start].me.y;
            let start = sp.stem_move_end_to(start, y, true, true);
            let y = sp.p[f_end].me.y;
            let end = sp.stem_move_end_to(end, y, false, true);
            sp.next_splice(start, f_start);
            sp.prev_splice(end, f_end);
            break;
        }
    }

    // ------------------------------------------------------ replacements

    /// `ItalReplaceWithReferenceTo` and `ItalReplaceWithRotated`.
    fn replace_with_reference(&mut self, w: &mut W, uni: u32, rotated: bool) {
        let Some(r) = self.get_char(uni) else { return };
        let (base, width) = (self.font.glyphs[r].name.clone(), self.font.glyphs[r].advance);
        w.sp = Splines { p: Vec::new(), s: Vec::new(), sets: Vec::new(), order2: self.order2 };
        w.width = width;
        let transform = if rotated { [-1.0, 0.0, 0.0, -1.0, width, self.ii.x_height] } else { [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] };
        let g = &mut self.font.glyphs[w.idx];
        g.contours.clear();
        g.components = vec![Component { base, transform }];
    }

    /// `Ital_a_From_d`.
    fn a_from_d(&mut self, w: &mut W) {
        let Some(di) = self.get_char('d' as u32) else { return };
        let dg = &self.font.glyphs[di];
        let mut contours = dg.contours.clone();
        for c in &dg.components {
            let mut tmp = Glyph { components: vec![c.clone()], ..Default::default() };
            crate::ops::unlink_refs(self.font, &mut tmp, None);
            contours.extend(tmp.contours);
        }
        let dwidth = dg.advance;
        let tmpg = Glyph { contours, ..Default::default() };
        let mut sp = super::super::glyph_splines(&tmpg, self.order2);
        let tan = self.ii.tan_ia;
        if self.ticked[di] {
            let sets = live_sets(&sp);
            sp.transform_trim(&sets, &[1.0, 0.0, tan, 1.0, 0.0, 0.0]);
        }
        let xh = self.ii.x_height;
        let mut splines: Vec<(Sid, usize)> = Vec::new();
        for si in live_set_ids(&sp) {
            for s in sp.set_splines(sp.set(si)) {
                let (fy, ty) = (sp.p[sp.s[s].from].me.y, sp.p[sp.s[s].to].me.y);
                if (ty < xh && fy > xh + 50.0) || (fy < xh && ty > xh + 50.0) {
                    if splines.len() >= 2 {
                        return;
                    }
                    splines.push((s, si));
                }
            }
        }
        if splines.len() != 2 || splines[0].1 != splines[1].1 {
            return;
        }
        let (left, right) = if sp.p[sp.s[splines[0].0].from].me.x < sp.p[sp.s[splines[1].0].from].me.x { (splines[0].0, splines[1].0) } else { (splines[1].0, splines[0].0) };
        let stemwidth = sp.p[sp.s[right].from].me.x - sp.p[sp.s[left].from].me.x;
        let drop = stemwidth * tan;
        let (lf, lt) = (sp.p[sp.s[left].from].me.y, sp.p[sp.s[left].to].me.y);
        let (min, left_is_start) = if lf < lt { (lf, true) } else { (lt, false) };
        let ltemp = if xh + drop < min {
            sp.s[left].from
        } else {
            let ts = cubic_solve(&sp.s[left].s[1], xh + drop);
            sp.bisect(left, ts[0])
        };
        let ts = cubic_solve(&sp.s[right].s[1], xh);
        let rtemp = sp.bisect(right, ts[0]);
        let (start, end) = if left_is_start { (ltemp, rtemp) } else { (rtemp, ltemp) };
        sp.serif_remove(start, end, Some(splines[0].1));
        sp.p[start].nextcp = sp.p[start].me;
        sp.p[end].prevcp = sp.p[end].me;
        sp.make(start, end, self.order2);

        self.font.glyphs[w.idx].components.clear();
        w.sp = sp;
        w.width = dwidth;
        self.autohint(w);
        figure_good_stems(&mut w.hints.v);
    }

    // ---------------------------------------------------------- squashing

    /// `ItalicCompress`.
    fn italic_compress(&mut self, w: &mut W, squash: Squash) {
        let pre = self.bounds(w);
        if squash.stem != 1.0 {
            let sets = live_sets(&w.sp);
            w.sp.transform_trim(&sets, &[squash.stem, 0.0, 0.0, 1.0, 0.0, 0.0]);
        }
        if !real_near(squash.stem, squash.counter) {
            self.autohint(w);
            let (_, counter_len) = find_hint_overlaps(&w.hints.v, pre.minx * squash.stem, pre.maxx * squash.stem);
            if counter_len > 0.0 {
                let mid = self.bounds(w);
                let anchors = &mut self.font.glyphs[w.idx].anchors;
                small_caps_remove_space(&mut w.sp, anchors, &w.hints.v, 0, counter_len * (1.0 - squash.counter / squash.stem), mid.minx, mid.maxx);
                w.sp.refigure_sets();
            }
        }
        if self.font.glyphs[w.idx].components.is_empty() {
            let post = self.bounds(w);
            let mut t4 = 0.0;
            if (pre.minx == 0.0 && post.minx != 0.0) || (pre.minx != 0.0 && !real_near(post.minx / pre.minx, squash.lsb)) {
                t4 = if pre.minx == 0.0 { -post.minx } else { pre.minx.mul_add(squash.lsb, -post.minx) };
                let sets = live_sets(&w.sp);
                w.sp.transform_trim(&sets, &[1.0, 0.0, 0.0, 1.0, t4, 0.0]);
            }
            w.width = ((w.width - pre.maxx).mul_add(squash.rsb, post.maxx) + t4) as i16 as f64;
        }
    }

    // ------------------------------------------------------------ a glyph

    /// `SCMakeItalic`.
    fn make_italic_glyph(&mut self, idx: usize) {
        let mut w = self.load(idx);
        let uni = unicode_enc(&self.font.glyphs[idx]);
        {
            let g = &self.font.glyphs[idx];
            let stale = autohint_before_generate() && (glyph_flag(g, "changedsincelasthinted") || w.hints.v.is_empty()) && !glyph_flag(g, "manualHints");
            let wants_d = w.hints.d.is_empty() && [0x6b, 0x76, 0x77, 0x78, 0x79, 0x436, 0x43a, 0x443, 0x445, 0x3ba, 0x3bb, 0x3bd, 0x3c7].contains(&uni);
            if stale || wants_d {
                self.autohint(&mut w);
            }
        }
        let case = figure_case(&self.font.glyphs[idx]);
        if case == Case::Lc {
            figure_good_stems(&mut w.hints.v);
            let ii = self.ii.clone();
            if ii.a_from_d && uni == 'a' as i32 {
                self.a_from_d(&mut w);
            }
            if ii.a_from_d && uni == 0x430 {
                self.replace_with_reference(&mut w, 'a' as u32, false);
            }
            if ii.cyrl_i && uni == 0x438 {
                self.replace_with_reference(&mut w, 'u' as u32, false);
            } else if ii.cyrl_pi && uni == 0x43f {
                self.replace_with_reference(&mut w, 'n' as u32, false);
            } else if ii.cyrl_te && uni == 0x442 {
                self.replace_with_reference(&mut w, 'm' as u32, false);
            } else if ii.cyrl_dje && uni == 0x448 {
                self.replace_with_reference(&mut w, 'm' as u32, true);
            } else if ii.cyrl_dje && uni == 0x452 {
                // ItalReplaceWithSmallCaps: clears the layer, then ChangeGlyph
                // from `T` (not ported yet).
                if self.get_char('T' as u32).is_some() {
                    w.sp = Splines { p: Vec::new(), s: Vec::new(), sets: Vec::new(), order2: self.order2 };
                    let g = &mut self.font.glyphs[idx];
                    g.contours.clear();
                    g.components.clear();
                }
            }
            if ii.cyrl_dzhe && uni == 0x45f {
                self.replace_with_reference(&mut w, 'u' as u32, false);
            }
            let g = &self.font.glyphs[idx];
            if (ii.f_rotate_top || ii.f_long_tail) && (like_an_f(g) != 0 || (uni == 0x444 && ii.cyrl_phi)) {
                self.f_bottom_transform(&mut w);
            } else if like_pq(g) && ii.pq_deserif {
                self.deserif_descender(&mut w);
            } else if ii.transform_bottom_serifs {
                self.add_bottom_italic_serifs(&mut w);
            }
            if uni == 0x444 && ii.cyrl_phi {
                self.cyrillic_phi_top(&mut w);
            } else if ii.transform_top_xh_serifs || ii.transform_top_as_serifs {
                self.add_top_italic_serifs(&mut w);
            }
            if ii.transform_diagon_serifs {
                self.add_diagonal_italic_serifs(&mut w);
            }
        }
        let squash = match case {
            Case::Lc | Case::SmallCaps => self.ii.lc,
            Case::Uc => self.ii.uc,
            Case::Neither => self.ii.neither,
        };
        self.italic_compress(&mut w, squash);
        if (case == Case::Lc || case == Case::SmallCaps) && w.sp.sets.iter().any(Option::is_some) && self.ii.xheight_percent > 0.0 && self.ii.xheight_percent != 1.0 {
            let xi = XHeightInfo { xheight_current: self.ii.x_height, xheight_desired: self.ii.xheight_percent * self.ii.x_height, serif_height: 0.0 };
            sc_change_xheight(self, &mut w, &xi);
        }
        let tan = self.ii.tan_ia;
        let sets = live_sets(&w.sp);
        w.sp.transform_trim(&sets, &[1.0, 0.0, -tan, 1.0, 0.0, 0.0]);
        self.store(&w);
        let order2 = self.order2;
        let g = &mut self.font.glyphs[idx];
        for c in g.components.iter_mut() {
            c.transform[4] += -tan * c.transform[5];
        }
        super::clear_hints(g);
        super::super::round_glyph(g, 1.0, order2);
        g.mark_changed();
    }
}

// --------------------------------------------------- counters and spaces

#[derive(Clone, Copy, Debug, Default)]
struct Overlap {
    start: f64,
    stop: f64,
    new_start: f64,
    new_stop: f64,
}

/// `SCFindHintOverlaps`: the coalesced stem zones and the counter length.
fn find_hint_overlaps(hints: &[H], min_coord: f64, max_coord: f64) -> (Vec<Overlap>, f64) {
    let mut o = vec![Overlap { start: min_coord, stop: min_coord, ..Default::default() }, Overlap { start: max_coord, stop: max_coord, ..Default::default() }];
    for h in hints.iter().filter(|h| !h.ghost) {
        let tot = o.len();
        let mut i = 0;
        while i < tot && o[i].stop < h.start {
            i += 1;
        }
        if i == tot {
            continue;
        }
        if h.start + h.width < o[i].start {
            o.insert(i, Overlap { start: h.start, stop: h.start + h.width, ..Default::default() });
        } else {
            if h.start < o[i].start {
                o[i].start = h.start;
            }
            if h.start + h.width > o[i].stop {
                o[i].stop = h.start + h.width;
            }
            while i + 1 < o.len() && o[i].stop >= o[i + 1].start {
                o[i].stop = o[i + 1].stop;
                o.remove(i + 1);
            }
        }
    }
    let counter_len = (0..o.len() - 1).map(|i| o[i + 1].start - o[i].stop).fold(0.0, |a, b| a + b);
    (o, counter_len)
}

/// `InterpolateVal`.
fn interpolate_val(a: f64, b: f64, a1: f64, b1: f64, val: f64) -> f64 {
    let (mut w1, mut w2) = (0.5, 0.5);
    if !real_near(a, b) {
        w1 = (b - val) / (b - a);
        w1 = w1.clamp(-20.0, 21.0);
        w2 = 1.0 - w1;
    }
    a1.mul_add(w1, b1 * w2)
}

impl Splines {
    /// `IsExtremum`.
    fn is_extremum_k(&self, p: Pid, k: usize) -> bool {
        if self.p[p].next.is_none() || self.p[p].prev.is_none() {
            return false;
        }
        // A `real` (double) in this build.
        let val = self.p[p].me.get(k);
        let (a, b) = (self.p[self.pfrom(p)].me.get(k), self.p[self.nto(p)].me.get(k));
        (val < a && val < b) || (val > a && val > b)
    }

    /// `IsAnglePoint`.
    fn is_angle_point(&self, p: Pid) -> bool {
        let pt = &self.p[p];
        if pt.next.is_none() || pt.prev.is_none() || pt.pointtype != Pt::Corner || pt.implied {
            return false;
        }
        let (ps, ns) = (self.p[self.pfrom(p)].me, self.p[self.nto(p)].me);
        let prev = (pt.me.y - ps.y).atan2(pt.me.x - ps.x);
        let next = (ns.y - pt.me.y).atan2(ns.x - pt.me.x);
        (prev - next).abs() > 0.261
    }
}

/// `SmallCapsPlacePoints`.
fn place_points(sp: &mut Splines, anchors: &mut [crate::font::Anchor], k: usize, hints: &[H], o: &[Overlap]) {
    #[derive(Clone, Copy, Default)]
    struct PtPos {
        old: f64,
        new_pos: f64,
    }
    let tot = o.len();
    let mut pos = vec![PtPos::default(); sp.p.len()];
    let sets = live_sets(sp);
    let mut order2 = false;
    for &ss in &sets {
        let mut p = ss.first;
        loop {
            sp.p[p].ticked = false;
            let val = sp.p[p].me.get(k);
            pos[p].old = val;
            for ov in o {
                if val >= ov.start && val <= ov.stop {
                    if hints.iter().any(|h| real_near(val, h.start) || real_near(val, h.start + h.width)) {
                        sp.p[p].ticked = true;
                        pos[p].new_pos = ov.new_start + (val - ov.start);
                    }
                    break;
                }
            }
            let Some(n) = sp.p[p].next else { break };
            order2 = sp.s[n].order2;
            p = sp.s[n].to;
            if p == ss.first {
                break;
            }
        }
    }
    let place = |val: f64| -> Option<f64> {
        for i in 0..tot {
            if val >= o[i].start && val < o[i].stop {
                return Some(interpolate_val(o[i].start, o[i].stop, o[i].new_start, o[i].new_stop, val));
            } else if i > 0 && val >= o[i - 1].stop && val <= o[i].start {
                return Some(interpolate_val(o[i - 1].stop, o[i].start, o[i - 1].new_stop, o[i].new_start, val));
            }
        }
        None
    };
    for &ss in &sets {
        let mut p = ss.first;
        loop {
            if sp.p[p].next.is_none() {
                break;
            }
            let val = sp.p[p].me.get(k);
            if !sp.p[p].ticked && (sp.is_extremum_k(p, k) || sp.is_angle_point(p)) {
                if let Some(v) = place(val) {
                    sp.p[p].ticked = true;
                    pos[p].new_pos = v;
                }
            }
            p = sp.nto(p);
            if p == ss.first {
                break;
            }
        }
    }
    for &ss in &sets {
        let mut p = ss.first;
        while !sp.p[p].ticked {
            let Some(n) = sp.p[p].next else { break };
            p = sp.s[n].to;
            if p == ss.first {
                break;
            }
        }
        if !sp.p[p].ticked {
            continue;
        }
        let first = p;
        loop {
            let start = p;
            if sp.p[p].next.is_none() {
                break;
            }
            p = sp.nto(p);
            while !sp.p[p].ticked {
                let Some(n) = sp.p[p].next else { break };
                p = sp.s[n].to;
                if p == first {
                    break;
                }
            }
            if !sp.p[p].ticked {
                break;
            }
            let last = p;
            let (sv, lv) = (sp.p[start].me.get(k), sp.p[last].me.get(k));
            p = sp.nto(start);
            while p != last {
                let v = sp.p[p].me.get(k);
                if (v < sv && v < lv) || (v > sv && v > lv) {
                    break;
                }
                p = sp.nto(p);
            }
            if p == last {
                p = sp.nto(start);
                while p != last {
                    pos[p].new_pos = interpolate_val(pos[start].old, pos[last].old, pos[start].new_pos, pos[last].new_pos, sp.p[p].me.get(k));
                    sp.p[p].ticked = true;
                    p = sp.nto(p);
                }
            } else {
                p = last;
            }
            if p == first {
                break;
            }
        }
    }
    for &ss in &sets {
        let mut p = ss.first;
        loop {
            if !sp.p[p].ticked {
                let val = sp.p[p].me.get(k);
                match place(val) {
                    Some(v) => {
                        sp.p[p].ticked = true;
                        pos[p].new_pos = v;
                    }
                    None => pos[p].new_pos = pos[p].old,
                }
            }
            let Some(n) = sp.p[p].next else { break };
            p = sp.s[n].to;
            if p == ss.first {
                break;
            }
        }
    }
    for ap in anchors.iter_mut() {
        let val = if k == 0 { ap.x } else { ap.y };
        let nv = match place(val) {
            Some(v) => v,
            None if val < o[0].start => val + o[0].new_start - o[0].start,
            None => val + o[tot - 1].new_stop - o[tot - 1].stop,
        };
        if k == 0 {
            ap.x = nv;
        } else {
            ap.y = nv;
        }
    }
    let interp_cp = |pos: &[PtPos], a: Pid, b: Pid, cp: f64| {
        if pos[b].old == pos[a].old {
            pos[a].new_pos
        } else {
            interpolate_val(pos[a].old, pos[b].old, pos[a].new_pos, pos[b].new_pos, cp)
        }
    };
    if !order2 {
        for &ss in &sets {
            let mut p = ss.first;
            loop {
                if sp.p[p].prev.is_some() {
                    let pf = sp.pfrom(p);
                    let v = interp_cp(&pos, p, pf, sp.p[p].prevcp.get(k));
                    sp.p[p].prevcp.set(k, v);
                }
                if sp.p[p].next.is_none() {
                    break;
                }
                let nt = sp.nto(p);
                let v = interp_cp(&pos, p, nt, sp.p[p].nextcp.get(k));
                sp.p[p].nextcp.set(k, v);
                p = nt;
                if p == ss.first {
                    break;
                }
            }
        }
    } else {
        for &ss in &sets {
            let mut p = ss.first;
            loop {
                sp.p[p].ticked = sp.sp_interpolate(p);
                if sp.p[p].next.is_none() {
                    break;
                }
                let nt = sp.nto(p);
                let v = interp_cp(&pos, p, nt, sp.p[p].nextcp.get(k));
                sp.p[p].nextcp.set(k, v);
                sp.p[nt].prevcp.set(k, v);
                p = nt;
                if p == ss.first {
                    break;
                }
            }
            let mut p = ss.first;
            loop {
                if sp.p[p].ticked {
                    pos[p].new_pos = (sp.p[p].nextcp.get(k) + sp.p[p].prevcp.get(k)) / 2.0;
                }
                let Some(n) = sp.p[p].next else { break };
                p = sp.s[n].to;
                if p == ss.first {
                    break;
                }
            }
        }
    }
    for &ss in &sets {
        let mut p = ss.first;
        loop {
            sp.p[p].me.set(k, pos[p].new_pos);
            let Some(n) = sp.p[p].next else { break };
            p = sp.s[n].to;
            if p == ss.first {
                break;
            }
        }
    }
}

/// `SmallCapsRemoveSpace`: the amount removed.
fn small_caps_remove_space(sp: &mut Splines, anchors: &mut [crate::font::Anchor], hints: &[H], k: usize, mut remove: f64, min_coord: f64, max_coord: f64) -> f64 {
    if remove > max_coord - min_coord {
        return 0.0;
    }
    let (mut o, counter_len) = find_hint_overlaps(hints, min_coord, max_coord);
    if counter_len == 0.0 {
        return 0.0;
    }
    if 1.5 * remove > counter_len {
        remove = 2.0 * counter_len / 3.0;
    }
    let shrink = (counter_len - remove) / counter_len;
    let tot = o.len();
    let mut i = 0;
    while i < tot && o[i].stop < 0.0 {
        i += 1;
    }
    let set;
    if i == tot {
        set = tot - 1;
        o[set].new_stop = shrink * o[set].stop;
        o[set].new_start = o[set].new_stop - (o[set].stop - o[set].start);
    } else if o[i].start > 0.0 {
        set = i;
        o[set].new_start = shrink * o[set].start;
        o[set].new_stop = o[set].new_start + (o[set].stop - o[set].start);
    } else {
        set = i;
        o[set].new_start = o[set].start;
        o[set].new_stop = o[set].stop;
    }
    for i in set + 1..tot {
        o[i].new_start = (o[i].start - o[i - 1].stop).mul_add(shrink, o[i - 1].new_stop);
        o[i].new_stop = o[i].new_start + (o[i].stop - o[i].start);
    }
    for i in (0..set).rev() {
        o[i].new_stop = (-(o[i + 1].start - o[i].stop)).mul_add(shrink, o[i + 1].new_start);
        o[i].new_start = o[i].new_stop - (o[i].stop - o[i].start);
    }
    place_points(sp, anchors, k, hints, &o);
    remove
}

/// `struct position_maps`.
#[derive(Clone, Copy, Debug, Default)]
struct PosMap {
    current: f64,
    desired: f64,
}

/// `LowerCaseRemoveSpace`.
fn lower_case_remove_space(sp: &mut Splines, anchors: &mut [crate::font::Anchor], hints: &[H], k: usize, maps: &mut Vec<PosMap>) {
    let (mut o, counter_len) = find_hint_overlaps(hints, maps[0].current, maps[maps.len() - 1].current);
    if counter_len == 0.0 {
        return;
    }
    let tot = o.len();
    o.iter_mut().for_each(|v| v.new_start = -10000.0);
    let mut kk: isize = -1;
    let mut i = 0;
    while i < maps.len() {
        let cur = maps[i].current;
        let hit = |ov: &Overlap| ov.start <= cur + 2.0 && ov.stop >= cur - 2.0;
        let mut index = None;
        for j in (kk + 1) as usize..tot {
            if hit(&o[j]) && (j == tot - 1 || !hit(&o[j + 1])) {
                o[j].new_start = maps[i].desired + o[j].start - cur;
                o[j].new_stop = maps[i].desired + o[j].stop - cur;
                index = Some(j);
                if kk != -1 {
                    let ku = kk as usize;
                    let osum: f64 = (ku + 1..j).map(|l| o[l].stop - o[l].start).fold(0.0, |a, b| a + b);
                    let shrink = (o[j].new_start - o[ku].new_stop - osum) / (o[j].start - o[ku].stop - osum);
                    for l in ku + 1..j {
                        o[l].new_start = shrink.mul_add(o[l].start - o[l - 1].stop, o[l - 1].new_stop);
                        o[l].new_stop = o[l].new_start + (o[l].stop - o[l].start);
                    }
                }
                kk = j as isize;
                break;
            }
        }
        if index.is_none() {
            maps.remove(i);
            continue;
        }
        i += 1;
    }
    if o.iter().any(|v| v.new_start == -10000.0) {
        return;
    }
    place_points(sp, anchors, k, hints, &o);
}

/// `struct xheightinfo`'s fields `_SCChangeXHeight` reads.
struct XHeightInfo {
    xheight_current: f64,
    xheight_desired: f64,
    serif_height: f64,
}

/// `_SCChangeXHeight`.
fn sc_change_xheight(ctx: &mut Ctx, w: &mut W, xi: &XHeightInfo) {
    let b = ctx.bounds(w);
    let mut maps = vec![PosMap { current: b.miny, desired: b.miny }];
    if b.miny < -xi.xheight_current / 4.0 {
        maps.push(PosMap { current: 0.0, desired: 0.0 });
        if xi.serif_height != 0.0 {
            maps.push(PosMap { current: xi.serif_height, desired: xi.serif_height });
        }
    }
    if xi.serif_height != 0.0 && b.maxy >= xi.xheight_current {
        maps.push(PosMap { current: xi.xheight_current - xi.serif_height, desired: xi.xheight_desired - xi.serif_height });
    }
    if b.maxy >= xi.xheight_current {
        maps.push(PosMap { current: xi.xheight_current, desired: xi.xheight_desired });
    }
    if b.maxy >= xi.xheight_desired {
        maps.push(PosMap { current: b.maxy, desired: b.maxy });
    } else {
        maps.push(PosMap { current: b.maxy, desired: b.maxy + xi.xheight_desired - xi.xheight_current });
    }
    let anchors = &mut ctx.font.glyphs[w.idx].anchors;
    lower_case_remove_space(&mut w.sp, anchors, &w.hints.h, 1, &mut maps);
    if xi.xheight_current != 0.0 {
        let (_, counter_len) = find_hint_overlaps(&w.hints.v, b.minx, b.maxx);
        let remove_x = counter_len - xi.xheight_desired * counter_len / xi.xheight_current;
        let removed = small_caps_remove_space(&mut w.sp, anchors, &w.hints.v, 0, remove_x, b.minx, b.maxx);
        w.width = (w.width - removed) as i16 as f64;
    }
    w.sp.refigure_sets();
}

// ---------------------------------------------------------------- driver

/// `SerifExtent`.
fn serif_extent(ctx: &mut Ctx, idx: Option<usize>, is_bottom: bool) -> f64 {
    let Some(idx) = idx else { return 0.0 };
    let mut w = ctx.load(idx);
    ctx.autohint_if_stale(&mut w);
    figure_good_stems(&mut w.hints.v);
    let fuzz = ctx.fuzz();
    let (mut min, mut max) = (0.0f64, 0.0f64);
    for h in w.hints.v.iter().filter(|h| h.tobeused) {
        let (start, end, _) = if is_bottom {
            find_serif_on_stem(&w.sp, h, 0.0, fuzz, 1000.0, false)
        } else {
            let b = ctx.bounds(&w);
            find_serif_on_stem(&w.sp, h, b.maxy, fuzz, 1000.0, true)
        };
        let (Some(start), Some(end)) = (start, end) else { continue };
        let mut p = start;
        while p != end {
            let x = w.sp.p[p].me.x;
            if x - (h.start + h.width) > max {
                max = x - (h.start + h.width);
            } else if h.start - x > min {
                min = h.start - x;
            }
            p = w.sp.nto(p);
        }
        if min > max {
            return min;
        }
        if max != 0.0 {
            return max;
        }
    }
    0.0
}

/// `MakeItalic` on the selected glyphs (`FVMakeAllItalic` order:
/// selected references first).
pub fn make_italic(font: &mut Font, selected: &[bool], ii: &mut ItalicInfo) {
    // FontForge walks the selection in encoding order.
    let slots = crate::encoding::encoding_slots(font);
    let mut order: Vec<usize> = (0..font.glyphs.len()).filter(|&i| selected.get(i).copied().unwrap_or(false)).collect();
    order.sort_by_key(|&i| slots.get(i).copied().unwrap_or(i64::MAX));
    crate::splineutil::stemdb::with_detect_diagonal_stems(|| {
        let order2 = crate::order2::is_quadratic_font(font);
        let n = font.glyphs.len();
        let mut ctx = Ctx { font, ii, order2, ticked: vec![false; n] };
        ctx.ii.tan_ia = (ctx.ii.italic_angle * FF_PI / 180.0).tan();
        ctx.ii.x_height = crate::metricsfiles::sf_xheight(ctx.font);
        ctx.ii.ascender_height = crate::metricsfiles::sf_ascender(ctx.font);
        ctx.ii.pq_depth = crate::metricsfiles::sf_descender(ctx.font);
        ctx.ii.emsize = ctx.font.info.units_per_em as f64;
        ctx.ii.order2 = order2;
        for u in LC_BOTSERIF {
            let g = ctx.get_char(u);
            let v = serif_extent(&mut ctx, g, true);
            if v > ctx.ii.serif_extent {
                ctx.ii.serif_extent = v;
            }
        }
        for u in LC_TOPSERIF {
            let g = ctx.get_char(u);
            let v = serif_extent(&mut ctx, g, false);
            if v > ctx.ii.serif_extent {
                ctx.ii.serif_extent = v;
            }
        }
        fn all(ctx: &mut Ctx, sel: &[bool], i: usize) {
            ctx.ticked[i] = true;
            let refs: Vec<usize> = ctx.font.glyphs[i].components.iter().filter_map(|c| ctx.font.index_of(&c.base)).collect();
            for r in refs {
                if !ctx.ticked[r] && sel.get(r).copied().unwrap_or(false) {
                    all(ctx, sel, r);
                }
            }
            ctx.make_italic_glyph(i);
        }
        for &i in &order {
            if !ctx.ticked[i] {
                all(&mut ctx, selected, i);
            }
        }
    });
    ii.f = None;
    ii.ff = None;
    ii.serif_extent = 0.0;
}
