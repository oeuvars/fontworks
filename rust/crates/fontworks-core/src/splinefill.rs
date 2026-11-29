//! FontForge's own glyph rasterizer and the bitmap glyph it fills, ported
//! from splinefill.c: the edge list (`AddSpline`, `AddEdge`,
//! `FindEdgesSplineSet`, `TOfNextMajor`, `SlopeLess`), the active edge
//! list (`ActiveEdgesInsertNew`, `ActiveEdgesRefigure`,
//! `ActiveEdgesFindStem`), the scan conversion with its stem hint
//! adjustments (`FillChar`, `InitializeHints`), `SplineCharRasterize`,
//! `SplineCharAntiAlias` (`BDFCAntiAlias`), `SplineFontToBDFHeader`, the
//! grey cluts (`_BDFClut`, `BDFDepth`) and the bitmap housekeeping
//! (`BCCompressBitmap`, `BCRegularizeBitmap`).
//!
//! FontForge only uses this rasterizer when FreeType is missing or cannot
//! load the glyph's font (see [`crate::freetype`]). Multilayer (Type 3) and
//! stroked fonts, whose fills, strokes, clip paths and images go through
//! the bytemap code of splinefill.c, are rasterized as plain filled
//! outlines here.
//!
//! `real` is a double in the oracle build and clang fuses multiply-adds on
//! arm64, so the arithmetic below uses `mul_add` where the C contracts.

use crate::autowidth::{Spline as Spl, Spline1, check_extrema_single_bit, find_extrema, iterate_spline_solve, real_near, rint};
use crate::font::Font;
use crate::splinesave::{self as ss, Sc, Ss};

/// A BDFChar: one rasterized glyph. Rows run from `ymax` down to `ymin`;
/// bits are most significant first, or one byte a pixel when `byte_data`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BdfChar {
    pub xmin: i32,
    pub xmax: i32,
    pub ymin: i32,
    pub ymax: i32,
    pub width: i32,
    pub vwidth: i32,
    pub bytes_per_line: usize,
    pub bitmap: Vec<u8>,
    pub byte_data: bool,
    pub depth: u8,
}

impl BdfChar {
    pub fn rows(&self) -> usize {
        (self.ymax - self.ymin + 1).max(0) as usize
    }

    /// The pixel at column `x` (from `xmin`) of row `y` (from the top).
    pub fn pixel(&self, x: usize, y: usize) -> u8 {
        if self.byte_data {
            self.bitmap.get(y * self.bytes_per_line + x).copied().unwrap_or(0)
        } else {
            self.bitmap.get(y * self.bytes_per_line + (x >> 3)).map_or(0, |b| (b >> (7 - (x & 7))) & 1)
        }
    }

    /// A 1-bit bitmap from the model's strike data.
    pub fn from_bitmap(b: &crate::bitmaps::Bitmap) -> BdfChar {
        let (w, h) = (b.width(), b.height());
        let bpl = if w == 0 { 1 } else { w.div_ceil(8) };
        let mut bitmap = vec![0u8; bpl * h.max(1)];
        b.rows.iter().enumerate().for_each(|(y, row)| row.iter().enumerate().filter(|(_, on)| **on).for_each(|(x, _)| bitmap[y * bpl + (x >> 3)] |= 0x80 >> (x & 7)));
        BdfChar {
            xmin: b.left,
            xmax: b.left + w as i32 - 1,
            ymin: b.top - h as i32,
            ymax: b.top - 1,
            width: b.advance as i32,
            vwidth: 0,
            bytes_per_line: bpl,
            bitmap,
            byte_data: false,
            depth: 1,
        }
    }

    /// The model's 1-bit strike data for this bitmap (ink is any non-zero
    /// pixel).
    pub fn to_bitmap(&self) -> crate::bitmaps::Bitmap {
        let w = (self.xmax - self.xmin + 1).max(0) as usize;
        let rows = (0..self.rows()).map(|y| (0..w).map(|x| self.pixel(x, y) != 0).collect()).collect();
        crate::bitmaps::Bitmap { left: self.xmin, top: self.ymax + 1, advance: self.width.max(0) as u32, rows }
    }

    /// `BCRegularizeBitmap`: rows of exactly the bytes the bounds need.
    /// The C copies the new row length from the old stride, reading into
    /// the following row when the new one is longer; past the end it reads
    /// whatever follows the buffer, taken as zeros here.
    pub fn regularize(&mut self, bitsperpixel: i32) {
        let bpl = ((self.xmax - self.xmin) * bitsperpixel / 8 + 1).max(0) as usize;
        if self.bytes_per_line != bpl {
            let old = self.bytes_per_line;
            let bitmap = (0..self.rows()).flat_map(|i| (0..bpl).map(move |j| (i, j))).map(|(i, j)| self.bitmap.get(i * old + j).copied().unwrap_or(0)).collect();
            self.bitmap = bitmap;
            self.bytes_per_line = bpl;
        }
    }

    /// `BCCompressBitmap`: trims empty rows and columns.
    pub fn compress(&mut self) {
        let bpl = self.bytes_per_line;
        let row_any = |b: &BdfChar, i: usize| b.bitmap[i * bpl..(i + 1) * bpl].iter().any(|&v| v != 0);
        let mut i = 0;
        while (i as i32) < self.ymax - self.ymin {
            if row_any(self, i) {
                break;
            }
            i += 1;
        }
        if i != 0 {
            self.ymax -= i as i32;
            let n = self.rows() * bpl;
            self.bitmap.copy_within(i * bpl..i * bpl + n, 0);
        }
        let mut i = self.ymax - self.ymin;
        while i > 0 {
            if row_any(self, i as usize) {
                break;
            }
            i -= 1;
        }
        if i != self.ymax - self.ymin {
            self.ymin += self.ymax - self.ymin - i;
        }
        let rows = self.rows();
        if !self.byte_data {
            let col_any = |b: &BdfChar, j: i32| (0..rows).any(|i| b.bitmap[i * bpl + (j >> 3) as usize] & (1 << (7 - (j & 7))) != 0);
            let mut j = 0;
            while j < self.xmax - self.xmin {
                if col_any(self, j) {
                    break;
                }
                j += 1;
            }
            let mut off = j;
            if off / 8 > 0 {
                let skip = (off / 8) as usize;
                (0..rows).for_each(|i| {
                    let r = &mut self.bitmap[i * bpl..(i + 1) * bpl];
                    r.copy_within(skip.., 0);
                    r[bpl - skip..].fill(0);
                });
                self.xmin += off - off % 8;
                off %= 8;
            }
            if off != 0 {
                (0..rows).for_each(|i| {
                    let mut last = 0u8;
                    (0..bpl).rev().for_each(|j| {
                        let idx = i * bpl + j;
                        let temp = self.bitmap[idx] >> (8 - off);
                        self.bitmap[idx] = (self.bitmap[idx] << off) | last;
                        last = temp;
                    });
                });
                self.xmin += off;
            }
            let mut j = self.xmax - self.xmin;
            while j > 0 {
                if col_any(self, j) {
                    break;
                }
                j -= 1;
            }
            self.xmax -= self.xmax - self.xmin - j;
            self.regularize(1);
        } else {
            let col_any = |b: &BdfChar, j: i32| (0..rows).any(|i| b.bitmap[i * bpl + j as usize] != 0);
            let mut j = 0;
            while j < self.xmax - self.xmin {
                if col_any(self, j) {
                    break;
                }
                j += 1;
            }
            let off = j as usize;
            if off != 0 {
                (0..rows).for_each(|i| {
                    let r = &mut self.bitmap[i * bpl..(i + 1) * bpl];
                    r.copy_within(off.., 0);
                    r[bpl - off..].fill(0);
                });
                self.xmin += off as i32;
            }
            let mut j = self.xmax - self.xmin;
            while j > 0 {
                if col_any(self, j) {
                    break;
                }
                j -= 1;
            }
            self.xmax -= self.xmax - self.xmin - j;
            self.regularize(8);
        }
        if self.xmax < self.xmin || self.ymax < self.ymin {
            self.ymax = self.ymin - 1;
            self.xmax = self.xmin - 1;
        }
    }

    /// `BDFCAntiAlias`: averages `linear_scale` square blocks into a grey
    /// pixel of `linear_scale`² levels.
    pub fn anti_alias(&mut self, linear_scale: i32) {
        let ls = linear_scale;
        let max = ls * ls - 1;
        let xmin = (self.xmin as f64 / ls as f64).floor() as i32;
        let ymin = (self.ymin as f64 / ls as f64).floor() as i32;
        let xmax = xmin + (self.xmax - self.xmin + ls - 1) / ls;
        let ymax = ymin + (self.ymax - self.ymin + ls - 1) / ls;
        let bpl = (xmax - xmin + 1) as usize;
        let mut bitmap = vec![0u8; (ymax - ymin + 1).max(0) as usize * bpl];
        if self.depth > 1 {
            let mut sum = vec![0u32; bpl];
            (0..=self.ymax - self.ymin).for_each(|i| {
                let row = i as usize * self.bytes_per_line;
                (0..=self.xmax - self.xmin).for_each(|j| {
                    if let Some(s) = sum.get_mut((j / ls) as usize) {
                        *s += self.bitmap[row + j as usize] as u32;
                    }
                });
                if (i + 1) % ls == 0 {
                    let pt = (i / ls) as usize * bpl;
                    (0..(self.xmax - self.xmin) / ls).rev().for_each(|j| {
                        let val = ((sum[j as usize] + 128) / 255).min(max as u32);
                        bitmap[pt + j as usize] = val as u8;
                    });
                    sum.fill(0);
                }
            });
        } else {
            (0..=self.ymax - self.ymin).for_each(|i| {
                let row = i as usize * self.bytes_per_line;
                let pt = (i / ls) as usize * bpl;
                (0..=self.xmax - self.xmin).for_each(|j| {
                    if self.bitmap[row + (j >> 3) as usize] & (1 << (7 - (j & 7))) != 0 {
                        let p = &mut bitmap[pt + (j / ls) as usize];
                        if *p as i32 != max {
                            *p += 1;
                        }
                    }
                });
            });
        }
        *self = BdfChar {
            xmin,
            ymin,
            xmax,
            ymax,
            width: rint(self.width as f64 / ls as f64) as i32,
            vwidth: 0,
            bytes_per_line: bpl,
            bitmap,
            byte_data: true,
            depth: if max == 3 { 2 } else if max == 15 { 4 } else { 8 },
        };
    }
}

/// `_BDFClut`: `linear_scale`² greys from the white background to black.
pub fn clut(linear_scale: i32) -> Vec<u32> {
    let scale = linear_scale * linear_scale;
    let bg = 0xff;
    let mut c: Vec<u32> = (0..scale).map(|i| (bg - (i * bg) / (scale - 1)) as u32).map(|g| (g << 16) | (g << 8) | g).collect();
    c[scale as usize - 1] = 0;
    c
}

/// `BDFDepth` from a clut length: 1 without a clut.
pub fn depth_of_clut(len: Option<usize>) -> u8 {
    match len {
        None => 1,
        Some(256) => 8,
        Some(16) => 4,
        Some(_) => 2,
    }
}

/// FontForge's em: ascent plus descent.
pub fn em(font: &Font) -> i32 {
    crate::pfminfo::ascent(font) + crate::pfminfo::descent(font)
}

/// `sc->vwidth`: the vertical advance, the em when the font has none.
pub fn vwidth(font: &Font, index: usize) -> i32 {
    font.glyphs[index].height.map_or(em(font), |h| h.round() as i32)
}

// ------------------------------------------------------------ edge list

/// A spline of the glyph with its neighbours in the contour.
struct Seg {
    sp: Spl,
    islinear: bool,
    /// `spline->to->next` and `spline->from->prev`.
    next: Option<usize>,
    prev: Option<usize>,
}

#[derive(Clone, Debug, Default)]
struct Edge {
    mmin: f64,
    mmax: f64,
    t_mmin: f64,
    t_mmax: f64,
    tmin: f64,
    tmax: f64,
    o_mmin: f64,
    o_mmax: f64,
    t_cur: f64,
    o_cur: f64,
    m_cur: f64,
    up: bool,
    max_adjusted: bool,
    min_adjusted: bool,
    spline: usize,
    esnext: Option<usize>,
    aenext: Option<usize>,
    before: Option<usize>,
    after: Option<usize>,
    last_opos: i32,
    last_mpos: i32,
}

#[derive(Clone, Debug, Default)]
struct Hint {
    adjustb: bool,
    adjuste: bool,
    ab: f64,
    ae: f64,
    b1: f64,
    b2: f64,
    e1: f64,
    e2: f64,
}

struct EdgeList<'a> {
    segs: &'a [Seg],
    edge: Vec<Edge>,
    edges: Vec<Option<usize>>,
    cnt: i32,
    mmin: f64,
    omin: f64,
    scale: f64,
    bytes_per_line: usize,
    bitmap: Vec<u8>,
    last: Option<usize>,
    splinesetfirst: Option<usize>,
    major: usize,
    other: usize,
    hhints: Vec<Hint>,
    vhints: Vec<Hint>,
}

impl EdgeList<'_> {
    fn msp(&self, e: usize) -> Spline1 {
        self.segs[self.edge[e].spline].sp.s[self.major]
    }
    fn osp(&self, e: usize) -> Spline1 {
        self.segs[self.edge[e].spline].sp.s[self.other]
    }

    /// `TOfNextMajor` (not an overlap list): the `t` at which the edge's
    /// spline reaches scan line `sought_m`.
    fn t_of_next_major(&mut self, e: usize, sought_m: f64) -> f64 {
        let msp = self.msp(e);
        let (scale, mmin) = (self.scale, self.mmin);
        let ed = &mut self.edge[e];
        if self.segs[ed.spline].islinear {
            let new_t = ed.t_cur + (sought_m - ed.m_cur) / (scale * msp.c);
            ed.m_cur = msp.c.mul_add(new_t, msp.d).mul_add(scale, -mmin);
            return new_t;
        }
        if sought_m + 1.0 > ed.mmax {
            ed.m_cur = ed.mmax;
            return ed.t_mmax;
        }
        if ed.max_adjusted && sought_m == ed.mmax {
            ed.m_cur = sought_m;
            return if ed.up { 1.0 } else { 0.0 };
        }
        let new_t = iterate_spline_solve(&msp, ed.t_mmin, ed.t_mmax, (sought_m + mmin) / scale);
        ed.m_cur = msp.at(new_t).mul_add(scale, -mmin);
        new_t
    }

    fn slope_less(&self, e: usize, p: usize) -> bool {
        let (other, major) = (self.other, self.major);
        let (ee, pe) = (&self.edge[e], &self.edge[p]);
        let osp = self.segs[ee.spline].sp.s[other];
        let psp = self.segs[pe.spline].sp.s[other];
        let msp = self.segs[ee.spline].sp.s[major];
        let qsp = self.segs[pe.spline].sp.s[major];
        let d = |s: &Spline1, t: f64| (3.0 * s.a).mul_add(t, 2.0 * s.b).mul_add(t, s.c);
        let (mut os, mut ps) = (d(&osp, ee.t_cur), d(&psp, pe.t_cur));
        let (mut ms, mut qs) = (d(&msp, ee.t_cur), d(&qsp, pe.t_cur));
        if ms < 0.0001 && ms > -0.0001 {
            ms = 0.0;
        }
        if qs < 0.0001 && qs > -0.0001 {
            qs = 0.0;
        }
        if qs == 0.0 {
            let t = if pe.t_cur == 1.0 { 0.9999 } else { pe.t_cur + 0.0001 };
            qs = d(&qsp, t);
            ps = d(&psp, t);
        }
        if ms == 0.0 {
            let t = if ee.t_cur == 1.0 { 0.9999 } else { ee.t_cur + 0.0001 };
            ms = d(&msp, t);
            os = d(&osp, t);
        }
        if ee.t_cur - ee.tmin > ee.tmax - ee.t_cur {
            os = -os;
            ms = -ms;
        }
        if pe.t_cur - pe.tmin > pe.tmax - pe.t_cur {
            ps = -ps;
            qs = -qs;
        }
        if ms != 0.0 && qs != 0.0 {
            os /= ms;
            ps /= qs;
        } else if ms == 0.0 && qs == 0.0 {
        } else if (ms == 0.0 && os > 0.0) || (qs == 0.0 && ps < 0.0) {
            return false;
        } else if (ms == 0.0 && os < 0.0) || (qs == 0.0 && ps > 0.0) {
            return true;
        }
        if os == ps || ms == 0.0 || qs == 0.0 {
            return ee.o_mmax < pe.o_mmax;
        }
        os < ps
    }

    fn add_edge(&mut self, spline: usize, tmin: f64, tmax: f64) {
        let sp = self.segs[spline].sp;
        let (msp, osp) = (sp.s[self.major], sp.s[self.other]);
        let mut e = Edge { spline, ..Default::default() };
        let m1 = msp.at(tmin) * self.scale;
        let m2 = msp.at(tmax) * self.scale;
        if m1 > m2 {
            (e.mmin, e.t_mmin, e.mmax, e.t_mmax, e.up) = (m2, tmax, m1, tmin, false);
        } else {
            (e.mmax, e.t_mmax, e.mmin, e.t_mmin, e.up) = (m2, tmax, m1, tmin, true);
        }
        if real_near(e.mmin, self.mmin) {
            e.mmin = self.mmin;
        }
        e.o_mmin = osp.at(e.t_mmin) * self.scale;
        e.o_mmax = osp.at(e.t_mmax) * self.scale;
        e.mmin -= self.mmin;
        e.mmax -= self.mmin;
        e.t_cur = e.t_mmin;
        e.o_cur = e.o_mmin;
        e.m_cur = e.mmin;
        e.last_opos = -2;
        e.last_mpos = -2;
        e.tmin = tmin;
        e.tmax = tmax;
        if e.mmin < 0.0 || e.mmin >= e.mmax {
            return;
        }
        for h in &self.hhints {
            if h.adjustb {
                if e.m_cur > h.b1 && e.m_cur < h.b2 {
                    e.m_cur = h.ab;
                    e.mmin = h.ab;
                    e.min_adjusted = true;
                } else if e.mmax > h.b1 && e.mmax < h.b2 {
                    e.mmax = h.ab;
                    e.max_adjusted = true;
                }
            } else if h.adjuste {
                if e.m_cur > h.e1 && e.m_cur < h.e2 {
                    e.m_cur = h.ae;
                    e.mmin = h.ae;
                    e.min_adjusted = true;
                } else if e.mmax > h.e1 && e.mmax < h.e2 {
                    e.mmax = h.ae;
                    e.max_adjusted = true;
                }
            }
        }
        let mpos = e.m_cur.ceil() as i32;
        if mpos as f64 > e.mmax || mpos >= self.cnt {
            return;
        }
        let id = self.edge.len();
        self.edge.push(e);
        if self.edge[id].m_cur != self.edge[id].m_cur.ceil() {
            let t = self.t_of_next_major(id, self.edge[id].m_cur.ceil());
            self.edge[id].t_cur = t;
            self.edge[id].o_cur = osp.at(t) * self.scale;
        }
        self.edge[id].before = self.last;
        if let Some(l) = self.last {
            self.edge[l].after = Some(id);
        }
        if self.last.is_none() {
            self.splinesetfirst = Some(id);
        }
        self.last = Some(id);
        let m = mpos as usize;
        let head = self.edges[m];
        let o = self.edge[id].o_cur;
        if head.is_none_or(|h| o < self.edge[h].o_cur || (o == self.edge[h].o_cur && self.slope_less(id, h))) {
            self.edge[id].esnext = head;
            self.edges[m] = Some(id);
        } else {
            let mut pr = head.unwrap();
            while let Some(n) = self.edge[pr].esnext {
                if self.edge[n].o_cur < o {
                    pr = n;
                } else {
                    break;
                }
            }
            if let Some(n) = self.edge[pr].esnext
                && self.edge[n].o_cur == o
                && self.slope_less(id, n)
            {
                pr = n;
            }
            self.edge[id].esnext = self.edge[pr].esnext;
            self.edge[pr].esnext = Some(id);
        }
    }

    fn add_spline(&mut self, spline: usize) {
        let sp = self.segs[spline].sp;
        let msp = sp.s[self.major];
        let (mut t1, mut t2) = (2.0f64, 2.0f64);
        if !real_near(msp.a, 0.0) {
            let disc = (4.0 * msp.b).mul_add(msp.b, -(12.0 * msp.a * msp.c));
            if disc >= 0.0 {
                let r = disc.sqrt();
                t1 = (-2.0 * msp.b - r) / (6.0 * msp.a);
                t2 = (-2.0 * msp.b + r) / (6.0 * msp.a);
                t1 = check_extrema_single_bit(&msp, t1, t2);
                t2 = check_extrema_single_bit(&msp, t2, t1);
                if t1 > t2 {
                    std::mem::swap(&mut t1, &mut t2);
                } else if t1 == t2 {
                    t2 = 2.0;
                }
                let (fm, tm) = (sp.from[self.major], sp.to[self.major]);
                if fm == tm {
                    let (mut m1, mut m2) = (fm, fm);
                    if t1 > 0.0 && t1 < 1.0 {
                        m1 = msp.at(t1);
                    }
                    if t2 > 0.0 && t2 < 1.0 {
                        m2 = msp.at(t2);
                    }
                    let d1 = (m1 - fm) * self.scale;
                    let d2 = (m2 - fm) * self.scale;
                    if d1 > -0.5 && d1 < 0.5 && d2 > -0.5 && d2 < 0.5 {
                        return;
                    }
                }
            }
        } else if !real_near(msp.b, 0.0) {
            t1 = -msp.c / (2.0 * msp.b);
        } else if !real_near(msp.c, 0.0) {
        } else {
            return;
        }
        if real_near(t1, 0.0) {
            t1 = 0.0;
        }
        if real_near(t1, 1.0) {
            t1 = 1.0;
        }
        if real_near(t2, 0.0) {
            t2 = 0.0;
        }
        if real_near(t2, 1.0) {
            t2 = 1.0;
        }
        if real_near(t1, t2) {
            t2 = 2.0;
        }
        let mut t = 0.0;
        if t1 > 0.0 && t1 < 1.0 {
            self.add_edge(spline, 0.0, t1);
            t = t1;
        }
        if t2 > 0.0 && t2 < 1.0 {
            self.add_edge(spline, t, t2);
            t = t2;
        }
        self.add_edge(spline, t, 1.0);
    }

    /// `ActiveEdgesInsertNew`.
    fn insert_new(&mut self, mut active: Option<usize>, i: usize) -> Option<usize> {
        let (mut pr, mut apt, mut npt) = (None::<usize>, active, self.edges[i]);
        while let (Some(a), Some(n)) = (apt, npt) {
            if self.edge[n].o_cur < self.edge[a].o_cur {
                self.edge[n].aenext = Some(a);
                match pr {
                    None => active = Some(n),
                    Some(p) => self.edge[p].aenext = Some(n),
                }
                pr = Some(n);
                npt = self.edge[n].esnext;
            } else {
                pr = Some(a);
                apt = self.edge[a].aenext;
            }
        }
        while let Some(n) = npt {
            self.edge[n].aenext = None;
            match pr {
                None => active = Some(n),
                Some(p) => self.edge[p].aenext = Some(n),
            }
            pr = Some(n);
            npt = self.edge[n].esnext;
        }
        active
    }

    /// `ActiveEdgesRefigure`.
    fn refigure(&mut self, mut active: Option<usize>, i: usize) -> Option<usize> {
        let fi = i as f64;
        let mut pr: Option<usize> = None;
        let mut apt = active;
        while let Some(a) = apt {
            if self.edge[a].mmax < fi {
                match pr {
                    None => active = self.edge[a].aenext,
                    Some(p) => self.edge[p].aenext = self.edge[a].aenext,
                }
            } else {
                pr = Some(a);
            }
            apt = self.edge[a].aenext;
        }
        let mut apt = active;
        while let Some(a) = apt {
            let osp = self.osp(a);
            let t = self.t_of_next_major(a, fi);
            self.edge[a].t_cur = t;
            self.edge[a].o_cur = osp.at(t) * self.scale;
            apt = self.edge[a].aenext;
        }
        if let Some(first) = active {
            let mut any = true;
            let _ = first;
            while any {
                any = false;
                let mut pr: Option<usize> = None;
                let mut apt = active.unwrap();
                while let Some(n) = self.edge[apt].aenext {
                    if self.edge[apt].o_cur <= self.edge[n].o_cur {
                        pr = Some(apt);
                        apt = n;
                    } else if let Some(p) = pr {
                        self.edge[p].aenext = Some(n);
                        self.edge[apt].aenext = self.edge[n].aenext;
                        self.edge[n].aenext = Some(apt);
                        any = true;
                        pr = Some(n);
                    } else {
                        active = Some(n);
                        self.edge[apt].aenext = self.edge[n].aenext;
                        self.edge[n].aenext = Some(apt);
                        pr = active;
                    }
                }
            }
        }
        self.insert_new(active, i)
    }

    /// `ActiveEdgesFindStem`: the edge closing the filled run that starts
    /// at `apt`, and the edge after it.
    fn find_stem(&self, apt: usize, i: f64) -> (usize, Option<usize>) {
        let ed = &self.edge;
        let mut cnt = if ed[apt].up { 1 } else { -1 };
        let mut pr = apt;
        let mut e = ed[apt].aenext;
        while let Some(x) = e {
            if cnt == 0 {
                break;
            }
            if ed[pr].up != ed[x].up {
                cnt += if ed[x].up { 1 } else { -1 };
            } else if (ed[pr].before == Some(x) || ed[pr].after == Some(x)) && ((ed[pr].mmax == i && ed[x].mmin == i) || (ed[pr].mmin == i && ed[x].mmax == i)) {
            } else {
                cnt += if ed[x].up { 1 } else { -1 };
            }
            pr = x;
            e = ed[x].aenext;
        }
        if let Some(x) = e {
            let (p, q) = (&ed[pr], &ed[x]);
            if (q.before == Some(pr) || q.after == Some(pr)) && ((p.mmax == i && q.mmin == i) || (p.mmin == i && q.mmax == i)) {
                return (x, q.aenext);
            }
            let (ps, qs) = (&self.segs[p.spline], q.spline);
            let around = (p.after == Some(x) && ps.next.is_some_and(|n| n != qs && self.segs[n].next == Some(qs))) || (p.before == Some(x) && ps.prev.is_some_and(|n| n != qs && self.segs[n].prev == Some(qs)));
            if p.up != q.up && p.spline != q.spline && around && ((p.mmax == i && q.mmax == i) || (p.mmin == i && q.mmin == i)) {
                return (x, e);
            }
        }
        (pr, e)
    }

    fn isvstem(&self, stem: f64) -> Option<f64> {
        self.vhints.iter().find_map(|h| {
            if stem >= h.b1 && stem <= h.b2 {
                Some(h.ab)
            } else if stem >= h.e1 && stem <= h.e2 {
                Some(h.ae)
            } else {
                None
            }
        })
    }

    fn set(&mut self, row: usize, x: i32) {
        if x >= 0
            && let Some(b) = self.bitmap.get_mut(row + (x >> 3) as usize)
        {
            *b |= 1 << (7 - (x & 7));
        }
    }

    /// `FillChar`.
    fn fill(&mut self) {
        let mut active = None;
        for i in 0..self.cnt as usize {
            active = self.refigure(active, i);
            let bpt = (self.cnt as usize - 1 - i) * self.bytes_per_line;
            let bpl = self.bytes_per_line;
            let mut apt = active;
            while let Some(a) = apt {
                let (pr, e) = self.find_stem(a, i as f64);
                let (ao, po) = (self.edge[a].o_cur, self.edge[pr].o_cur);
                let mut width = rint(po - ao) as i32;
                if width <= 0 {
                    width = 1;
                }
                let mut k = (rint(ao - self.omin) as i32).max(0);
                let mut end = rint(po - self.omin) as i32;
                if end - k > width - 1 {
                    let (mut kval, mut eval) = (-999999, -999999);
                    if let Some(v) = self.isvstem(ao) {
                        kval = v as i32;
                        k = kval;
                    }
                    if let Some(v) = self.isvstem(po) {
                        eval = v as i32;
                        end = eval;
                    }
                    if end - k > width - 1 {
                        if k != kval && (end == eval || (ao - self.omin) - k as f64 > end as f64 - (po - self.omin)) {
                            k += 1;
                        } else if end != eval {
                            end -= 1;
                        }
                    }
                }
                let oldk = k;
                let im1 = i as i32 - 1;
                if self.edge[a].last_mpos == im1 || self.edge[pr].last_mpos == im1 {
                    let (mut lx1, mut lx2) = (self.edge[a].last_opos, self.edge[pr].last_opos);
                    if self.edge[a].last_mpos != im1 {
                        lx1 = lx2;
                    } else if self.edge[pr].last_mpos != im1 {
                        lx2 = lx1;
                    }
                    if lx1 > lx2 {
                        std::mem::swap(&mut lx1, &mut lx2);
                    }
                    if lx2 < k - 1 {
                        let mid = (lx2 + k) / 2;
                        while lx2 < mid {
                            self.set(bpt + bpl, lx2);
                            lx2 += 1;
                        }
                        while lx2 < k {
                            self.set(bpt, lx2);
                            lx2 += 1;
                        }
                    } else if lx1 > end + 1 {
                        let mid = (lx1 + end) / 2;
                        while lx1 < mid {
                            self.set(bpt + bpl, lx1);
                            lx1 -= 1;
                        }
                        while lx1 < end {
                            self.set(bpt, lx1);
                            lx1 -= 1;
                        }
                    }
                }
                while k <= end {
                    self.set(bpt, k);
                    k += 1;
                }
                self.edge[a].last_mpos = i as i32;
                self.edge[pr].last_mpos = i as i32;
                self.edge[a].last_opos = oldk;
                self.edge[pr].last_opos = end;
                apt = e;
            }
        }
    }

    /// `InitializeHints`.
    fn hints(&mut self, sc: &Sc) {
        let (scale, mmin, omin) = (self.scale, self.mmin, self.omin);
        self.hhints = sc
            .hstem
            .iter()
            .map(|s| {
                let mut h = Hint::default();
                let t1 = s.start.mul_add(scale, -mmin);
                let t2 = (s.start + s.width).mul_add(scale, -mmin);
                if t1.floor() == t2.floor() && t1 != t1.floor() && t2 != t2.floor() {
                    if t1 < t2 {
                        if t1 - t1.floor() > t2.ceil() - t2 {
                            (h.adjuste, h.ae) = (true, t2.ceil());
                        } else {
                            (h.adjustb, h.ab) = (true, t1.floor());
                        }
                    } else if t2 - t2.floor() > t1.ceil() - t1 {
                        (h.adjustb, h.ab) = (true, t1.ceil());
                    } else {
                        (h.adjuste, h.ae) = (true, t2.floor());
                    }
                }
                (h.b1, h.b2, h.e1, h.e2) = (t1 - 0.2, t1 + 0.2, t2 - 0.2, t2 + 0.2);
                h
            })
            .collect();
        self.vhints = sc
            .vstem
            .iter()
            .map(|s| {
                let (width, t1, t2) = if s.width < 0.0 {
                    (-(rint(-s.width * scale) as i32), (s.start + s.width) * scale, s.start * scale)
                } else {
                    (rint(s.width * scale) as i32, s.start * scale, (s.start + s.width) * scale)
                };
                let mut k = rint(t1 - omin) as i32;
                let mut end = rint(t2 - omin) as i32;
                if end - k > width - 1 {
                    if (t1 - omin) - k as f64 > end as f64 - (t2 - omin) {
                        k += 1;
                    } else {
                        end -= 1;
                    }
                }
                Hint { ab: k as f64, ae: end as f64, b1: t1 - 0.2, b2: t1 + 0.2, e1: t2 - 0.2, e2: t2 + 0.2, ..Default::default() }
            })
            .collect();
    }
}

/// The splines of contours in FontForge's order, linked to their
/// neighbours. `sets` gives each closed contour's spline range.
fn segments(sets: &[&Ss]) -> (Vec<Seg>, Vec<std::ops::Range<usize>>) {
    let mut segs = Vec::new();
    let mut ranges = Vec::new();
    sets.iter().for_each(|s| {
        let n = s.pts.len();
        // `spl->first->prev!=NULL && spl->first->prev->from!=spl->first`:
        // closed with more than one point.
        if !s.closed || n < 2 {
            return;
        }
        let start = segs.len();
        (0..n).for_each(|i| {
            let (f, t) = (&s.pts[i], &s.pts[(i + 1) % n]);
            let sp = if s.order2 { Spl::quad(f.me, f.nextcp, t.me) } else { Spl::cubic(f.me, f.nextcp, t.prevcp, t.me) };
            let islinear = sp.s[0].a == 0.0 && sp.s[0].b == 0.0 && sp.s[1].a == 0.0 && sp.s[1].b == 0.0;
            segs.push(Seg { sp, islinear, next: Some(start + (i + 1) % n), prev: Some(start + (i + n - 1) % n) });
        });
        ranges.push(start..segs.len());
    });
    (segs, ranges)
}

/// `_SplineCharRasterize` for a plain (not multilayer or stroked) font:
/// the glyph `sc` filled at `pixelsize` pixels to an em of `em` units.
/// `bbox` is SplineCharFindBounds of the glyph.
fn rasterize_sc(sc: &Sc, em: i32, vwidth: i32, pixelsize: f64) -> BdfChar {
    let b = ss::char_bounds(sc);
    let scale = (pixelsize - 0.1) / em as f64;
    let mut mmin = (b.miny * scale).floor();
    let mut mmax = (b.maxy * scale).ceil();
    let mut omin = b.minx * scale;
    let mut omax = b.maxx * scale;
    let cnt = (mmax - mmin) as i32 + 1;
    let (bitmap, bytes_per_line) = if cnt < 8000 && omax - omin < 8000.0 && cnt > 1 {
        let bpl = (((omax - omin).ceil() as i32 + 8) / 8) as usize;
        // References first, then the glyph's own contours (FindEdges).
        let sets: Vec<&Ss> = sc.refs.iter().flat_map(|r| r.splines.iter()).chain(sc.splines.iter()).collect();
        let (segs, ranges) = segments(&sets);
        let mut es = EdgeList {
            segs: &segs,
            edge: Vec::new(),
            edges: vec![None; cnt as usize],
            cnt,
            mmin,
            omin,
            scale,
            bytes_per_line: bpl,
            bitmap: vec![0; cnt as usize * bpl],
            last: None,
            splinesetfirst: None,
            major: 1,
            other: 0,
            hhints: Vec::new(),
            vhints: Vec::new(),
        };
        es.hints(sc);
        ranges.into_iter().for_each(|r| {
            es.last = None;
            es.splinesetfirst = None;
            r.for_each(|s| es.add_spline(s));
            if let (Some(l), Some(f)) = (es.last, es.splinesetfirst) {
                es.edge[f].before = Some(l);
                es.edge[l].after = Some(f);
            }
        });
        es.fill();
        (es.bitmap, bpl)
    } else {
        (mmin, mmax, omin, omax) = (0.0, 0.0, 0.0, 0.0);
        (vec![0], 1)
    };
    let xmin = rint(omin) as i32;
    let mut c = BdfChar {
        xmin,
        ymin: mmin as i32,
        xmax: (omax - omin).ceil() as i32 + xmin,
        ymax: mmax as i32,
        width: rint(sc.width as f64 * pixelsize / em as f64) as i32,
        vwidth: rint(vwidth as f64 * pixelsize / em as f64) as i32,
        bytes_per_line,
        bitmap,
        byte_data: false,
        depth: 0,
    };
    c.compress();
    c
}

/// The FontForge glyphs of a font, built once for several rasterizations.
pub struct Glyphs {
    scs: Vec<Sc>,
    em: i32,
}

impl Glyphs {
    pub fn new(font: &Font) -> Glyphs {
        Glyphs { scs: ss::build(font), em: em(font) }
    }

    /// `SplineCharRasterize`: a 1-bit bitmap at `pixelsize`.
    pub fn rasterize(&self, font: &Font, index: usize, pixelsize: f64) -> BdfChar {
        rasterize_sc(&self.scs[index], self.em, vwidth(font, index), pixelsize)
    }

    /// `SplineCharAntiAlias`: rendered `linear_scale` times larger, then
    /// averaged into `linear_scale`² greys.
    pub fn anti_alias(&self, font: &Font, index: usize, pixelsize: i32, linear_scale: i32) -> BdfChar {
        let mut bc = self.rasterize(font, index, (pixelsize * linear_scale) as f64);
        if linear_scale != 1 {
            bc.anti_alias(linear_scale);
        }
        bc.compress();
        bc
    }
}

/// `SplineCharRasterize` for one glyph.
pub fn rasterize(font: &Font, index: usize, pixelsize: f64) -> BdfChar {
    Glyphs::new(font).rasterize(font, index, pixelsize)
}

/// `SplineCharAntiAlias` for one glyph.
pub fn anti_alias(font: &Font, index: usize, pixelsize: i32, linear_scale: i32) -> BdfChar {
    Glyphs::new(font).anti_alias(font, index, pixelsize, linear_scale)
}

/// `find_extrema` is what SplineFindExtrema computes; kept reachable for
/// the overlap callers of the edge list.
#[allow(dead_code)]
fn extrema(s: &Spline1) -> (f64, f64) {
    find_extrema(s)
}
