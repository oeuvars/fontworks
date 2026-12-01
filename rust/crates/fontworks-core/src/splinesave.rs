//! FontForge's PostScript charstring generation, ported from splinesave.c
//! (Type 2: SplineChar2PS2, SplineFont2ChrsSubrs2, CID2ChrsSubrs2; Type 1:
//! SplineChar2PS, SplineFont2ChrsSubrs) with the hint mask work of
//! autohint.c (SCFigureHintMasks, SplineFontIsFlexible, FindBlues,
//! FigureStems) and splineutil.c (SPLCopyTranslatedHintMasks,
//! HintMaskFromTransformedRef) it relies on.
//!
//! The C walks FontForge's SplineChar: stem lists in file order with their
//! instances, ghost flags and conflict marks, a hint mask on any point,
//! counter masks, and splines whose `knownlinear` flag decides between line
//! and curve operators. Fonts read from an SFD keep those details in the
//! glyph lib ([`stash_sfd`]); other glyphs get them from their stems.

use std::collections::HashMap;

use crate::autowidth::{Spline as Spl, Spline1, real_near, rint};
use crate::font::{Font, Glyph};
use crate::outline::{Contour, PointType};

pub(crate) type P = [f64; 2];
pub(crate) type HintMask = [u8; 12];
const HNT_MAX: usize = 96;
const NO_SUBR: i32 = 0x7fff;

// ------------------------------------------------------------ the model

/// A SplinePoint: its control points, hint mask and flex marks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sp {
    pub me: P,
    pub nextcp: P,
    pub prevcp: P,
    pub hintmask: Option<HintMask>,
    pub flexx: bool,
    pub flexy: bool,
    /// The source point's smooth flag (not a corner).
    pub smooth: bool,
}

impl Sp {
    fn at(me: P) -> Sp {
        Sp { me, nextcp: me, prevcp: me, hintmask: None, flexx: false, flexy: false, smooth: false }
    }
}

/// A SplineSet: spline `i` runs from `pts[i]` to the next point (to the
/// first one again on a closed contour); `lin[i]` is its `knownlinear`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ss {
    pub pts: Vec<Sp>,
    pub closed: bool,
    pub order2: bool,
    pub lin: Vec<bool>,
}

impl Ss {
    fn nspl(&self) -> usize {
        if self.pts.len() < 2 {
            return if self.closed && self.pts.len() == 1 && self.lin.len() == 1 { 1 } else { 0 };
        }
        if self.closed { self.pts.len() } else { self.pts.len() - 1 }
    }
    fn to(&self, s: usize) -> usize {
        (s + 1) % self.pts.len()
    }
    /// `spline->to->next`.
    fn next(&self, s: usize) -> Option<usize> {
        let n = self.nspl();
        if s + 1 < n {
            Some(s + 1)
        } else if self.closed {
            Some(0)
        } else {
            None
        }
    }
    /// The spline arriving at point `p` (`sp->prev`).
    fn prev_of(&self, p: usize) -> Option<usize> {
        if p > 0 {
            Some(p - 1)
        } else if self.closed {
            Some(self.pts.len() - 1)
        } else {
            None
        }
    }
    fn has_next(&self, p: usize) -> bool {
        self.closed || p + 1 < self.pts.len()
    }
    fn spline(&self, s: usize) -> Spl {
        let (f, t) = (&self.pts[s], &self.pts[self.to(s)]);
        if self.order2 { Spl::quad(f.me, f.nextcp, t.me) } else { Spl::cubic(f.me, f.nextcp, t.prevcp, t.me) }
    }
    /// SplineRefigure on every spline.
    fn refigure(&mut self) {
        self.lin = (0..self.nspl()).map(|s| self.spline(s).known_linear).collect();
    }
    /// `nonextcp` as SplineRefigure leaves it: the next spline has no
    /// control points at either end.
    fn nonextcp(&self, p: usize) -> bool {
        if !self.has_next(p) {
            return true;
        }
        let t = &self.pts[(p + 1) % self.pts.len()];
        self.pts[p].nextcp == self.pts[p].me && t.prevcp == t.me
    }
    fn noprevcp(&self, p: usize) -> bool {
        match self.prev_of(p) {
            None => true,
            Some(s) => {
                let f = &self.pts[s];
                f.nextcp == f.me && self.pts[p].prevcp == self.pts[p].me
            }
        }
    }
    /// SplineSetReverse: a closed contour keeps its first point.
    pub(crate) fn reverse(&mut self) {
        if self.pts.len() < 2 {
            return;
        }
        if self.closed {
            self.pts[1..].reverse();
        } else {
            self.pts.reverse();
        }
        self.pts.iter_mut().for_each(|p| std::mem::swap(&mut p.nextcp, &mut p.prevcp));
        self.refigure();
    }
    /// Indices of the points in reversed order (what SplineSetReverse
    /// would make them), first point first.
    fn reversed_order(&self) -> Vec<usize> {
        let n = self.pts.len();
        if self.closed { std::iter::once(0).chain((1..n).rev()).collect() } else { (0..n).rev().collect() }
    }
    fn transform(&mut self, t: &[f64; 6]) {
        // _BpTransform keeps 1/1024 units.
        let tp = |p: P| [rint(1024.0 * t[0].mul_add(p[0], t[2].mul_add(p[1], t[4]))) / 1024.0, rint(1024.0 * t[1].mul_add(p[0], t[3].mul_add(p[1], t[5]))) / 1024.0];
        self.pts.iter_mut().for_each(|p| {
            p.me = tp(p.me);
            p.nextcp = tp(p.nextcp);
            p.prevcp = tp(p.prevcp);
        });
        self.refigure();
    }
    /// SSPSApprox: an order 2 contour as cubic splines.
    fn ps_approx(&self) -> Ss {
        if !self.order2 {
            return self.clone();
        }
        let mut out = self.clone();
        out.order2 = false;
        for s in 0..self.nspl() {
            let (f, t) = (s, self.to(s));
            if self.lin[s] {
                continue;
            }
            let (fm, tm) = (self.pts[f].me, self.pts[t].me);
            let (mut nc, mut pc) = (self.pts[f].nextcp, self.pts[t].prevcp);
            for k in 0..2 {
                nc[k] = fm[k] + 2.0 * (nc[k] - fm[k]) / 3.0;
                pc[k] = tm[k] + 2.0 * (pc[k] - tm[k]) / 3.0;
                improve_b3(fm[k], &mut nc[k], &mut pc[k], tm[k]);
            }
            out.pts[f].nextcp = nc;
            out.pts[t].prevcp = pc;
        }
        out.refigure();
        out
    }
}

/// `ImproveB3CPForQuadratic`.
fn improve_b3(from: f64, ncp: &mut f64, pcp: &mut f64, to: f64) {
    let (mut n, mut p) = (*ncp, *pcp);
    let mut noff = (n / 32768.0).abs().max(1.0 / 32768.0);
    let mut poff = (p / 32768.0).abs().max(1.0 / 32768.0);
    let off = |n: f64, p: f64| {
        let c = 3.0 * (n - from);
        let b = 3.0f64.mul_add(p - n, -c);
        to - from - c - b
    };
    let mut best = off(n, p);
    if best == 0.0 {
        return;
    }
    for _ in 0..10 {
        let mut offs = [0.0; 9];
        for (i, o) in offs.iter_mut().enumerate() {
            *o = if i == 4 { best } else { off(n + [-noff, 0.0, noff][i / 3], p + [-poff, 0.0, poff][i % 3]) };
        }
        let mut besti = 4;
        for (i, o) in offs.iter_mut().enumerate() {
            *o = o.abs();
            if *o < best {
                besti = i;
                best = *o;
            }
        }
        if besti != 4 {
            n += [-noff, 0.0, noff][besti / 3];
            p += [-poff, 0.0, poff][besti % 3];
            if best == 0.0 {
                break;
            }
        }
        noff /= 2.0;
        poff /= 2.0;
    }
    *ncp = n;
    *pcp = p;
}

/// A StemInfo.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stem {
    pub start: f64,
    pub width: f64,
    pub ghost: bool,
    pub r#where: Vec<(f64, f64)>,
    pub hasconflicts: bool,
}

/// A DStemInfo: its left and right edge points, the edges' unit vector
/// and where along it the stem applies.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DStem {
    pub left: (f64, f64),
    pub right: (f64, f64),
    pub unit: (f64, f64),
    pub r#where: Vec<(f64, f64)>,
}

/// `MergeDStemInfo`: adds a diagonal stem unless an equal or colinear one
/// is there (which takes it as one more instance, or is replaced by it),
/// keeping stems ordered left to right. `em` is ascent + descent.
pub(crate) fn merge_dstem(em: f64, ds: &mut Vec<DStem>, test: DStem) {
    if ds.is_empty() {
        ds.push(test);
        return;
    }
    let dist_error_diag = em * 0.0065;
    for k in 0..ds.len() {
        let dn = &ds[k];
        if test.unit == dn.unit && test.left == dn.left && test.right == dn.right {
            return;
        }
        let dot = test.unit.0.mul_add(dn.unit.1, -(test.unit.1 * dn.unit.0));
        if dot <= -0.5 || dot >= 0.5 {
            continue;
        }
        let loff = (test.left.0 - dn.left.0).mul_add(dn.unit.1, -((test.left.1 - dn.left.1) * dn.unit.0));
        let roff = (test.right.0 - dn.right.0).mul_add(dn.unit.1, -((test.right.1 - dn.right.1) * dn.unit.0));
        if loff <= -dist_error_diag || loff >= dist_error_diag || roff <= -dist_error_diag || roff >= dist_error_diag {
            continue;
        }
        let soff = (test.left.0 - dn.left.0).mul_add(dn.unit.0, (test.left.1 - dn.left.1) * dn.unit.1);
        let (mut ibegin, mut iend) = (0.0, 0.0);
        let overlap = if !dn.r#where.is_empty() && test.r#where.len() == 1 {
            ibegin = test.r#where[0].0 + soff;
            iend = test.r#where[0].1 + soff;
            dn.r#where.iter().any(|&(b, e)| (b <= ibegin && ibegin <= e) || (b <= iend && iend <= e) || (ibegin <= b && e <= iend))
        } else {
            true
        };
        // A colinear stem with instances elsewhere (as older SFDs have
        // them) is one more instance; a close one replaces the older.
        if !overlap {
            ds[k].r#where.push((ibegin, iend));
        } else {
            ds[k] = test;
        }
        return;
    }
    // Ordered by the left edge's key point: x, then y downwards. The C
    // drops a stem it finds no place for.
    let key = |d: &DStem| if d.unit.1 < 0.0 { d.right } else { d.left };
    let b = key(&test);
    let first = key(&ds[0]);
    if b.0 < first.0 || (b.0 == first.0 && b.1 >= first.1) {
        ds.insert(0, test);
        return;
    }
    for k in 0..ds.len() {
        let p = key(&ds[k]);
        let next = ds.get(k + 1).map(key);
        if (p.0 < b.0 || (p.0 == b.0 && p.1 >= b.1)) && next.is_none_or(|n| b.0 < n.0 || (b.0 == n.0 && b.1 >= n.1)) {
            ds.insert(k + 1, test);
            return;
        }
    }
}

/// StemListAnyConflicts: marks overlapping stems.
pub(crate) fn mark_conflicts(stems: &mut [Stem]) -> bool {
    stems.iter_mut().for_each(|s| s.hasconflicts = false);
    let mut any = false;
    for i in 0..stems.len() {
        let end = if stems[i].width < 0.0 { stems[i].start } else { stems[i].start + stems[i].width };
        let mut j = i + 1;
        while j < stems.len() && (if stems[j].width > 0.0 { stems[j].start } else { stems[j].start + stems[j].width }) <= end {
            stems[i].hasconflicts = true;
            stems[j].hasconflicts = true;
            any = true;
            j += 1;
        }
    }
    any
}

/// A RefChar: the glyph it uses, its transform, and its own copy of that
/// glyph's outline (`ref->layers[0].splines`).
#[derive(Clone, Debug)]
pub(crate) struct Ref {
    pub sc: usize,
    pub transform: [f64; 6],
    pub splines: Vec<Ss>,
}

impl Ref {
    fn justtranslated(&self) -> bool {
        self.transform[0] == 1.0 && self.transform[3] == 1.0 && self.transform[1] == 0.0 && self.transform[2] == 0.0
    }
}

/// A SplineChar, as much as charstring generation reads.
#[derive(Clone, Debug)]
pub(crate) struct Sc {
    pub name: String,
    pub unicode: i32,
    pub width: i32,
    pub hstem: Vec<Stem>,
    pub vstem: Vec<Stem>,
    pub dstem: Vec<DStem>,
    pub hconflicts: bool,
    pub vconflicts: bool,
    pub countermasks: Vec<HintMask>,
    pub splines: Vec<Ss>,
    pub refs: Vec<Ref>,
    pub worth: bool,
    pub fd: usize,
    pub anyflexes: bool,
}

impl Sc {
    fn hintnumber(&self, horizontal: bool, i: usize) -> i32 {
        let n = if horizontal { i } else { self.hstem.len() + i };
        if n < HNT_MAX { n as i32 } else { -1 }
    }
    fn hint_count(&self) -> usize {
        (self.hstem.len() + self.vstem.len()).min(HNT_MAX)
    }
    fn stems(&self, h: bool) -> &[Stem] {
        if h { &self.hstem } else { &self.vstem }
    }
}

fn bit(mask: &HintMask, n: i32) -> bool {
    n >= 0 && mask[(n >> 3) as usize] & (0x80 >> (n & 7)) != 0
}

fn set_bit(mask: &mut HintMask, n: i32) {
    if n >= 0 {
        mask[(n >> 3) as usize] |= 0x80 >> (n & 7);
    }
}

// ------------------------------------------------------------ the SFD details

const STASH: &str = "ffhints";

fn hex_mask(s: &str) -> HintMask {
    let mut m = [0u8; 12];
    s.chars().map_while(|c| c.to_digit(16)).enumerate().filter(|(i, _)| *i < 24).for_each(|(i, d)| m[i >> 1] |= (d as u8) << (4 * (1 - (i & 1))));
    m
}

fn mask_hex(m: &HintMask) -> String {
    let last = m.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
    m[..last.max(1)].iter().map(|b| format!("{b:02x}")).collect()
}

/// SFDReadHints: `start width[G][<begin end ...>]` in file order.
fn read_hints(text: &str) -> Vec<Stem> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    loop {
        let mut toks = rest.splitn(3, char::is_whitespace);
        let (Some(a), Some(b)) = (toks.next(), toks.next()) else { break };
        let ghost = b.contains('G');
        let wtxt = b.split(['G', '<']).next().unwrap_or("");
        let (Ok(start), Ok(width)) = (a.parse::<f64>(), wtxt.parse::<f64>()) else { break };
        // `b` starts after `a` and the white space following it (searching
        // for its text could match inside `a`, as `47` inside `473`).
        let b_at = a.len() + (rest[a.len()..].len() - rest[a.len()..].trim_start().len());
        let after_b = &rest[b_at + wtxt.len()..];
        let mut tail = after_b.trim_start();
        let mut ghost = ghost;
        if let Some(t) = tail.strip_prefix('G') {
            ghost = true;
            tail = t.trim_start();
        }
        let mut r#where = Vec::new();
        if let Some(t) = tail.strip_prefix('<') {
            let end = t.find('>').unwrap_or(t.len());
            let v: Vec<f64> = t[..end].split_whitespace().filter_map(|x| x.parse().ok()).collect();
            r#where = v.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect();
            tail = t.get(end + 1..).unwrap_or("").trim_start();
        }
        out.push(Stem { start, width, ghost, r#where, hasconflicts: false });
        rest = tail;
    }
    out
}

/// Keeps what FontForge reads from a glyph's SFD block and the Rust model
/// drops: the stem lists as written (order, ghost flags, instances), the
/// counter masks and each point's hint mask. `fore` holds the foreground
/// spline lines.
pub fn stash_sfd(glyph: &mut Glyph, block: &[&str], fore: &[&str]) {
    use plist::Value;
    let stems = |key: &str| block.iter().find_map(|l| l.strip_prefix(key)).map(read_hints).unwrap_or_default();
    let (h, v) = (stems("HStem:"), stems("VStem:"));
    let counters: Vec<String> = block.iter().find_map(|l| l.strip_prefix("CounterMasks:")).map(|t| t.split_whitespace().skip(1).map(|m| mask_hex(&hex_mask(m))).collect()).unwrap_or_default();
    // Point masks: `x y m flags[xMASK]`; a contour's closing point is
    // dropped with its mask.
    let mut masks: Vec<Value> = Vec::new();
    let mut shape: Vec<Value> = Vec::new();
    let (mut contour, mut count, mut first): (i64, i64, Option<(f64, f64)>) = (-1, 0, None);
    let mut last_mask: Option<(i64, i64)> = None;
    let mut last_pt = (0.0, 0.0);
    let mut finish = |contour: i64, count: i64, first: Option<(f64, f64)>, last_pt: (f64, f64), masks: &mut Vec<Value>, shape: &mut Vec<Value>, last_mask: &Option<(i64, i64)>| {
        if contour < 0 {
            return;
        }
        let closed = count > 1 && first.is_some_and(|f| real_near(f.0, last_pt.0) && real_near(f.1, last_pt.1));
        if closed && last_mask.is_some_and(|(c, p)| c == contour && p == count - 1) {
            masks.pop();
        }
        shape.push(Value::Integer((if closed { count - 1 } else { count }).into()));
    };
    fore.iter().for_each(|line| {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(at) = parts.iter().position(|t| *t == "m" || *t == "l" || *t == "c") else { return };
        let nums: Vec<f64> = parts[..at].iter().filter_map(|t| t.parse().ok()).collect();
        let Some(&y) = nums.last() else { return };
        let x = nums[nums.len().saturating_sub(2)];
        if parts[at] == "m" {
            finish(contour, count, first, last_pt, &mut masks, &mut shape, &last_mask);
            contour += 1;
            count = 0;
            first = Some((x, y));
        }
        if let Some(m) = parts.get(at + 1).and_then(|f| f.split_once('x')).map(|(_, m)| m) {
            masks.push(Value::Array(vec![Value::Integer(contour.into()), Value::Integer(count.into()), Value::String(mask_hex(&hex_mask(m)))]));
            last_mask = Some((contour, count));
        }
        last_pt = (x, y);
        count += 1;
    });
    finish(contour, count, first, last_pt, &mut masks, &mut shape, &last_mask);
    if h.is_empty() && v.is_empty() && counters.is_empty() && masks.is_empty() {
        return;
    }
    let stem_list = |l: &[Stem]| Value::Array(l.iter().map(|s| Value::Array(vec![Value::Real(s.start), Value::Real(s.width), Value::Boolean(s.ghost), Value::Array(s.r#where.iter().flat_map(|w| [Value::Real(w.0), Value::Real(w.1)]).collect())])).collect());
    let mut d = plist::Dictionary::new();
    d.insert("h".into(), stem_list(&h));
    d.insert("v".into(), stem_list(&v));
    d.insert("counters".into(), Value::Array(counters.into_iter().map(Value::String).collect()));
    d.insert("masks".into(), Value::Array(masks));
    d.insert("shape".into(), Value::Array(shape));
    glyph.lib.insert(format!("{}{STASH}", crate::ufo::ATTR_PREFIX), Value::Dictionary(d));
}

/// The stem lists, counter masks and point masks of a glyph: the SFD's own
/// when they still describe its stems and contours, else its stems sorted,
/// negative widths standing for ghosts.
/// A glyph's stem lists as FontForge keeps them: the stored ones (order,
/// ghost flags, instances) while they still match the model's stems.
pub(crate) fn glyph_stem_lists(g: &Glyph) -> (Vec<Stem>, Vec<Stem>) {
    let (h, v, _, _) = glyph_hints(g);
    (h, v)
}

/// The stem lists as Python's `glyph.hhints`/`vhints` give them
/// (PyFF_Glyph_get_hints): a ghost is its edge and a negative width.
pub fn glyph_hint_tuples(g: &Glyph) -> (Vec<(f64, f64)>, Vec<(f64, f64)>) {
    let (h, v) = glyph_stem_lists(g);
    let t = |l: Vec<Stem>| l.into_iter().map(|s| if s.ghost && s.width > 0.0 { (s.start + s.width, -s.width) } else { (s.start, s.width) }).collect();
    (t(h), t(v))
}

/// Edits a glyph's stem lists as FontForge keeps them (order, ghosts,
/// instances) and keeps the model's stems in step.
pub fn edit_stem_lists(g: &mut Glyph, f: impl FnOnce(&mut Vec<Stem>, &mut Vec<Stem>)) {
    use plist::Value;
    let (mut h, mut v) = glyph_stem_lists(g);
    f(&mut h, &mut v);
    let key = format!("{}{STASH}", crate::ufo::ATTR_PREFIX);
    let mut d = g.lib.get(&key).and_then(Value::as_dictionary).cloned().unwrap_or_default();
    let stem_list = |l: &[Stem]| Value::Array(l.iter().map(|s| Value::Array(vec![Value::Real(s.start), Value::Real(s.width), Value::Boolean(s.ghost), Value::Array(s.r#where.iter().flat_map(|w| [Value::Real(w.0), Value::Real(w.1)]).collect())])).collect());
    d.insert("h".into(), stem_list(&h));
    d.insert("v".into(), stem_list(&v));
    if !d.contains_key("shape") {
        d.insert("shape".into(), Value::Array(g.contours.iter().map(|c| Value::Integer((c.points.iter().filter(|p| p.on_curve()).count() as i64).into())).collect()));
    }
    g.lib.insert(key, Value::Dictionary(d));
    let mut stems = crate::pshints::Stems::default();
    h.iter().for_each(|x| stems.add(true, x.start, if x.ghost { -x.width } else { x.width }));
    v.iter().for_each(|x| stems.add(false, x.start, if x.ghost { -x.width } else { x.width }));
    g.stems = stems;
}

/// `TransHints`: stems scaled by `mul1` and moved by `off1`, their
/// instances by `mul2` and `off2`.
pub fn trans_hints(list: &mut [Stem], mul1: f64, off1: f64, mul2: f64, off2: f64, round: bool) {
    let rint = |v: f64| v.round_ties_even();
    for st in list.iter_mut() {
        st.start = st.start.mul_add(mul1, off1);
        st.width *= mul1;
        if round {
            st.start = rint(st.start);
            st.width = rint(st.width);
        }
        if mul1 < 0.0 {
            st.start += st.width;
            st.width = -st.width;
        }
        for hi in st.r#where.iter_mut() {
            hi.0 = hi.0.mul_add(mul2, off2);
            hi.1 = hi.1.mul_add(mul2, off2);
            if round {
                hi.0 = rint(hi.0);
                hi.1 = rint(hi.1);
            }
            if mul2 < 0.0 {
                std::mem::swap(&mut hi.0, &mut hi.1);
            }
        }
    }
}

/// SCSynchronizeLBearing's own part: vertical stems and the horizontal
/// stems' instances move by `off`.
pub fn shift_hints_lbearing(g: &mut Glyph, off: f64) {
    edit_stem_lists(g, |h, v| {
        v.iter_mut().for_each(|s| s.start += off);
        h.iter_mut().flat_map(|s| s.r#where.iter_mut()).for_each(|w| {
            w.0 += off;
            w.1 += off;
        });
    });
}

/// A glyph's counter masks as SFDDumpHintMask writes them.
pub(crate) fn glyph_counter_masks(g: &Glyph) -> Vec<String> {
    glyph_hints(g).2.iter().map(mask_hex).collect()
}

/// A glyph's diagonal stems (`sc->dstem`) with their instances.
pub(crate) fn glyph_dstems(g: &Glyph) -> Vec<DStem> {
    let num = |v: &plist::Value| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)).unwrap_or(0.0);
    let wh = g.lib.get(&format!("{}{}", crate::ufo::ATTR_PREFIX, crate::sfd::DHINT_WHERE)).and_then(plist::Value::as_array);
    let where_of = |i: usize| -> Vec<(f64, f64)> {
        let w: Vec<f64> = wh.and_then(|w| w.get(i)).and_then(plist::Value::as_array).map_or(Vec::new(), |a| a.iter().map(num).collect());
        w.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect()
    };
    crate::fvtrans::dhints(g).unwrap_or_default().iter().enumerate().map(|(i, d)| DStem { left: (d[0], d[1]), right: (d[2], d[3]), unit: (d[4], d[5]), r#where: where_of(i) }).collect()
}

/// Sets a glyph's diagonal stems and their instances, as the SFD reader
/// keeps them (no instance list when no stem has one).
fn set_glyph_dstems(g: &mut Glyph, ds: &[DStem]) {
    use plist::Value;
    let (dkey, wkey) = (format!("{}dhints", crate::ufo::ATTR_PREFIX), format!("{}{}", crate::ufo::ATTR_PREFIX, crate::sfd::DHINT_WHERE));
    g.lib.remove(&dkey);
    g.lib.remove(&wkey);
    if ds.is_empty() {
        return;
    }
    let p = |a: (f64, f64)| Value::Array(vec![Value::Real(a.0), Value::Real(a.1)]);
    g.lib.insert(dkey, Value::Array(ds.iter().map(|d| Value::Array(vec![p(d.left), p(d.right), p(d.unit)])).collect()));
    if ds.iter().any(|d| !d.r#where.is_empty()) {
        g.lib.insert(wkey, Value::Array(ds.iter().map(|d| Value::Array(d.r#where.iter().flat_map(|w| [Value::Real(w.0), Value::Real(w.1)]).collect())).collect()));
    }
}

fn glyph_hints(g: &Glyph) -> (Vec<Stem>, Vec<Stem>, Vec<HintMask>, Vec<(usize, usize, HintMask)>) {
    let from_stems = |l: &[(f64, f64)]| -> Vec<Stem> { l.iter().map(|&(a, w)| Stem { start: a, width: (w.abs()), ghost: w < 0.0, r#where: Vec::new(), hasconflicts: false }).collect() };
    let fallback = (from_stems(&g.stems.h), from_stems(&g.stems.v), Vec::new(), Vec::new());
    let Some(d) = g.lib.get(&format!("{}{STASH}", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_dictionary) else { return fallback };
    let num = |v: &plist::Value| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)).unwrap_or(0.0);
    let stems = |k: &str| -> Vec<Stem> {
        d.get(k).and_then(plist::Value::as_array).map_or(Vec::new(), |a| {
            a.iter()
                .filter_map(|s| {
                    let s = s.as_array()?;
                    let w: Vec<f64> = s.get(3).and_then(plist::Value::as_array).map_or(Vec::new(), |w| w.iter().map(num).collect());
                    Some(Stem { start: num(s.first()?), width: num(s.get(1)?), ghost: s.get(2).and_then(plist::Value::as_boolean).unwrap_or(false), r#where: w.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect(), hasconflicts: false })
                })
                .collect()
        })
    };
    let (h, v) = (stems("h"), stems("v"));
    // The model's form of the stored lists: ghosts negative, sorted, deduped.
    let modelled = |l: &[Stem]| {
        let mut s = crate::pshints::Stems::default();
        l.iter().for_each(|x| s.add(true, x.start as f64, if x.ghost { -(x.width as f64) } else { x.width as f64 }));
        s.h
    };
    if modelled(&h) != g.stems.h || modelled(&v) != g.stems.v {
        return fallback;
    }
    let counters = d.get("counters").and_then(plist::Value::as_array).map_or(Vec::new(), |a| a.iter().filter_map(|m| m.as_string().map(hex_mask)).collect());
    let shape: Vec<usize> = d.get("shape").and_then(plist::Value::as_array).map_or(Vec::new(), |a| a.iter().map(|v| num(v) as usize).collect());
    let current: Vec<usize> = g.contours.iter().map(|c| c.points.iter().filter(|p| p.on_curve()).count()).collect();
    let masks = if shape == current {
        d.get("masks").and_then(plist::Value::as_array).map_or(Vec::new(), |a| {
            a.iter()
                .filter_map(|m| {
                    let m = m.as_array()?;
                    Some((num(m.first()?) as usize, num(m.get(1)?) as usize, hex_mask(m.get(2)?.as_string()?)))
                })
                .collect()
        })
    } else {
        Vec::new()
    };
    (h, v, counters, masks)
}

/// A contour as FontForge's SplineSet in its own (TrueType) direction,
/// starting at the contour's first on-curve point.
fn splineset(c: &Contour, order2: bool) -> Option<Ss> {
    let pts = &c.points;
    let start = pts.iter().position(|p| p.on_curve())?;
    let closed = c.is_closed();
    let n = pts.len();
    let order: Vec<usize> = if closed { (0..n).map(|k| (start + k) % n).collect() } else { (start..n).collect() };
    let w = |p: &crate::outline::Point| [p.x, p.y];
    let mut out: Vec<Sp> = Vec::new();
    let mut offs: Vec<P> = Vec::new();
    // One quadratic piece: kept as order 2 in a quadratic font, raised to
    // a cubic otherwise.
    let piece = |out: &mut Vec<Sp>, cp: P, to: P| {
        let l = out.len() - 1;
        let f = out[l].me;
        if order2 {
            out[l].nextcp = cp;
            out.push(Sp { prevcp: cp, ..Sp::at(to) });
        } else {
            out[l].nextcp = [f[0] + 2.0 * (cp[0] - f[0]) / 3.0, f[1] + 2.0 * (cp[1] - f[1]) / 3.0];
            out.push(Sp { prevcp: [to[0] + 2.0 * (cp[0] - to[0]) / 3.0, to[1] + 2.0 * (cp[1] - to[1]) / 3.0], ..Sp::at(to) });
        }
    };
    let push_seg = |out: &mut Vec<Sp>, offs: &[P], to: P, quad: bool| match offs.len() {
        0 => out.push(Sp::at(to)),
        k if quad || k == 1 => (0..k).for_each(|i| {
            // Implied on-curve points between consecutive controls.
            let end = if i + 1 < k { [(offs[i][0] + offs[i + 1][0]) / 2.0, (offs[i][1] + offs[i + 1][1]) / 2.0] } else { to };
            piece(out, offs[i], end);
            if i + 1 < k {
                let l = out.len() - 1;
                out[l].smooth = true;
            }
        }),
        k => {
            let l = out.len() - 1;
            out[l].nextcp = offs[0];
            out.push(Sp { prevcp: offs[k - 1], ..Sp::at(to) });
        }
    };
    out.push(Sp { smooth: pts[start].smooth, ..Sp::at(w(&pts[start])) });
    order.iter().skip(1).chain(if closed { Some(&start) } else { None }).for_each(|&i| {
        let p = &pts[i];
        if !p.on_curve() {
            offs.push(w(p));
            return;
        }
        push_seg(&mut out, &offs, w(p), order2 || p.typ == PointType::QCurve);
        let l = out.len() - 1;
        out[l].smooth = p.smooth;
        offs.clear();
    });
    if closed {
        // The closing segment ended on the first point again.
        let last = out.pop()?;
        if out.is_empty() {
            out.push(last);
        } else {
            out[0].prevcp = last.prevcp;
        }
    }
    let mut ss = Ss { pts: out, closed, order2, lin: Vec::new() };
    ss.refigure();
    Some(ss)
}

/// The FontForge view of every glyph, in font order (`sf->glyphs`).
/// [`build`], with glyphs changed since they were last hinted hinted
/// again first, as FontForge does before PostScript output
/// (`autohint_before_generate`).
pub(crate) fn build_hinted(font: &Font) -> Vec<Sc> {
    let mut scs = build(font);
    crate::splineutil::stemdb::autohint_font(font, &mut scs);
    scs
}

/// `SplineFontAutoHint` as FontForge runs it before PostScript output,
/// kept in the font: each glyph it hints gets the new stems (with their
/// instances) and counter masks, and is no longer changed since hinted.
/// Hint masks are not kept; output figures them again from the stems.
pub fn autohint_before_output(font: &mut Font) {
    autohint_into(font, crate::splineutil::stemdb::Which::Changed);
}

/// `FVAutoHint` (font.autoHint(), native AutoHint()): the selected glyphs
/// worth outputting, and the referenced glyphs they need.
pub fn autohint_selected(font: &mut Font, selected: &[bool]) {
    autohint_into(font, crate::splineutil::stemdb::Which::Selected(selected));
}

/// `SplineCharAutoHint` on each listed glyph changed since last hinted
/// and not manually hinted, in order.
pub(crate) fn autohint_changed_among(font: &mut Font, list: &[bool]) {
    let wanted = font.glyphs.iter().enumerate().any(|(i, g)| list.get(i).copied().unwrap_or(false) && g.lib.get(&format!("{}changedsincelasthinted", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_boolean) == Some(true));
    if wanted {
        autohint_into(font, crate::splineutil::stemdb::Which::ChangedAmong(list));
    }
}

/// `SplineCharAutoHint` (glyph.autoHint()).
pub fn autohint_glyph(font: &mut Font, index: usize) {
    autohint_into(font, crate::splineutil::stemdb::Which::One(index));
}

fn autohint_into(font: &mut Font, which: crate::splineutil::stemdb::Which) {
    use plist::Value;
    let mut scs = build(font);
    let hinted = crate::splineutil::stemdb::autohint(font, &mut scs, which);
    let order2 = crate::order2::is_quadratic_font(font);
    for (i, sc) in scs.iter().enumerate().take(font.glyphs.len()) {
        if !hinted[i] {
            continue;
        }
        let g = &mut font.glyphs[i];
        // GlyphDataBuild's SSsToMContours drops the glyph's zero-length splines.
        crate::splineutil::splineoverlap::remove_null_splines(g, order2);
        // SCFigureHintMasks reverses a glyph with conflicts there and back.
        if order2 && (sc.hconflicts || sc.vconflicts) {
            crate::splineutil::reverse_twice_numbered(g);
        }
        let stem_list = |l: &[Stem]| Value::Array(l.iter().map(|s| Value::Array(vec![Value::Real(s.start), Value::Real(s.width), Value::Boolean(s.ghost), Value::Array(s.r#where.iter().flat_map(|w| [Value::Real(w.0), Value::Real(w.1)]).collect())])).collect());
        let mut d = plist::Dictionary::new();
        d.insert("h".into(), stem_list(&sc.hstem));
        d.insert("v".into(), stem_list(&sc.vstem));
        d.insert("counters".into(), Value::Array(sc.countermasks.iter().map(|m| Value::String(mask_hex(m))).collect()));
        d.insert("masks".into(), Value::Array(Vec::new()));
        d.insert("shape".into(), Value::Array(g.contours.iter().map(|c| Value::Integer((c.points.iter().filter(|p| p.on_curve()).count() as i64).into())).collect()));
        g.lib.insert(format!("{}{STASH}", crate::ufo::ATTR_PREFIX), Value::Dictionary(d));
        // The model's form: ghosts as negative widths, sorted, deduped.
        let mut stems = crate::pshints::Stems::default();
        sc.hstem.iter().for_each(|x| stems.add(true, x.start, if x.ghost { -x.width } else { x.width }));
        sc.vstem.iter().for_each(|x| stems.add(false, x.start, if x.ghost { -x.width } else { x.width }));
        g.stems = stems;
        for k in ["changedsincelasthinted", "manualHints"] {
            g.lib.remove(&format!("{}{k}", crate::ufo::ATTR_PREFIX));
        }
        set_glyph_dstems(g, &sc.dstem);
    }
}

/// `FVAutoInstr` (font.autoInstr(), native AutoInstr()): FontForge's
/// TrueType instructions for the selected glyphs worth outputting.
/// With every glyph selected the old cvt, fpgm and prep go first.
pub fn auto_instr_selected(font: &mut Font, selected: &[bool], all_selected: bool) {
    use crate::splineutil::stemdb::nowakowski;
    if all_selected {
        font.programs = None;
    }
    let pick: Vec<bool> = (0..font.glyphs.len()).map(|i| selected.get(i).copied().unwrap_or(false) && font.worth_outputting(i)).collect();
    let mut gic = nowakowski::Gic::for_font(font);
    // Each glyph is autohinted just before it is instructed if it changed;
    // hinting one never changes what an earlier one was instructed from,
    // so all of them can be hinted first, in the same order.
    let hint: Vec<bool> = (0..font.glyphs.len()).map(|i| pick[i] && nowakowski::refuses(font, i).is_none()).collect();
    autohint_changed_among(font, &hint);
    for i in 0..font.glyphs.len() {
        if pick[i] {
            nowakowski::auto_instr(font, i, &mut gic);
        }
    }
    gic.finish(font);
}

/// glyph.autoInstr(): one glyph, with a context of its own.
pub fn auto_instr_glyph(font: &mut Font, index: usize) {
    use crate::splineutil::stemdb::nowakowski;
    let mut gic = nowakowski::Gic::for_font(font);
    nowakowski::auto_instr(font, index, &mut gic);
    gic.finish(font);
}

pub(crate) fn build(font: &Font) -> Vec<Sc> {
    FONT_KEY.with(|k| *k.borrow_mut() = format!("{}|{}", font.path.display(), font.info.postscript_name));
    let order2 = crate::order2::is_quadratic_font(font);
    let mut scs: Vec<Sc> = font
        .glyphs
        .iter()
        .enumerate()
        .map(|(gi, g)| {
            let (mut hstem, mut vstem, countermasks, masks) = glyph_hints(g);
            let hconflicts = mark_conflicts(&mut hstem);
            let vconflicts = mark_conflicts(&mut vstem);
            let mut splines: Vec<Ss> = g.contours.iter().filter_map(|c| splineset(c, order2)).collect();
            masks.iter().for_each(|&(c, p, m)| {
                if let Some(pt) = splines.get_mut(c).and_then(|s| s.pts.get_mut(p)) {
                    pt.hintmask = Some(m);
                }
            });
            let refs = g.components.iter().filter_map(|c| Some(Ref { sc: font.index_of(&c.base)?, transform: c.transform, splines: Vec::new() })).collect();
            Sc {
                name: g.name.clone(),
                unicode: g.unicode().map_or(-1, |c| c as i32),
                width: g.advance.round() as i32,
                hstem,
                vstem,
                dstem: glyph_dstems(g),
                hconflicts,
                vconflicts,
                countermasks,
                splines: std::mem::take(&mut splines),
                refs,
                worth: font.worth_outputting(gi),
                fd: g.fd.unwrap_or(0) as usize,
                anyflexes: false,
            }
        })
        .collect();
    // Each reference's own copy of its glyph's outline (SCReinstanciateRefChar).
    fn flat(scs: &[Sc], i: usize, t: &[f64; 6], depth: usize) -> Vec<Ss> {
        if depth > 16 {
            return Vec::new();
        }
        let mut out: Vec<Ss> = scs[i].splines.iter().map(|s| {
            let mut s = s.clone();
            s.transform(t);
            s
        }).collect();
        scs[i].refs.iter().for_each(|r| {
            let rt = compose(&r.transform, t);
            out.extend(flat(scs, r.sc, &rt, depth + 1));
        });
        out
    }
    let copies: Vec<Vec<Vec<Ss>>> = scs.iter().map(|sc| sc.refs.iter().map(|r| flat(&scs, r.sc, &r.transform, 0)).collect()).collect();
    scs.iter_mut().zip(copies).for_each(|(sc, c)| sc.refs.iter_mut().zip(c).for_each(|(r, s)| r.splines = s));
    // Points keep the flex flags the last output left (FontForge writes
    // charstrings before it looks for flexes again).
    scs.iter_mut().for_each(load_flex);
    scs.iter_mut().for_each(load_masks);
    scs
}

/// `inner` then `outer`, as FontForge composes a reference's transform.
fn compose(inner: &[f64; 6], outer: &[f64; 6]) -> [f64; 6] {
    [
        inner[0] * outer[0] + inner[1] * outer[2],
        inner[0] * outer[1] + inner[1] * outer[3],
        inner[2] * outer[0] + inner[3] * outer[2],
        inner[2] * outer[1] + inner[3] * outer[3],
        inner[4] * outer[0] + inner[5] * outer[2] + outer[4],
        inner[4] * outer[1] + inner[5] * outer[3] + outer[5],
    ]
}

// ------------------------------------------------------------ bounds

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Bounds {
    pub minx: f64,
    pub miny: f64,
    pub maxx: f64,
    pub maxy: f64,
}

impl Bounds {
    fn is_zero(&self) -> bool {
        self.minx == 0.0 && self.maxx == 0.0 && self.miny == 0.0 && self.maxy == 0.0
    }
    fn merge(&mut self, b: &Bounds) {
        if self.is_zero() {
            *self = *b;
        } else if !b.is_zero() {
            self.minx = self.minx.min(b.minx);
            self.miny = self.miny.min(b.miny);
            self.maxx = self.maxx.max(b.maxx);
            self.maxy = self.maxy.max(b.maxy);
        }
    }
}

/// SplineFindBounds on one coordinate.
fn spline1_bounds(s: &Spline1, to: f64, min: &mut f64, max: &mut f64) {
    *min = min.min(to);
    *max = max.max(to);
    let mut take = |t: f64, v: f64| {
        if t > 0.0 && t < 1.0 {
            *min = min.min(v);
            *max = max.max(v);
        }
    };
    if s.a != 0.0 {
        let disc = (4.0 * s.b).mul_add(s.b, -(12.0 * s.a * s.c));
        if disc >= 0.0 {
            let r = disc.sqrt();
            let t = (-2.0 * s.b + r) / (6.0 * s.a);
            take(t, s.at(t));
            let t = (-2.0 * s.b - r) / (6.0 * s.a);
            take(t, s.at(t));
        }
    } else if s.b != 0.0 {
        let t = -s.c / (2.0 * s.b);
        take(t, s.b.mul_add(t, s.c).mul_add(t, s.d));
    }
}

/// _SplineSetFindBounds.
pub(crate) fn sets_bounds(sets: &[Ss], b: &mut Bounds) {
    sets.iter().filter(|s| s.nspl() > 0 && !(s.closed && s.pts.len() == 1)).for_each(|s| {
        let f = s.pts[0].me;
        if b.is_zero() {
            *b = Bounds { minx: f[0], maxx: f[0], miny: f[1], maxy: f[1] };
        } else {
            b.minx = b.minx.min(f[0]);
            b.maxx = b.maxx.max(f[0]);
            b.miny = b.miny.min(f[1]);
            b.maxy = b.maxy.max(f[1]);
        }
        (0..s.nspl()).for_each(|i| {
            let sp = s.spline(i);
            let to = s.pts[s.to(i)].me;
            spline1_bounds(&sp.s[0], to[0], &mut b.minx, &mut b.maxx);
            spline1_bounds(&sp.s[1], to[1], &mut b.miny, &mut b.maxy);
        });
    });
}

/// SplineCharLayerFindBounds.
pub(crate) fn char_bounds(sc: &Sc) -> Bounds {
    let mut b = Bounds::default();
    sc.refs.iter().for_each(|r| {
        let mut rb = Bounds::default();
        sets_bounds(&r.splines, &mut rb);
        b.merge(&rb);
    });
    let mut own = Bounds::default();
    sets_bounds(&sc.splines, &mut own);
    b.merge(&own);
    b
}

/// SplineFontLayerFindBounds.
pub(crate) fn font_bounds(scs: &[Sc]) -> Bounds {
    let mut b = Bounds::default();
    scs.iter().for_each(|sc| b.merge(&char_bounds(sc)));
    b
}

// ------------------------------------------------------------ hint masks

/// OnHHint / OnVHint: the stem a point lies on the edge of.
fn on_hint(sp: &Sp, stems: &[Stem], horizontal: bool) -> Option<usize> {
    let (along, across) = if horizontal { (sp.me[1], sp.me[0]) } else { (sp.me[0], sp.me[1]) };
    let mut possible = None;
    for (i, s) in stems.iter().enumerate() {
        if along < s.start {
            return possible;
        }
        if s.start == along || s.start + s.width == along {
            if !s.hasconflicts {
                return Some(i);
            }
            if s.r#where.iter().any(|&(b, e)| b <= across && e >= across) {
                return Some(i);
            }
            possible = Some(i);
        }
    }
    possible
}

/// ConflictsWithMask.
fn conflicts_with_mask(sc: &Sc, horizontal: bool, mask: &HintMask, h: usize) -> bool {
    let stems = sc.stems(horizontal);
    let hs = &stems[h];
    for (i, s) in stems.iter().enumerate() {
        if s.start > hs.start + hs.width {
            break;
        }
        if s.start + s.width >= hs.start && i != h && bit(mask, sc.hintnumber(horizontal, i)) {
            return true;
        }
    }
    false
}

/// FigureHintMask: the mask in effect from point `start` of `pts` (in
/// the walking order `order`).
fn figure_hint_mask(sc: &Sc, ss: &Ss, order: &[usize], start: usize) -> HintMask {
    let mut mask = [0u8; 12];
    [true, false].iter().for_each(|&h| sc.stems(h).iter().enumerate().filter(|(_, s)| !s.hasconflicts).for_each(|(i, _)| set_bit(&mut mask, sc.hintnumber(h, i))));
    [(true, sc.hconflicts), (false, sc.vconflicts)].iter().filter(|(_, c)| *c).for_each(|&(h, _)| {
        // sp walks on through sp->next->to, around to `start` again.
        let n = order.len();
        let has_next = |k: usize| ss.closed || k + 1 < n;
        let mut k = start;
        loop {
            if let Some(s) = on_hint(&ss.pts[order[k]], sc.stems(h), h) {
                let hn = sc.hintnumber(h, s);
                if hn != -1 {
                    if conflicts_with_mask(sc, h, &mask, s) {
                        break;
                    }
                    set_bit(&mut mask, hn);
                }
            }
            if !has_next(k) {
                break;
            }
            k = (k + 1) % n;
            if k == start {
                break;
            }
        }
    });
    mask
}

/// SplFigureHintMasks over a list of splinesets (each walked reversed).
fn spl_figure_hint_masks(sc: &Sc, sets: &mut [Ss], mask: &mut HintMask, mut inited: bool) -> bool {
    for (si, _) in (0..sets.len()).enumerate() {
        let order = sets[si].reversed_order();
        if order.is_empty() {
            continue;
        }
        if !inited {
            *mask = figure_hint_mask(sc, &sets[si], &order, 0);
            sets[si].pts[order[0]].hintmask = Some(*mask);
            inited = true;
        }
        for k in 0..order.len() {
            // TestHintMask.
            if !sc.hconflicts && !sc.vconflicts {
                continue;
            }
            let p = &sets[si].pts[order[k]];
            let h = if sc.hconflicts { on_hint(p, &sc.hstem, true) } else { None };
            let v = if sc.vconflicts { on_hint(p, &sc.vstem, false) } else { None };
            let need = h.is_some_and(|h| sc.hintnumber(true, h) != -1 && !bit(mask, sc.hintnumber(true, h))) || v.is_some_and(|v| sc.hintnumber(false, v) != -1 && !bit(mask, sc.hintnumber(false, v)));
            if need {
                *mask = figure_hint_mask(sc, &sets[si], &order, k);
                sets[si].pts[order[k]].hintmask = Some(*mask);
            }
        }
    }
    inited
}

/// CvtPsStem3 as a test: three stems with equal outer widths, evenly spaced.
fn is_stem3(sc: &Sc, horizontal: bool) -> bool {
    if (horizontal && sc.hconflicts) || (!horizontal && sc.vconflicts) {
        return false;
    }
    let l = sc.stems(horizontal);
    if l.len() != 3 {
        return false;
    }
    let mut h: Vec<(f64, f64)> = l.iter().map(|s| if s.width < 0.0 { (s.start + s.width, -s.width) } else { (s.start, s.width) }).collect();
    if h[0].0 > h[1].0 {
        h.swap(0, 1);
    }
    if h[0].0 > h[2].0 {
        h.swap(0, 2);
    }
    if h[1].0 > h[2].0 {
        h.swap(1, 2);
    }
    h[0].1 == h[2].1 && (h[1].0 + h[1].1 / 2.0) - (h[0].0 + h[0].1 / 2.0) == (h[2].0 + h[2].1 / 2.0) - (h[1].0 + h[1].1 / 2.0)
}

/// SCFigureSimpleCounterMasks.
fn simple_counter_masks(sc: &mut Sc) {
    if !sc.countermasks.is_empty() {
        return;
    }
    let (h3, v3) = (is_stem3(sc, true), is_stem3(sc, false));
    if h3 || v3 {
        let mut mask = [0u8; 12];
        if h3 {
            mask[0] = 0x80 | 0x40 | 0x20;
        }
        if v3 {
            let base = sc.hstem.len();
            (0..3).for_each(|i| set_bit(&mut mask, (i + base) as i32));
        }
        sc.countermasks = vec![mask];
    }
}

/// SCFigureHintMasks.
pub(crate) fn figure_hint_masks(sc: &mut Sc) {
    sc.splines.iter_mut().for_each(|s| s.pts.iter_mut().for_each(|p| p.hintmask = None));
    sc.refs.iter_mut().for_each(|r| r.splines.iter_mut().for_each(|s| s.pts.iter_mut().for_each(|p| p.hintmask = None)));
    if !sc.hconflicts && !sc.vconflicts {
        simple_counter_masks(sc);
        return;
    }
    let mut mask = [0u8; 12];
    let probe = sc.clone();
    let mut inited = spl_figure_hint_masks(&probe, &mut sc.splines, &mut mask, false);
    for r in 0..sc.refs.len() {
        inited = spl_figure_hint_masks(&probe, &mut sc.refs[r].splines, &mut mask, inited);
    }
    simple_counter_masks(sc);
}

/// _SCNeedsSubsPts / SCNeedsSubsPts.
fn needs_subs_pts(sc: &Sc) -> bool {
    if !sc.hconflicts && !sc.vconflicts {
        return false;
    }
    if sc.hstem.is_empty() && sc.vstem.is_empty() {
        return false;
    }
    if let Some(s) = sc.splines.first() {
        return s.pts[0].hintmask.is_none();
    }
    sc.refs.iter().find_map(|r| r.splines.first().map(|s| s.pts[0].hintmask.is_none())).unwrap_or(false)
}

/// HintMaskTransform: a referenced glyph's mask in the base glyph's stems.
fn hint_mask_transform(old: &HintMask, t: &[f64; 6], base: &Sc, sub: &Sc) -> Option<HintMask> {
    if t[1] != 0.0 || t[2] != 0.0 {
        return None;
    }
    let mut m = [0u8; 12];
    let mut cnt = 0i32;
    sub.hstem.iter().for_each(|st| {
        if bit(old, cnt) {
            let (start, width) = (st.start * t[3] + t[5], st.width * t[3]);
            if let Some(b) = base.hstem.iter().position(|s2| s2.start == start && s2.width == width) {
                set_bit(&mut m, b as i32);
            }
        }
        cnt += 1;
    });
    let hst = base.hstem.len();
    sub.vstem.iter().for_each(|st| {
        if bit(old, cnt) {
            let (start, width) = (st.start * t[0] + t[4], st.width * t[0]);
            if let Some(b) = base.vstem.iter().position(|s2| s2.start == start && s2.width == width) {
                set_bit(&mut m, (b + hst) as i32);
            }
        }
        cnt += 1;
    });
    Some(m)
}

/// HintMaskFromTransformedRef.
fn hint_mask_from_ref(r: &Ref, rsc: &Sc, trans: P, base: &Sc) -> Option<HintMask> {
    let t = &r.transform;
    if t[1] != 0.0 || t[2] != 0.0 {
        return None;
    }
    let mut m = [0u8; 12];
    rsc.hstem.iter().for_each(|st| {
        let (start, width) = (st.start * t[3] + t[5] + trans[1], st.width * t[3]);
        if let Some(b) = base.hstem.iter().position(|s2| s2.start == start && s2.width == width) {
            set_bit(&mut m, b as i32);
        }
    });
    let hst = base.hstem.len();
    rsc.vstem.iter().for_each(|st| {
        let (start, width) = (st.start * t[0] + t[4] + trans[0], st.width * t[0]);
        if let Some(b) = base.vstem.iter().position(|s2| s2.start == start && s2.width == width) {
            set_bit(&mut m, (b + hst) as i32);
        }
    });
    m.iter().any(|b| *b != 0).then_some(m)
}

/// _SPLCopyTransformedHintMasks (SPLCopyTranslatedHintMasks when the
/// transform only moves, without the nested references).
fn copy_transformed(scs: &[Sc], sub: usize, t: &[f64; 6], base: &Sc, with_refs: bool, depth: usize) -> Vec<Ss> {
    let subsc = &scs[sub];
    let mut out: Vec<Ss> = subsc
        .splines
        .iter()
        .map(|s| {
            let mut c = s.clone();
            c.transform(t);
            c.pts.iter_mut().zip(&s.pts).for_each(|(p, o)| {
                if let Some(m) = &o.hintmask {
                    p.hintmask = hint_mask_transform(m, t, base, subsc);
                }
            });
            c
        })
        .collect();
    if with_refs && depth < 16 {
        subsc.refs.iter().for_each(|rf| out.extend(copy_transformed(scs, rf.sc, &compose(&rf.transform, t), base, true, depth + 1)));
    }
    out
}

// ------------------------------------------------------------ Type 2 output

/// GrowBuf plus the GlyphInfo subroutine bookkeeping.
#[derive(Default)]
struct Bits {
    data: Vec<u8>,
    psub: i32,
}

struct PSubr {
    data: Vec<u8>,
    cnt: usize,
    fd: i32,
    idx: i32,
}

#[derive(Default)]
pub(crate) struct GlyphInfo {
    psubrs: Vec<PSubr>,
    hashed: HashMap<Vec<u8>, usize>,
    bcnt: i32,
    bits: Vec<Bits>,
    justbroken: bool,
    active_fd: i32,
    glyph_bits: Vec<Vec<Bits>>,
}

struct HintDb {
    mask: HintMask,
    cnt: usize,
    noconflicts: bool,
    skiphm: bool,
    donefirsthm: bool,
    current: P,
}

/// AddNumber2.
fn add_number2(gb: &mut Vec<u8>, pos: f64, round: bool) {
    let mut pos = rint(65536.0 * pos) / 65536.0;
    if round {
        pos = rint(pos);
    }
    if pos > 32767.99 || pos < -32768.0 {
        if pos > 0x3fffffff as f64 || pos < -(0x40000000 as f64) {
            pos = if pos > 0.0 { 0x3fffffff as f64 } else { -(0x40000000 as f64) };
        }
        let mut factor = 2i32;
        while factor < 32768 {
            if pos / factor as f64 > -32768.0 && pos / (factor as f64) < 32767.99 {
                break;
            }
            factor <<= 2;
        }
        add_number2(gb, pos / factor as f64, false);
        add_number2(gb, factor as f64, false);
        gb.extend([0x0c, 0x18]);
    } else if pos != pos.floor() {
        let val = (pos * 65536.0) as i32;
        gb.push(255);
        gb.extend(val.to_be_bytes());
    } else {
        let val = rint(pos) as i32;
        if (-107..=107).contains(&val) {
            gb.push((val + 139) as u8);
        } else if (108..=1131).contains(&val) {
            let v = val - 108;
            gb.extend([((v >> 8) + 247) as u8, (v & 0xff) as u8]);
        } else if (-1131..=-108).contains(&val) {
            let v = -val - 108;
            gb.extend([((v >> 8) + 251) as u8, (v & 0xff) as u8]);
        } else {
            gb.extend([28, ((val >> 8) & 0xff) as u8, (val & 0xff) as u8]);
        }
    }
}

fn myround2(v: f64, round: bool) -> f64 {
    if round { rint(v) } else { rint(65536.0 * v) / 65536.0 }
}

fn add_mask2(gb: &mut Vec<u8>, mask: &HintMask, cnt: usize, oper: u8) {
    gb.push(oper);
    gb.extend(&mask[..(cnt + 7) >> 3]);
}

impl GlyphInfo {
    fn start_next(&mut self, gb: &mut Vec<u8>) {
        if self.bcnt == -1 {
            self.bcnt = 0;
        }
        let b = self.bcnt as usize;
        if self.bits.len() <= b {
            self.bits.resize_with(b + 1, Default::default);
        }
        self.bits[b] = Bits { data: std::mem::take(gb), psub: -1 };
        self.justbroken = false;
    }
    fn break_subr(&mut self, gb: &mut Vec<u8>) {
        if self.bcnt == -1 {
            self.bcnt = 0;
            self.justbroken = true;
            return;
        } else if self.justbroken {
            return;
        }
        let data = std::mem::take(gb);
        let idx = match self.hashed.get(&data) {
            Some(&i) => i,
            None => {
                let i = self.psubrs.len();
                self.hashed.insert(data.clone(), i);
                self.psubrs.push(PSubr { data, cnt: 0, fd: self.active_fd, idx: i as i32 });
                i
            }
        };
        if self.psubrs[idx].fd != self.active_fd {
            self.psubrs[idx].fd = -1;
        }
        let b = self.bcnt as usize;
        if self.bits.len() <= b {
            self.bits.resize_with(b + 1, Default::default);
        }
        self.bits[b].psub = idx as i32;
        self.psubrs[idx].cnt += 1;
        self.bcnt += 1;
        self.justbroken = true;
    }
}

struct Gen<'a> {
    gi: &'a mut GlyphInfo,
    gb: Vec<u8>,
    hdb: HintDb,
    round: bool,
}

impl Gen<'_> {
    /// HintSetup2.
    fn hint_setup(&mut self, mask: &Option<HintMask>, break_subr: bool) -> bool {
        let Some(m) = mask else { return false };
        if self.hdb.cnt == 0 || self.hdb.noconflicts || self.hdb.skiphm {
            return false;
        }
        let n = (self.hdb.cnt + 7) / 8;
        if self.hdb.mask[..n] == m[..n] {
            return false;
        }
        if break_subr {
            self.gi.break_subr(&mut self.gb);
        }
        add_mask2(&mut self.gb, m, self.hdb.cnt, 19);
        self.hdb.mask = *m;
        self.hdb.donefirsthm = true;
        if break_subr {
            self.gi.start_next(&mut self.gb);
        }
        true
    }

    fn moveto(&mut self, to: &Sp) {
        self.gi.break_subr(&mut self.gb);
        self.hint_setup(&to.hintmask.clone(), false);
        let tom = if self.round { [rint(to.me[0]), rint(to.me[1])] } else { to.me };
        let c = self.hdb.current;
        if c[0] == tom[0] {
            add_number2(&mut self.gb, tom[1] - c[1], self.round);
            self.gb.push(4);
        } else if c[1] == tom[1] {
            add_number2(&mut self.gb, tom[0] - c[0], self.round);
            self.gb.push(22);
        } else {
            add_number2(&mut self.gb, tom[0] - c[0], self.round);
            add_number2(&mut self.gb, tom[1] - c[1], self.round);
            self.gb.push(21);
        }
        self.hdb.current = [rint(32768.0 * tom[0]) / 32768.0, rint(32768.0 * tom[1]) / 32768.0];
        self.gi.start_next(&mut self.gb);
    }

    fn rpt(&self, p: P) -> P {
        if self.round { [rint(p[0]), rint(p[1])] } else { p }
    }

    /// lineto2.
    fn lineto(&mut self, ss: &Ss, spline: usize, done: usize) -> Option<usize> {
        let mut cnt = 0;
        let mut lastgood = None;
        let mut test = Some(spline);
        while let Some(t) = test.filter(|t| ss.lin[*t] && cnt < 15) {
            cnt += 1;
            lastgood = Some(t);
            test = ss.next(t);
            match test {
                None => break,
                Some(n) if n == done || ss.next(n) == Some(done) => break,
                _ => {}
            }
        }
        let to_mask = ss.pts[ss.to(spline)].hintmask;
        self.hint_setup(&to_mask, true);
        let (from_me, to_me) = (ss.pts[spline].me, ss.pts[ss.to(spline)].me);
        let mut hv = if from_me[0] == to_me[0] {
            1
        } else if from_me[1] == to_me[1] {
            0
        } else {
            -1
        };
        if hv != -1 {
            let mut lasthvgood = spline;
            let mut hvcnt = 1;
            if cnt != 1 {
                let mut t = ss.next(spline);
                while let Some(ti) = t {
                    let fromm = self.rpt(ss.pts[ti].me);
                    let tom = self.rpt(ss.pts[ss.to(ti)].me);
                    if hv == 1 && tom[1] == fromm[1] {
                        hv = 0;
                    } else if hv == 0 && tom[0] == fromm[0] {
                        hv = 1;
                    } else {
                        break;
                    }
                    lasthvgood = ti;
                    hvcnt += 1;
                    if Some(ti) == lastgood {
                        break;
                    }
                    t = ss.next(ti);
                }
            }
            if hvcnt == cnt || hvcnt >= 2 {
                let mut donehm = true;
                let mut t = Some(spline);
                let mut ret = None;
                while let Some(ti) = t {
                    if !donehm && ss.pts[ss.to(ti)].hintmask.is_some() {
                        ret = Some(ti);
                        break;
                    }
                    donehm = false;
                    let fromm = self.rpt(ss.pts[ti].me);
                    let tom = self.rpt(ss.pts[ss.to(ti)].me);
                    if fromm[0] == tom[0] {
                        add_number2(&mut self.gb, tom[1] - fromm[1], self.round);
                    } else {
                        add_number2(&mut self.gb, tom[0] - fromm[0], self.round);
                    }
                    self.hdb.current = [rint(32768.0 * tom[0]) / 32768.0, rint(32768.0 * tom[1]) / 32768.0];
                    if ti == lasthvgood {
                        ret = ss.next(ti);
                        break;
                    }
                    t = ss.next(ti);
                    ret = t;
                }
                self.gb.push(if from_me[0] == to_me[0] { 7 } else { 6 });
                return ret;
            }
        }
        let mut donehm = true;
        let mut t = Some(spline);
        let mut ret = None;
        while let Some(ti) = t {
            if !donehm && ss.pts[ss.to(ti)].hintmask.is_some() {
                ret = Some(ti);
                break;
            }
            donehm = false;
            let fromm = self.rpt(ss.pts[ti].me);
            let tom = self.rpt(ss.pts[ss.to(ti)].me);
            add_number2(&mut self.gb, tom[0] - fromm[0], self.round);
            add_number2(&mut self.gb, tom[1] - fromm[1], self.round);
            self.hdb.current = [rint(32768.0 * tom[0]) / 32768.0, rint(32768.0 * tom[1]) / 32768.0];
            if Some(ti) == lastgood {
                ret = ss.next(ti);
                break;
            }
            t = ss.next(ti);
            ret = t;
        }
        self.gb.push(5);
        ret
    }

    /// curveto2.
    fn curveto(&mut self, ss: &Ss, spline: usize, done: usize) -> Option<usize> {
        let r = self.round;
        let m = |v: f64| myround2(v, r);
        let to_mask = ss.pts[ss.to(spline)].hintmask;
        self.hint_setup(&to_mask, true);
        let nc = |s: usize| ss.pts[s].nextcp;
        let pc = |s: usize| ss.pts[ss.to(s)].prevcp;
        let tm = |s: usize| ss.pts[ss.to(s)].me;
        let cur = self.hdb.current;
        let mut hv = if cur[0] == m(nc(spline)[0]) && m(pc(spline)[1]) == m(tm(spline)[1]) {
            1
        } else if cur[1] == m(nc(spline)[1]) && m(pc(spline)[0]) == m(tm(spline)[0]) {
            0
        } else {
            -1
        };
        let mut donehm = true;
        let mut cnt = 0;
        let mut sp = Some(spline);
        if hv != -1 {
            let first = spline;
            let start = self.hdb.current;
            while let Some(s) = sp {
                let c = self.hdb.current;
                let ok = (hv == 1 && c[0] == m(nc(s)[0]) && m(pc(s)[1]) == m(tm(s)[1])) || (hv == 0 && c[1] == m(nc(s)[1]) && m(pc(s)[0]) == m(tm(s)[0]));
                if !ok {
                    break;
                }
                if !donehm && ss.pts[ss.to(s)].hintmask.is_some() {
                    break;
                }
                donehm = false;
                if hv == 1 {
                    add_number2(&mut self.gb, m(nc(s)[1]) - c[1], r);
                    add_number2(&mut self.gb, m(pc(s)[0]) - m(nc(s)[0]), r);
                    add_number2(&mut self.gb, m(pc(s)[1]) - m(nc(s)[1]), r);
                    add_number2(&mut self.gb, m(tm(s)[0]) - m(pc(s)[0]), r);
                    hv = 0;
                } else {
                    add_number2(&mut self.gb, m(nc(s)[0]) - c[0], r);
                    add_number2(&mut self.gb, m(pc(s)[0]) - m(nc(s)[0]), r);
                    add_number2(&mut self.gb, m(pc(s)[1]) - m(nc(s)[1]), r);
                    add_number2(&mut self.gb, m(tm(s)[1]) - m(pc(s)[1]), r);
                    hv = 1;
                }
                self.hdb.current = [m(tm(s)[0]), m(tm(s)[1])];
                cnt += 1;
                sp = ss.next(s);
                match sp {
                    None => break,
                    Some(n) if n == done || cnt > 9 || ss.lin[n] => break,
                    _ => {}
                }
            }
            self.gb.push(if start[0] == m(nc(first)[0]) && m(pc(first)[1]) == m(tm(first)[1]) { 30 } else { 31 });
            return sp;
        }
        while cnt < 6 {
            let Some(s) = sp else { break };
            if !donehm && ss.pts[ss.to(s)].hintmask.is_some() {
                break;
            }
            donehm = false;
            let c = self.hdb.current;
            let tp = ss.to(s);
            let has_next = ss.has_next(tp);
            let after = ss.next(s);
            if has_next {
                let n = after.unwrap();
                if c[0] == m(nc(s)[0]) && m(pc(s)[1]) == m(tm(s)[1]) && m(tm(s)[1]) == m(ss.pts[tp].nextcp[1]) && m(pc(n)[0]) == m(tm(n)[0]) {
                    break;
                } else if c[1] == m(nc(s)[1]) && m(pc(s)[0]) == m(tm(s)[0]) && m(tm(s)[0]) == m(ss.pts[tp].nextcp[0]) && m(pc(n)[1]) == m(tm(n)[1]) {
                    break;
                }
            }
            add_number2(&mut self.gb, m(nc(s)[0]) - c[0], r);
            add_number2(&mut self.gb, m(nc(s)[1]) - c[1], r);
            add_number2(&mut self.gb, m(pc(s)[0]) - m(nc(s)[0]), r);
            add_number2(&mut self.gb, m(pc(s)[1]) - m(nc(s)[1]), r);
            add_number2(&mut self.gb, m(tm(s)[0]) - m(pc(s)[0]), r);
            add_number2(&mut self.gb, m(tm(s)[1]) - m(pc(s)[1]), r);
            self.hdb.current = [m(tm(s)[0]), m(tm(s)[1])];
            cnt += 1;
            sp = after;
            match sp {
                None => break,
                Some(n) if n == done || ss.lin[n] => break,
                _ => {}
            }
        }
        self.gb.push(8);
        sp
    }

    /// flexto2: two splines meeting at a flex point.
    fn flexto(&mut self, ss: &Ss, ps: usize) {
        let r = self.round;
        let m = |v: f64| myround2(v, r);
        let ns = ss.next(ps).unwrap_or(ps);
        let (c0, c1, mid) = (ss.pts[ps].nextcp, ss.pts[ss.to(ps)].prevcp, ss.pts[ss.to(ps)].me);
        let (nc0, nc1, end) = (ss.pts[ns].nextcp, ss.pts[ss.to(ns)].prevcp, ss.pts[ss.to(ns)].me);
        let to_mask = ss.pts[ss.to(ns)].hintmask;
        self.hint_setup(&to_mask, true);
        let c = self.hdb.current;
        let g = &mut self.gb;
        if m(c0[1]) == c[1] && m(nc1[1]) == c[1] && m(end[1]) == c[1] && m(c1[1]) == m(mid[1]) && m(nc0[1]) == m(mid[1]) {
            [m(c0[0]) - c[0], m(c1[0]) - m(c0[0]), m(c1[1]) - m(c0[1]), m(mid[0]) - m(c1[0]), m(nc0[0]) - m(mid[0]), m(nc1[0]) - m(nc0[0]), m(end[0]) - m(nc1[0])].iter().for_each(|v| add_number2(g, *v, r));
            g.extend([12, 34]);
        } else {
            [m(c0[0]) - c[0], m(c0[1]) - c[1], m(c1[0]) - m(c0[0]), m(c1[1]) - m(c0[1]), m(mid[0]) - m(c1[0]), m(mid[1]) - m(c1[1]), m(nc0[0]) - m(mid[0]), m(nc0[1]) - m(mid[1]), m(nc1[0]) - m(nc0[0]), m(nc1[1]) - m(nc0[1])].iter().for_each(|v| add_number2(g, *v, r));
            if c[1] == m(end[1]) {
                add_number2(g, m(end[0]) - m(nc1[0]), r);
            } else {
                add_number2(g, m(end[1]) - m(nc1[1]), r);
            }
            g.extend([12, 37]);
        }
        self.hdb.current = [rint(32768.0 * end[0]) / 32768.0, rint(32768.0 * end[1]) / 32768.0];
    }

    /// CvtPsSplineSet2: the sets are in FontForge's own direction.
    fn splinesets(&mut self, sets: &[Ss]) {
        let mut unhinted = true;
        for orig in sets {
            let mut spl = orig.ps_approx();
            spl.reverse();
            if spl.pts.is_empty() {
                continue;
            }
            if spl.pts[0].flexx || spl.pts[0].flexy {
                if spl.closed && spl.pts.len() > 1 && (spl.pts[0].hintmask.is_none() || spl.pts[1].hintmask.is_some()) {
                    spl.pts.rotate_left(1);
                    spl.lin.rotate_left(1);
                }
                if spl.pts[0].flexx || spl.pts[0].flexy {
                    spl.pts[0].flexx = false;
                    spl.pts[0].flexy = false;
                }
            }
            if unhinted && self.hdb.cnt > 0 && spl.pts[0].hintmask.is_some() {
                self.hdb.mask[0] = !spl.pts[0].hintmask.unwrap()[0];
                unhinted = false;
            }
            let first_pt = spl.pts[0].clone();
            self.moveto(&first_pt);
            let mut first: Option<usize> = None;
            let mut spline = if spl.nspl() > 0 { Some(0) } else { None };
            while let Some(s) = spline {
                if first == Some(s) {
                    break;
                }
                if first.is_none() {
                    first = Some(s);
                } else if spl.to(s) == 0 && spl.closed {
                    self.hdb.skiphm = true;
                }
                let to = spl.to(s);
                if spl.pts[to].flexx || spl.pts[to].flexy {
                    self.flexto(&spl, s);
                    spline = spl.next(s).and_then(|n| spl.next(n));
                } else if spl.lin[s] && to == 0 && spl.closed {
                    break;
                } else if spl.lin[s] {
                    spline = self.lineto(&spl, s, first.unwrap());
                } else {
                    spline = self.curveto(&spl, s, first.unwrap());
                }
            }
            self.hdb.skiphm = false;
        }
    }
}

/// DumpHints.
fn dump_hints(gb: &mut Vec<u8>, sc: &Sc, horizontal: bool, oper: i32, midoper: u8, round: bool) {
    let stems = sc.stems(horizontal);
    if stems.is_empty() {
        return;
    }
    let mut last = 0.0;
    let mut cnt = 0;
    for (i, h) in stems.iter().enumerate() {
        if sc.hintnumber(horizontal, i) == -1 {
            break;
        }
        if cnt > 24 - 2 {
            gb.push(midoper);
            cnt = 0;
        }
        let mut cur = myround2(h.start, round) + myround2(h.width, round);
        if h.width < 0.0 {
            add_number2(gb, cur - last, round);
            add_number2(gb, -myround2(h.width, round), round);
            cur -= myround2(h.width, round);
        } else if h.ghost {
            if h.width == 20.0 {
                add_number2(gb, myround2(h.start, round) - last + 20.0, round);
                add_number2(gb, -20.0, round);
                cur = myround2(h.start, round);
            } else {
                add_number2(gb, myround2(h.start + 21.0, round) - last, round);
                add_number2(gb, -21.0, round);
                cur = myround2(h.start + 21.0, round) - 21.0;
            }
        } else {
            add_number2(gb, myround2(h.start, round) - last, round);
            add_number2(gb, myround2(h.width, round), round);
        }
        last = cur;
        cnt += 1;
    }
    if oper != -1 {
        gb.push(oper as u8);
    }
}

/// RSC2PS2.
fn rsc2ps2(g: &mut Gen, scs: &mut Vec<Sc>, base: usize, rsc: usize, trans: P) {
    let stationary = trans[0] == 0.0 && trans[1] == 0.0;
    let wasntconflicted = g.hdb.noconflicts;
    let mut unsafe_ref: Option<usize> = None;
    let mut allwithouthints = true;
    for ri in 0..scs[rsc].refs.len() {
        let rs = scs[rsc].refs[ri].sc;
        if needs_subs_pts(&scs[rs]) {
            figure_hint_masks(&mut scs[rs]);
        }
        let r = &scs[rsc].refs[ri];
        if !r.justtranslated() {
            continue;
        }
        let rsc_c = &scs[r.sc];
        if rsc_c.hconflicts || rsc_c.vconflicts {
            unsafe_ref = Some(ri);
        } else if !rsc_c.hstem.is_empty() || !rsc_c.vstem.is_empty() {
            allwithouthints = false;
        }
    }
    if !stationary {
        allwithouthints = false;
    }
    if allwithouthints && unsafe_ref.is_some_and(|u| g.hdb.cnt != scs[scs[rsc].refs[u].sc].hint_count()) {
        allwithouthints = false;
    }
    if let (Some(u), true) = (unsafe_ref, allwithouthints) {
        let r = scs[rsc].refs[u].clone();
        if r.transform[4] == 0.0 && r.transform[5] == 0.0 {
            rsc2ps2(g, scs, base, r.sc, trans);
        } else {
            unsafe_ref = None;
        }
    } else {
        unsafe_ref = None;
    }
    let temp = if base != rsc { copy_transformed(scs, rsc, &[1.0, 0.0, 0.0, 1.0, trans[0], trans[1]], &scs[base], false, 0) } else { scs[rsc].splines.clone() };
    g.splinesets(&temp);
    for ri in 0..scs[rsc].refs.len() {
        if Some(ri) == unsafe_ref {
            continue;
        }
        let r = scs[rsc].refs[ri].clone();
        let (rc_h, rc_v) = (scs[r.sc].hconflicts, scs[r.sc].vconflicts);
        if !r.justtranslated() {
            let t = &r.transform;
            if !rc_h && !rc_v && !g.hdb.noconflicts && t[1] == 0.0 && t[2] == 0.0 && t[0] > 0.0 && t[3] > 0.0 {
                set_transformed_hint_mask(g, &scs[base], &r, &scs[r.sc], trans);
            }
            if !g.hdb.donefirsthm {
                dummy_hintmask(g);
            }
            let mut tt = r.transform;
            tt[4] += trans[0];
            tt[5] += trans[1];
            let temp = copy_transformed(scs, r.sc, &tt, &scs[base], true, 0);
            g.splinesets(&temp);
        } else {
            let subtrans = [trans[0] + r.transform[4], trans[1] + r.transform[5]];
            if !g.hdb.noconflicts && !rc_h && !rc_v {
                set_transformed_hint_mask(g, &scs[base], &r, &scs[r.sc], trans);
                g.hdb.noconflicts = true;
            }
            rsc2ps2(g, scs, base, r.sc, subtrans);
            g.hdb.noconflicts = wasntconflicted;
        }
    }
}

fn dummy_hintmask(g: &mut Gen) {
    if g.hdb.cnt != 0 {
        g.gi.break_subr(&mut g.gb);
        g.hdb.donefirsthm = true;
        add_mask2(&mut g.gb, &[0; 12], g.hdb.cnt, 19);
    }
}

fn set_transformed_hint_mask(g: &mut Gen, base: &Sc, r: &Ref, rsc: &Sc, trans: P) {
    if let Some(hm) = hint_mask_from_ref(r, rsc, trans, base) {
        g.gi.break_subr(&mut g.gb);
        g.hdb.donefirsthm = true;
        add_mask2(&mut g.gb, &hm, g.hdb.cnt, 19);
    } else if !g.hdb.donefirsthm {
        dummy_hintmask(g);
    }
}

/// SplineChar2PS2: the glyph's pieces go into `gi`.
fn splinechar2ps2(scs: &mut Vec<Sc>, i: usize, nomwid: i32, defwid: i32, round: bool, gi: &mut GlyphInfo) {
    if needs_subs_pts(&scs[i]) {
        figure_hint_masks(&mut scs[i]);
    }
    // A glyph without conflicts writes no hint mask at its start.
    let mut hm = None;
    if !scs[i].splines.is_empty() && !scs[i].vconflicts && !scs[i].hconflicts {
        hm = scs[i].splines[0].pts[0].hintmask.take();
    }
    let sc = scs[i].clone();
    let mut gb = Vec::new();
    if sc.width != defwid {
        add_number2(&mut gb, (sc.width - nomwid) as f64, round);
    }
    gi.bcnt = -1;
    let conflicts = sc.hconflicts || sc.vconflicts;
    let hdb = HintDb { mask: [0; 12], cnt: sc.hint_count(), noconflicts: !conflicts, skiphm: false, donefirsthm: false, current: [0.0, 0.0] };
    dump_hints(&mut gb, &sc, true, if conflicts { 18 } else { 1 }, if conflicts { 18 } else { 1 }, round);
    dump_hints(&mut gb, &sc, false, if conflicts { -1 } else { 3 }, if conflicts { 23 } else { 3 }, round);
    sc.countermasks.iter().for_each(|m| add_mask2(&mut gb, m, hdb.cnt, 20));
    let mut g = Gen { gi, gb, hdb, round };
    rsc2ps2(&mut g, scs, i, i, [0.0, 0.0]);
    let Gen { gi, mut gb, .. } = g;
    if gi.bcnt == -1 {
        gi.bcnt = 0;
        gi.start_next(&mut gb);
    }
    gi.break_subr(&mut gb);
    let n = gi.bcnt.max(0) as usize;
    let bits: Vec<Bits> = gi.bits.drain(..n.min(gi.bits.len())).collect();
    gi.glyph_bits.push(bits);
    gi.bits.clear();
    gi.bcnt = 0;
    if let Some(m) = hm {
        scs[i].splines[0].pts[0].hintmask = Some(m);
    }
}

/// The 2-to-8 byte encoding of a subroutine number before its call.
fn subr_number(out: &mut Vec<u8>, si: i32) {
    if (-107..=107).contains(&si) {
        out.push((si + 139) as u8);
    } else if si > 0 && si <= 1131 {
        let v = si - 108;
        out.extend([((v >> 8) + 247) as u8, (v & 0xff) as u8]);
    } else if (-1131..0).contains(&si) {
        let v = -si - 108;
        out.extend([((v >> 8) + 251) as u8, (v & 0xff) as u8]);
    } else if (-32768..=32767).contains(&si) {
        out.extend([28, ((si >> 8) & 0xff) as u8, (si & 0xff) as u8]);
    } else {
        let v = si.wrapping_mul(65536 / 64);
        out.push(255);
        out.extend(v.to_be_bytes());
        out.extend([64 + 139, 0x0c, 0x18]);
    }
}

fn bias(n: usize) -> i32 {
    if n < 1240 {
        107
    } else if n < 33900 {
        1131
    } else {
        32768
    }
}

/// Type2NotDefSplines: FontForge's box for a missing `.notdef`.
fn notdef_glyph(width: i32, ascent: i32, descent: i32) -> Sc {
    let stem = ((ascent + descent) / 20) as f64;
    let ymax = (2 * ascent / 3) as f64;
    let w = width as f64;
    let set = |pts: &[P]| {
        let mut s = Ss { pts: pts.iter().map(|p| Sp::at(*p)).collect(), closed: true, order2: false, lin: Vec::new() };
        s.refigure();
        s
    };
    let st = |start: f64| Stem { start, width: stem, ghost: false, r#where: Vec::new(), hasconflicts: false };
    Sc {
        name: ".notdef".into(),
        unicode: -1,
        width,
        hstem: vec![st(0.0), st(ymax - stem)],
        vstem: vec![st(stem), st(w - 2.0 * stem)],
        dstem: Vec::new(),
        hconflicts: false,
        vconflicts: false,
        countermasks: Vec::new(),
        splines: vec![set(&[[stem, 0.0], [stem, ymax], [w - stem, ymax], [w - stem, 0.0]]), set(&[[2.0 * stem, stem], [w - 2.0 * stem, stem], [w - 2.0 * stem, ymax - stem], [2.0 * stem, ymax - stem]])],
        refs: Vec::new(),
        worth: true,
        fd: 0,
        anyflexes: false,
    }
}

/// The charstrings of one font, with their local (and, CID-keyed, global)
/// subroutines.
pub(crate) struct Type2 {
    pub chars: Vec<Vec<u8>>,
    pub subrs: Vec<Vec<Vec<u8>>>,
    pub gsubrs: Vec<Vec<u8>>,
}

/// SplineFont2ChrsSubrs2 (`fds` of one entry) and CID2ChrsSubrs2: `glyphs`
/// lists, in output order, each glyph index and its font dict (`None` is
/// the `.notdef` FontForge makes up).
pub(crate) fn type2(scs: &mut Vec<Sc>, glyphs: &[(Option<usize>, usize)], widths: &[(i32, i32)], notdef: (i32, i32, i32), round: bool, cid: bool) -> Type2 {
    let mut gi = GlyphInfo::default();
    glyphs.iter().for_each(|&(g, fd)| {
        gi.active_fd = fd as i32;
        let (nomwid, defwid) = widths[fd];
        match g {
            Some(i) => splinechar2ps2(scs, i, nomwid, defwid, round, &mut gi),
            None => {
                scs.push(notdef_glyph(notdef.0, notdef.1, notdef.2));
                let i = scs.len() - 1;
                splinechar2ps2(scs, i, nomwid, defwid, round, &mut gi);
                scs.pop();
            }
        }
    });
    let nfd = widths.len();
    let mut counts = vec![0i32; nfd + 1];
    gi.psubrs.iter_mut().for_each(|p| {
        let (c, l) = (p.cnt, p.data.len());
        p.idx = -1;
        if c * l > c * 4 + l + 1 {
            let slot = if cid { (p.fd + 1) as usize } else { 1 };
            p.idx = counts[slot];
            counts[slot] += 1;
        }
    });
    let mut subrs: Vec<Vec<Vec<u8>>> = (0..nfd).map(|f| vec![Vec::new(); counts[if cid { f + 1 } else { 1 }] as usize]).collect();
    let mut gsubrs: Vec<Vec<u8>> = vec![Vec::new(); counts[0] as usize];
    gi.psubrs.iter().filter(|p| p.idx != -1).for_each(|p| {
        let mut d = p.data.clone();
        d.push(11);
        if cid && p.fd == -1 {
            gsubrs[p.idx as usize] = d;
        } else {
            let f = if cid { p.fd as usize } else { 0 };
            subrs[f][p.idx as usize] = d;
        }
    });
    let biases: Vec<i32> = subrs.iter().map(|s| bias(s.len())).collect();
    let gbias = bias(gsubrs.len());
    let chars = gi
        .glyph_bits
        .iter()
        .map(|bits| {
            let mut out = Vec::new();
            bits.iter().for_each(|b| {
                out.extend(&b.data);
                let Some(p) = usize::try_from(b.psub).ok().map(|i| &gi.psubrs[i]) else { return };
                if p.idx == -1 {
                    out.extend(&p.data);
                } else if cid && p.fd == -1 {
                    subr_number(&mut out, p.idx - gbias);
                    out.push(29);
                } else {
                    let f = if cid { p.fd as usize } else { 0 };
                    subr_number(&mut out, p.idx - biases[f]);
                    out.push(10);
                }
            });
            out.push(14);
            out
        })
        .collect();
    scs.iter().for_each(store_masks);
    Type2 { chars, subrs, gsubrs }
}

// ------------------------------------------------------------ font-wide values

/// SFFigureDefWidth: the commonest width and the nominal width that puts
/// the most widths within one byte of it.
pub(crate) fn figure_def_width(scs: &[Sc]) -> (i32, i32) {
    // FontForge compares against 0x8000000, so its "all the same" case
    // never happens.
    let worth: Vec<i32> = scs.iter().filter(|s| s.worth).map(|s| s.width).collect();
    let mut maxw = worth.iter().copied().max().unwrap_or(0).max(0);
    maxw += 1;
    let maxw = maxw as usize;
    let mut widths = vec![0u32; maxw];
    let mut cumwid = vec![0u32; maxw];
    let (mut defwid, mut cnt) = (0i32, 0u32);
    worth.iter().filter(|w| **w >= 0 && (**w as usize) < maxw).for_each(|&w| {
        widths[w as usize] += 1;
        if widths[w as usize] > cnt {
            defwid = w;
            cnt = widths[w as usize];
        }
    });
    widths[defwid as usize] = 0;
    for i in 0..maxw as i64 {
        for j in -107i64..=107 {
            if i + j >= 0 && i + j < maxw as i64 {
                cumwid[i as usize] += widths[(i + j) as usize];
            }
        }
    }
    let (mut c, mut nomwid) = (0u32, 0i32);
    (0..maxw).for_each(|i| {
        if c < cumwid[i] {
            c = cumwid[i];
            nomwid = i as i32;
        }
    });
    (nomwid, defwid)
}

/// IsFlexSmooth.
fn is_flex_smooth(ss: &Ss, p: usize) -> bool {
    if ss.nonextcp(p) || ss.noprevcp(p) {
        return false;
    }
    let sp = &ss.pts[p];
    let n = [sp.nextcp[0] - sp.me[0], sp.nextcp[1] - sp.me[1]];
    let pv = [sp.me[0] - sp.prevcp[0], sp.me[1] - sp.prevcp[1]];
    let same = n[0] * pv[0] + n[1] * pv[1];
    if same <= 0.0 {
        return false;
    }
    let normal = (n[0] * pv[1] - n[1] * pv[0]).abs();
    same >= 16.0 * normal
}

/// _SplineCharIsFlexible: marks flex points, returns the deepest flex.
/// Each glyph's flex flags as the last PostScript output left them, by
/// font and glyph. FontForge keeps `flexx`/`flexy` on its SplinePoints,
/// and the flex test reads the previous point's flags before it has
/// looked at it again, so one output's flags shape the next.
static FLEX_STATE: std::sync::Mutex<Option<HashMap<(String, String), (bool, Vec<Vec<(bool, bool)>>)>>> = std::sync::Mutex::new(None);

thread_local! {
    /// The font `build` last read, naming its flex state.
    static FONT_KEY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn flex_key(sc: &Sc) -> (String, String) {
    (FONT_KEY.with(|k| k.borrow().clone()), sc.name.clone())
}

fn load_flex(sc: &mut Sc) {
    let key = flex_key(sc);
    let state = FLEX_STATE.lock().unwrap();
    let Some((any, saved)) = state.as_ref().and_then(|m| m.get(&key)) else { return };
    if saved.len() != sc.splines.len() || saved.iter().zip(&sc.splines).any(|(f, s)| f.len() != s.pts.len()) {
        return;
    }
    sc.anyflexes = *any;
    sc.splines.iter_mut().zip(saved).for_each(|(s, f)| s.pts.iter_mut().zip(f).for_each(|(p, &(x, y))| (p.flexx, p.flexy) = (x, y)));
}

fn store_flex(sc: &Sc) {
    let key = flex_key(sc);
    let flags = sc.splines.iter().map(|s| s.pts.iter().map(|p| (p.flexx, p.flexy)).collect()).collect();
    FLEX_STATE.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, (sc.anyflexes, flags));
}

/// Hint masks FontForge figured during an output stay on its points and
/// RefChars, and counter masks on the glyph: the next output (and a
/// save) finds them there. Per font and glyph: point masks of the
/// glyph's own splines and of each reference's copy, and counter masks.
type MaskState = (Vec<Vec<Option<HintMask>>>, Vec<Vec<Vec<Option<HintMask>>>>, Vec<HintMask>);
static MASK_STATE: std::sync::Mutex<Option<HashMap<(String, String), MaskState>>> = std::sync::Mutex::new(None);

fn store_masks(sc: &Sc) {
    let own = sc.splines.iter().map(|s| s.pts.iter().map(|p| p.hintmask).collect()).collect();
    let refs = sc.refs.iter().map(|r| r.splines.iter().map(|s| s.pts.iter().map(|p| p.hintmask).collect()).collect()).collect();
    MASK_STATE.lock().unwrap().get_or_insert_with(HashMap::new).insert(flex_key(sc), (own, refs, sc.countermasks.clone()));
}

fn load_masks(sc: &mut Sc) {
    // Masks the glyph carries from its source stay.
    if sc.splines.iter().flat_map(|s| &s.pts).any(|p| p.hintmask.is_some()) {
        return;
    }
    let state = MASK_STATE.lock().unwrap();
    let Some((own, refs, counters)) = state.as_ref().and_then(|m| m.get(&flex_key(sc))) else { return };
    let fits = |a: &Vec<Vec<Option<HintMask>>>, b: &[Ss]| a.len() == b.len() && a.iter().zip(b).all(|(m, s)| m.len() == s.pts.len());
    if !fits(own, &sc.splines) || refs.len() != sc.refs.len() || refs.iter().zip(&sc.refs).any(|(m, r)| !fits(m, &r.splines)) {
        return;
    }
    sc.splines.iter_mut().zip(own).for_each(|(s, m)| s.pts.iter_mut().zip(m).for_each(|(p, &h)| p.hintmask = h));
    sc.refs.iter_mut().zip(refs).for_each(|(r, rm)| r.splines.iter_mut().zip(rm).for_each(|(s, m)| s.pts.iter_mut().zip(m).for_each(|(p, &h)| p.hintmask = h)));
    if sc.countermasks.is_empty() {
        sc.countermasks = counters.clone();
    }
}

fn char_is_flexible(sc: &mut Sc, blueshift: i32) -> i32 {
    load_flex(sc);
    char_is_flexible_inner(sc, blueshift)
}

fn char_is_flexible_inner(sc: &mut Sc, blueshift: i32) -> i32 {
    let mut max = 0;
    let bs = blueshift as f64;
    for ss in sc.splines.iter_mut() {
        if !ss.closed {
            ss.pts.iter_mut().for_each(|p| {
                p.flexx = false;
                p.flexy = false;
            });
            continue;
        }
        let n = ss.pts.len();
        let mut p = 0;
        loop {
            let (np, pp) = ((p + 1) % n, (p + n - 1) % n);
            if !ss.pts[pp].flexx && !ss.pts[pp].flexy {
                ss.pts[p].flexx = false;
                ss.pts[p].flexy = false;
                let mut val = 0.0;
                let (sp, npt, ppt) = (ss.pts[p].clone(), ss.pts[np].clone(), ss.pts[pp].clone());
                let (pp_smooth, np_smooth) = (is_flex_smooth(ss, pp), is_flex_smooth(ss, np));
                for k in 0..2 {
                    if real_near(sp.nextcp[k], sp.me[k]) && real_near(sp.prevcp[k], sp.me[k]) && real_near(npt.me[k], ppt.me[k]) && !real_near(npt.me[k], sp.me[k]) && (!pp_smooth || real_near(ppt.nextcp[k], ppt.me[k])) && (!np_smooth || real_near(npt.prevcp[k], npt.me[k])) && npt.me[k] - sp.me[k] < bs && npt.me[k] - sp.me[k] > -bs {
                        // FontForge tests the previous point's prevcp in x
                        // and its nextcp in y.
                        let ppo = if k == 0 { ppt.prevcp[k] } else { ppt.nextcp[k] };
                        if (npt.me[k] > sp.me[k] && npt.prevcp[k] <= npt.me[k] && npt.prevcp[k] >= sp.me[k] && ppt.nextcp[k] <= ppt.me[k] && ppo >= sp.me[k]) || (npt.me[k] < sp.me[k] && npt.prevcp[k] >= npt.me[k] && npt.prevcp[k] <= sp.me[k] && ppt.nextcp[k] >= ppt.me[k] && ppo <= sp.me[k]) {
                            if k == 0 {
                                ss.pts[p].flexx = true;
                            } else {
                                ss.pts[p].flexy = true;
                            }
                            val = npt.me[k] - sp.me[k];
                        }
                    }
                }
                let v = (val as i32).abs();
                if v > max {
                    max = v;
                }
            }
            p = np;
            if p == 0 {
                break;
            }
        }
    }
    sc.anyflexes = max > 0;
    max
}

/// SplineFontIsFlexible: marks flex points in every glyph and returns the
/// value FontForge writes as BlueShift when the font has none.
pub(crate) fn font_is_flexible(scs: &mut [Sc], private: &[(String, String)], noflex: bool) -> i32 {
    if noflex {
        scs.iter_mut().for_each(|sc| {
            sc.splines.iter_mut().for_each(|s| s.pts.iter_mut().for_each(|p| (p.flexx, p.flexy) = (false, false)));
            store_flex(sc);
        });
        return 0;
    }
    let get = |k: &str| private.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let blueshift = match get("BlueShift") {
        Some(v) => strtol(v).min(21) as i32,
        None if get("BlueValues").is_some() => 7,
        None => 21,
    };
    let mut max = 0;
    (0..scs.len()).for_each(|i| max = max.max(char_is_flexible(&mut scs[i], blueshift)));
    // Dependents of flexed glyphs are flexed too.
    loop {
        let mut changed = false;
        for i in 0..scs.len() {
            if !scs[i].anyflexes && scs[i].refs.iter().any(|r| scs[r.sc].anyflexes) {
                scs[i].anyflexes = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    scs.iter().for_each(store_flex);
    max
}

pub(crate) fn strtol(s: &str) -> i64 {
    let t = s.trim_start();
    let end = t.char_indices().find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+')))).map_or(t.len(), |(i, _)| i);
    t[..end].parse().unwrap_or(0)
}

pub(crate) fn strtod(s: &str) -> (f64, usize) {
    let t = s.trim_start();
    let skip = s.len() - t.len();
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
        i += 1;
    }
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'-' || b[j] == b'+') {
            j += 1;
        }
        if j < b.len() && b[j].is_ascii_digit() {
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            i = j;
        }
    }
    match t[..i].parse::<f64>() {
        Ok(v) => (v, skip + i),
        Err(_) => (0.0, 0),
    }
}

/// FigureStems (FindHStems / FindVStems): up to 12 common stem widths
/// and how much each is used.
pub(crate) fn figure_stems(scs: &[Sc], horizontal: bool) -> ([f64; 12], [f64; 12]) {
    let mut stemwidths = vec![0.0f64; 2000];
    let (mut smax, mut smin) = (0usize, 2000usize);
    scs.iter().for_each(|sc| {
        sc.stems(horizontal).iter().filter(|t| !t.ghost).for_each(|t| {
            let j = (t.width as i32).abs();
            if j < 2000 {
                let mut len: i32 = 0;
                t.r#where.iter().for_each(|&(b, e)| len = (len as f64 + (e - b)) as i32);
                if len == 0 {
                    len = 100;
                }
                stemwidths[j as usize] += len as f64;
                smax = smax.max(j as usize);
                smin = smin.min(j as usize);
            }
        });
    });
    let count = |sw: &[f64]| (smin..=smax).filter(|&i| i < 2000 && sw[i] != 0.0).count();
    let mut cnt = if smin <= smax { count(&stemwidths) } else { 0 };
    if cnt > 12 {
        let windsize = 3i64;
        for i in smin..=smax {
            if stemwidths[i] == 0.0 {
                continue;
            }
            let mut j = (i as i64 - windsize).max(0) as usize;
            while j < smax && j as i64 <= i as i64 + windsize {
                if stemwidths[i] < stemwidths[j] {
                    break;
                }
                j += 1;
            }
            if j == smax || j as i64 > i as i64 + windsize {
                let mut j = (i as i64 - windsize).max(0) as usize;
                while j < smax && j as i64 <= i as i64 + windsize {
                    if j != i {
                        stemwidths[i] += stemwidths[j];
                        stemwidths[j] = 0.0;
                    }
                    j += 1;
                }
            }
        }
        let mut i = smin;
        while i <= smax {
            if i < smax && stemwidths[i] != 0.0 && stemwidths[i + 1] != 0.0 {
                if stemwidths[i] > stemwidths[i + 1] {
                    stemwidths[i] += stemwidths[i + 1];
                    stemwidths[i + 1] = 0.0;
                } else {
                    if i + 2 <= smax && stemwidths[i + 2] != 0.0 && stemwidths[i + 2] < stemwidths[i + 1] {
                        stemwidths[i + 1] += stemwidths[i + 2];
                        stemwidths[i + 2] = 0.0;
                    }
                    stemwidths[i + 1] += stemwidths[i];
                    stemwidths[i] = 0.0;
                    i += 1;
                }
            }
            i += 1;
        }
        cnt = count(&stemwidths);
    }
    let (mut snaps, mut cnts) = ([0.0f64; 12], [0.0f64; 12]);
    if cnt <= 12 {
        let mut c = 0;
        if smin <= smax {
            (smin..=smax).filter(|&i| stemwidths[i] != 0.0).for_each(|i| {
                snaps[c] = i as f64;
                cnts[c] = stemwidths[i];
                c += 1;
            });
        }
    } else {
        let mut firstbiggest = 0.0;
        let mut c = 0;
        while c < 12 {
            let (mut biggesti, mut biggest) = (0usize, 0.0f64);
            (smin..=smax).for_each(|i| {
                if stemwidths[i] > biggest {
                    biggest = stemwidths[i];
                    biggesti = i;
                }
            });
            if biggest < firstbiggest / 6.0 {
                break;
            }
            let j = (0..c).find(|&j| snaps[j] > biggesti as f64).unwrap_or(c);
            for k in (j..c).rev() {
                snaps[k + 1] = snaps[k];
                cnts[k + 1] = cnts[k];
            }
            snaps[j] = biggesti as f64;
            cnts[j] = biggest;
            stemwidths[biggesti] = 0.0;
            if firstbiggest == 0.0 {
                firstbiggest = biggest;
            }
            c += 1;
        }
    }
    (snaps, cnts)
}

/// FontForge's `isalnum`, `isdigit` and `isupper` on code points.
fn u_isalnum(c: i32) -> bool {
    char::from_u32(c as u32).is_some_and(char::is_alphanumeric)
}
fn u_isdigit(c: i32) -> bool {
    (b'0' as i32..=b'9' as i32).contains(&c)
}
fn u_isupper(c: i32) -> bool {
    char::from_u32(c as u32).is_some_and(char::is_uppercase)
}

/// `unialt(enc)` names more than one character.
fn has_alt(c: i32) -> bool {
    char::from_u32(c as u32).is_some_and(|ch| {
        let s = ch.to_string();
        icu_normalizer::DecomposingNormalizerBorrowed::new_nfkd().normalize(&s).chars().count() > 1
    })
}

/// FindBlues: zones from the bounds of the Latin, Greek and Cyrillic
/// letters and digits.
pub(crate) fn find_blues(scs: &[Sc]) -> ([f64; 14], [f64; 10]) {
    let (mut caph, mut xh, mut ascenth, mut digith, mut descenth, mut base, mut otherdigits) = ([0.0f64; 5], [0.0f64; 5], [0.0f64; 5], [0.0f64; 5], [0.0f64; 5], [0.0f64; 5], [0.0f64; 5]);
    let wanted = |enc: i32| u_isalnum(enc) && ((32..128).contains(&enc) || enc == 0xfe || enc == 0xf0 || enc == 0xdf || enc == 0x131 || (0x391..=0x3f3).contains(&enc) || (0x400..=0x4e9).contains(&enc));
    let add = |a: &mut [f64; 5], v: f64| {
        a[0] += v;
        a[1] += v * v;
        a[2] += 1.0;
    };
    scs.iter().filter(|sc| !sc.splines.is_empty()).for_each(|sc| {
        let enc = sc.unicode;
        if !wanted(enc) || has_alt(enc) {
            return;
        }
        let b = char_bounds(sc);
        if b.miny == 0.0 && b.maxy == 0.0 {
            return;
        }
        let ch = |c: char| enc == c as i32;
        if ch('g') || ch('j') || ch('p') || ch('q') || ch('y') || [0xfe, 0x3c1, 0x3c6, 0x3c7, 0x3c8, 0x440, 0x443, 0x444].contains(&enc) {
            add(&mut descenth, b.miny);
        } else if "xroeschklmn".chars().any(ch) || [0x3b5, 0x3b9, 0x3ba, 0x3bf, 0x3c3, 0x3c5, 0x430, 0x432, 0x433, 0x435, 0x436, 0x438, 0x43a, 0x43d, 0x43e, 0x441, 0x445, 0x447, 0x448, 0x44f].contains(&enc) {
            add(&mut base, b.miny);
        }
        if ch('6') || ch('8') {
            add(&mut digith, b.maxy);
        } else if u_isdigit(enc) {
            add(&mut otherdigits, b.maxy);
        } else if u_isupper(enc) && enc != 0x462 && enc != 0x490 {
            add(&mut caph, b.maxy);
        } else if "bdfhkl".chars().any(ch) || [0xf0, 0xfe, 0xdf, 0x3b2, 0x3b6, 0x3b8, 0x3bb, 0x3be, 0x431].contains(&enc) {
            add(&mut ascenth, b.maxy);
        } else if XH_CHARS.contains(&enc) || "ceosuvwxyz".chars().any(ch) {
            add(&mut xh, b.maxy);
        }
    });
    if otherdigits[2] > 0.0 && digith[2] > 0.0 && otherdigits[0] / otherdigits[2] >= 0.95 * digith[0] / digith[2] {
        digith[0] += otherdigits[0];
        digith[1] += otherdigits[1];
        digith[2] += otherdigits[2];
    }
    [&mut xh, &mut ascenth, &mut caph, &mut digith, &mut base, &mut descenth].into_iter().for_each(|a| {
        if a[2] > 1.0 {
            a[1] = ((a[1] - a[0] * a[0] / a[2]) / (a[2] - 1.0)).sqrt();
            a[0] /= a[2];
        }
    });
    if base[0] + base[1] < 0.0 {
        base[1] = -base[0];
    }
    [&mut caph, &mut xh, &mut ascenth, &mut digith, &mut descenth, &mut base].into_iter().for_each(|a| {
        a[3] = 0.0;
        a[4] = 0.0;
    });
    let add_blue = |val: f64, a: &mut [f64; 5], force: bool| {
        let val = rint(val);
        if !force && (val < a[0] - a[1] || val > a[0] + a[1]) {
            return;
        }
        if a[3] == 0.0 && a[4] == 0.0 {
            a[3] = val;
            a[4] = val;
        } else if val > a[4] {
            a[4] = val;
        } else if val < a[3] {
            a[3] = val;
        }
    };
    scs.iter().for_each(|sc| {
        let enc = sc.unicode;
        if !wanted(enc) || has_alt(enc) {
            return;
        }
        let b = char_bounds(sc);
        if b.miny == 0.0 && b.maxy == 0.0 {
            return;
        }
        let ch = |c: char| enc == c as i32;
        if ch('g') || ch('j') || ch('p') || ch('q') || ch('y') || [0xfe, 0x3c6, 0x3c8, 0x440, 0x443, 0x444].contains(&enc) {
            add_blue(b.miny, &mut descenth, false);
        } else {
            add_blue(b.miny, &mut base, ch('O') || ch('o'));
        }
        if u_isdigit(enc) {
            add_blue(b.maxy, &mut digith, false);
        } else if u_isupper(enc) {
            add_blue(b.maxy, &mut caph, ch('O'));
        } else if "bdfhklt".chars().any(ch) || [0xf0, 0xfe, 0xdf, 0x3b2, 0x3b6, 0x3b8, 0x3bb, 0x3be, 0x431].contains(&enc) {
            add_blue(b.maxy, &mut ascenth, false);
        } else if XH_CHARS.contains(&enc) || "ceosuvwxyz".chars().any(ch) {
            add_blue(b.maxy, &mut xh, ch('o') || ch('x'));
        }
    });
    let merge = |z1: &mut [f64; 5], z2: &mut [f64; 5]| {
        if z1[2] != 0.0 && z2[2] != 0.0 && ((z1[4] + 3.0 > z2[3] && z1[3] <= z2[3]) || (z2[4] + 3.0 > z1[3] && z2[3] <= z1[3])) {
            if (z2[0] < z1[0] - z1[1] || z2[0] > z1[0] + z1[1]) && (z1[0] < z2[0] - z2[1] || z1[0] > z2[0] + z2[1]) {
            } else {
                if z1[0] < z2[0] {
                    z2[0] = z1[0];
                }
                if z1[1] > z2[1] {
                    z2[1] = z1[1];
                }
            }
            z1[2] = 0.0;
        }
    };
    merge(&mut descenth, &mut base);
    merge(&mut xh, &mut base);
    merge(&mut ascenth, &mut caph);
    merge(&mut digith, &mut caph);
    merge(&mut xh, &mut caph);
    merge(&mut ascenth, &mut digith);
    merge(&mut xh, &mut digith);
    let (mut blues, mut other) = ([0.0f64; 14], [0.0f64; 10]);
    if descenth[2] != 0.0 {
        other[0] = descenth[3];
        other[1] = descenth[4];
    }
    let mut i = 0;
    if base[2] == 0.0 && (xh[2] != 0.0 || ascenth[2] != 0.0 || caph[2] != 0.0 || digith[2] != 0.0) {
        blues[0] = -20.0;
        blues[1] = 0.0;
        i = 2;
    } else if base[2] != 0.0 {
        blues[0] = base[3];
        blues[1] = base[4];
        i = 2;
    }
    [&xh, &caph, &digith, &ascenth].iter().filter(|z| z[2] != 0.0).for_each(|z| {
        blues[i] = z[3];
        blues[i + 1] = z[4];
        i += 2;
    });
    let mut j = 0;
    while j < i {
        let mut k = j + 2;
        while k < i {
            if blues[j] > blues[k] {
                blues.swap(j, k);
                blues.swap(j + 1, k + 1);
            }
            k += 2;
        }
        j += 2;
    }
    (blues, other)
}

const XH_CHARS: [i32; 36] = [0x3b5, 0x3b9, 0x3ba, 0x3bc, 0x3bd, 0x3bf, 0x3c0, 0x3c1, 0x3c5, 0x433, 0x435, 0x436, 0x438, 0x43b, 0x43d, 0x43e, 0x43f, 0x440, 0x441, 0x442, 0x443, 0x445, 0x446, 0x447, 0x448, 0x449, 0x44a, 0x44b, 0x44c, 0x44d, 0x44f, 0, 0, 0, 0, 0];

/// FindMaxDiffOfBlues.
fn max_diff_of_blues(text: &str, mut max: f64) -> f64 {
    let mut pt = text.trim_start_matches([' ', '[']);
    loop {
        let (p1, n1) = strtod(pt);
        if n1 == 0 {
            break;
        }
        pt = &pt[n1..];
        let (p2, n2) = strtod(pt);
        if n2 == 0 {
            break;
        }
        if p2 - p1 > max {
            max = p2 - p1;
        }
        pt = &pt[n2..];
    }
    max
}

/// BlueScaleFigure: -1 when FontForge writes none.
pub(crate) fn blue_scale_figure(private: &[(String, String)], blues: Option<&[f64; 14]>, other: Option<&[f64; 10]>) -> f64 {
    let get = |k: &str| private.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if get("BlueScale").is_some() {
        return -1.0;
    }
    let mut max = 0.0;
    if let Some(p) = get("BlueValues") {
        max = max_diff_of_blues(p, max);
    } else if let Some(b) = blues {
        let mut i = 0;
        while i < 14 && (b[i] != 0.0 || b.get(i + 1).is_some_and(|v| *v != 0.0)) {
            if b[i + 1] - b[i] >= max {
                max = b[i + 1] - b[i];
            }
            i += 2;
        }
    }
    if let Some(p) = get("FamilyBlues") {
        max = max_diff_of_blues(p, max);
    }
    if let Some(p) = get("OtherBlues") {
        max = max_diff_of_blues(p, max);
    } else if let Some(o) = other {
        let mut i = 0;
        while i < 10 && (o[i] != 0.0 || o.get(i + 1).is_some_and(|v| *v != 0.0)) {
            if o[i + 1] - o[i] >= max {
                max = o[i + 1] - o[i];
            }
            i += 2;
        }
    }
    if let Some(p) = get("FamilyOtherBlues") {
        max = max_diff_of_blues(p, max);
    }
    if max <= 0.0 || 1.0 / max > 0.039625 {
        return -1.0;
    }
    rint(240.0 * 0.99 / max) / 240.0
}

/// Keeps an SFD's `DupEnc: slot orig` lines: further encoding slots of a
/// glyph (by its SFD position), which FontForge's map holds and output
/// glyph order follows.
pub fn stash_dupenc(font: &mut Font, lines: &[&str]) {
    let v: Vec<plist::Value> = lines
        .iter()
        .filter_map(|l| l.strip_prefix("DupEnc:"))
        .filter_map(|r| {
            let n: Vec<i64> = r.split_whitespace().filter_map(|t| t.parse().ok()).collect();
            (n.len() >= 2).then(|| plist::Value::Array(vec![plist::Value::Integer(n[0].into()), plist::Value::Integer(n[1].into())]))
        })
        .collect();
    if !v.is_empty() {
        font.extra.lib.insert(format!("{}dupenc", crate::ufo::ATTR_PREFIX), plist::Value::Array(v));
    }
}

/// The DupEnc slots: (slot, glyph index).
pub(crate) fn dup_slots(font: &Font) -> Vec<(usize, usize)> {
    font.extra.lib.get(&format!("{}dupenc", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_array).map_or(Vec::new(), |a| {
        a.iter()
            .filter_map(|e| {
                let e = e.as_array()?;
                Some((e.first()?.as_signed_integer()? as usize, e.get(1)?.as_signed_integer()? as usize))
            })
            .filter(|(_, g)| *g < font.glyphs.len())
            .collect()
    })
}

// ------------------------------------------------------------ Type 1 output

/// myround.
fn myround(pos: f64, round: bool) -> f64 {
    if round { rint(pos) } else { rint(pos * 1024.0) / 1024.0 }
}

/// AddNumber: integers, or a fraction of 64ths or 1024ths with `div`.
fn add_number1(gb: &mut Vec<u8>, pos: f64, round: bool) {
    let mut pos = pos;
    let mut dodiv = 0;
    if !round && pos != pos.floor() {
        if rint(pos * 64.0) / 64.0 == pos {
            pos *= 64.0;
            dodiv = 64;
        } else {
            pos *= 1024.0;
            dodiv = 1024;
        }
    }
    pos = rint(pos);
    if dodiv > 0 && pos.floor() / dodiv as f64 == (pos / dodiv as f64).floor() {
        pos = rint(pos / dodiv as f64);
        dodiv = 0;
    }
    let val = pos as i32;
    if (-107.0..=107.0).contains(&pos) {
        gb.push((val + 139) as u8);
    } else if (108.0..=1131.0).contains(&pos) {
        let v = val - 108;
        gb.extend([((v >> 8) + 247) as u8, (v & 0xff) as u8]);
    } else if (-1131.0..=-108.0).contains(&pos) {
        let v = -val - 108;
        gb.extend([((v >> 8) + 251) as u8, (v & 0xff) as u8]);
    } else {
        gb.push(255);
        gb.extend(val.to_be_bytes());
    }
    if dodiv != 0 {
        if dodiv < 107 {
            gb.push((dodiv + 139) as u8);
        } else {
            let d = dodiv - 108;
            gb.extend([((d >> 8) + 247) as u8, (d & 0xff) as u8]);
        }
        gb.extend([12, 12]);
    }
}

/// CvtPsHints (with CvtPsStem3) and CvtPsMasked: one direction's stems,
/// vertical ones from the side bearing.
fn cvt_ps_hints(gb: &mut Vec<u8>, sc: &Sc, horizontal: bool, round: bool, iscjk: bool, lsb: f64, mask: Option<&HintMask>) {
    let stems = sc.stems(horizontal);
    let off = if horizontal { 0.0 } else { lsb };
    if mask.is_none() && stems.len() == 3 && !iscjk && is_stem3(sc, horizontal) {
        let mut h: Vec<(f64, f64)> = stems.iter().map(|s| if s.width < 0.0 { (s.start + s.width, -s.width) } else { (s.start, s.width) }).collect();
        if h[0].0 > h[1].0 {
            h.swap(0, 1);
        }
        if h[0].0 > h[2].0 {
            h.swap(0, 2);
        }
        if h[1].0 > h[2].0 {
            h.swap(1, 2);
        }
        h.iter().for_each(|(s, w)| {
            add_number1(gb, s - off, round);
            add_number1(gb, *w, round);
        });
        gb.extend([12, if horizontal { 2 } else { 1 }]);
        return;
    }
    stems.iter().enumerate().for_each(|(i, s)| {
        if let Some(m) = mask
            && !bit(m, sc.hintnumber(horizontal, i))
        {
            return;
        }
        if s.ghost {
            add_number1(gb, s.start - off + s.width, round);
            add_number1(gb, -s.width, round);
        } else {
            add_number1(gb, s.start - off, round);
            add_number1(gb, s.width, round);
        }
        gb.push(if horizontal { 1 } else { 3 });
    });
}

/// CounterHints1: counter groups through OtherSubr 12 and 13.
fn counter_hints1(gb: &mut Vec<u8>, sc: &Sc, lsb: f64, round: bool) {
    if sc.countermasks.is_empty() {
        return;
    }
    let mut hints: Vec<f64> = vec![0.0];
    let mut figure = |horizontal: bool, offset: f64, hints: &mut Vec<f64>| {
        let base = hints.len() - 1;
        let mut cnt = 0;
        for m in &sc.countermasks {
            let sub = hints.len();
            let mut last = offset;
            sc.stems(horizontal).iter().enumerate().filter(|(i, _)| bit(m, sc.hintnumber(horizontal, *i))).for_each(|(_, h)| {
                hints.push(h.start - last);
                hints.push(h.width);
                last = h.start + h.width;
            });
            if hints.len() != sub {
                let n = hints.len();
                hints[n - 2] += hints[n - 1];
                hints[n - 1] = -hints[n - 1];
                cnt += 1;
            }
        }
        hints[base] = cnt as f64;
    };
    figure(true, 0.0, &mut hints);
    hints.push(0.0);
    figure(false, lsb, &mut hints);
    let pos = hints.len();
    if pos == 2 {
        return;
    }
    let mut i = pos;
    while i > 22 {
        (i - 22..i).for_each(|j| add_number1(gb, hints[j], round));
        add_number1(gb, 22.0, round);
        add_number1(gb, 12.0, round);
        gb.extend([12, 16]);
        i -= 22;
    }
    (0..i).for_each(|j| add_number1(gb, hints[j], round));
    add_number1(gb, i as f64, round);
    add_number1(gb, 13.0, round);
    gb.extend([12, 16]);
}

struct Gen1<'a> {
    gi: &'a mut GlyphInfo,
    gb: Vec<u8>,
    subrs: &'a mut Vec<Vec<u8>>,
    sublist: Vec<(HintMask, usize)>,
    noconflicts: bool,
    cursub: i32,
    current: P,
    round: bool,
    iscjk: bool,
    lsb: f64,
}

impl Gen1<'_> {
    /// FindOrBuildHintSubr: this glyph's subroutine setting `mask`'s stems.
    fn hint_subr(&mut self, sc: &Sc, mask: &HintMask) -> usize {
        if let Some(&(_, s)) = self.sublist.iter().find(|(m, _)| m == mask) {
            return s;
        }
        let mut gb = Vec::new();
        cvt_ps_hints(&mut gb, sc, true, self.round, self.iscjk, self.lsb, sc.hconflicts.then_some(mask));
        cvt_ps_hints(&mut gb, sc, false, self.round, self.iscjk, self.lsb, sc.vconflicts.then_some(mask));
        gb.push(11);
        self.subrs.push(gb);
        let s = self.subrs.len() - 1;
        self.sublist.insert(0, (*mask, s));
        s
    }

    /// HintSetup.
    fn hint_setup(&mut self, sc: &Sc, mask: &Option<HintMask>, break_subr: bool) {
        let Some(m) = mask else { return };
        // HintSetup's empty-mask test reads `to->hintmask[i]`, a pointer to
        // a whole mask, so it never finds a mask empty: an all-zero mask
        // still calls a hint subr.
        if self.noconflicts || (sc.hstem.is_empty() && sc.vstem.is_empty()) {
            return;
        }
        let s = self.hint_subr(sc, m) as i32;
        if self.cursub == s {
            return;
        }
        if break_subr {
            self.gi.break_subr(&mut self.gb);
        }
        add_number1(&mut self.gb, s as f64, self.round);
        add_number1(&mut self.gb, 4.0, self.round);
        self.gb.push(10);
        self.cursub = s;
        if break_subr {
            self.gi.start_next(&mut self.gb);
        }
    }

    /// _moveto: a move or (`line`) a line to `to`.
    fn moveto_(&mut self, to: P, line: bool) {
        let to = [myround(to[0], self.round), myround(to[1], self.round)];
        let c = self.current;
        if c[0] == to[0] {
            add_number1(&mut self.gb, to[1] - c[1], self.round);
            self.gb.push(if line { 7 } else { 4 });
            self.current[1] += to[1] - c[1];
        } else if c[1] == to[1] {
            add_number1(&mut self.gb, to[0] - c[0], self.round);
            self.gb.push(if line { 6 } else { 22 });
            self.current[0] += to[0] - c[0];
        } else {
            add_number1(&mut self.gb, to[0] - c[0], self.round);
            add_number1(&mut self.gb, to[1] - c[1], self.round);
            self.gb.push(if line { 5 } else { 21 });
            self.current[0] += to[0] - c[0];
            self.current[1] += to[1] - c[1];
        }
        if !line {
            self.gi.start_next(&mut self.gb);
        }
    }

    fn curveto(&mut self, sc: &Sc, ss: &Ss, s: usize) {
        let t = ss.to(s);
        self.hint_setup(sc, &ss.pts[t].hintmask, true);
        let r = |p: P| [myround(p[0], self.round), myround(p[1], self.round)];
        let (c0, c1, s1) = (r(ss.pts[s].nextcp), r(ss.pts[t].prevcp), r(ss.pts[t].me));
        let cur = self.current;
        let vh = cur[0] == c0[0] && c1[1] == s1[1];
        let hv = cur[1] == c0[1] && c1[0] == s1[0];
        let (data, op): (Vec<f64>, u8) = if vh {
            (vec![c0[1] - cur[1], c1[0] - c0[0], c1[1] - c0[1], s1[0] - c1[0]], 30)
        } else if hv {
            (vec![c0[0] - cur[0], c1[0] - c0[0], c1[1] - c0[1], s1[1] - c1[1]], 31)
        } else {
            (vec![c0[0] - cur[0], c0[1] - cur[1], c1[0] - c0[0], c1[1] - c0[1], s1[0] - c1[0], s1[1] - c1[1]], 8)
        };
        match op {
            30 => {
                self.current[0] += data[1] + data[3];
                self.current[1] += data[0] + data[2];
            }
            31 => {
                self.current[0] += data[0] + data[1];
                self.current[1] += data[2] + data[3];
            }
            _ => {
                self.current[0] += data[0] + data[2] + data[4];
                self.current[1] += data[1] + data[3] + data[5];
            }
        }
        data.iter().for_each(|v| add_number1(&mut self.gb, *v, false));
        self.gb.push(op);
    }

    /// flexto: two splines through OtherSubrs 0 to 2.
    fn flexto(&mut self, sc: &Sc, ss: &Ss, ps: usize) {
        let r = |p: P| [myround(p[0], self.round), myround(p[1], self.round)];
        let ns = ss.next(ps).unwrap_or(ps);
        let (c0, c1, mid) = (r(ss.pts[ps].nextcp), r(ss.pts[ss.to(ps)].prevcp), r(ss.pts[ss.to(ps)].me));
        let cur = self.current;
        let mut offs = [[0.0f64; 2]; 8];
        if cur[1] == ss.pts[ss.to(ns)].me[1] {
            offs[0] = [mid[0] - cur[0], 0.0];
            offs[1] = [c0[0] - mid[0], c0[1] - cur[1]];
        } else {
            offs[0] = [0.0, mid[1] - cur[1]];
            offs[1] = [c0[0] - cur[0], c0[1] - mid[1]];
        }
        offs[2] = [c1[0] - c0[0], c1[1] - c0[1]];
        offs[3] = [mid[0] - c1[0], mid[1] - c1[1]];
        let (n0, n1, end) = (r(ss.pts[ns].nextcp), r(ss.pts[ss.to(ns)].prevcp), r(ss.pts[ss.to(ns)].me));
        offs[4] = [n0[0] - mid[0], n0[1] - mid[1]];
        offs[5] = [n1[0] - n0[0], n1[1] - n0[1]];
        offs[6] = [end[0] - n1[0], end[1] - n1[1]];
        offs[7] = end;
        self.current = end;
        self.hint_setup(sc, &ss.pts[ss.to(ns)].hintmask, false);
        self.gb.extend([1 + 139, 10]);
        (0..7).for_each(|i| {
            add_number1(&mut self.gb, offs[i][0], self.round);
            add_number1(&mut self.gb, offs[i][1], self.round);
            self.gb.extend([21, 2 + 139, 10]);
        });
        self.gb.push(50 + 139);
        add_number1(&mut self.gb, offs[7][0], self.round);
        add_number1(&mut self.gb, offs[7][1], self.round);
        self.gb.extend([139, 10]);
    }

    /// _CvtPsSplineSet.
    fn splinesets(&mut self, sc: &Sc, sets: &[Ss]) {
        for orig in sets {
            let mut spl = orig.ps_approx();
            spl.reverse();
            if spl.pts.is_empty() {
                continue;
            }
            if (spl.pts[0].flexx || spl.pts[0].flexy) && spl.pts.len() > 1 {
                spl.pts.rotate_left(1);
                spl.lin.rotate_left(1);
                if spl.pts[0].flexx || spl.pts[0].flexy {
                    spl.pts[0].flexx = false;
                    spl.pts[0].flexy = false;
                }
            }
            // splmoveto.
            self.gi.break_subr(&mut self.gb);
            self.hint_setup(sc, &spl.pts[0].hintmask.clone(), false);
            self.moveto_(spl.pts[0].me, false);
            let mut first: Option<usize> = None;
            let mut spline = if spl.nspl() > 0 { Some(0) } else { None };
            while let Some(s) = spline {
                if first == Some(s) {
                    break;
                }
                if first.is_none() {
                    first = Some(s);
                }
                let to = spl.to(s);
                if (spl.pts[to].flexx || spl.pts[to].flexy) && (self.noconflicts || spl.pts[to].hintmask.is_none()) {
                    self.flexto(sc, &spl, s);
                    spline = spl.next(s);
                } else if spl.lin[s] && to == 0 && spl.closed {
                    break;
                } else if spl.lin[s] {
                    self.hint_setup(sc, &spl.pts[to].hintmask.clone(), true);
                    self.moveto_(spl.pts[to].me, true);
                } else {
                    self.curveto(sc, &spl, s);
                }
                spline = spline.and_then(|s| spl.next(s));
            }
            self.gb.push(9);
        }
    }

    /// CallTransformedHintSubr.
    fn transformed_hint_subr(&mut self, base: &Sc, r: &Ref, rsc: &Sc, trans: P) {
        let Some(hm) = hint_mask_from_ref(r, rsc, trans, base) else { return };
        let s = self.hint_subr(base, &hm);
        add_number1(&mut self.gb, s as f64, self.round);
        add_number1(&mut self.gb, 4.0, self.round);
        self.gb.push(10);
    }
}

/// RSC2PS1.
fn rsc2ps1(g: &mut Gen1, scs: &[Sc], base: usize, rsc: usize, trans: P) {
    let wasntconflicted = g.noconflicts;
    let temp = if base != rsc { copy_transformed(scs, rsc, &[1.0, 0.0, 0.0, 1.0, trans[0], trans[1]], &scs[base], false, 0) } else { scs[rsc].splines.clone() };
    g.splinesets(&scs[base], &temp);
    for r in &scs[rsc].refs {
        let rc = &scs[r.sc];
        let never = !rc.hconflicts && !rc.vconflicts;
        if !r.justtranslated() {
            let mut tt = r.transform;
            tt[4] += trans[0];
            tt[5] += trans[1];
            let temp = copy_transformed(scs, r.sc, &tt, &scs[base], true, 0);
            if never && !g.noconflicts && r.transform[1] == 0.0 && r.transform[2] == 0.0 {
                g.transformed_hint_subr(&scs[base], r, rc, trans);
            }
            g.splinesets(&scs[base], &temp);
        } else {
            let subtrans = [trans[0] + r.transform[4], trans[1] + r.transform[5]];
            if !g.noconflicts && never {
                g.transformed_hint_subr(&scs[base], r, rc, trans);
                g.noconflicts = true;
            }
            rsc2ps1(g, scs, base, r.sc, subtrans);
            g.noconflicts = wasntconflicted;
        }
    }
}

/// A glyph's place in Adobe's standard encoding (`adobe_enc`), -1 if none.
fn adobe_enc(name: &str) -> i32 {
    (0..256).find(|&c| crate::agl::standard_encoding(c) == Some(name)).map_or(-1, |c| c as i32)
}

/// RefFindAdobe: follows single, translated references to a glyph in the
/// standard encoding.
fn ref_find_adobe(scs: &[Sc], mut sc: usize, mut t: [f64; 2]) -> (usize, [f64; 2]) {
    while adobe_enc(&scs[sc].name) == -1 && scs[sc].refs.len() == 1 && scs[sc].splines.is_empty() && scs[sc].refs[0].justtranslated() {
        let r = &scs[sc].refs[0];
        t = [t[0] + r.transform[4], t[1] + r.transform[5]];
        sc = r.sc;
    }
    (sc, t)
}

/// IsSeacable: a glyph of two translated references in the standard
/// encoding, written as `seac`.
fn seac(gb: &mut Vec<u8>, scs: &[Sc], i: usize, lsb: f64, round: bool) -> bool {
    let sc = &scs[i];
    if sc.refs.is_empty() || !sc.splines.is_empty() || sc.refs.iter().any(|r| !r.justtranslated()) {
        return false;
    }
    let tr = |r: &Ref| [r.transform[4], r.transform[5]];
    let (mut r1, mut r2): ((usize, [f64; 2]), Option<(usize, [f64; 2])>) = ((sc.refs[0].sc, tr(&sc.refs[0])), sc.refs.get(1).map(|r| (r.sc, tr(r))));
    if r2.is_none() {
        let inner = &scs[r1.0];
        if inner.refs.len() == 2 && inner.splines.is_empty() && adobe_enc(&scs[inner.refs[0].sc].name) != -1 && adobe_enc(&scs[inner.refs[1].sc].name) != -1 {
            r2 = Some((inner.refs[1].sc, tr(&inner.refs[1])));
            r1 = (inner.refs[0].sc, tr(&inner.refs[0]));
        }
    }
    let mut is_space = false;
    if r2.is_none() {
        r2 = scs.iter().position(|s| s.name == "space").filter(|&s| scs[s].splines.is_empty() && scs[s].refs.is_empty()).map(|s| (s, [0.0, 0.0]));
        is_space = r2.is_some();
    } else if sc.refs.len() > 2 {
        r2 = None;
    }
    let Some(mut r2) = r2 else { return false };
    if !is_space || adobe_enc(&scs[r1.0].name) == -1 {
        if adobe_enc(&scs[r1.0].name) == -1 {
            r1 = ref_find_adobe(scs, r1.0, r1.1);
        }
        if !is_space && adobe_enc(&scs[r2.0].name) == -1 {
            r2 = ref_find_adobe(scs, r2.0, r2.1);
        }
    }
    let space_glyph = r2.0;
    let enc = |r: &(usize, [f64; 2])| if is_space && r.0 == space_glyph && scs[r.0].name == "space" { 32 } else { adobe_enc(&scs[r.0].name) };
    let moved = |r: &(usize, [f64; 2])| r.1[0] != 0.0 || r.1[1] != 0.0 || scs[r.0].width != sc.width;
    if enc(&r1) == -1 || enc(&r2) == -1 || (moved(&r1) && moved(&r2)) {
        return false;
    }
    let mut swap = false;
    if r1.1[0] != 0.0 || r1.1[1] != 0.0 {
        std::mem::swap(&mut r1, &mut r2);
        swap = !swap;
    }
    let lsb_of = |g: usize| myround(char_bounds(&scs[g]).minx, round);
    let (l1, l2) = (lsb_of(r1.0), lsb_of(r2.0));
    if (scs[r1.0].width != sc.width || l1 != lsb) && scs[r2.0].width == sc.width && l2 == lsb && r2.1 == [0.0, 0.0] {
        std::mem::swap(&mut r1, &mut r2);
        swap = !swap;
    }
    let l1 = lsb_of(r1.0);
    if scs[r1.0].width != sc.width || l1 != lsb || r1.1 != [0.0, 0.0] {
        return false;
    }
    let b = char_bounds(&scs[r2.0]);
    let r3 = if sc.refs.len() == 1 {
        r2
    } else if swap {
        ref_find_adobe(scs, sc.refs[0].sc, tr(&sc.refs[0]))
    } else {
        ref_find_adobe(scs, sc.refs[1].sc, tr(&sc.refs[1]))
    };
    let minx = myround(b.minx, round);
    [minx, r3.1[0] + minx - lsb, r3.1[1]].iter().for_each(|v| add_number1(gb, *v, round));
    add_number1(gb, enc(&r1) as f64, round);
    add_number1(gb, enc(&r2) as f64, round);
    gb.extend([12, 6]);
    true
}

/// SplineChar2PS: the glyph's pieces go into `gi`; true when it is a seac.
fn splinechar2ps(scs: &mut Vec<Sc>, i: usize, round: bool, iscjk: bool, cid: bool, subrs: &mut Vec<Vec<u8>>, gi: &mut GlyphInfo) -> bool {
    if needs_subs_pts(&scs[i]) {
        figure_hint_masks(&mut scs[i]);
    }
    let mut hm = None;
    if !scs[i].splines.is_empty() && !scs[i].vconflicts && !scs[i].hconflicts {
        hm = scs[i].splines[0].pts[0].hintmask.take();
    }
    let sc = scs[i].clone();
    let mut gb = Vec::new();
    let lsb = myround(char_bounds(&sc).minx, round);
    add_number1(&mut gb, lsb, round);
    add_number1(&mut gb, sc.width as f64, round);
    gb.push(13);
    gi.bcnt = -1;
    let noconflicts = !sc.hconflicts && !sc.vconflicts;
    let mut wasseac = false;
    if !cid && seac(&mut gb, scs, i, lsb, round) {
        wasseac = true;
    } else {
        if iscjk {
            counter_hints1(&mut gb, &sc, lsb, round);
        }
        if noconflicts {
            cvt_ps_hints(&mut gb, &sc, true, round, iscjk, lsb, None);
            cvt_ps_hints(&mut gb, &sc, false, round, iscjk, lsb, None);
        }
    }
    let mut g = Gen1 { gi, gb, subrs, sublist: Vec::new(), noconflicts, cursub: 0, current: [lsb, 0.0], round, iscjk, lsb };
    if !wasseac {
        rsc2ps1(&mut g, scs, i, i, [0.0, 0.0]);
    }
    let Gen1 { gi, mut gb, .. } = g;
    if gi.bcnt == -1 {
        gi.bcnt = 0;
        gi.start_next(&mut gb);
    }
    gi.break_subr(&mut gb);
    let n = gi.bcnt.max(0) as usize;
    let bits: Vec<Bits> = gi.bits.drain(..n.min(gi.bits.len())).collect();
    gi.glyph_bits.push(bits);
    gi.bits.clear();
    gi.bcnt = 0;
    if let Some(m) = hm {
        scs[i].splines[0].pts[0].hintmask = Some(m);
    }
    wasseac
}

/// SplineFont2ChrsSubrs (and, `cid`, the CID-keyed form without names):
/// Type 1 charstrings of `glyphs` (`None` is an empty `.notdef` of
/// `notdef_width`), adding hint and shared subroutines to `subrs`.
pub(crate) fn type1(scs: &mut Vec<Sc>, glyphs: &[Option<usize>], subrs: &mut Vec<Vec<u8>>, round: bool, iscjk: bool, cid: bool, notdef_width: i32) -> Vec<Vec<u8>> {
    let mut gi = GlyphInfo::default();
    let mut wasseac = Vec::new();
    glyphs.iter().for_each(|g| {
        let w = match g {
            Some(i) => splinechar2ps(scs, *i, round, iscjk, cid, subrs, &mut gi),
            None => {
                scs.push(Sc { name: ".notdef".into(), width: notdef_width, splines: Vec::new(), refs: Vec::new(), hstem: Vec::new(), vstem: Vec::new(), dstem: Vec::new(), hconflicts: false, vconflicts: false, countermasks: Vec::new(), unicode: -1, worth: true, fd: 0, anyflexes: false });
                let i = scs.len() - 1;
                let w = splinechar2ps(scs, i, round, iscjk, cid, subrs, &mut gi);
                scs.pop();
                w
            }
        };
        wasseac.push(w);
    });
    // SetupType1Subrs.
    let mut scnt = subrs.len() as i32;
    let call_size = if gi.psubrs.len() as i32 + scnt < 1131 { 3 } else { 6 };
    gi.psubrs.iter_mut().for_each(|p| {
        let (c, l) = (p.cnt, p.data.len());
        p.idx = -1;
        if c * l > c * call_size + l + 1 {
            p.idx = scnt;
            scnt += 1;
        }
    });
    subrs.resize(scnt as usize, Vec::new());
    gi.psubrs.iter().filter(|p| p.idx != -1).for_each(|p| {
        let mut d = p.data.clone();
        d.push(11);
        subrs[p.idx as usize] = d;
    });
    // SetupType1Chrs.
    let chars: Vec<Vec<u8>> = gi.glyph_bits
        .iter()
        .zip(wasseac)
        .map(|(bits, seac)| {
            let mut out = Vec::new();
            bits.iter().for_each(|b| {
                out.extend(&b.data);
                let Some(p) = usize::try_from(b.psub).ok().map(|i| &gi.psubrs[i]) else { return };
                if p.idx == -1 {
                    out.extend(&p.data);
                } else {
                    let si = p.idx;
                    if si <= 107 {
                        out.push((si + 139) as u8);
                    } else if si <= 1131 {
                        let v = si - 108;
                        out.extend([((v >> 8) + 247) as u8, (v & 0xff) as u8]);
                    } else {
                        out.push(255);
                        out.extend(si.to_be_bytes());
                    }
                    out.push(10);
                }
            });
            if !seac {
                out.push(14);
            }
            out
        })
        .collect();
    scs.iter().for_each(store_masks);
    chars
}

/// FontForge's standard Subrs 0 to 4: flex, hint replacement.
pub(crate) fn initial_subrs() -> Vec<Vec<u8>> {
    vec![vec![3 + 139, 139, 12, 16, 12, 17, 12, 17, 12, 33, 11], vec![139, 1 + 139, 12, 16, 11], vec![139, 2 + 139, 12, 16, 11], vec![11], vec![1 + 139, 3 + 139, 12, 16, 12, 17, 10, 11]]
}
