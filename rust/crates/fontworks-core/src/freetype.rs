//! FontForge's FreeType rasterization, ported from freetype.c: the
//! temporary font FreeType loads (`__FreeTypeFontContext`: the glyph, the
//! glyphs it references, `I O x o` when the font has no BlueValues, and
//! `.notdef`; a TrueType font for order 2 outlines, a bare CFF otherwise),
//! hinted glyph rendering (`SplineCharFreeTypeRasterize`,
//! `SplineFontFreeTypeRasterize`), unhinted rendering of the glyph's own
//! outline (`SplineCharFreeTypeRasterizeNoHints`, `FillOutline`) and the
//! conversion of FreeType's bitmap (`BdfCFromBitmap`, `BCTruncateToDepth`,
//! `BDFCReClut`).
//!
//! FreeType is opened at run time, the way `hasFreeType` checks for it:
//! without it (or with `FONTWORKS_NO_FREETYPE` set) every caller falls
//! back to FontForge's own rasterizer in [`crate::splinefill`], as a
//! FontForge built without FreeType does.

use std::ffi::{CString, c_char, c_int, c_long, c_uint, c_void};
use std::sync::{Mutex, OnceLock};

use crate::autowidth::rint;
use crate::font::{Font, Glyph};
use crate::splinefill::{self, BdfChar};

type FtError = c_int;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FtVector {
    x: c_long,
    y: c_long,
}

#[repr(C)]
struct FtBitmap {
    rows: c_uint,
    width: c_uint,
    pitch: c_int,
    buffer: *mut u8,
    num_grays: u16,
    pixel_mode: u8,
    palette_mode: u8,
    palette: *mut c_void,
}

#[repr(C)]
struct FtOutline {
    n_contours: u16,
    n_points: u16,
    points: *mut FtVector,
    tags: *mut u8,
    contours: *mut u16,
    flags: c_int,
}

#[repr(C)]
struct FtGeneric {
    data: *mut c_void,
    finalizer: *mut c_void,
}

#[repr(C)]
struct FtBBox {
    x_min: c_long,
    y_min: c_long,
    x_max: c_long,
    y_max: c_long,
}

#[repr(C)]
struct FtFaceRec {
    num_faces: c_long,
    face_index: c_long,
    face_flags: c_long,
    style_flags: c_long,
    num_glyphs: c_long,
    family_name: *mut c_char,
    style_name: *mut c_char,
    num_fixed_sizes: c_int,
    available_sizes: *mut c_void,
    num_charmaps: c_int,
    charmaps: *mut c_void,
    generic: FtGeneric,
    bbox: FtBBox,
    units_per_em: u16,
    ascender: i16,
    descender: i16,
    height: i16,
    max_advance_width: i16,
    max_advance_height: i16,
    underline_position: i16,
    underline_thickness: i16,
    glyph: *mut FtGlyphSlotRec,
}

#[repr(C)]
struct FtGlyphMetrics {
    width: c_long,
    height: c_long,
    hori_bearing_x: c_long,
    hori_bearing_y: c_long,
    hori_advance: c_long,
    vert_bearing_x: c_long,
    vert_bearing_y: c_long,
    vert_advance: c_long,
}

#[repr(C)]
struct FtGlyphSlotRec {
    library: *mut c_void,
    face: *mut c_void,
    next: *mut c_void,
    glyph_index: c_uint,
    generic: FtGeneric,
    metrics: FtGlyphMetrics,
    linear_hori_advance: c_long,
    linear_vert_advance: c_long,
    advance: FtVector,
    format: c_uint,
    bitmap: FtBitmap,
    bitmap_left: c_int,
    bitmap_top: c_int,
}

const FT_LOAD_RENDER: i32 = 1 << 2;
const FT_LOAD_NO_AUTOHINT: i32 = 1 << 15;
const FT_LOAD_TARGET_MONO: i32 = 2 << 16;
const FT_PIXEL_MODE_MONO: u8 = 1;
const FT_PIXEL_MODE_GRAY: u8 = 2;

struct Lib {
    library: *mut c_void,
    new_memory_face: unsafe extern "C" fn(*mut c_void, *const u8, c_long, c_long, *mut *mut FtFaceRec) -> FtError,
    done_face: unsafe extern "C" fn(*mut FtFaceRec) -> FtError,
    set_char_size: unsafe extern "C" fn(*mut FtFaceRec, c_long, c_long, c_uint, c_uint) -> FtError,
    load_glyph: unsafe extern "C" fn(*mut FtFaceRec, c_uint, i32) -> FtError,
    outline_get_bitmap: unsafe extern "C" fn(*mut c_void, *const FtOutline, *const FtBitmap) -> FtError,
}

// The library handle is only used under the mutex.
unsafe impl Send for Lib {}

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

fn open_lib() -> Option<Lib> {
    if std::env::var_os("FONTWORKS_NO_FREETYPE").is_some() {
        return None;
    }
    let candidates = [
        std::env::var("FONTWORKS_FREETYPE").unwrap_or_default(),
        "/opt/homebrew/opt/freetype/lib/libfreetype.6.dylib".into(),
        "/usr/local/opt/freetype/lib/libfreetype.6.dylib".into(),
        "libfreetype.6.dylib".into(),
        "libfreetype.so.6".into(),
        "/opt/X11/lib/libfreetype.6.dylib".into(),
    ];
    let handle = candidates.iter().filter(|p| !p.is_empty()).find_map(|p| {
        let c = CString::new(p.as_str()).ok()?;
        let h = unsafe { dlopen(c.as_ptr(), 2) };
        (!h.is_null()).then_some(h)
    })?;
    let sym = |name: &str| {
        let c = CString::new(name).unwrap();
        let p = unsafe { dlsym(handle, c.as_ptr()) };
        (!p.is_null()).then_some(p)
    };
    unsafe {
        let init: unsafe extern "C" fn(*mut *mut c_void) -> FtError = std::mem::transmute(sym("FT_Init_FreeType")?);
        let mut library = std::ptr::null_mut();
        if init(&mut library) != 0 {
            return None;
        }
        Some(Lib {
            library,
            new_memory_face: std::mem::transmute(sym("FT_New_Memory_Face")?),
            done_face: std::mem::transmute(sym("FT_Done_Face")?),
            set_char_size: std::mem::transmute(sym("FT_Set_Char_Size")?),
            load_glyph: std::mem::transmute(sym("FT_Load_Glyph")?),
            outline_get_bitmap: std::mem::transmute(sym("FT_Outline_Get_Bitmap")?),
        })
    }
}

fn lib() -> &'static Option<Mutex<Lib>> {
    static LIB: OnceLock<Option<Mutex<Lib>>> = OnceLock::new();
    LIB.get_or_init(|| open_lib().map(Mutex::new))
}

/// `hasFreeType`.
pub fn has_freetype() -> bool {
    lib().is_some()
}

/// `BCTruncateToDepth`.
fn truncate_to_depth(c: &mut BdfChar, depth: u8) {
    let div = 255 / ((1u32 << depth) - 1);
    let n = c.rows() * c.bytes_per_line;
    c.bitmap.iter_mut().take(n).for_each(|b| *b = ((*b as u32 + div / 2) / div) as u8);
}

/// `BdfCFromBitmap`.
#[allow(clippy::too_many_arguments)]
fn from_bitmap(rows: u32, width: u32, pitch: i32, buffer: *const u8, left: i32, top: i32, depth: u8, sc_width: i32, sc_vwidth: i32, metrics: Option<(c_long, c_long)>) -> BdfChar {
    let mut c = BdfChar { ymax: top - 1, ymin: top - rows as i32, xmin: left, xmax: left + width as i32 - 1, ..Default::default() };
    if rows == 0 {
        c.ymax = c.ymin;
    }
    if width == 0 {
        c.xmax = c.xmin;
    }
    c.byte_data = depth != 1;
    c.depth = depth;
    (c.width, c.vwidth) = (sc_width, sc_vwidth);
    if let Some((h, v)) = metrics {
        c.width = rint(h as f64 / 64.0) as i32;
        c.vwidth = rint(v as f64 / 64.0) as i32;
    }
    c.bytes_per_line = if pitch == 0 { 1 } else { pitch.unsigned_abs() as usize };
    let n = c.rows() * c.bytes_per_line;
    c.bitmap = vec![0; n];
    if rows != 0 && width != 0 && !buffer.is_null() {
        let copy = (rows as usize * c.bytes_per_line).min(n);
        c.bitmap[..copy].copy_from_slice(unsafe { std::slice::from_raw_parts(buffer, copy) });
    }
    c.compress();
    if depth != 1 && depth != 8 {
        truncate_to_depth(&mut c, depth);
    }
    c
}

/// `BDFCReClut`: a 16-level greymap stretched to 256.
fn re_clut(mut c: BdfChar) -> BdfChar {
    let n = c.rows() * c.bytes_per_line;
    c.bitmap.iter_mut().take(n).for_each(|b| *b = b.wrapping_mul(17));
    c
}

// ------------------------------------------------------------ the temporary font

/// A font loaded into FreeType (`FTC`).
pub struct Context {
    face: *mut FtFaceRec,
    /// Kept alive while the face reads from it.
    _data: Vec<u8>,
    /// FreeType glyph index of each font glyph (`glyph_indeces`).
    glyph_index: Vec<Option<u32>>,
}

impl Drop for Context {
    fn drop(&mut self) {
        if let Some(l) = lib() {
            let l = l.lock().unwrap();
            unsafe { (l.done_face)(self.face) };
        }
    }
}

/// `TransitiveClosureAdd`.
fn closure(font: &Font, index: usize, keep: &mut [bool]) {
    if keep[index] {
        return;
    }
    keep[index] = true;
    font.glyphs[index].components.iter().for_each(|c| {
        if let Some(b) = font.index_of(&c.base) {
            closure(font, b, keep);
        }
    });
}

/// `SFFindNotdef(sf, -2)`: the glyph named `.notdef`.
fn notdef(font: &Font) -> Option<usize> {
    font.index_of(".notdef")
}

/// `FreeTypeFontContext`: the font FreeType rasterizes `glyph` (or every
/// glyph when `None`) from. `None` when FreeType is missing, the font is
/// multilayer or stroked, or FreeType rejects the font.
pub fn context(font: &Font, glyph: Option<usize>) -> Option<Context> {
    match glyph {
        None => build(font, vec![true; font.glyphs.len()]),
        Some(g) => {
            let mut seeds = vec![false; font.glyphs.len()];
            seeds[g] = true;
            context_of(font, &seeds)
        }
    }
}

/// `FreeTypeFontContext` for a font view's selection: the selected glyphs,
/// what they reference, `I O x o` when the private dict has no
/// BlueValues, and `.notdef`.
pub fn context_of(font: &Font, selected: &[bool]) -> Option<Context> {
    let mut keep = vec![false; font.glyphs.len()];
    (0..font.glyphs.len()).filter(|&i| selected.get(i).copied().unwrap_or(false)).for_each(|i| closure(font, i, &mut keep));
    // Glyphs that give the private dict reasonable blue values.
    if !crate::psdict::entries(font).iter().any(|(k, _)| k == "BlueValues") {
        ['I', 'O', 'x', 'o'].iter().for_each(|&c| {
            if let Some(i) = font.index_of_char(c).filter(|&i| font.worth_outputting(i)) {
                closure(font, i, &mut keep);
            }
        });
    }
    if let Some(nd) = notdef(font) {
        closure(font, nd, &mut keep);
    }
    build(font, keep)
}

fn build(font: &Font, keep: Vec<bool>) -> Option<Context> {
    let lib = lib().as_ref()?;
    if multilayer(font) || stroked(font) {
        return None;
    }
    let quadratic = crate::order2::is_quadratic_font(font);
    let (data, glyph_index) = if quadratic { truetype(font, &keep) } else { cff(font, &keep) };
    // FONTWORKS_DUMPTEMP=<path>: the temporary font, as FontForge's
    // freetype.c writes it (for comparing with an instrumented oracle).
    if let Ok(p) = std::env::var("FONTWORKS_DUMPTEMP") {
        let _ = std::fs::write(&p, &data);
    }
    let l = lib.lock().unwrap();
    let mut face = std::ptr::null_mut();
    if unsafe { (l.new_memory_face)(l.library, data.as_ptr(), data.len() as c_long, 0, &mut face) } != 0 {
        return None;
    }
    Some(Context { face, _data: data, glyph_index })
}

/// The glyphs to write, in font order: kept and worth outputting.
fn subset(font: &Font, keep: &[bool]) -> (Font, Vec<usize>) {
    let picked: Vec<usize> = (0..font.glyphs.len()).filter(|&i| keep[i]).collect();
    let mut sub = font.clone();
    sub.glyphs = picked.iter().map(|&i| font.glyphs[i].clone()).collect();
    sub.reindex();
    (sub, picked)
}

/// A bare CFF of the kept glyphs, as `_WriteTTFFont(ff_cff)` writes the
/// temporary font (no rounding, no PostScript wrapper).
fn cff(font: &Font, keep: &[bool]) -> (Vec<u8>, Vec<Option<u32>>) {
    let (sub, picked) = subset(font, keep);
    let built = crate::cff_write::build(&sub, false, false, true);
    let mut index = vec![None; font.glyphs.len()];
    built.order.iter().enumerate().for_each(|(gid, g)| {
        if let Some(g) = g {
            index[picked[*g]] = Some(gid as u32);
        }
    });
    // _WriteTTFFont pads the bare CFF to four bytes.
    let mut bytes = built.bytes;
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
    (bytes, index)
}

/// A TrueType font of the kept glyphs with the tables FreeType reads:
/// glyph outlines as tottf.c writes them (`dumpglyph`, `dumpcomposite`,
/// `ttfdumpmetrics`), the font's TrueType programs and `maxp` limits.
fn truetype(font: &Font, keep: &[bool]) -> (Vec<u8>, Vec<Option<u32>>) {
    let em = splinefill::em(font);
    let worth: Vec<usize> = (0..font.glyphs.len()).filter(|&i| keep[i] && font.worth_outputting(i)).collect();
    let nd = notdef(font).filter(|i| worth.contains(i));
    // Glyph 0 is .notdef, then the others in font order.
    let order: Vec<Option<usize>> = std::iter::once(nd).chain(worth.iter().filter(|&&i| Some(i) != nd).map(|&i| Some(i))).collect();
    let mut index = vec![None; font.glyphs.len()];
    order.iter().enumerate().for_each(|(gid, g)| {
        if let Some(g) = g {
            index[*g] = Some(gid as u32);
        }
    });
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    let mut hmtx = Vec::new();
    let (mut bb, mut max_pts, mut max_ctrs, mut max_instr, mut max_comps) = ([i16::MAX, i16::MAX, i16::MIN, i16::MIN], 0u16, 0u16, 0u16, 0u16);
    let mut max_adv = 0u16;
    let put = |v: &mut Vec<u8>, x: i16| v.extend(x.to_be_bytes());
    order.iter().for_each(|g| {
        loca.push(glyf.len() as u32);
        let Some(i) = *g else {
            // An empty .notdef, half an em wide.
            put(&mut hmtx, (em / 2) as i16);
            put(&mut hmtx, 0);
            return;
        };
        let gl = &font.glyphs[i];
        let width = gl.advance.round().max(0.0) as i16;
        max_adv = max_adv.max(width as u16);
        let instrs = gl.instructions.clone().unwrap_or_default();
        let refable = gl.contours.is_empty() && !gl.components.is_empty() && gl.components.iter().all(|c| c.transform[..4].iter().all(|v| (-2.0..=1.999939).contains(&(*v as f64))));
        let mut lsb = 0i16;
        if gl.contours.is_empty() && gl.components.is_empty() {
            // dumpspace: no glyph data.
        } else if refable {
            // dumpcomposite.
            let b = font.bounds(i).unwrap_or((0.0, 0.0, 0.0, 0.0));
            let hb = [b.0.floor() as i16, b.1.floor() as i16, b.2.ceil() as i16, b.3.ceil() as i16];
            put(&mut glyf, -1);
            hb.iter().for_each(|v| put(&mut glyf, *v));
            (0..4).for_each(|k| bb[k] = if k < 2 { bb[k].min(hb[k]) } else { bb[k].max(hb[k]) });
            let comps: Vec<_> = gl.components.iter().filter_map(|c| Some((c, index[font.index_of(&c.base)?]?))).collect();
            max_comps = max_comps.max(gl.components.len() as u16);
            comps.iter().enumerate().for_each(|(k, (c, gid))| {
                let t = c.transform;
                let mut flags = 0u16;
                let rf = ref_flags(gl, k);
                if rf & 2 != 0 {
                    flags |= 0x4;
                }
                if rf & 1 != 0 {
                    flags |= 0x200;
                }
                if k + 1 < comps.len() {
                    flags |= 0x20;
                } else if !instrs.is_empty() {
                    flags |= 0x100;
                }
                if t[1] != 0.0 || t[2] != 0.0 {
                    flags |= 0x80;
                } else if t[0] != t[3] {
                    flags |= 0x40;
                } else if t[0] != 1.0 {
                    flags |= 0x8;
                }
                let (a1, a2) = (rint(t[4]) as i32, rint(t[5]) as i32);
                flags |= 0x2 | 0x1000;
                if !(-128..=127).contains(&a1) || !(-128..=127).contains(&a2) {
                    flags |= 0x1;
                }
                glyf.extend(flags.to_be_bytes());
                glyf.extend((*gid as u16).to_be_bytes());
                if flags & 1 != 0 {
                    put(&mut glyf, a1 as i16);
                    put(&mut glyf, a2 as i16);
                } else {
                    glyf.extend([a1 as i8 as u8, a2 as i8 as u8]);
                }
                let f2d14 = |v: f64| ((v * 16384.0).round() as i32 as i16).to_be_bytes();
                if flags & 0x80 != 0 {
                    [t[0], t[1], t[2], t[3]].iter().for_each(|v| glyf.extend(f2d14(*v)));
                } else if flags & 0x40 != 0 {
                    glyf.extend(f2d14(t[0]));
                    glyf.extend(f2d14(t[3]));
                } else if flags & 0x8 != 0 {
                    glyf.extend(f2d14(t[0]));
                }
            });
            if !instrs.is_empty() {
                glyf.extend((instrs.len() as u16).to_be_bytes());
                glyf.extend(&instrs);
                max_instr = max_instr.max(instrs.len() as u16);
            }
            lsb = b.0.trunc() as i16;
        } else {
            // dumpglyph: references become contours.
            let mut flat = gl.clone();
            crate::ops::decompose(font, &mut flat);
            let contours = crate::order2::tt_contours(font, &flat);
            let pts: Vec<(f64, f64, bool)> = contours.iter().flatten().copied().collect();
            let (mut lo, mut hi) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
            pts.iter().for_each(|p| {
                lo = (lo.0.min(p.0), lo.1.min(p.1));
                hi = (hi.0.max(p.0), hi.1.max(p.1));
            });
            if pts.is_empty() {
                (lo, hi) = ((0.0, 0.0), (0.0, 0.0));
            }
            let hb = [lo.0.floor() as i16, lo.1.floor() as i16, hi.0.ceil() as i16, hi.1.ceil() as i16];
            put(&mut glyf, contours.len() as i16);
            hb.iter().for_each(|v| put(&mut glyf, *v));
            (0..4).for_each(|k| bb[k] = if k < 2 { bb[k].min(hb[k]) } else { bb[k].max(hb[k]) });
            max_pts = max_pts.max(pts.len() as u16);
            max_ctrs = max_ctrs.max(contours.len() as u16);
            let mut end = 0;
            contours.iter().for_each(|c| {
                end += c.len();
                glyf.extend(((end - 1) as u16).to_be_bytes());
            });
            glyf.extend((instrs.len() as u16).to_be_bytes());
            glyf.extend(&instrs);
            max_instr = max_instr.max(instrs.len() as u16);
            let r: Vec<(i32, i32, bool)> = pts.iter().map(|p| (rint(p.0) as i32, rint(p.1) as i32, p.2)).collect();
            // Flags, then x and y deltas, uncompressed but for repeats.
            r.iter().for_each(|p| glyf.push(u8::from(p.2)));
            let mut prev = 0;
            r.iter().for_each(|p| {
                put(&mut glyf, (p.0 - prev) as i16);
                prev = p.0;
            });
            prev = 0;
            r.iter().for_each(|p| {
                put(&mut glyf, (p.1 - prev) as i16);
                prev = p.1;
            });
            lsb = lo.0.trunc() as i16;
        }
        while glyf.len() % 4 != 0 {
            glyf.push(0);
        }
        put(&mut hmtx, width);
        put(&mut hmtx, lsb);
    });
    loca.push(glyf.len() as u32);
    if bb[0] > bb[2] {
        bb = [0; 4];
    }
    let n = order.len() as u16;
    let mut head = Vec::new();
    head.extend([0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0x5f, 0x0f, 0x3c, 0xf5]);
    let any_instr = font.programs.as_ref().is_some_and(|p| !p.fpgm.is_empty() || !p.prep.is_empty()) || font.glyphs.iter().any(|g| g.instructions.as_ref().is_some_and(|i| !i.is_empty()));
    let flags: u16 = if any_instr { 0x10 | 8 | 4 | 2 | 1 } else { 8 | 2 | 1 };
    head.extend(flags.to_be_bytes());
    head.extend((em as u16).to_be_bytes());
    head.extend([0u8; 16]);
    bb.iter().for_each(|v| put(&mut head, *v));
    head.extend([0, 0, 0, 8, 0, 2, 0, 1, 0, 0]);
    let mut hhea = vec![0, 1, 0, 0];
    put(&mut hhea, crate::pfminfo::ascent(font) as i16);
    put(&mut hhea, -(crate::pfminfo::descent(font) as i16));
    put(&mut hhea, 0);
    hhea.extend(max_adv.to_be_bytes());
    hhea.extend([0u8; 22]);
    hhea.extend(n.to_be_bytes());
    let limits = font.programs.as_ref().map_or([2, 0, 1, 1, 0, 64], |p| p.limits);
    let mut maxp = vec![0, 1, 0, 0];
    maxp.extend(n.to_be_bytes());
    [max_pts, max_ctrs, max_pts.max(1000), max_ctrs.max(100)].iter().for_each(|v| maxp.extend(v.to_be_bytes()));
    limits.iter().for_each(|v| maxp.extend(v.max(&1).to_be_bytes()));
    maxp.extend(max_instr.to_be_bytes());
    maxp.extend(max_comps.max(1).to_be_bytes());
    maxp.extend(16u16.to_be_bytes());
    let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca.iter().flat_map(|v| v.to_be_bytes()).collect()),
        (b"maxp", maxp),
    ];
    if let Some(p) = &font.programs {
        if !p.cvt.is_empty() {
            tables.push((b"cvt ", p.cvt.iter().flat_map(|v| v.to_be_bytes()).collect()));
        }
        if !p.fpgm.is_empty() {
            tables.push((b"fpgm", p.fpgm.clone()));
        }
        if !p.prep.is_empty() {
            tables.push((b"prep", p.prep.clone()));
        }
    }
    tables.sort_by_key(|t| *t.0);
    let mut out = vec![0, 1, 0, 0];
    out.extend((tables.len() as u16).to_be_bytes());
    out.extend([0u8; 6]);
    let mut offset = 12 + 16 * tables.len();
    let mut body = Vec::new();
    tables.iter().for_each(|(tag, data)| {
        out.extend(*tag);
        out.extend(0u32.to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        body.extend(data);
        while body.len() % 4 != 0 {
            body.push(0);
        }
        offset = 12 + 16 * tables.len() + body.len();
    });
    out.extend(body);
    (out, index)
}

/// A reference's TrueType flags as the SFD reader keeps them (`refflags`:
/// 1 use my metrics, 2 round to the grid, 4 point matching); a reference
/// read without flags has none.
fn ref_flags(g: &Glyph, k: usize) -> i64 {
    g.lib
        .get(&format!("{}refflags", crate::ufo::ATTR_PREFIX))
        .and_then(plist::Value::as_array)
        .and_then(|a| a.get(k))
        .and_then(plist::Value::as_array)
        .and_then(|a| a.first())
        .and_then(plist::Value::as_signed_integer)
        .unwrap_or(0)
}

fn multilayer(font: &Font) -> bool {
    font.extra.lib.get(&format!("{}multilayer", crate::ufo::ATTR_PREFIX)).is_some_and(|v| v.as_signed_integer().is_some_and(|i| i != 0) || v.as_boolean() == Some(true))
}

fn stroked(font: &Font) -> bool {
    font.extra.lib.get(&format!("{}strokedfont", crate::ufo::ATTR_PREFIX)).is_some_and(|v| v.as_signed_integer().is_some_and(|i| i != 0) || v.as_boolean() == Some(true))
}

// ------------------------------------------------------------ rendering

impl Context {
    /// `SplineCharFreeTypeRasterize`: the hinted glyph at `ptsize` points
    /// and `dpi`, in `depth` bits. A glyph FreeType cannot render falls
    /// back to FontForge's rasterizer.
    pub fn rasterize(&self, font: &Font, glyphs: &splinefill::Glyphs, index: usize, ptsize: i32, dpi: i32, depth: u8) -> BdfChar {
        let pixelsize = rint((ptsize * dpi) as f64 / 72.0) as i32;
        let rendered = self.glyph_index[index].and_then(|gid| {
            let l = lib().as_ref()?.lock().unwrap();
            unsafe {
                if (l.set_char_size)(self.face, (ptsize * 64) as c_long, (ptsize * 64) as c_long, dpi as c_uint, dpi as c_uint) != 0 {
                    return None;
                }
                let flags = if depth == 1 { FT_LOAD_NO_AUTOHINT | FT_LOAD_RENDER | FT_LOAD_TARGET_MONO } else { FT_LOAD_NO_AUTOHINT | FT_LOAD_RENDER };
                if (l.load_glyph)(self.face, gid, flags) != 0 {
                    return None;
                }
                let slot = &*(*self.face).glyph;
                let b = &slot.bitmap;
                let em = splinefill::em(font);
                let w = rint(font.glyphs[index].advance.round() as f64 * pixelsize as f64 / em as f64) as i32;
                let vw = rint(splinefill::vwidth(font, index) as f64 * pixelsize as f64 / em as f64) as i32;
                Some(from_bitmap(b.rows, b.width, b.pitch, b.buffer, slot.bitmap_left, slot.bitmap_top, depth, w, vw, Some((slot.metrics.hori_advance, slot.metrics.vert_advance))))
            }
        });
        rendered.unwrap_or_else(|| if depth == 1 { glyphs.rasterize(font, index, pixelsize as f64) } else { re_clut(glyphs.anti_alias(font, index, pixelsize, 4)) })
    }
}

/// `SplineCharFreeTypeRasterizeNoHints`: the glyph's outline (references
/// included) scaled and rendered by FreeType without a font, or `None`
/// without FreeType.
pub fn rasterize_no_hints(font: &Font, index: usize, ptsize: i32, dpi: i32, depth: u8) -> Option<BdfChar> {
    let em = splinefill::em(font);
    if em == 0 {
        return None;
    }
    let lib = lib().as_ref()?;
    if multilayer(font) || stroked(font) {
        return None;
    }
    let rscale = (ptsize * dpi) as f64 / 72.0 / em as f64;
    let scale = rscale * 64.0;
    let scs = crate::splinesave::build(font);
    let sc = &scs[index];
    let b = crate::splinesave::char_bounds(sc);
    let (mut minx, mut maxx, mut miny, mut maxy) = (b.minx, b.maxx, b.miny, b.maxy);
    if maxx - minx > 32767.0 {
        maxx = minx + 32767.0;
    }
    if maxy - miny > 32767.0 {
        maxy = miny + 32767.0;
    }
    (minx, maxx, miny, maxy) = (minx * scale, maxx * scale, miny * scale, maxy * scale);
    minx = 64.0 * (minx * (1.0 / 64.0)).floor();
    miny = 64.0 * (miny * (1.0 / 64.0)).floor();
    maxx = 64.0 * (maxx * (1.0 / 64.0)).ceil();
    maxy = 64.0 * (maxy * (1.0 / 64.0)).ceil();
    let rows = ((maxy - miny) as i32 >> 6) as u32;
    let width = ((maxx - minx) as i32 >> 6) as u32;
    let (pitch, grays, mode) = if depth == 1 { ((width + 7) >> 3, 2, FT_PIXEL_MODE_MONO) } else { (width, 256, FT_PIXEL_MODE_GRAY) };
    let mut buffer = vec![0u8; (pitch * rows) as usize];
    // FillOutline over LayerAllOutlines: the glyph's contours, then each
    // reference's.
    let sets: Vec<&crate::splinesave::Ss> = sc.splines.iter().chain(sc.refs.iter().flat_map(|r| r.splines.iter())).collect();
    let (mut points, mut tags, mut contours) = (Vec::<FtVector>::new(), Vec::<u8>::new(), Vec::<u16>::new());
    let pt = |p: [f64; 2]| FtVector { x: (rint(p[0] * scale) - minx) as c_long, y: (rint(p[1] * scale) - miny) as c_long };
    sets.iter().filter(|s| s.closed && !s.pts.is_empty()).for_each(|s| {
        let n = s.pts.len();
        (0..n).for_each(|i| {
            let sp = &s.pts[i];
            points.push(pt(sp.me));
            tags.push(1);
            let t = &s.pts[(i + 1) % n];
            if s.order2 {
                if sp.nextcp != sp.me {
                    points.push(pt(sp.nextcp));
                    tags.push(0);
                }
            } else if sp.nextcp != sp.me || t.prevcp != t.me {
                points.push(pt(sp.nextcp));
                tags.push(2);
                points.push(pt(t.prevcp));
                tags.push(2);
            }
        });
        contours.push((points.len() - 1) as u16);
    });
    let real = points.len();
    let ncontours = contours.len();
    points.push(FtVector::default());
    tags.push(0);
    contours.push(0);
    let outline = FtOutline { n_contours: ncontours as u16, n_points: real as u16, points: points.as_mut_ptr(), tags: tags.as_mut_ptr(), contours: contours.as_mut_ptr(), flags: 0 };
    let bitmap = FtBitmap { rows, width, pitch: pitch as c_int, buffer: buffer.as_mut_ptr(), num_grays: grays, pixel_mode: mode, palette_mode: 0, palette: std::ptr::null_mut() };
    let err = {
        let l = lib.lock().unwrap();
        unsafe { (l.outline_get_bitmap)(l.library, &outline, &bitmap) }
    };
    if err != 0 {
        return None;
    }
    let pixelsize = rint((ptsize * dpi) as f64 / 72.0);
    let w = rint(font.glyphs[index].advance.round() as f64 * pixelsize / em as f64) as i32;
    let vw = rint(splinefill::vwidth(font, index) as f64 * pixelsize / em as f64) as i32;
    Some(from_bitmap(rows, width, pitch as i32, buffer.as_ptr(), ((minx as i32) + 0x20) >> 6, ((maxy as i32) + 0x20) >> 6, depth, w, vw, None))
}
