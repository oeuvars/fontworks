//! FontForge's "Change Glyph" machinery (`scstyles.c` IsAnglePoint ..
//! ChangeGlyph), small capitals (SmallCapsFindConstants .. FVAddSmallCaps)
//! and the generic change (FVGenericChange, CVGenericChange).
//!
//! ChangeGlyph builds stemdb's glyph data from the glyph's own hints,
//! gives every horizontal and vertical stem a new place and width (stems
//! keep their scaled width, counters between them their own factor, mapped
//! zones their mapped place), lines diagonal stems up with those, then
//! interpolates every other point between the stems around it. The glyph
//! data's spline arena is the glyph's own outline, as in the C, so the
//! points moved there are written back to the glyph at the end.

use super::super::splineoverlap::{c_qsort, Overlap};
use super::super::splinestroke::{Cap, Join, Rmov, StrokeInfo, StrokeType};
use super::super::stemdb::{glyph_data_build_with, BlueData, Bundle, Existing, GlyphData, Segment};
use super::super::{glyph_splines, round_glyph, set_glyph, Bp, DBounds, Pid, Pt, Splines, Ss};
use super::italic::interpolate_val;
use crate::autowidth::real_near;
use crate::font::{Component, Font, Glyph};
use crate::lookups::{Lookup, Rule, Subtable};

const FF_PI: f64 = 3.141_592_653_589_793_2;
const TF_X: u8 = 1;
const TF_Y: u8 = 2;
const TF_D: u8 = 4;
const CZONE_TOP: u8 = 2;
const CZONE_BOT: u8 = 1;

const LC_STEM: [u32; 11] = ['l' as u32, 'l' as u32, 'l' as u32, 'm' as u32, 'f' as u32, 't' as u32, 0x438, 0x43D, 0x43f, 0x448, 0x3b9];
const UC_STEM: [u32; 13] = ['I' as u32, 'L' as u32, 'T' as u32, 'H' as u32, 0x3a0, 0x397, 0x399, 0x406, 0x418, 0x41d, 0x41f, 0x422, 0x428];

/// `struct position_maps`: a zone at `current` (`cur_width` up or down
/// from it) that should end at `desired`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PositionMap {
    pub current: f64,
    pub desired: f64,
    pub cur_width: f64,
    pub des_width: f64,
    pub overlap_index: i32,
}

/// `enum glyphchange_type`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlyphChangeType {
    #[default]
    Generic,
    SmallCaps,
    SubSuper,
}

/// `struct smallcaps` (what SmallCapsFindConstants measures).
#[derive(Clone, Debug, Default)]
pub struct SmallCaps {
    pub lc_stem_width: f64,
    pub uc_stem_width: f64,
    pub stem_factor: f64,
    pub v_stem_factor: f64,
    pub xheight: f64,
    pub scheight: f64,
    pub capheight: f64,
    pub vscale: f64,
    pub hscale: f64,
    pub italic_angle: f64,
    pub tan_ia: f64,
}

/// `struct genericchange`. `m` is the caller's zone mappings, which
/// InitZoneMappings sorts, prunes and gives desired widths in place, so
/// later glyphs see what earlier ones left.
#[derive(Clone, Debug, Default)]
pub struct GenericChange {
    pub gc: GlyphChangeType,
    /// A feature tag for the new glyphs' lookup (sub/superscripts).
    pub feature_tag: Option<String>,
    /// Make `name.ext` glyphs instead of changing the selection.
    pub glyph_extension: Option<String>,
    pub extension_for_letters: String,
    pub extension_for_symbols: String,
    pub stem_height_scale: f64,
    pub stem_width_scale: f64,
    pub stem_height_add: f64,
    pub stem_width_add: f64,
    pub stem_threshold: f64,
    pub serif_height_scale: f64,
    pub serif_width_scale: f64,
    pub serif_height_add: f64,
    pub serif_width_add: f64,
    pub hcounter_scale: f64,
    pub hcounter_add: f64,
    pub lsb_scale: f64,
    pub lsb_add: f64,
    pub rsb_scale: f64,
    pub rsb_add: f64,
    pub center_in_hor_advance: u8,
    pub use_vert_mapping: bool,
    pub do_smallcap_symbols: bool,
    pub petite: bool,
    pub vcounter_scale: f64,
    pub vcounter_add: f64,
    pub v_scale: f64,
    pub m: Vec<PositionMap>,
    pub vertical_offset: f64,
    pub dstem_control: bool,
    pub serif_control: bool,
    pub italic_angle: f64,
    pub tan_ia: f64,
}

// ------------------------------------------------------------ helpers

/// `[x_dir]`: y for the vertical-stem (x) pass.
fn kx(x_dir: bool) -> usize {
    usize::from(x_dir)
}
/// `[!x_dir]`: the coordinate the pass moves.
fn kn(x_dir: bool) -> usize {
    usize::from(!x_dir)
}
fn b01(v: bool) -> f64 {
    if v { 1.0 } else { 0.0 }
}

fn bundle(gd: &GlyphData, x_dir: bool) -> Vec<usize> {
    let b = if x_dir { &gd.vbundle } else { &gd.hbundle };
    b.as_ref().map_or_else(Vec::new, |b| b.stemlist.clone())
}

fn is_diag(u: Bp) -> bool {
    (u.x < -0.05 || u.x > 0.05) && (u.y < -0.05 || u.y > 0.05)
}

/// `IsPointFixed`.
fn is_point_fixed(t: u8) -> bool {
    (t & TF_X != 0 && t & TF_Y != 0) || (t & TF_X != 0 && t & TF_D != 0) || (t & TF_Y != 0 && t & TF_D != 0)
}

/// `IsAnglePoint`: the C's `ttfindex == 0xffff` is the glyph data's own
/// numbering (an order 2 point TrueType implies).
fn is_angle_point(gd: &GlyphData, p: Pid) -> bool {
    let pt = &gd.sp.p[p];
    if pt.next.is_none() || pt.prev.is_none() || pt.pointtype != Pt::Corner || gd.ttfindex[p] == 0xffff {
        return false;
    }
    let (ps, ns) = (gd.sp.p[gd.sp.pfrom(p)].me, gd.sp.p[gd.sp.nto(p)].me);
    let prev = (pt.me.y - ps.y).atan2(pt.me.x - ps.x);
    let next = (ns.y - pt.me.y).atan2(ns.x - pt.me.x);
    (prev - next).abs() > 0.261
}

/// The point data of the point at the other end of `p`'s next (or
/// previous) spline.
fn neighbour(gd: &GlyphData, p: Pid, next: bool) -> Option<usize> {
    let s = if next { gd.sp.p[p].next } else { gd.sp.p[p].prev }?;
    Some(gd.ptindex[if next { gd.sp.s[s].to } else { gd.sp.s[s].from }])
}

extern "C" fn active_cmp(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[Segment]`.
    let (a, b) = unsafe { ((*a.cast::<Segment>()).start, (*b.cast::<Segment>()).start) };
    if a < b { -1 } else if a > b { 1 } else { 0 }
}

extern "C" fn fixed_cmp(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[PositionMap]`.
    let (a, b) = unsafe { ((*a.cast::<PositionMap>()).current, (*b.cast::<PositionMap>()).current) };
    if a < b { -1 } else if a > b { 1 } else { 0 }
}

extern "C" fn ds_cmp(a: *const std::ffi::c_void, b: *const std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: called by qsort on elements of a `[(Bp, usize)]`.
    let (a, b) = unsafe { ((*a.cast::<(Bp, usize)>()).0, (*b.cast::<(Bp, usize)>()).0) };
    if a.x < b.x || (a.x == b.x && a.y < b.y) {
        -1
    } else if b.x < a.x || (b.x == a.x && b.y < a.y) {
        1
    } else {
        0
    }
}

// ------------------------------------------------------- stems, counters

/// `GetStemCounterZone`.
fn stem_counter_zone(gd: &GlyphData, stem: Option<usize>, orig_b: &DBounds) -> u8 {
    let Some(st) = stem.map(|s| &gd.stems[s]) else { return CZONE_TOP | CZONE_BOT };
    let by_x = st.unit.x > st.unit.y;
    let (min, max) = if by_x { (orig_b.minx, orig_b.maxx) } else { (orig_b.miny, orig_b.maxy) };
    // FontForge's middle is half the extent, not its midpoint.
    let middle = (max - min) / 2.0;
    let fudge = (max - min) / 16.0;
    let k = usize::from(!by_x);
    let mut ret = 0;
    for a in st.active.iter().take(st.activecnt) {
        if ret >= 3 {
            break;
        }
        let s = a.start.mul_add(st.unit.get(k), st.left.get(k));
        let e = a.end.mul_add(st.unit.get(k), st.left.get(k));
        if s < middle - fudge || e < middle - fudge {
            ret |= CZONE_BOT;
        }
        if e > middle + fudge || s > middle + fudge {
            ret |= CZONE_TOP;
        }
    }
    ret
}

/// `GetCounterBlackSpace`.
#[allow(clippy::too_many_arguments)]
fn counter_black_space(gd: &GlyphData, dstems: &[usize], orig_b: &DBounds, cstart: f64, cend: f64, pos: f64, czone: u8, gc: &GenericChange, x_dir: bool) -> f64 {
    let (k, n) = (kx(x_dir), kn(x_dir));
    let mut inters: Vec<Segment> = Vec::new();
    let seg = |start: f64, end: f64| Segment { start, end, ..Default::default() };
    for &s in dstems {
        let st = &gd.stems[s];
        // More horizontal than vertical stems leave vertical counters alone
        // (and the reverse), with 0.75 as the boundary.
        if (x_dir && st.unit.x.abs() > 0.75) || (!x_dir && st.unit.y.abs() > 0.75) {
            continue;
        }
        let ldist = (pos - st.left.get(k)) / st.unit.get(k);
        let rdist = (pos - st.right.get(k)) / st.unit.get(k);
        let lrdist = (st.right.x - st.left.x).mul_add(st.unit.x, (st.right.y - st.left.y) * st.unit.y);
        for a in st.active.iter().take(st.activecnt) {
            if ldist >= a.start && ldist <= a.end && rdist + lrdist >= a.start && rdist + lrdist <= a.end {
                let mut is = ldist.mul_add(st.unit.get(n), st.left.get(n));
                let mut ie = rdist.mul_add(st.unit.get(n), st.right.get(n));
                if is > ie {
                    std::mem::swap(&mut is, &mut ie);
                }
                if is >= cstart && is < cend {
                    inters.push(seg(is, if ie < cend { ie } else { cend }));
                } else if ie > cstart && ie <= cend {
                    inters.push(seg(if is > cstart { is } else { cstart }, ie));
                }
            }
        }
    }
    for s in bundle(gd, x_dir) {
        let st = &gd.stems[s];
        if st.bbox {
            continue;
        }
        let is = if x_dir { st.left.x } else { st.right.y };
        let ie = if x_dir { st.right.x } else { st.left.y };
        if is >= cstart && is < cend && stem_counter_zone(gd, Some(s), orig_b) & czone != 0 {
            inters.push(seg(is, if ie < cend { ie } else { cend }));
        } else if ie > cstart && ie <= cend && stem_counter_zone(gd, Some(s), orig_b) & czone != 0 {
            inters.push(seg(if is > cstart { is } else { cstart }, ie));
        }
    }
    c_qsort(&mut inters, active_cmp);
    let icnt = inters.len();
    let mut black = 0.0;
    let (mut i, mut j) = (0, 0);
    while i < icnt {
        let w;
        if i == 0 {
            w = inters[i].end - inters[i].start;
        } else {
            while i < icnt && inters[i].end <= inters[j].end {
                i += 1;
            }
            if i == icnt {
                break;
            }
            w = if inters[i].start < inters[i - 1].end { inters[i].end - inters[i - 1].end } else { inters[i].end - inters[i].start };
        }
        let scale = if gc.stem_threshold > 0.0 {
            if w > gc.stem_threshold { gc.stem_width_scale } else { gc.stem_height_scale }
        } else if x_dir {
            gc.stem_width_scale
        } else {
            gc.stem_height_scale
        };
        black = w.mul_add(scale, black);
        j = i;
        i += 1;
    }
    black
}

/// `ScaleCounter`: the new width of the counter between two stems (or a
/// stem and the glyph's edge), its black parts (diagonals crossing it,
/// stems of the other zone) scaled as stems.
fn scale_counter(gd: &GlyphData, dstems: &[usize], orig_b: &DBounds, pstem: Option<usize>, nstem: Option<usize>, gc: &GenericChange, x_dir: bool) -> f64 {
    let (min, max) = if x_dir { (orig_b.minx, orig_b.maxx) } else { (orig_b.miny, orig_b.maxy) };
    let cntr_scale = if x_dir { gc.hcounter_scale } else { gc.vcounter_scale };
    let cstart = pstem.map_or(min, |p| if x_dir { gd.stems[p].right.x } else { gd.stems[p].left.y });
    let cend = nstem.map_or(max, |n| if x_dir { gd.stems[n].left.x } else { gd.stems[n].right.y });
    if cend == cstart {
        return 0.0;
    }
    let pczone = stem_counter_zone(gd, pstem, orig_b);
    let nczone = stem_counter_zone(gd, nstem, orig_b);
    let (min, max) = if x_dir { (orig_b.miny, orig_b.maxy) } else { (orig_b.minx, orig_b.maxx) };
    let onequarter = (max - min).mul_add(0.25, min);
    let threequarters = (max - min).mul_add(0.75, min);
    let black25 = counter_black_space(gd, dstems, orig_b, cstart, cend, onequarter, CZONE_BOT, gc, x_dir);
    let black75 = counter_black_space(gd, dstems, orig_b, cstart, cend, threequarters, CZONE_TOP, gc, x_dir);
    let mut white25 = cend - cstart - black25;
    let mut white75 = cend - cstart - black75;
    // A stem missing from a zone (both zones when it is the glyph's edge,
    // so these never read a missing stem).
    let pw = || gd.stems[pstem.unwrap()].width / 2.0;
    let nw = || gd.stems[nstem.unwrap()].width / 2.0;
    if pczone & CZONE_TOP == 0 && white75 > white25 + pw() {
        white75 -= pw();
    }
    if nczone & CZONE_TOP == 0 && white75 > white25 + nw() {
        white75 -= nw();
    }
    if pczone & CZONE_BOT == 0 && white25 > white75 + pw() {
        white25 -= pw();
    }
    if nczone & CZONE_BOT == 0 && white25 > white75 + nw() {
        white25 -= nw();
    }
    let gen25 = white25.mul_add(cntr_scale, black25);
    let gen75 = white75.mul_add(cntr_scale, black75);
    if gen25 > gen75 { gen25 } else { gen75 }
}

fn expanded(gc: &GenericChange) -> bool {
    gc.stem_width_add != 0.0 && gc.stem_height_add != 0.0 && gc.stem_height_add / gc.stem_width_add > 0.0
}

/// `StemPosDependent`: stems the autoinstructor ties to `stem` follow it.
fn stem_pos_dependent(gd: &mut GlyphData, stem: usize, gc: &GenericChange, x_dir: bool) {
    let k = kn(x_dir);
    let exp = expanded(gc);
    let st = &gd.stems[stem];
    let (l, r, l1, r1) = (st.left.get(k), st.right.get(k), st.newleft.get(k), st.newright.get(k));
    let (mut stem_scale, mut stem_add, serif_scale) = if x_dir { (gc.stem_width_scale, gc.stem_width_add, gc.serif_width_scale) } else { (gc.stem_height_scale, gc.stem_height_add, gc.serif_height_scale) };
    let deps = gd.stems[stem].dependent.clone();
    for d in deps {
        let slave = d.stem;
        let lbase = d.lbase;
        if gc.stem_threshold > 0.0 {
            stem_scale = if gd.stems[slave].width > gc.stem_threshold { gc.stem_width_scale } else { gc.stem_height_scale };
            stem_add = gc.stem_height_add;
        }
        let stroke_add = if exp { stem_add } else { 0.0 };
        let sv = &mut gd.stems[slave];
        // FontForge never marks the slave done.
        if !sv.ldone && !sv.rdone {
            let mut width_new = (sv.width - stroke_add).mul_add(stem_scale, stem_add);
            let (sl, sr) = (sv.left.get(k), sv.right.get(k));
            if !x_dir {
                width_new = -width_new;
            }
            if d.dep_type == b'a' || d.dep_type == b'm' {
                let mut dist = if lbase { sl - l } else { sr - r };
                dist *= stem_scale;
                if lbase {
                    sv.newleft.set(k, l1 + (dist + 0.5).floor());
                } else {
                    sv.newright.set(k, r1 + (dist + 0.5).floor());
                }
            } else if d.dep_type == b'i' {
                if lbase {
                    sv.newleft.set(k, (interpolate_val(l, r, l1, r1, sl) + 0.5).floor());
                } else {
                    sv.newright.set(k, (interpolate_val(l, r, l1, r1, sr) + 0.5).floor());
                }
            }
            if lbase {
                let v = sv.newleft.get(k) + (width_new + 0.5).floor();
                sv.newright.set(k, v);
            } else {
                let v = sv.newright.get(k) - (width_new + 0.5).floor();
                sv.newleft.set(k, v);
            }
        }
        if !gd.stems[slave].dependent.is_empty() {
            stem_pos_dependent(gd, slave, gc, x_dir);
        }
    }
    if gc.serif_control {
        let serifs = gd.stems[stem].serifs.clone();
        for s in serifs {
            let sv = &mut gd.stems[s.stem];
            // The left serif edge follows the master's left edge, and the
            // right its right, whatever `lbase` says.
            let mut dist = if s.lbase { sv.right.get(k) - r } else { l - sv.left.get(k) };
            dist *= serif_scale;
            if s.lbase {
                sv.newright.set(k, r1 + (dist + 0.5).floor());
            } else {
                sv.newleft.set(k, l1 - (dist + 0.5).floor());
            }
        }
    }
}

/// `StemResize`: stems and the counters between them along one direction,
/// and the new bounds there.
fn stem_resize(gd: &mut GlyphData, dstems: &[usize], orig_b: &DBounds, new_b: &mut DBounds, gc: &GenericChange, x_dir: bool) {
    let k = kn(x_dir);
    let exp = expanded(gc);
    let (mut stem_scale, mut stem_add, cntr_scale, cntr_add) =
        if x_dir { (gc.stem_width_scale, gc.stem_width_add, gc.hcounter_scale, gc.hcounter_add) } else { (gc.stem_height_scale, gc.stem_height_add, gc.vcounter_scale, gc.vcounter_add) };
    let min_coord = if x_dir { orig_b.minx } else { orig_b.miny };
    let min_new = (min_coord.mul_add(cntr_scale, cntr_add) + 0.5).floor();
    let list = bundle(gd, x_dir);
    // The end edge is right for vertical stems, the top (left) for
    // horizontal ones.
    let end_of = |st: &super::super::stemdb::StemData| if x_dir { st.newright.get(k) } else { st.newleft.get(k) };
    let mut prev: Option<usize> = None;
    for &s in &list {
        if gc.stem_threshold > 0.0 {
            stem_scale = if gd.stems[s].width > gc.stem_threshold { gc.stem_width_scale } else { gc.stem_height_scale };
            stem_add = gc.stem_height_add;
        }
        let stroke_add = if exp { stem_add } else { 0.0 };
        if gd.stems[s].master.is_none() {
            let cntr_new = scale_counter(gd, dstems, orig_b, prev, Some(s), gc, x_dir);
            let start = match prev {
                None => min_new + (cntr_new + cntr_add + 0.5).floor(),
                Some(p) => end_of(&gd.stems[p]) + (cntr_new + cntr_add + 0.5).floor(),
            };
            // Bounding box hints are not real stems: they scale as counters.
            let width_new = if gd.stems[s].bbox { scale_counter(gd, dstems, orig_b, None, None, gc, x_dir) } else { (gd.stems[s].width - stroke_add).mul_add(stem_scale, stem_add) };
            let end = start + (width_new + 0.5).floor();
            let st = &mut gd.stems[s];
            if x_dir {
                st.newleft.set(k, start);
                st.newright.set(k, end);
            } else {
                st.newright.set(k, start);
                st.newleft.set(k, end);
            }
            st.ldone = true;
            st.rdone = true;
            stem_pos_dependent(gd, s, gc, x_dir);
            prev = Some(s);
        }
    }
    // The far edge, dependent stems included. FontForge indexes
    // `&stem->left.y` and `&stem->newleft.y` by `!x_dir` here, so the
    // horizontal pass reads the next fields, `right.x` and `newright.x`,
    // as the vertical one does.
    let mut max_new = min_new;
    let mut prev: Option<usize> = None;
    let mut prevend = 0.0;
    for &s in &list {
        let st = &gd.stems[s];
        if st.bbox {
            continue;
        }
        let end = st.right.x;
        if prev.is_none() || end > prevend {
            max_new = (st.newright.x + 0.5).floor();
            prevend = end;
            prev = Some(s);
        }
    }
    let cntr_new = scale_counter(gd, dstems, orig_b, prev, None, gc, x_dir);
    max_new += (cntr_new + cntr_add + 0.5).floor();
    if x_dir {
        new_b.minx = min_new;
        new_b.maxx = max_new;
    } else {
        new_b.miny = min_new;
        new_b.maxy = max_new;
    }
}

/// `HStemResize`: horizontal stems placed by the zone mappings (a stem's
/// `blue` is the index of its mapping), the rest between them.
fn hstem_resize(gd: &mut GlyphData, orig_b: &DBounds, new_b: &mut DBounds, gc: &GenericChange) {
    let exp = expanded(gc);
    let stem_add = gc.stem_height_add;
    let stroke_add = if exp { stem_add } else { 0.0 };
    let scale = gc.v_scale;
    let fuzz = gd.fuzz as f64;
    let fix = &gc.m;
    new_b.miny = orig_b.miny * scale;
    new_b.maxy = orig_b.maxy * scale;
    // Grow the scaled bounds to hold every mapped zone.
    if !fix.is_empty() {
        let m0 = fix[0];
        if m0.cur_width < 0.0 && new_b.miny > m0.desired + m0.des_width {
            new_b.miny = (-gc.v_scale).mul_add(m0.current + m0.cur_width - orig_b.miny, m0.desired + m0.des_width);
        } else if m0.cur_width > 0.0 && new_b.miny > m0.desired {
            new_b.miny = (-gc.v_scale).mul_add(m0.current - orig_b.miny, m0.desired);
        }
        let mf = fix[fix.len() - 1];
        if mf.cur_width > 0.0 && new_b.maxy < mf.desired + mf.des_width {
            new_b.maxy = gc.v_scale.mul_add(orig_b.maxy - (mf.current + mf.cur_width), mf.desired + mf.des_width);
        } else if mf.cur_width < 0.0 && new_b.maxy < mf.desired {
            new_b.maxy = gc.v_scale.mul_add(orig_b.maxy - mf.current, mf.desired);
        }
    }
    let list = bundle(gd, false);
    let scale_of = |gd: &GlyphData, s: usize| {
        if gc.stem_threshold > 0.0 {
            if gd.stems[s].width > gc.stem_threshold { gc.stem_width_scale } else { gc.stem_height_scale }
        } else {
            gc.stem_height_scale
        }
    };
    for &s in &list {
        let stem_scale = scale_of(gd, s);
        let st = &mut gd.stems[s];
        if st.blue != -1 {
            let pm = fix[st.blue as usize];
            let width_new = (st.width - stroke_add).mul_add(stem_scale, stem_add);
            let lpos = st.left.y - stroke_add / 2.0;
            let rpos = st.right.y + stroke_add / 2.0;
            if pm.cur_width < 0.0 && (!st.ghost || st.width == 21.0) && rpos >= pm.current + pm.cur_width - fuzz && rpos <= pm.current + fuzz {
                let (top, bot) = (pm.current, pm.current + pm.cur_width);
                if rpos >= bot && rpos <= top {
                    st.newright.y = (interpolate_val(bot, top, pm.desired + pm.des_width, pm.desired, rpos) + 0.5).floor();
                } else if rpos < bot {
                    st.newright.y = ((-(bot - rpos)).mul_add(stem_scale, pm.desired + pm.des_width) + 0.5).floor();
                } else if rpos > top {
                    st.newright.y = ((rpos - top).mul_add(stem_scale, pm.desired) + 0.5).floor();
                }
                st.newleft.y = if !st.ghost { st.newright.y + (width_new + 0.5).floor() } else { st.newright.y + 21.0 };
                st.ldone = true;
                st.rdone = true;
            } else if pm.cur_width > 0.0 && (!st.ghost || st.width == 20.0) && lpos >= pm.current - fuzz && lpos <= pm.current + pm.cur_width + fuzz {
                let (top, bot) = (pm.current + pm.cur_width, pm.current);
                if lpos >= bot && lpos <= top {
                    st.newleft.y = (interpolate_val(bot, top, pm.desired, pm.desired + pm.des_width, lpos) + 0.5).floor();
                } else if lpos < bot {
                    st.newleft.y = ((-(bot - lpos)).mul_add(stem_scale, pm.desired) + 0.5).floor();
                } else if lpos > top {
                    st.newleft.y = ((lpos - top).mul_add(stem_scale, pm.desired + pm.des_width) + 0.5).floor();
                }
                st.newright.y = if !st.ghost { st.newleft.y - (width_new + 0.5).floor() } else { st.newleft.y - 20.0 };
                st.ldone = true;
                st.rdone = true;
            } else {
                st.blue = -1;
            }
        }
        let st = &gd.stems[s];
        if st.bbox && st.blue != -1 {
            new_b.miny = st.newright.y;
            new_b.maxy = st.newleft.y;
        }
    }
    for &s in &list {
        let stem_scale = scale_of(gd, s);
        if gd.stems[s].blue != -1 || gd.stems[s].master.is_some() {
            continue;
        }
        let st = &gd.stems[s];
        let mut middle = st.right.y + st.width / 2.0;
        let width_new = (st.width - stroke_add).mul_add(stem_scale, stem_add);
        let (mut upper, mut lower): (Option<usize>, Option<usize>) = (None, None);
        for &t in &list {
            let test = &gd.stems[t];
            if t != s && test.blue != -1 {
                if test.right.y > st.left.y && upper.is_none_or(|u| test.right.y < gd.stems[u].right.y) {
                    upper = Some(t);
                } else if test.left.y < st.right.y && lower.is_none_or(|l| test.left.y > gd.stems[l].left.y) {
                    lower = Some(t);
                }
            }
        }
        let (left_y, right_y) = (st.left.y, st.right.y);
        let (nl, nr);
        match (upper, lower) {
            (Some(u), Some(l)) => {
                let (u, l) = (&gd.stems[u], &gd.stems[l]);
                middle = interpolate_val(l.left.y, u.right.y, l.newleft.y, u.newright.y, middle);
                nl = (middle + (width_new / 2.0 + 0.5)).floor();
                nr = (middle - (width_new / 2.0 + 0.5)).floor();
            }
            (Some(u), None) => {
                let u = &gd.stems[u];
                nr = (interpolate_val(orig_b.miny, u.right.y, new_b.miny, u.newright.y, right_y) + 0.5).floor();
                nl = nr + (width_new + 0.5).floor();
            }
            (None, Some(l)) => {
                let l = &gd.stems[l];
                nl = (interpolate_val(l.left.y, orig_b.maxy, l.newleft.y, new_b.maxy, left_y) + 0.5).floor();
                nr = nl - (width_new + 0.5).floor();
            }
            (None, None) => {
                middle = interpolate_val(orig_b.miny, orig_b.maxy, new_b.miny, new_b.maxy, middle);
                nl = (middle + (width_new / 2.0 + 0.5)).floor();
                nr = (middle - (width_new / 2.0 + 0.5)).floor();
            }
        }
        gd.stems[s].newleft.y = nl;
        gd.stems[s].newright.y = nr;
    }
    for &s in &list {
        if gd.stems[s].master.is_none() {
            stem_pos_dependent(gd, s, gc, false);
        }
    }
    // Stems may now stand outside the bounds: move the bounds out.
    let (mut upper, mut lower): (Option<usize>, Option<usize>) = (None, None);
    for &s in &list {
        let st = &gd.stems[s];
        if upper.is_none_or(|u| st.newleft.y > gd.stems[u].newleft.y) {
            upper = Some(s);
        }
        if lower.is_none_or(|l| st.newright.y < gd.stems[l].newright.y) {
            lower = Some(s);
        }
    }
    if let Some(u) = upper {
        let u = &gd.stems[u];
        new_b.maxy = (orig_b.maxy - u.left.y).mul_add(scale, u.newleft.y);
    }
    if let Some(l) = lower {
        let l = &gd.stems[l];
        new_b.miny = (-(l.right.y - orig_b.miny)).mul_add(scale, l.newright.y);
    }
}

/// `InitZoneMappings`: the mappings sorted, overlapping ones dropped, each
/// given its desired width, and the first twelve made blue zones for the
/// stem detector.
fn init_zone_mappings(fix: &mut Vec<PositionMap>, bd: &mut BlueData, stem_scale: f64) {
    c_qsort(fix, fixed_cmp);
    let cnt = fix.len();
    let mut j = 0;
    for i in 0..cnt {
        if i == j {
            continue;
        }
        let s_cur = if fix[i].cur_width > 0.0 { fix[i].current } else { fix[i].current + fix[i].cur_width };
        let e_cur = if fix[j].cur_width > 0.0 { fix[j].current + fix[j].cur_width } else { fix[j].current };
        let s_des = if fix[i].des_width > 0.0 { fix[i].desired } else { fix[i].desired + fix[i].des_width };
        let e_des = if fix[j].des_width > 0.0 { fix[j].desired + fix[j].des_width } else { fix[j].desired };
        if s_cur > e_cur && s_des > e_des {
            j += 1;
            if j < i {
                fix[j] = fix[i];
            }
        }
    }
    if cnt > 0 {
        fix.truncate(j + 1);
    }
    for (i, m) in fix.iter_mut().enumerate() {
        m.des_width = m.cur_width.mul_add(stem_scale, 0.5).floor();
        if i < 12 {
            bd.blues[i][0] = if m.cur_width < 0.0 { m.current + m.cur_width } else { m.current };
            bd.blues[i][1] = if m.cur_width < 0.0 { m.current } else { m.current + m.cur_width };
            bd.bluecnt += 1;
        }
    }
}

/// `PosStemPoints`: points on a horizontal or vertical stem's edge move
/// with that edge.
fn pos_stem_points(gd: &mut GlyphData, gc: &GenericChange, has_dstems: bool, x_dir: bool) {
    let flag = if x_dir { TF_X } else { TF_Y };
    let k = kn(x_dir);
    let (xd, nxd) = (b01(x_dir), b01(!x_dir));
    for i in 0..gd.pcnt {
        if gd.points[i].sp.is_none() {
            continue;
        }
        let pd = &gd.points[i];
        let (mut best, mut bdist, mut best_is_l): (Option<usize>, f64, bool) = (None, 0.0, false);
        for (j, &t) in pd.prevstems.iter().enumerate() {
            let ts = &gd.stems[t];
            if ts.toobig == 0 && ts.unit.x == nxd && real_near(ts.unit.y, xd) {
                let sbase = if pd.prev_is_l[j] { ts.left } else { ts.right };
                let dist = (pd.base.x - sbase.x).mul_add(xd, -((pd.base.y - sbase.y) * nxd));
                if best.is_none() || dist.abs() < bdist.abs() {
                    best = Some(t);
                    bdist = dist;
                    best_is_l = pd.prev_is_l[j];
                }
            }
        }
        for (j, &t) in pd.nextstems.iter().enumerate() {
            let ts = &gd.stems[t];
            if ts.toobig == 0 && ts.unit.x == nxd && ts.unit.y == xd {
                let sbase = if pd.next_is_l[j] { ts.left } else { ts.right };
                let dist = (pd.base.x - sbase.x).mul_add(xd, -((pd.base.y - sbase.y) * nxd));
                if best.is_none() || dist.abs() < bdist.abs() {
                    best = Some(t);
                    bdist = dist;
                    best_is_l = pd.next_is_l[j];
                }
            }
        }
        let Some(b) = best else { continue };
        let bs = &gd.stems[b];
        // Inner points at diagonal intersections are for the diagonal stem
        // processor.
        if has_dstems && (pd.x_corner == 2 || pd.y_corner == 2) && bs.chunks.iter().any(|c| (c.l == Some(i) || c.r == Some(i)) && (c.stemcheat == 2 || c.stemcheat == 3)) {
            continue;
        }
        let stem_scale = if gc.stem_threshold > 0.0 {
            if bs.width > gc.stem_threshold { gc.stem_width_scale } else { gc.stem_height_scale }
        } else if x_dir {
            gc.stem_width_scale
        } else {
            gc.stem_height_scale
        };
        if !x_dir {
            bdist = -bdist;
        }
        let v = if best_is_l { bdist.mul_add(stem_scale, bs.newleft.get(k)) } else { bdist.mul_add(stem_scale, bs.newright.get(k)) };
        let pd = &mut gd.points[i];
        pd.newpos.set(k, v);
        pd.touched |= flag;
        pd.posdir = Bp::new(nxd, xd);
    }
}

/// `InterpolateBetweenEdges`: `coord` between the nearest stem edges
/// around it (or the bounds).
fn interpolate_between_edges(gd: &GlyphData, coord: f64, min: f64, max: f64, min_new: f64, max_new: f64, x_dir: bool) -> f64 {
    let (mut prev_pos, mut next_pos) = (-1e4, 1e4);
    let (mut prev_new, mut next_new) = (0.0, 0.0);
    let b = if x_dir { &gd.vbundle } else { &gd.hbundle };
    for &s in b.as_ref().map_or(&[][..], |b| &b.stemlist[..]) {
        let st = &gd.stems[s];
        let start = if x_dir { st.left.x } else { st.right.y };
        let end = if x_dir { st.right.x } else { st.left.y };
        if start >= min && start <= max {
            if start < coord && start > prev_pos {
                prev_pos = start;
                prev_new = if x_dir { st.newleft.x } else { st.newright.y };
            }
            if start > coord && start < next_pos {
                next_pos = start;
                next_new = if x_dir { st.newleft.x } else { st.newright.y };
            }
        }
        if end >= min && end <= max {
            if end > coord && end < next_pos {
                next_pos = end;
                next_new = if x_dir { st.newright.x } else { st.newleft.y };
            }
            if end < coord && end > prev_pos {
                prev_pos = end;
                prev_new = if x_dir { st.newright.x } else { st.newleft.y };
            }
        }
    }
    if prev_pos > -1e4 && next_pos < 1e4 {
        interpolate_val(prev_pos, next_pos, prev_new, next_new, coord)
    } else if prev_pos > -1e4 {
        interpolate_val(prev_pos, max, prev_new, max_new, coord)
    } else if next_pos < 1e4 {
        interpolate_val(min, next_pos, min_new, next_new, coord)
    } else {
        interpolate_val(min, max, min_new, max_new, coord)
    }
}

fn axis(b: &DBounds, x_dir: bool) -> (f64, f64) {
    if x_dir { (b.minx, b.maxx) } else { (b.miny, b.maxy) }
}

/// `InterpolateStrong`: extrema and corners not yet placed.
fn interpolate_strong(gd: &mut GlyphData, orig_b: &DBounds, new_b: &DBounds, x_dir: bool) {
    let flag = if x_dir { TF_X } else { TF_Y };
    let mask = flag | TF_D;
    let k = kn(x_dir);
    let ((min, max), (min_new, max_new)) = (axis(orig_b, x_dir), axis(new_b, x_dir));
    for i in 0..gd.pcnt {
        let Some(sp) = gd.points[i].sp else { continue };
        if gd.points[i].touched & mask == 0 && (gd.sp.is_extremum_k(sp, k) || is_angle_point(gd, sp)) {
            let coord = gd.points[i].base.get(k);
            let new = interpolate_between_edges(gd, coord, min, max, min_new, max_new, x_dir);
            let pd = &mut gd.points[i];
            pd.newpos.set(k, new);
            pd.touched |= flag;
            pd.posdir = Bp::new(b01(!x_dir), b01(x_dir));
        }
    }
}

/// `InterpolateWeak`: the remaining points between placed neighbours,
/// then the control points.
fn interpolate_weak(gd: &mut GlyphData, orig_b: &DBounds, new_b: &DBounds, scale: f64, x_dir: bool) {
    let flag = if x_dir { TF_X } else { TF_Y };
    let mask = flag | TF_D;
    let k = kn(x_dir);
    let ((min, max), (min_new, max_new)) = (axis(orig_b, x_dir), axis(new_b, x_dir));
    let posdir = Bp::new(b01(!x_dir), b01(x_dir));
    for i in 0..gd.pcnt {
        let Some(sp) = gd.points[i].sp else { continue };
        if gd.points[i].touched & mask != 0 {
            continue;
        }
        let coord = gd.points[i].base.get(k);
        if gd.sp.p[sp].prev.is_none() || gd.sp.p[sp].next.is_none() {
            continue;
        }
        let mut fpd = gd.ptindex[gd.sp.pfrom(sp)];
        while gd.points[fpd].touched & mask == 0 && fpd != i && gd.points[fpd].sp.is_some_and(|p| gd.sp.p[p].prev.is_some()) {
            fpd = gd.ptindex[gd.sp.pfrom(gd.points[fpd].sp.unwrap())];
        }
        let mut tpd = gd.ptindex[gd.sp.nto(sp)];
        while gd.points[tpd].touched & mask == 0 && tpd != i && gd.points[tpd].sp.is_some_and(|p| gd.sp.p[p].next.is_some()) {
            tpd = gd.ptindex[gd.sp.nto(gd.points[tpd].sp.unwrap())];
        }
        let (f, t) = (&gd.points[fpd], &gd.points[tpd]);
        let (fb, tb) = (f.base.get(k), t.base.get(k));
        if f.touched & mask != 0 && t.touched & mask != 0 && fb != tb && ((fb <= coord && coord <= tb) || (tb <= coord && coord <= fb)) {
            let new = interpolate_val(fb, tb, f.newpos.get(k), t.newpos.get(k), coord);
            let pd = &mut gd.points[i];
            pd.newpos.set(k, new);
            pd.touched |= flag;
            pd.posdir = posdir;
        }
    }
    // FontForge doubts any point is still loose here.
    for i in 0..gd.pcnt {
        if gd.points[i].sp.is_none() || gd.points[i].touched & mask != 0 {
            continue;
        }
        let coord = gd.points[i].base.get(k);
        let new = interpolate_between_edges(gd, coord, min, max, min_new, max_new, x_dir);
        let pd = &mut gd.points[i];
        pd.newpos.set(k, new);
        pd.touched |= flag;
        pd.posdir = posdir;
    }
    let order2 = gd.order2;
    let cp = |coord: f64, pb: f64, ob: f64, pn: f64, on: f64| {
        if coord == pb {
            pn
        } else if (coord >= ob && coord <= pb) || (coord <= ob && coord >= pb) {
            interpolate_val(pb, ob, pn, on, coord)
        } else {
            (coord - pb).mul_add(scale, pn)
        }
    };
    for i in 0..gd.pcnt {
        let Some(sp) = gd.points[i].sp else { continue };
        let pt = gd.sp.p[sp].clone();
        let (pb, pn) = (gd.points[i].base.get(k), gd.points[i].newpos.get(k));
        if !pt.noprevcp && !order2 && pt.prev.is_some() {
            let f = &gd.points[gd.ptindex[gd.sp.pfrom(sp)]];
            let v = cp(pt.prevcp.get(k), pb, f.base.get(k), pn, f.newpos.get(k));
            gd.points[i].newprev.set(k, v);
        } else if !order2 {
            gd.points[i].newprev.set(k, pn);
        }
        if !pt.nonextcp && pt.next.is_some() {
            let ti = gd.ptindex[gd.sp.nto(sp)];
            let t = &gd.points[ti];
            let v = cp(pt.nextcp.get(k), pb, t.base.get(k), pn, t.newpos.get(k));
            gd.points[i].newnext.set(k, v);
            if order2 {
                gd.points[ti].newprev.set(k, v);
            }
        } else {
            gd.points[i].newnext.set(k, pn);
        }
    }
    if order2 {
        for pd in gd.points.iter_mut().take(gd.pcnt) {
            if pd.sp.is_some() && pd.ttfindex == 0xffff {
                pd.newpos.set(k, (pd.newnext.get(k) + pd.newprev.get(k)) / 2.0);
            }
        }
    }
}

/// `InterpolateAnchorPoints`.
fn interpolate_anchor_points(gd: &GlyphData, anchors: &mut [crate::font::Anchor], orig_b: &DBounds, new_b: &DBounds, scale: f64, x_dir: bool) {
    let ((min, max), (min_new, max_new)) = (axis(orig_b, x_dir), axis(new_b, x_dir));
    for ap in anchors.iter_mut() {
        let coord = if x_dir { ap.x } else { ap.y };
        // Anchors may lie outside the bounds.
        let new = if coord >= min && coord <= max {
            interpolate_between_edges(gd, coord, min, max, min_new, max_new, x_dir)
        } else if coord < min {
            (-(min - coord)).mul_add(scale, min_new)
        } else {
            (coord - max).mul_add(scale, max_new)
        };
        if x_dir {
            ap.x = new;
        } else {
            ap.y = new;
        }
    }
}

// ------------------------------------------------------- diagonal stems

/// `PrepareDStemList`: the usable diagonal stems with their end points,
/// left to right.
fn prepare_dstem_list(gd: &mut GlyphData) -> Vec<usize> {
    let mut keyed: Vec<(Bp, usize)> = Vec::new();
    for i in 0..gd.stems.len() {
        let st = &gd.stems[i];
        if st.toobig != 0 || (st.unit.y > -0.05 && st.unit.y < 0.05) || (st.unit.x > -0.05 && st.unit.x < 0.05) || st.activecnt == 0 || st.lpcnt == 0 || st.rpcnt == 0 {
            continue;
        }
        let (mut prevlsp, mut prevrsp, mut prevlep, mut prevrep) = (1e4, 1e4, -1e4, -1e4);
        let (mut ls, mut rs, mut le, mut re) = (None, None, None, None);
        for c in &st.chunks {
            if let Some(l) = c.l {
                let b = gd.points[l].base;
                let lpos = (b.x - st.left.x).mul_add(st.unit.x, (b.y - st.left.y) * st.unit.y);
                if lpos < prevlsp {
                    ls = Some(l);
                    prevlsp = lpos;
                }
                if lpos > prevlep {
                    le = Some(l);
                    prevlep = lpos;
                }
            }
            if let Some(r) = c.r {
                let b = gd.points[r].base;
                let rpos = (b.x - st.right.x).mul_add(st.unit.x, (b.y - st.right.y) * st.unit.y);
                if rpos < prevrsp {
                    rs = Some(r);
                    prevrsp = rpos;
                }
                if rpos > prevrep {
                    re = Some(r);
                    prevrep = rpos;
                }
            }
        }
        let (Some(ls), Some(rs), Some(le), Some(re)) = (ls, rs, le, re) else { continue };
        let key = if st.unit.y > 0.0 { gd.points[ls].base } else { gd.points[rs].base };
        gd.stems[i].keypts = [Some(ls), Some(le), Some(rs), Some(re)];
        keyed.push((key, i));
    }
    c_qsort(&mut keyed, ds_cmp);
    keyed.into_iter().map(|k| k.1).collect()
}

/// `MovePointToDiag`: the point onto the stem's new edge, along the way
/// it was moved before (or across the stem's main direction).
fn move_point_to_diag(gd: &mut GlyphData, pd: usize, stem: usize, is_l: bool) {
    let st = &gd.stems[stem];
    let (base, nu) = (if is_l { st.newleft } else { st.newright }, st.newunit);
    let p = &gd.points[pd];
    let (fv, ptpos) = if p.touched == 0 {
        (if st.unit.x.abs() > st.unit.y.abs() { Bp::new(0.0, 1.0) } else { Bp::new(1.0, 0.0) }, p.base)
    } else {
        (p.posdir, p.newpos)
    };
    let d = nu.x.mul_add(fv.y, -(nu.y * fv.x));
    let da = (base.x - ptpos.x).mul_add(fv.y, -((base.y - ptpos.y) * fv.x));
    if d.abs() > 0.0 {
        let p = &mut gd.points[pd];
        p.newpos.x = (-(da / d)).mul_add(nu.x, base.x);
        p.newpos.y = (-(da / d)).mul_add(nu.y, base.y);
        if p.touched & TF_D != 0 && (p.posdir.x != nu.x || p.posdir.y != nu.y) {
            p.touched |= TF_X;
            p.touched |= TF_Y;
        } else {
            p.touched |= TF_D;
        }
        p.posdir = nu;
    }
}

/// `GetDStemBounds`: narrows `prev`/`next` to the stem edges of the other
/// bundle just before and after the diagonal's extent.
fn dstem_bounds(gd: &GlyphData, stem: usize, prev: &mut f64, next: &mut f64, x_dir: bool) {
    let st = &gd.stems[stem];
    let roff = (st.right.x - st.left.x).mul_add(st.unit.x, (st.right.y - st.left.y) * st.unit.y);
    let maxact = st.activecnt - 1;
    let (a0, am) = (st.active[0], st.active[maxact]);
    let (mut dstart, mut dend);
    if st.unit.y > 0.0 {
        dstart = if x_dir { (a0.start - roff).mul_add(st.unit.x, st.right.x) } else { a0.start.mul_add(st.unit.y, st.left.y) };
        dend = if x_dir { am.end.mul_add(st.unit.x, st.left.x) } else { (am.end - roff).mul_add(st.unit.y, st.right.y) };
    } else {
        dstart = if x_dir { a0.start.mul_add(st.unit.x, st.left.x) } else { (a0.start - roff).mul_add(st.unit.y, st.right.y) };
        dend = if x_dir { (am.end - roff).mul_add(st.unit.x, st.right.x) } else { am.end.mul_add(st.unit.y, st.left.y) };
    }
    if dstart > dend {
        std::mem::swap(&mut dstart, &mut dend);
    }
    for s in bundle(gd, x_dir) {
        let hv = &gd.stems[s];
        let hvstart = if x_dir { hv.left.x } else { hv.right.y };
        let hvend = if x_dir { hv.right.x } else { hv.left.y };
        if hvend > *prev && hvend <= dstart {
            *prev = hvend;
        } else if hvstart < *next && hvstart >= dend {
            *next = hvstart;
        }
    }
}

/// `AlignPointPair`: the stub ends of a diagonal keep their alignment.
fn align_point_pair(gd: &mut GlyphData, stem: usize, lpd: usize, rpd: usize, hscale: f64, vscale: f64) {
    let (l, r) = (&gd.points[lpd], &gd.points[rpd]);
    if (l.base.x == r.base.x && l.newpos.x == r.newpos.x) || (l.base.y == r.base.y && l.newpos.y == r.newpos.y) {
        return;
    }
    let st = &gd.stems[stem];
    let (u, nu) = (st.unit, st.newunit);
    // pow does not contract.
    let (a, b) = (hscale * u.x, vscale * u.y);
    let dscale = (a * a + b * b).sqrt();
    let (mv, fixed) = if !is_point_fixed(r.touched) {
        (rpd, lpd)
    } else if !is_point_fixed(l.touched) {
        (lpd, rpd)
    } else {
        return;
    };
    let (m, f) = (&gd.points[mv], &gd.points[fixed]);
    let off = (m.base.x - f.base.x).mul_add(u.x, (m.base.y - f.base.y) * u.y);
    let newoff = (m.newpos.x - f.newpos.x).mul_add(nu.x, (m.newpos.y - f.newpos.y) * nu.y);
    let delta = off.mul_add(dscale, -newoff);
    let m = &mut gd.points[mv];
    m.newpos.x = delta.mul_add(nu.x, m.newpos.x);
    m.newpos.y = delta.mul_add(nu.y, m.newpos.y);
}

fn is_hv_of(st: &super::super::stemdb::StemData, x_dir: bool) -> bool {
    st.toobig == 0 && st.unit.x == b01(!x_dir) && st.unit.y == b01(x_dir)
}

/// `CorrectDPointPos`: a diagonal point moved past the stem of the other
/// direction it follows comes back to its side of it.
#[allow(clippy::too_many_arguments)]
fn correct_dpoint_pos(gd: &mut GlyphData, pd: usize, stem: usize, scale: f64, next: bool, x_dir: bool) -> bool {
    let flag = if x_dir { TF_X } else { TF_Y };
    let k = kn(x_dir);
    if is_point_fixed(gd.points[pd].touched) {
        return false;
    }
    let Some(sp) = gd.points[pd].sp else { return false };
    let Some(mut npd) = neighbour(gd, sp, next) else { return false };
    if gd.is_stem_assigned_to_point(npd, stem, !next).is_some() {
        return false;
    }
    let (pnu, ppu) = (gd.points[pd].nextunit, gd.points[pd].prevunit);
    let dots = |gd: &GlyphData, n: usize| (pnu.x.mul_add(gd.points[n].nextunit.x, pnu.y * gd.points[n].nextunit.y), ppu.x.mul_add(gd.points[n].prevunit.x, ppu.y * gd.points[n].prevunit.y));
    let (mut ndot, mut pdot) = dots(gd, npd);
    let mut found = false;
    while npd != pd && (ndot > 0.0 || pdot > 0.0) {
        let n = &gd.points[npd];
        if n.touched & flag != 0 {
            found = n.prevstems.iter().chain(&n.nextstems).any(|&t| is_hv_of(&gd.stems[t], x_dir));
        }
        if found {
            break;
        }
        let Some(nsp) = n.sp else { break };
        let Some(nn) = neighbour(gd, nsp, next) else { break };
        npd = nn;
        (ndot, pdot) = dots(gd, npd);
    }
    if !found {
        return false;
    }
    let coord_orig = gd.points[pd].base.get(k);
    let mut coord_new = gd.points[pd].newpos.get(k);
    let base_orig = gd.points[npd].base.get(k);
    let base_new = gd.points[npd].newpos.get(k);
    if (coord_orig > base_orig && coord_new <= base_new) || (coord_orig < base_orig && coord_new >= base_new) {
        coord_new = (coord_orig - base_orig).mul_add(scale, base_new);
        let nu = gd.stems[stem].newunit;
        let p = &mut gd.points[pd];
        if x_dir {
            p.newpos.y = nu.y.mul_add((coord_new - p.newpos.x) / nu.x, p.newpos.y);
            p.newpos.x = coord_new;
        } else {
            p.newpos.x = nu.x.mul_add((coord_new - p.newpos.y) / nu.y, p.newpos.x);
            p.newpos.y = coord_new;
        }
        return true;
    }
    false
}

/// `ShiftDependent`: extrema and corners beside a diagonal's point keep
/// their distance to it, scaled.
#[allow(clippy::too_many_arguments)]
fn shift_dependent(gd: &mut GlyphData, pd: usize, stem: usize, cscale: f64, next: bool, is_l: bool, x_dir: bool) {
    let flag = if x_dir { TF_X } else { TF_Y };
    let k = kn(x_dir);
    // A side another diagonal holds is that one's.
    {
        let p = &gd.points[pd];
        let list = if next { &p.nextstems } else { &p.prevstems };
        if list.iter().any(|&t| t != stem && gd.stems[t].toobig == 0 && is_diag(gd.stems[t].unit)) {
            return;
        }
    }
    let unit = gd.stems[stem].unit;
    let from_min = (x_dir && is_l && unit.y > 0.0) || (x_dir && !is_l && unit.y < 0.0) || (!x_dir && !is_l);
    let Some(sp) = gd.points[pd].sp else { return };
    let Some(mut npd) = neighbour(gd, sp, next) else { return };
    if gd.is_stem_assigned_to_point(npd, stem, !next).is_some() {
        return;
    }
    let (pnu, ppu, pbase) = (gd.points[pd].nextunit, gd.points[pd].prevunit, gd.points[pd].base);
    let state = |gd: &GlyphData, n: usize| {
        let q = &gd.points[n];
        (
            pnu.x.mul_add(q.nextunit.x, pnu.y * q.nextunit.y),
            ppu.x.mul_add(q.prevunit.x, ppu.y * q.prevunit.y),
            (q.base.x - pbase.x).mul_add(unit.y, -((q.base.y - pbase.y) * unit.x)),
            q.base.get(k) - pbase.get(k),
        )
    };
    let (mut ndot, mut pdot, mut off, mut dist) = state(gd, npd);
    let mut dstem = None;
    while npd != pd && (ndot > 0.0 || pdot > 0.0) && gd.points[npd].touched & flag == 0 && ((is_l && off <= 0.0) || (!is_l && off >= 0.0) || (from_min && dist <= 0.0) || (!from_min && dist >= 0.0)) {
        // A point on a diagonal stem is not for strong interpolation, done
        // or not.
        {
            let n = &gd.points[npd];
            if dstem.is_none() {
                dstem = n.prevstems.iter().chain(&n.nextstems).copied().find(|&t| gd.stems[t].toobig == 0 && is_diag(gd.stems[t].unit));
            }
        }
        if dstem.is_some() {
            break;
        }
        let nsp = gd.points[npd].sp.unwrap();
        if gd.sp.is_extremum_k(nsp, k) || is_angle_point(gd, nsp) {
            let v = (gd.points[npd].base.get(k) - pbase.get(k)).mul_add(cscale, gd.points[pd].newpos.get(k));
            let n = &mut gd.points[npd];
            n.newpos.set(k, v);
            n.touched |= flag;
            n.posdir = Bp::new(b01(!x_dir), b01(x_dir));
        }
        let Some(nn) = neighbour(gd, nsp, next) else { break };
        npd = nn;
        (ndot, pdot, off, dist) = state(gd, npd);
    }
}

/// `PreferredDStem`: of diagonals sharing an edge, the longest places it.
fn preferred_dstem(gd: &GlyphData, pd: usize, stem: usize, next: bool) -> bool {
    let p = &gd.points[pd];
    let list = if next { &p.nextstems } else { &p.prevstems };
    !list.iter().any(|&t| t != stem && gd.stems[t].toobig == 0 && is_diag(gd.stems[t].unit) && gd.stems[t].clen > gd.stems[stem].clen)
}

/// `FixDStem`.
fn fix_dstem(gd: &mut GlyphData, stem: usize, orig_b: &DBounds, new_b: &DBounds, gc: &GenericChange) {
    // The ratios the stem's surroundings scale by: the counter it crosses,
    // between the stems of the other direction around it.
    let mut sb = DBounds { minx: orig_b.minx, maxx: orig_b.maxx, ..Default::default() };
    dstem_bounds(gd, stem, &mut sb.minx, &mut sb.maxx, true);
    let (mut min, mut max, mut min_new, mut max_new) = (orig_b.minx, orig_b.maxx, new_b.minx, new_b.maxx);
    for s in bundle(gd, true) {
        let hv = &gd.stems[s];
        if (real_near(hv.left.x, min) && real_near(hv.right.x, max)) || (real_near(hv.left.x, max) && real_near(hv.right.x, min)) {
            continue;
        }
        if hv.left.x >= sb.maxx && hv.left.x < max {
            max = hv.left.x;
            max_new = hv.newleft.x;
        } else if hv.right.x <= sb.minx && hv.right.x > min {
            min = hv.right.x;
            min_new = hv.newright.x;
        }
    }
    if max == min {
        gd.stems[stem].toobig = 1;
        return;
    }
    let hscale = (max_new - min_new) / (max - min);
    sb.miny = orig_b.miny;
    sb.maxy = orig_b.maxy;
    dstem_bounds(gd, stem, &mut sb.miny, &mut sb.maxy, false);
    (min, max, min_new, max_new) = (orig_b.miny, orig_b.maxy, new_b.miny, new_b.maxy);
    for s in bundle(gd, false) {
        let hv = &gd.stems[s];
        if hv.left.y == min && hv.right.y == max {
            continue;
        }
        if hv.right.y >= sb.maxy && hv.right.y < max {
            max = hv.right.y;
            max_new = hv.newright.y;
        } else if hv.left.y <= sb.miny && hv.left.y > min {
            min = hv.left.y;
            min_new = hv.newleft.y;
        }
    }
    if max == min {
        gd.stems[stem].toobig = 1;
        return;
    }
    let vscale = (max_new - min_new) / (max - min);

    // The desired width: the stem's edges scaled as horizontal and
    // vertical stems are.
    let (hscale1, vscale1) = if gc.stem_threshold > 0.0 {
        let v = if gd.stems[stem].width > gc.stem_threshold { gc.stem_width_scale } else { gc.stem_height_scale };
        (v, v)
    } else {
        (gc.stem_height_scale, gc.stem_width_scale)
    };
    let st = &mut gd.stems[stem];
    st.newleft = Bp::new(st.left.x * vscale1, st.left.y * hscale1);
    st.newright = Bp::new(st.right.x * vscale1, st.right.y * hscale1);
    st.newunit = Bp::new(st.unit.x * vscale1, st.unit.y * hscale1);
    let hyp = (st.newunit.x * st.newunit.x + st.newunit.y * st.newunit.y).sqrt();
    st.newunit.x /= hyp;
    st.newunit.y /= hyp;
    let des_w = (st.newright.x - st.newleft.x).mul_add(st.newunit.y, -((st.newright.y - st.newleft.y) * st.newunit.x));

    // Italic stems have their edges at the baseline, maybe outside the
    // bounds.
    let (mut left, mut right) = (st.left, st.right);
    if left.x < orig_b.minx {
        left.y += ((orig_b.minx - left.x) * st.unit.y) / st.unit.x;
        left.x = orig_b.minx;
    }
    if right.x < orig_b.minx {
        right.y += ((orig_b.minx - right.x) * st.unit.y) / st.unit.x;
        right.x = orig_b.minx;
    }
    // Where the edges would go without a diagonal processor.
    let nl = Bp::new(
        interpolate_between_edges(gd, left.x, orig_b.minx, orig_b.maxx, new_b.minx, new_b.maxx, true),
        interpolate_between_edges(gd, left.y, orig_b.miny, orig_b.maxy, new_b.miny, new_b.maxy, false),
    );
    let nr = Bp::new(
        interpolate_between_edges(gd, right.x, orig_b.minx, orig_b.maxx, new_b.minx, new_b.maxx, true),
        interpolate_between_edges(gd, right.y, orig_b.miny, orig_b.maxy, new_b.miny, new_b.maxy, false),
    );
    let st = &mut gd.stems[stem];
    st.newleft = nl;
    st.newright = nr;
    if st.bundle.is_some() && st.bundle == Some(Bundle::I) {
        st.newunit = st.unit;
    } else {
        st.newunit = Bp::new(st.unit.x * hscale, st.unit.y * vscale);
        let hyp = (st.newunit.x * st.newunit.x + st.newunit.y * st.newunit.y).sqrt();
        st.newunit.x /= hyp;
        st.newunit.y /= hyp;
    }
    let nu = st.newunit;
    let mut new_w = (st.newright.x - st.newleft.x).mul_add(nu.y, -((st.newright.y - st.newleft.y) * nu.x));
    if new_w < 0.0 {
        std::mem::swap(&mut st.newleft, &mut st.newright);
        new_w = -new_w;
    }
    let mut l_to_r = Bp::new(nu.y, -nu.x);
    if (st.newright.x - st.newleft.x).mul_add(l_to_r.x, (st.newright.y - st.newleft.y) * l_to_r.y) < 0.0 {
        l_to_r = Bp::new(-l_to_r.x, -l_to_r.y);
    }

    // Points on its edges already fixed both ways.
    let (mut lfixed, mut rfixed) = (None, None);
    for i in 0..gd.pcnt {
        if lfixed.is_some() && rfixed.is_some() {
            break;
        }
        if gd.points[i].sp.is_none() {
            continue;
        }
        let nextidx = gd.is_stem_assigned_to_point(i, stem, true);
        let previdx = gd.is_stem_assigned_to_point(i, stem, false);
        if (nextidx.is_some() || previdx.is_some()) && is_point_fixed(gd.points[i].touched) {
            let is_l = match nextidx {
                None => gd.points[i].prev_is_l[previdx.unwrap()],
                Some(n) => gd.points[i].next_is_l[n],
            };
            if is_l {
                lfixed = Some(i);
            } else {
                rfixed = Some(i);
            }
        }
    }
    match (lfixed, rfixed) {
        (Some(_), Some(_)) => {
            gd.stems[stem].toobig = 1;
            return;
        }
        (Some(l), None) => {
            let p = gd.points[l].newpos;
            let st = &mut gd.stems[stem];
            st.newleft = p;
            st.newright = Bp::new(des_w.mul_add(l_to_r.x, p.x), des_w.mul_add(l_to_r.y, p.y));
        }
        (None, Some(r)) => {
            let p = gd.points[r].newpos;
            let st = &mut gd.stems[stem];
            st.newright = p;
            st.newleft = Bp::new((-des_w).mul_add(l_to_r.x, p.x), (-des_w).mul_add(l_to_r.y, p.y));
        }
        (None, None) => {
            let half = (des_w - new_w) / 2.0;
            let st = &mut gd.stems[stem];
            st.newleft = Bp::new((-half).mul_add(l_to_r.x, st.newleft.x), (-half).mul_add(l_to_r.y, st.newleft.y));
            st.newright = Bp::new(half.mul_add(l_to_r.x, st.newright.x), half.mul_add(l_to_r.y, st.newright.y));
        }
    }

    // The direction untouched points prefer.
    let unit = gd.stems[stem].unit;
    let pref_y = unit.y.abs() > unit.x.abs();
    let ((min, max), (min_new, max_new)) = (axis(orig_b, !pref_y), axis(new_b, !pref_y));
    for i in 0..gd.pcnt {
        if gd.points[i].sp.is_none() {
            continue;
        }
        let nextidx = gd.is_stem_assigned_to_point(i, stem, true);
        let previdx = gd.is_stem_assigned_to_point(i, stem, false);
        if (nextidx.is_none() && previdx.is_none()) || is_point_fixed(gd.points[i].touched) {
            continue;
        }
        if (nextidx.is_some() && !preferred_dstem(gd, i, stem, true)) || (previdx.is_some() && !preferred_dstem(gd, i, stem, false)) {
            continue;
        }
        let is_l = match nextidx {
            None => gd.points[i].prev_is_l[previdx.unwrap()],
            Some(n) => gd.points[i].next_is_l[n],
        };
        // Onto the diagonal (perhaps still outside the bounds).
        move_point_to_diag(gd, i, stem, is_l);
        if !is_point_fixed(gd.points[i].touched) {
            // Then between the stem edges of the preferred direction, which
            // also keeps it in step with expanded serifs.
            let coord_new = interpolate_between_edges(gd, gd.points[i].base.get(usize::from(pref_y)), min, max, min_new, max_new, !pref_y);
            let nu = gd.stems[stem].newunit;
            let p = &mut gd.points[i];
            if pref_y {
                p.newpos.x = nu.x.mul_add((coord_new - p.newpos.y) / nu.y, p.newpos.x);
                p.newpos.y = coord_new;
            } else {
                p.newpos.y = nu.y.mul_add((coord_new - p.newpos.x) / nu.x, p.newpos.y);
                p.newpos.x = coord_new;
            }
        }
        // Points moved into a stem of the other direction come back out.
        let vmap = if gc.use_vert_mapping { gc.v_scale } else { gc.vcounter_scale };
        let cscale = if pref_y { gc.hcounter_scale } else { vmap };
        let sc = if pref_y { hscale } else { vscale };
        if !correct_dpoint_pos(gd, i, stem, sc, true, pref_y) {
            shift_dependent(gd, i, stem, cscale, true, is_l, pref_y);
        }
        if !correct_dpoint_pos(gd, i, stem, sc, false, pref_y) {
            shift_dependent(gd, i, stem, cscale, false, is_l, pref_y);
        }
        let cscale = if pref_y { vmap } else { gc.hcounter_scale };
        shift_dependent(gd, i, stem, cscale, true, is_l, !pref_y);
        shift_dependent(gd, i, stem, cscale, false, is_l, !pref_y);
    }

    // The ends of a stub diagonal (a slash, a less-than) stay aligned as
    // they were.
    let kp = gd.stems[stem].keypts;
    let linked = |gd: &GlyphData, a: usize, b: usize| {
        let (sa, sb) = (gd.points[a].sp.unwrap(), gd.points[b].sp.unwrap());
        gd.sp.p[sa].next.is_some_and(|n| gd.sp.s[n].to == sb) || gd.sp.p[sa].prev.is_some_and(|p| gd.sp.s[p].from == sb)
    };
    for (a, b) in [(0, 2), (1, 3)] {
        let (Some(pa), Some(pb)) = (kp[a], kp[b]) else { continue };
        if pa != pb && linked(gd, pa, pb) {
            align_point_pair(gd, stem, pa, pb, hscale, vscale);
        }
    }
}

// ------------------------------------------------------------ ChangeGlyph

/// The glyph lib entries that describe its points one by one.
fn point_keys() -> [&'static str; 7] {
    [super::super::POINT_TYPES, super::super::POINT_SELECTED, super::super::DONT, crate::order2::IMPLIED, crate::order2::KEEPCP, crate::order2::LEADCP, crate::order2::STALE]
}

fn dbounds_merge(b: &mut DBounds, t: DBounds) {
    let empty = |b: &DBounds| b.minx == 0.0 && b.maxx == 0.0 && b.miny == 0.0 && b.maxy == 0.0;
    if empty(b) {
        *b = t;
    } else if !empty(&t) {
        b.minx = b.minx.min(t.minx);
        b.maxx = b.maxx.max(t.maxx);
        b.miny = b.miny.min(t.miny);
        b.maxy = b.maxy.max(t.maxy);
    }
}

/// `SplineCharLayerFindBounds`: the references, then the contours `sp`.
fn layer_bounds(font: &Font, idx: usize, sp: &Splines) -> DBounds {
    let mut b = DBounds::default();
    for c in &font.glyphs[idx].components {
        if let Some((x0, y0, x1, y1)) = crate::font::path_bounds(&font.ref_splines(c)) {
            dbounds_merge(&mut b, DBounds { minx: x0, maxx: x1, miny: y0, maxy: y1 });
        }
    }
    let sets: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
    dbounds_merge(&mut b, sp.sets_find_bounds(&sets));
    b
}

/// The glyph's hints, as GlyphDataBuild reads them with `use_existing`.
fn existing_hints(g: &Glyph) -> Existing {
    let (hstem, vstem) = crate::splinesave::glyph_stem_lists(g);
    Existing { hstem, vstem, dstem: crate::fvtrans::dhints(g).unwrap_or_default() }
}

fn debug_on() -> bool {
    std::env::var("FONTWORKS_CG_DEBUG").is_ok()
}

/// `ChangeGlyph`: `sc` becomes `orig`'s contours changed as `gc` says
/// (`sc == orig` changes a glyph in place).
pub fn change_glyph(font: &mut Font, sc: usize, orig: usize, gc: &mut GenericChange) {
    let order2 = crate::order2::is_quadratic_font(font);
    let owidth = font.glyphs[orig].advance;
    if sc != orig {
        let o = font.glyphs[orig].clone();
        let g = &mut font.glyphs[sc];
        g.contours = o.contours.clone();
        for k in point_keys() {
            match o.lib.get(k) {
                Some(v) => g.lib.insert(k.to_string(), v.clone()),
                None => g.lib.remove(k),
            };
        }
        g.anchors = o.anchors.clone();
        let kinds = crate::font::anchor_kinds(&o);
        crate::font::set_anchor_kinds(g, &kinds);
    }
    let mut bd = BlueData::default();
    init_zone_mappings(&mut gc.m, &mut bd, gc.v_scale);

    if expanded(gc) {
        let ratio = gc.stem_height_add / gc.stem_width_add;
        let (add, s0, s3) = if ratio > 1.0 { (gc.stem_width_add, 1.0, 1.0 / ratio) } else { (gc.stem_height_add, ratio, 1.0) };
        let mut si = StrokeInfo { stroke_type: StrokeType::Round, rmov: Rmov::Contour, ..Default::default() };
        si.translate_ps_args(Join::Miter, Cap::Square);
        if add >= 0.0 {
            si.width = add;
            si.removeinternal = true;
        } else {
            si.width = -add;
            si.removeexternal = true;
        }
        // With a ratio of 1 the scale stays the identity it was.
        let (r0, r3) = if ratio != 1.0 { if ratio > 1.0 { (1.0, ratio) } else { (1.0 / ratio, 1.0) } } else { (s0, s3) };
        super::super::run(&mut font.glyphs[sc], order2, |sp| {
            let sets: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
            sp.transform_trim(&sets, &[s0, 0.0, 0.0, s3, 0.0, 0.0]);
            // BoldSSStroke: overlaps removed over all contours together.
            let mut temp = sp.stroke_sets(sets, &si, order2);
            if !temp.is_empty() && sp.sets_intersect(&temp) {
                temp = sp.with_sets(temp, |sp| sp.remove_overlap(Overlap::Remove));
            }
            sp.transform_trim(&temp, &[r0, 0.0, 0.0, r3, 0.0, 0.0]);
            sp.sets = temp.into_iter().map(Some).collect();
        });
        if debug_on() {
            for c in &font.glyphs[sc].contours {
                eprintln!("CG {} STROKE{}", font.glyphs[sc].name, c.points.iter().filter(|p| p.on_curve()).map(|p| format!(" {:.3},{:.3}", p.x, p.y)).collect::<String>());
            }
        }
        // The old hints are no longer the stems.
        super::clear_hints(&mut font.glyphs[sc]);
        // Blues grown so the detector snaps the emboldened stems to them.
        for b in bd.blues.iter_mut().take(bd.bluecnt) {
            if b[0] < 0.0 {
                b[0] -= gc.stem_height_add / 2.0;
                b[1] -= gc.stem_height_add / 2.0;
            } else if b[1] > 0.0 {
                b[1] += gc.stem_height_add / 2.0;
                b[0] += gc.stem_height_add / 2.0;
            }
        }
    }

    let orig_b = layer_bounds(font, orig, &glyph_splines(&font.glyphs[orig], order2));
    let mut new_b = orig_b;
    let existing = existing_hints(&font.glyphs[sc]);
    let Some(mut gd) = glyph_data_build_with(font, sc, &bd, Some(&existing)) else { return };
    // (FontForge then puts its local blues back, which nothing reads.)

    // Diagonal stems first: counters between vertical stems need them.
    let dstems = if gc.dstem_control { prepare_dstem_list(&mut gd) } else { Vec::new() };
    stem_resize(&mut gd, &dstems, &orig_b, &mut new_b, gc, true);
    if gc.use_vert_mapping && !gc.m.is_empty() {
        hstem_resize(&mut gd, &orig_b, &mut new_b, gc);
    } else {
        stem_resize(&mut gd, &dstems, &orig_b, &mut new_b, gc, false);
    }
    if debug_on() {
        for (i, st) in gd.stems.iter().enumerate() {
            eprintln!("CG {} stem {i} l={},{} r={},{} u={},{} nl={},{} nr={},{} blue={} master={:?} bbox={}", font.glyphs[sc].name, st.left.x, st.left.y, st.right.x, st.right.y, st.unit.x, st.unit.y, st.newleft.x, st.newleft.y, st.newright.x, st.newright.y, st.blue, i32::from(st.master.is_some()), i32::from(st.bbox));
        }
        eprintln!("CG {} orig_b {} {} {} {} new_b {} {} {} {}", font.glyphs[sc].name, orig_b.minx, orig_b.maxx, orig_b.miny, orig_b.maxy, new_b.minx, new_b.maxx, new_b.miny, new_b.maxy);
        eprintln!("CG {} vb {}", font.glyphs[sc].name, bundle(&gd, true).iter().map(|s| format!(" {s}")).collect::<String>().trim_start());
        eprintln!("CG {} hb {}", font.glyphs[sc].name, bundle(&gd, false).iter().map(|s| format!(" {s}")).collect::<String>().trim_start());
    }
    pos_stem_points(&mut gd, gc, !dstems.is_empty(), true);
    pos_stem_points(&mut gd, gc, !dstems.is_empty(), false);
    if gc.dstem_control {
        for &d in &dstems {
            fix_dstem(&mut gd, d, &orig_b, &new_b, gc);
        }
    }
    // Diagonals may have moved points past the bounds.
    for pd in gd.points.iter().take(gd.pcnt) {
        if pd.sp.is_none() || pd.touched & TF_D == 0 {
            continue;
        }
        if pd.newpos.x < new_b.minx {
            new_b.minx = pd.newpos.x;
        } else if pd.newpos.x > new_b.maxx {
            new_b.maxx = pd.newpos.x;
        }
        if pd.newpos.y < new_b.miny {
            new_b.miny = pd.newpos.y;
        } else if pd.newpos.y > new_b.maxy {
            new_b.maxy = pd.newpos.y;
        }
    }
    interpolate_strong(&mut gd, &orig_b, &new_b, true);
    interpolate_strong(&mut gd, &orig_b, &new_b, false);
    interpolate_weak(&mut gd, &orig_b, &new_b, gc.stem_width_scale, true);
    interpolate_weak(&mut gd, &orig_b, &new_b, gc.stem_height_scale, false);
    if debug_on() {
        for (i, q) in gd.points.iter().enumerate().take(gd.pcnt) {
            if q.sp.is_some() {
                eprintln!("CG {} pt {i} tt={} b={},{} np={},{} nn={},{} nv={},{} t={}", font.glyphs[sc].name, q.ttfindex as i32 as i16 as i32 & 0xffff, q.base.x, q.base.y, q.newpos.x, q.newpos.y, q.newnext.x, q.newnext.y, q.newprev.x, q.newprev.y, q.touched);
            }
        }
    }
    let mut anchors = std::mem::take(&mut font.glyphs[sc].anchors);
    interpolate_anchor_points(&gd, &mut anchors, &orig_b, &new_b, gc.hcounter_scale, true);
    interpolate_anchor_points(&gd, &mut anchors, &orig_b, &new_b, if gc.use_vert_mapping { gc.v_scale } else { gc.vcounter_scale }, false);

    // Every point to its new place.
    let mut sp = std::mem::replace(&mut gd.sp, Splines { p: Vec::new(), s: Vec::new(), sets: Vec::new(), order2 });
    // GlyphDataInit's SCNumberPoints numbered the glyph's own points: in
    // order 2 every point TrueType can imply is implied from now on.
    if order2 {
        for (p, t) in sp.p.iter_mut().zip(&gd.ttfindex) {
            p.implied = *t == 0xffff;
        }
    }
    for pd in gd.points.iter().take(gd.pcnt) {
        if let Some(p) = pd.sp {
            sp.p[p].me = pd.newpos;
            sp.p[p].nextcp = pd.newnext;
            sp.p[p].prevcp = pd.newprev;
        }
    }
    let sets: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
    for &ss in &sets {
        for s in sp.set_splines(ss) {
            sp.refigure(s);
        }
    }
    let new_b = layer_bounds(font, sc, &sp);

    // The side bearings.
    let dx = if gc.center_in_hor_advance == 1 {
        (owidth - (new_b.maxx - new_b.minx)) / 2.0 - new_b.minx
    } else if gc.center_in_hor_advance == 2 {
        (orig_b.minx / (owidth - (orig_b.maxx - orig_b.minx))).mul_add(owidth - (new_b.maxx - new_b.minx), -new_b.minx)
    } else {
        orig_b.minx.mul_add(gc.lsb_scale, gc.lsb_add) - new_b.minx
    };
    sp.transform_trim(&sets, &[1.0, 0.0, 0.0, 1.0, dx, 0.0]);
    anchors.iter_mut().for_each(|a| a.x += dx);
    let new_b = layer_bounds(font, sc, &sp);
    if gc.center_in_hor_advance == 0 {
        // An int16 in the C.
        font.glyphs[sc].advance = ((owidth - orig_b.maxx).mul_add(gc.rsb_scale, gc.rsb_add) + new_b.maxx) as i16 as f64;
    }
    // Subscripts and superscripts move to their height.
    sp.transform_trim(&sets, &[1.0, 0.0, 0.0, 1.0, 0.0, gc.vertical_offset]);
    anchors.iter_mut().for_each(|a| a.y += gc.vertical_offset);

    let g = &mut font.glyphs[sc];
    g.anchors = anchors;
    set_glyph(g, &sp);
    super::clear_hints(g);
    round_glyph(g, 1.0, order2);
    g.mark_changed();
}

// --------------------------------------------------------- small capitals

fn autohint_before_generate() -> bool {
    !matches!(crate::prefs::get("AutoHint"), Some(crate::prefs::Pref::Int(0)))
}

fn lib_flag(g: &Glyph, key: &str) -> bool {
    g.lib.get(&format!("{}{key}", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_boolean) == Some(true)
}

/// `CaseMajorVerticalStemWidth`: the vertical stem width the listed
/// letters use most (by length), snapped to StemSnapV; -1 when none has
/// one. Upright letters are autohinted where FontForge would; italic ones
/// (and those that end up without stems) are hinted deskewed as a copy.
fn case_major_vertical_stem_width(font: &mut Font, list: &[u32], tan_ia: f64) -> f64 {
    const MW: usize = 100;
    let mut widths: Vec<(f64, f64)> = Vec::new();
    let order2 = crate::order2::is_quadratic_font(font);
    for &u in list {
        let Some(sc) = char::from_u32(u).and_then(|c| font.index_of_char(c)) else { continue };
        let (_, v) = crate::splinesave::glyph_stem_lists(&font.glyphs[sc]);
        let g = &font.glyphs[sc];
        if tan_ia == 0.0 && autohint_before_generate() && (lib_flag(g, "changedsincelasthinted") || v.is_empty()) && !lib_flag(g, "manualHints") {
            crate::splinesave::autohint_glyph(font, sc);
        }
        let (_, v) = crate::splinesave::glyph_stem_lists(&font.glyphs[sc]);
        let vstem = if tan_ia == 0.0 && !v.is_empty() {
            v
        } else {
            // A deskewed copy of everything the layer draws (references as
            // they were made), hinted alone.
            let stale = StaleRefs::of(font, &[sc]);
            let mut contours = font.glyphs[sc].contours.clone();
            stale.with(font, sc, |font| {
                for c in &font.glyphs[sc].components {
                    let mut tmp = Glyph { components: vec![c.clone()], ..Default::default() };
                    crate::ops::unlink_refs(font, &mut tmp, None);
                    contours.extend(tmp.contours);
                }
            });
            let mut sp = Splines::from_contours(&contours, order2);
            let sets: Vec<Ss> = sp.sets.iter().flatten().copied().collect();
            sp.transform_trim(&sets, &[1.0, 0.0, tan_ia, 1.0, 0.0, 0.0]);
            let dummy = Glyph { name: "Fake".into(), contours: sp.to_contours(), ..Default::default() };
            font.glyphs.push(dummy);
            font.reindex();
            let di = font.glyphs.len() - 1;
            crate::splinesave::autohint_glyph(font, di);
            let (_, v) = crate::splinesave::glyph_stem_lists(&font.glyphs[di]);
            font.glyphs.pop();
            font.reindex();
            v
        };
        if debug_on() {
            eprintln!("CG CMVSW {} {:?}", font.glyphs[sc].name, vstem.iter().map(|s| (s.start, s.width, s.ghost, s.r#where.clone())).collect::<Vec<_>>());
        }
        for s in vstem.iter().filter(|s| !s.ghost) {
            let len: f64 = s.r#where.iter().map(|w| w.1 - w.0).sum();
            match widths.iter().position(|w| w.0 == s.width) {
                Some(j) => widths[j].1 += len,
                None if widths.len() < MW => widths.push((s.width, len)),
                None => {}
            }
        }
    }
    let cnt = widths.len();
    if cnt == 0 {
        return -1.0;
    }
    // Is one width much more common than the others?
    for i in 0..cnt {
        for j in i + 1..cnt {
            if widths[i].1 > widths[j].1 {
                widths.swap(i, j);
            }
        }
    }
    let mut width = if cnt == 1 || widths[cnt - 1].1 > 1.5 * widths[cnt - 2].1 {
        widths[cnt - 1].0
    } else {
        // Else the average.
        let (mut sum, mut total) = (0.0, 0.0);
        for w in &widths {
            sum = w.1.mul_add(w.0, sum);
            total += w.1;
        }
        sum / total
    };
    // Snapped to the closest StemSnapV entry within an em/100.
    if let Some((_, snaps)) = crate::psdict::entries(font).into_iter().find(|(k, _)| k == "StemSnapV") {
        let mut s = snaps.trim_start_matches([' ', '[']);
        let mut bestwidth = width;
        let mut bestdiff = (crate::pfminfo::ascent(font) + crate::pfminfo::descent(font)) as f64 / 100.0;
        while !s.is_empty() && !s.starts_with(']') {
            let (val, used) = crate::splinesave::strtod(s);
            if used == 0 {
                break;
            }
            s = s[used..].trim_start_matches(' ');
            let diff = (val - width).abs();
            if diff < bestdiff {
                bestwidth = val;
                bestdiff = diff;
            }
        }
        width = bestwidth;
    }
    width
}

/// `SmallCapsFindConstants`.
pub fn small_caps_find_constants(font: &mut Font) -> SmallCaps {
    let mut small = SmallCaps { italic_angle: font.info.italic_angle * FF_PI / 180.0, ..Default::default() };
    small.tan_ia = small.italic_angle.tan();
    small.lc_stem_width = case_major_vertical_stem_width(font, &LC_STEM, small.tan_ia);
    small.uc_stem_width = case_major_vertical_stem_width(font, &UC_STEM, small.tan_ia);
    small.stem_factor = if small.uc_stem_width <= small.lc_stem_width || small.lc_stem_width == 0.0 { 1.0 } else { small.lc_stem_width / small.uc_stem_width };
    small.v_stem_factor = small.stem_factor;
    small.xheight = crate::metricsfiles::sf_xheight(font);
    small.capheight = crate::metricsfiles::cap_and_x_height(font).0.unwrap_or_else(|| ((8 * crate::pfminfo::ascent(font)) / 10) as f64);
    small.scheight = small.xheight;
    small.vscale = if small.capheight > 0.0 { small.scheight / small.capheight } else { 0.75 };
    small.hscale = small.vscale;
    small
}

fn is_lower(u: i32) -> bool {
    u >= 0 && char::from_u32(u as u32).is_some_and(char::is_lowercase)
}
fn is_upper(u: i32) -> bool {
    u >= 0 && char::from_u32(u as u32).is_some_and(char::is_uppercase)
}
/// FontForge's `tolower`: the simple mapping (İ lowers to i).
fn to_lower(u: i32) -> i32 {
    let Some(c) = u32::try_from(u).ok().and_then(char::from_u32) else { return u };
    c.to_lowercase().next().map_or(u, |l| l as i32)
}
/// FontForge's `toupper`: the simple mapping (ß and the ligatures stay).
fn to_upper(u: i32) -> i32 {
    let Some(c) = u32::try_from(u).ok().and_then(char::from_u32) else { return u };
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(x), None) => x as i32,
        _ => u,
    }
}

/// `isaccent`.
fn is_accent(u: i32) -> bool {
    let combining = u32::try_from(u).ok().and_then(char::from_u32).is_some_and(|c| icu_properties::props::GeneralCategoryGroup::Mark.contains(icu_properties::CodePointMapData::<icu_properties::props::GeneralCategory>::new().get(c)));
    combining
        || (0x2b0..0x2ff).contains(&u)
        || [b'.' as i32, b',' as i32, 0x60, 0x5e, 0x7e, 0xa8, 0xaf, 0xb8, 0x384, 0x385].contains(&u)
        || (0x1fbd..=0x1fc1).contains(&u)
        || (0x1fcd..=0x1fcf).contains(&u)
        || (0x1fed..=0x1fef).contains(&u)
        || (0x1ffd..=0x1fff).contains(&u)
}

fn uni(g: &Glyph) -> i32 {
    g.unicode().map_or(-1, |c| c as i32)
}

fn get_char(font: &Font, u: i32) -> Option<usize> {
    u32::try_from(u).ok().and_then(char::from_u32).and_then(|c| font.index_of_char(c))
}

/// `SFMakeChar` for a slot past the encoding: an unencoded glyph an em
/// wide, its width not yet set.
fn make_char(font: &mut Font, name: &str) -> usize {
    let enc = crate::encoding::enc_count(font);
    let em = font.info.units_per_em;
    let i = font.add_glyph(name, None, em).expect("a new glyph name");
    let g = &mut font.glyphs[i];
    g.lib.insert(format!("{}widthset", crate::ufo::ATTR_PREFIX), plist::Value::Boolean(false));
    g.lib.insert(format!("{}slot", crate::ufo::ATTR_PREFIX), plist::Value::Integer(enc.into()));
    i
}

fn gsub_single(l: &Lookup) -> bool {
    !l.is_gpos() && l.kind == "gsub_single"
}

/// `FeatureScriptTagInFeatureScriptList`.
fn feature_script_in(l: &Lookup, tag: &str, script: &str) -> bool {
    l.features.iter().any(|(t, s)| t == tag && s.iter().any(|(sc, _)| sc == script))
}

/// `FListAppendScriptLang` on the lookup's feature `tag`: a new script
/// goes first, a new language last.
fn append_script_lang(l: &mut Lookup, tag: &str, script: &str, lang: &str) {
    let Some(f) = l.features.iter_mut().find(|(t, _)| t == tag) else { return };
    let i = match f.1.iter().position(|(s, _)| s == script) {
        Some(i) => i,
        None => {
            f.1.insert(0, (script.to_string(), Vec::new()));
            0
        }
    };
    if !f.1[i].1.iter().any(|l| l == lang) {
        f.1[i].1.push(lang.to_string());
    }
}

/// `NameOTLookup` for a lookup FontForge just made (its index is 0, as
/// chunkalloc leaves it) or gave a subtable: unnamed subtables get
/// their names.
fn name_subtables(l: &mut Lookup) {
    let n = l.subtables.len();
    let lname = l.name.clone();
    for (cnt, st) in l.subtables.iter_mut().enumerate() {
        if st.name.is_empty() {
            st.name = if n == 1 { format!("{lname} subtable") } else { format!("{lname} per glyph data {cnt}") };
        }
    }
}

/// `SFSubTableFindOrMake` for a single substitution: the lookup's name
/// and the subtable's.
fn subtable_find_or_make(font: &mut Font, tag: &str, script: &str) -> (String, String) {
    let mut found = None;
    for (i, l) in font.lookups.iter().enumerate() {
        if gsub_single(l) && feature_script_in(l, tag, script) {
            if let Some(st) = l.subtables.iter().find(|s| s.kern_class.is_none()) {
                return (l.name.clone(), st.name.clone());
            }
            found = Some(i);
        }
    }
    let li = match found {
        Some(i) => i,
        None => {
            let features = vec![(tag.to_string(), vec![(script.to_string(), vec!["dflt".to_string()])])];
            let name = crate::lookups::lookup_name("gsub_single", &features, 0);
            // SortInsertLookup compares the new lookup with itself, so it
            // always goes first.
            font.lookups.insert(0, Lookup { name, kind: "gsub_single".into(), features, ..Default::default() });
            0
        }
    };
    let l = &mut font.lookups[li];
    l.subtables.insert(0, Subtable::default());
    name_subtables(l);
    (l.name.clone(), l.subtables[0].name.clone())
}

fn first_subtable(font: &Font, lookup: &str) -> Option<String> {
    font.lookups.iter().find(|l| l.name == lookup).and_then(|l| l.subtables.first()).map(|s| s.name.clone())
}

/// `MakeLookups`: a lookup per script (`[latn, cyrl, grek, DFLT]`) for
/// `ftag`, made or extended as needed.
fn make_lookups(font: &mut Font, lookups: &mut [Option<String>; 4], need: [bool; 4], ftag: &str) {
    const SCRIPTS: [&str; 4] = ["latn", "cyrl", "grek", "DFLT"];
    enum Any {
        None,
        One(String),
        Many,
    }
    let mut any = Any::None;
    for l in lookups.iter().take(3) {
        any = match any {
            Any::None => l.clone().map_or(Any::None, Any::One),
            Any::One(a) if l.as_ref().is_some_and(|l| *l != a) => Any::Many,
            other => other,
        };
    }
    match any {
        Any::Many => {
            // One lookup per script: make the missing ones.
            for i in 0..4 {
                if lookups[i].is_none() && need[i] {
                    lookups[i] = Some(subtable_find_or_make(font, ftag, SCRIPTS[i]).0);
                }
            }
        }
        other => {
            // One lookup for every script.
            let any = match other {
                Any::One(a) => a,
                _ => {
                    let script = if need[0] { "latn" } else if need[1] { "cyrl" } else { "grek" };
                    subtable_find_or_make(font, ftag, script).0
                }
            };
            for i in 0..4 {
                if lookups[i].is_none() && need[i] {
                    lookups[i] = Some(any.clone());
                    if let Some(l) = font.lookups.iter_mut().find(|l| l.name == any) {
                        append_script_lang(l, ftag, SCRIPTS[i], "dflt");
                    }
                }
            }
        }
    }
    for name in lookups.iter().flatten() {
        if let Some(l) = font.lookups.iter_mut().find(|l| l.name == *name) {
            if l.subtables.is_empty() {
                l.subtables.push(Subtable::default());
                name_subtables(l);
            }
        }
    }
}

/// `MakeSCLookups`: the c2sc and smcp (or c2pc and pcap) subtables per
/// script.
fn make_sc_lookups(font: &mut Font, need: [bool; 4], petite: bool) -> ([Option<String>; 4], [Option<String>; 4]) {
    let (ucfeat, lcfeat) = if petite { ("c2pc", "pcap") } else { ("c2sc", "smcp") };
    let mut lc2sc: [Option<String>; 4] = Default::default();
    let mut lsmcp: [Option<String>; 4] = Default::default();
    for l in font.lookups.iter().filter(|l| gsub_single(l)) {
        for (tag, scripts) in &l.features {
            if tag != ucfeat && tag != lcfeat {
                continue;
            }
            for (script, _) in scripts {
                let i = match script.as_str() {
                    "latn" => 0,
                    "cyrl" => 1,
                    "grek" => 2,
                    _ => continue,
                };
                if tag == ucfeat {
                    lc2sc[i] = Some(l.name.clone());
                } else {
                    lsmcp[i] = Some(l.name.clone());
                }
            }
        }
    }
    make_lookups(font, &mut lc2sc, need, ucfeat);
    make_lookups(font, &mut lsmcp, need, lcfeat);
    let sub = |font: &Font, l: &[Option<String>; 4]| l.clone().map(|n| n.and_then(|n| first_subtable(font, &n)));
    (sub(font, &lc2sc), sub(font, &lsmcp))
}

/// A glyph's new single substitution (FontForge puts it first in the
/// glyph's own list).
fn add_substitution(font: &mut Font, subtable: Option<&str>, glyph: &str, by: &str) {
    let Some(st) = subtable else { return };
    if let Some((l, s)) = crate::lookups::find_subtable(&font.lookups, st) {
        let rules = &mut font.lookups[l].subtables[s].rules;
        let at = rules.iter().position(|r| r.glyph() == glyph).unwrap_or(rules.len());
        rules.insert(at, Rule::Single { glyph: glyph.to_string(), by: by.to_string() });
    }
}

/// `MakeSmallCapName`: the small cap's name and the lower case glyph.
fn small_cap_name(font: &Font, sc: usize, gc: &GenericChange) -> (String, Option<usize>) {
    let u = uni(&font.glyphs[sc]);
    let lower = to_lower(u);
    let ext = if is_upper(u) || is_lower(u) || u == 0xdf || (0xfb00..=0xfb06).contains(&u) { &gc.extension_for_letters } else { &gc.extension_for_symbols };
    let lc = get_char(font, lower);
    let name = match lc {
        // The Turkish dotted I lowers to the plain i, as I does.
        Some(_) if u == 0x130 => format!("idotaccent.{ext}"),
        Some(l) => format!("{}.{ext}", font.glyphs[l].name),
        None => {
            // StdGlyphName: -1 (no code point) is 0xFFFFFFFF there.
            let base = u32::try_from(lower).ok().and_then(char::from_u32).map_or_else(|| format!("u{:04X}", lower as u32), |c| crate::encoding::name_for(c, crate::encoding::Names::Friendly));
            format!("{base}.{ext}")
        }
    };
    (name, lc)
}

fn script_index(script: &str) -> usize {
    match script {
        "latn" => 0,
        "cyrl" => 1,
        "grek" => 2,
        _ => 3,
    }
}

/// `MakeSmallCapGlyphSlot`: an existing small cap is cleared; a new one is
/// made with the c2sc (and smcp) substitutions to it.
fn small_cap_glyph_slot(font: &mut Font, cap: usize, script: &str, c2sc: &[Option<String>; 4], smcp: &[Option<String>; 4], gc: &GenericChange) -> usize {
    let (name, lc) = small_cap_name(font, cap, gc);
    if let Some(i) = font.index_of(&name) {
        // SCClearLayer: hints and anchors stay.
        let g = &mut font.glyphs[i];
        clear_layer(g);
        return i;
    }
    let i = make_char(font, &name);
    let si = script_index(script);
    let cap_name = font.glyphs[cap].name.clone();
    add_substitution(font, c2sc[si].as_deref(), &cap_name, &name);
    // Symbols get both features, as Adobe has it.
    if let Some(l) = lc {
        let lc_name = font.glyphs[l].name.clone();
        add_substitution(font, smcp[si].as_deref(), &lc_name, &name);
    }
    i
}

/// `SCClearLayer` on the foreground: contours and references go, hints
/// and anchors stay.
fn clear_layer(g: &mut Glyph) {
    g.contours.clear();
    g.components.clear();
    for k in ["refselected", "refflags"] {
        g.lib.remove(&format!("{}{k}", crate::ufo::ATTR_PREFIX));
    }
}

/// A reference's SFD state (selected, and its flags), as the glyph lib
/// keeps them beside the components.
fn ref_state(g: &Glyph, k: usize) -> (plist::Value, plist::Value) {
    let get = |key: &str| g.lib.get(&format!("{}{key}", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_array).and_then(|a| a.get(k)).cloned();
    (get("refselected").unwrap_or(plist::Value::Boolean(false)), get("refflags").unwrap_or(plist::Value::Array(Vec::new())))
}

/// Appends references with their SFD state (`*r = *ref` keeps both;
/// a RefCharCreate one is unselected with default flags).
fn push_refs(g: &mut Glyph, refs: Vec<(Component, Option<(plist::Value, plist::Value)>)>) {
    let n = g.components.len();
    for (key, def) in [("refselected", plist::Value::Boolean(false)), ("refflags", plist::Value::Array(Vec::new()))] {
        let k = format!("{}{key}", crate::ufo::ATTR_PREFIX);
        let mut list = g.lib.get(&k).and_then(plist::Value::as_array).cloned().unwrap_or_default();
        list.resize(n, def.clone());
        for (_, st) in &refs {
            list.push(st.as_ref().map_or_else(|| def.clone(), |(sel, fl)| if key == "refselected" { sel.clone() } else { fl.clone() }));
        }
        g.lib.insert(k, plist::Value::Array(list));
    }
    g.components.extend(refs.into_iter().map(|r| r.0));
}

/// `BuildSCLigatures`: ß and the f ligatures from small cap letters.
fn build_sc_ligatures(font: &mut Font, sc_sc: usize, cap: usize, gc: &GenericChange) {
    const LIGS: [&str; 7] = ["ff", "fi", "fl", "ffi", "ffl", "st", "st"];
    let u = uni(&font.glyphs[cap]);
    let components = if u == 0xdf {
        "ss"
    } else if (0xfb00..=0xfb06).contains(&u) {
        LIGS[(u - 0xfb00) as usize]
    } else {
        return;
    };
    let mut width = 0i32;
    let mut refs = Vec::new();
    for c in components.chars() {
        let name = format!("{c}.{}", gc.extension_for_letters);
        if let Some(r) = font.index_of(&name) {
            refs.push((Component { base: name, transform: [1.0, 0.0, 0.0, 1.0, width as f64, 0.0] }, None));
            width += font.glyphs[r].advance as i32;
        }
    }
    let g = &mut font.glyphs[sc_sc];
    push_refs(g, refs);
    g.advance = width as f64;
    g.mark_changed();
}

/// The selected glyphs in encoding order.
fn encoding_order(font: &Font, selected: &[bool]) -> Vec<usize> {
    let slots = crate::encoding::encoding_slots(font);
    let mut order: Vec<usize> = (0..font.glyphs.len()).filter(|&i| selected.get(i).copied().unwrap_or(false)).collect();
    order.sort_by_key(|&i| slots.get(i).copied().unwrap_or(i64::MAX));
    order
}

fn wants_small_cap(g: &Glyph, gc: &GenericChange) -> bool {
    let u = uni(g);
    gc.do_smallcap_symbols || is_upper(u) || is_lower(u) || (0xfb00..=0xfb06).contains(&u)
}

/// `FVAddSmallCaps` on the selected glyphs.
pub fn add_small_caps(font: &mut Font, selected: &[bool], gc: &mut GenericChange) {
    let order = encoding_order(font, selected);
    let script_of = |g: &Glyph| crate::lookups::glyph_script(&g.name, g.unicode().map(|c| c as u32));
    let mut need = [false; 4];
    let mut cnt = 0;
    for &i in &order {
        let g = &font.glyphs[i];
        if !wants_small_cap(g, gc) {
            continue;
        }
        match script_of(g) {
            "latn" => need[0] = true,
            "cyrl" => need[1] = true,
            "grek" => need[2] = true,
            _ if gc.do_smallcap_symbols => need[3] = true,
            _ => continue,
        }
        cnt += 1;
    }
    if cnt == 0 {
        return;
    }
    let mut ticked = vec![false; font.glyphs.len()];
    let (c2sc, smcp) = make_sc_lookups(font, need, gc.petite);
    for &i in &order {
        if !wants_small_cap(&font.glyphs[i], gc) {
            continue;
        }
        let script = script_of(&font.glyphs[i]);
        if !["latn", "grek", "cyrl"].contains(&script) && !gc.do_smallcap_symbols {
            continue;
        }
        let mut sc = i;
        let u = uni(&font.glyphs[i]);
        if is_lower(u) {
            match get_char(font, to_upper(u)) {
                Some(c) => sc = c,
                None => continue,
            }
        }
        if ticked[sc] {
            continue;
        }
        // Made now, refs or not, to keep the encoding order.
        let sc_sc = small_cap_glyph_slot(font, sc, script, &c2sc, &smcp, gc);
        ticked.resize(font.glyphs.len(), false);
        if font.glyphs[sc].contours.is_empty() {
            // Done with the references below.
            continue;
        }
        ticked[sc] = true;
        let su = uni(&font.glyphs[sc]);
        if su == 0xdf || (0xfb00..=0xfb06).contains(&su) {
            build_sc_ligatures(font, sc_sc, sc, gc);
        } else {
            change_glyph(font, sc_sc, sc, gc);
        }
    }
    // Then what is made of references.
    for &i in &order {
        if !wants_small_cap(&font.glyphs[i], gc) {
            continue;
        }
        let script = script_of(&font.glyphs[i]);
        if !["latn", "grek", "cyrl"].contains(&script) && !gc.do_smallcap_symbols {
            continue;
        }
        let mut sc = i;
        let u = uni(&font.glyphs[i]);
        if is_lower(u) {
            match get_char(font, to_upper(u)) {
                Some(c) => sc = c,
                None => continue,
            }
        }
        if font.glyphs[sc].components.is_empty() {
            continue;
        }
        let (name, _) = small_cap_name(font, sc, gc);
        let sc_sc = match font.index_of(&name) {
            Some(x) => x,
            None => small_cap_glyph_slot(font, sc, script, &c2sc, &smcp, gc),
        };
        ticked.resize(font.glyphs.len(), false);
        // FontForge builds a decomposable glyph with SCBuildComposit,
        // which is not ported: such glyphs take their references below.
        if font.glyphs[sc_sc].components.is_empty() {
            let refs = font.glyphs[sc].components.clone();
            let mut out = Vec::new();
            let mut width = None;
            for (k, r) in refs.into_iter().enumerate() {
                let Some(ri) = font.index_of(&r.base) else { continue };
                let (rname, _) = small_cap_name(font, ri, gc);
                let ru = uni(&font.glyphs[ri]);
                let mut rsc = font.index_of(&rname);
                // grave.taboldstyle, then grave.sc, then grave.
                if rsc.is_none() && is_accent(ru) {
                    rsc = font.index_of(&format!("{}.{}", font.glyphs[ri].name, gc.extension_for_letters));
                }
                if rsc.is_none() && is_accent(ru) {
                    rsc = Some(ri);
                }
                if let Some(rs) = rsc {
                    let mut t = r.transform;
                    t[4] *= gc.hcounter_scale;
                    t[5] *= if gc.use_vert_mapping { gc.v_scale } else { gc.vcounter_scale };
                    out.push((Component { base: font.glyphs[rs].name.clone(), transform: t }, Some(ref_state(&font.glyphs[sc], k))));
                    width = Some(font.glyphs[rs].advance);
                }
            }
            let g = &mut font.glyphs[sc_sc];
            push_refs(g, out);
            if let Some(w) = width {
                g.advance = w;
            }
            g.mark_changed();
        }
        ticked[sc] = true;
    }
    crate::lookups::sync(font);
}

// --------------------------------------------------- sub/superscripts

/// `MakeSupSupLookup`: a single substitution for `feature` covering the
/// scripts.
fn make_sub_sup_lookup(font: &mut Font, feature: &str, scripts: &[&str]) -> Option<String> {
    let mut found = None;
    for s in scripts {
        if let Some(l) = font.lookups.iter().find(|l| gsub_single(l) && feature_script_in(l, feature, s)) {
            found = Some(l.name.clone());
            break;
        }
    }
    let found = match found {
        Some(f) => f,
        None => subtable_find_or_make(font, feature, scripts.first().copied().unwrap_or("DFLT")).0,
    };
    let l = font.lookups.iter_mut().find(|l| l.name == found)?;
    if let Some(f) = l.features.iter_mut().find(|(t, _)| t == feature) {
        for s in scripts {
            if !f.1.iter().any(|(sc, _)| sc == s) {
                f.1.insert(0, (s.to_string(), vec!["dflt".to_string()]));
            }
        }
    }
    l.subtables.first().map(|s| s.name.clone())
}

/// `MakeSubSupGlyphSlot`.
fn sub_sup_glyph_slot(font: &mut Font, sc: usize, feature: Option<&str>, ext: &str) -> usize {
    let name = format!("{}.{ext}", font.glyphs[sc].name);
    if let Some(i) = font.index_of(&name) {
        let g = &mut font.glyphs[i];
        clear_layer(g);
        return i;
    }
    let i = make_char(font, &name);
    let base = font.glyphs[sc].name.clone();
    add_substitution(font, feature, &base, &name);
    i
}

/// `FVGenericChange` on the selected glyphs: in place, or into
/// `name.ext` glyphs when `gc.glyph_extension` is set.
pub fn generic_change(font: &mut Font, selected: &[bool], gc: &mut GenericChange, small: &SmallCaps) {
    gc.italic_angle = small.italic_angle;
    gc.tan_ia = small.tan_ia;
    let order = encoding_order(font, selected);
    if order.is_empty() {
        return;
    }
    let feature = match gc.feature_tag.clone() {
        Some(tag) => {
            let mut scripts: Vec<&'static str> = Vec::new();
            for &i in &order {
                let g = &font.glyphs[i];
                let s = crate::lookups::glyph_script(&g.name, g.unicode().map(|c| c as u32));
                if !scripts.contains(&s) {
                    scripts.push(s);
                }
            }
            make_sub_sup_lookup(font, &tag, &scripts)
        }
        None => None,
    };
    // Without a window FontForge never reinstanciates a reference when its
    // glyph changes, so a glyph changed in place still measures its
    // references by the outlines they had before the change.
    let stale = StaleRefs::of(font, &order);
    let mut ticked = vec![false; font.glyphs.len()];
    for &i in &order {
        if ticked[i] {
            continue;
        }
        if font.glyphs[i].contours.is_empty() {
            // Made now so it is encoded in order, done below.
            if let Some(ext) = gc.glyph_extension.clone() {
                sub_sup_glyph_slot(font, i, feature.as_deref(), &ext);
            }
            continue;
        }
        ticked[i] = true;
        let sc_sc = match gc.glyph_extension.clone() {
            Some(ext) => sub_sup_glyph_slot(font, i, feature.as_deref(), &ext),
            None => i,
        };
        stale.with(font, i, |font| change_glyph(font, sc_sc, i, gc));
    }
    let vs = if gc.use_vert_mapping { gc.v_scale } else { gc.vcounter_scale };
    match gc.glyph_extension.clone() {
        Some(ext) => {
            for &i in &order {
                if font.glyphs[i].components.is_empty() {
                    continue;
                }
                let name = format!("{}.{ext}", font.glyphs[i].name);
                let sc_sc = match font.index_of(&name) {
                    Some(x) => x,
                    None => sub_sup_glyph_slot(font, i, feature.as_deref(), &ext),
                };
                // (SCBuildComposit for decomposable glyphs is not ported.)
                if font.glyphs[sc_sc].components.is_empty() {
                    let mut out = Vec::new();
                    for (k, r) in font.glyphs[i].components.clone().into_iter().enumerate() {
                        let Some(ri) = font.index_of(&r.base) else { continue };
                        let rname = format!("{}.{ext}", r.base);
                        let rsc = font.index_of(&rname).or_else(|| is_accent(uni(&font.glyphs[ri])).then_some(ri));
                        if let Some(rs) = rsc {
                            let mut t = r.transform;
                            t[4] *= gc.hcounter_scale;
                            t[5] *= vs;
                            if rs == ri {
                                t[5] += gc.vertical_offset;
                            }
                            out.push((Component { base: font.glyphs[rs].name.clone(), transform: t }, Some(ref_state(&font.glyphs[i], k))));
                        }
                    }
                    let g = &mut font.glyphs[sc_sc];
                    push_refs(g, out);
                    g.mark_changed();
                }
            }
        }
        None => {
            for &i in &order {
                let g = &mut font.glyphs[i];
                for c in g.components.iter_mut() {
                    c.transform[4] *= gc.hcounter_scale;
                    c.transform[5] *= vs;
                }
                if !g.components.is_empty() {
                    g.mark_changed();
                }
            }
        }
    }
    if gc.feature_tag.is_some() {
        crate::lookups::sync(font);
    }
}

/// The glyphs references point to, as they were when an operation began.
/// Without a window FontForge never reinstanciates a reference when its
/// glyph changes: a reference keeps the outline it was made with, moved
/// with its own transform.
#[derive(Clone, Default)]
pub struct RefSnapshot {
    glyphs: std::collections::HashMap<String, Glyph>,
}

thread_local! {
    /// The snapshot of the operation running (see [`with_reference_snapshot`]).
    static REF_SNAPSHOT: std::cell::RefCell<Option<RefSnapshot>> = const { std::cell::RefCell::new(None) };
}

/// Every glyph some glyph of the font refers to, as it is now.
pub fn reference_snapshot(font: &Font) -> RefSnapshot {
    let glyphs = font.glyphs.iter().flat_map(|g| g.components.iter()).filter_map(|c| font.index_of(&c.base)).map(|b| (font.glyphs[b].name.clone(), font.glyphs[b].clone())).collect();
    RefSnapshot { glyphs }
}

/// Runs `f` (an operation such as MakeItalic) with references measured
/// from `snap`, the font as the operation found it.
pub fn with_reference_snapshot<R>(snap: RefSnapshot, f: impl FnOnce() -> R) -> R {
    let old = REF_SNAPSHOT.replace(Some(snap));
    let r = f();
    REF_SNAPSHOT.set(old);
    r
}

struct StaleRefs {
    glyphs: std::collections::HashMap<usize, Glyph>,
}

impl StaleRefs {
    /// Every glyph the listed glyphs reach through references, from the
    /// running operation's snapshot or else as they are now.
    fn of(font: &Font, list: &[usize]) -> StaleRefs {
        let snap = REF_SNAPSHOT.with_borrow(Clone::clone);
        let mut glyphs = std::collections::HashMap::new();
        let mut todo: Vec<usize> = list.iter().flat_map(|&i| font.glyphs[i].components.iter().filter_map(|c| font.index_of(&c.base))).collect();
        while let Some(b) = todo.pop() {
            if glyphs.contains_key(&b) {
                continue;
            }
            let g = snap.as_ref().and_then(|s| s.glyphs.get(&font.glyphs[b].name)).cloned().unwrap_or_else(|| font.glyphs[b].clone());
            todo.extend(g.components.iter().filter_map(|c| font.index_of(&c.base)));
            glyphs.insert(b, g);
        }
        StaleRefs { glyphs }
    }

    /// Runs `f` with the glyphs `idx` reaches through references put back
    /// as they were.
    fn with<R>(&self, font: &mut Font, idx: usize, f: impl FnOnce(&mut Font) -> R) -> R {
        let mut reach = Vec::new();
        let mut todo: Vec<usize> = font.glyphs[idx].components.iter().filter_map(|c| font.index_of(&c.base)).collect();
        while let Some(b) = todo.pop() {
            if b == idx || reach.contains(&b) || !self.glyphs.contains_key(&b) {
                continue;
            }
            reach.push(b);
            todo.extend(self.glyphs[&b].components.iter().filter_map(|c| font.index_of(&c.base)));
        }
        let mut saved: Vec<(usize, Glyph)> = reach.iter().map(|&b| (b, std::mem::replace(&mut font.glyphs[b], self.glyphs[&b].clone()))).collect();
        let r = f(font);
        for (b, g) in saved.drain(..) {
            font.glyphs[b] = g;
        }
        r
    }
}

/// PyFFGlyph_genericGlyphChange: ChangeGlyph on one glyph with contours.
pub fn generic_change_glyph(font: &mut Font, idx: usize, gc: &mut GenericChange, small: &SmallCaps) {
    gc.italic_angle = small.italic_angle;
    gc.tan_ia = small.tan_ia;
    if !font.glyphs[idx].contours.is_empty() {
        change_glyph(font, idx, idx, gc);
    }
}

/// `ItalReplaceWithSmallCaps`: the glyph becomes a small cap of `uni`.
pub(crate) fn replace_with_small_caps(font: &mut Font, idx: usize, uni: u32) -> bool {
    let Some(uc) = get_char(font, uni as i32) else { return false };
    let small = small_caps_find_constants(font);
    if debug_on() {
        eprintln!("CG SMALL {small:?}");
    }
    clear_layer(&mut font.glyphs[idx]);
    let mut gc = GenericChange { gc: GlyphChangeType::SmallCaps, extension_for_letters: "sc".into(), extension_for_symbols: "taboldstyle".into(), ..Default::default() };
    gc.stem_width_scale = small.lc_stem_width / small.uc_stem_width;
    gc.stem_height_scale = gc.stem_width_scale;
    gc.v_scale = small.xheight / small.capheight;
    gc.hcounter_scale = gc.v_scale;
    gc.lsb_scale = gc.v_scale;
    gc.rsb_scale = gc.v_scale;
    change_glyph(font, idx, uc, &mut gc);
    true
}
