//! `fontforge.glyph`, `layer` and `contour` beyond lib.rs, and the font's
//! helper objects: `math`, `mathKern`, `cvt`, `private`, the font's layer
//! list and a glyph's layers, after python.cpp.

use std::path::PathBuf;

use fontworks_core::lookups::{self, Rule};
use fontworks_core::tables::{Construction, MathKern, Part};
use fontworks_core::{geometry, splineutil, Font, Glyph, ATTR_PREFIX};
use plist::Value;
use pyo3::exceptions::{PyAttributeError, PyTypeError};
use pyo3::types::PyBool;
use pyo3::IntoPyObjectExt;

use super::*;
use crate::convert::{from_py, to_py};

fn key(name: &str) -> String {
    format!("{ATTR_PREFIX}{name}")
}

fn obj<'py, T: pyo3::IntoPyObject<'py>>(py: Python<'py>, v: T) -> PyResult<Py<PyAny>> {
    Ok(v.into_bound_py_any(py)?.unbind())
}

// ------------------------------------------------------------ shared helpers

/// A layer's index from its name: 0 is the background, 1 the foreground,
/// then the font's other layers in order.
pub fn layer_index(font: &Font, name: &str) -> Option<i64> {
    match name {
        "Back" | "Background" | "public.background" => Some(0),
        "Fore" | "Foreground" | "public.default" => Some(1),
        n => font.layer_names().iter().position(|l| l == n).map(|i| i as i64 + 2),
    }
}

fn layer_name(font: &Font, i: i64) -> Option<String> {
    match i {
        0 => Some("Back".into()),
        1 => Some("Fore".into()),
        n => font.layer_names().get((n - 2) as usize).cloned(),
    }
}

fn layer_of(font: &Font, g: &Glyph, i: i64) -> Option<Vec<Contour>> {
    match i {
        0 => Some(g.background.clone()),
        1 => Some(g.contours.clone()),
        n => Some(g.layers.get(&layer_name(font, n)?).cloned().unwrap_or_default()),
    }
}

fn set_layer_of(font: &Font, g: &mut Glyph, i: i64, c: Vec<Contour>) -> PyResult<()> {
    match i {
        0 => g.background = c,
        1 => g.contours = c,
        n => drop(g.layers.insert(layer_name(font, n).ok_or_else(|| PyIndexError::new_err("layer index out of range"))?, c)),
    }
    g.mark_changed();
    Ok(())
}

pub fn layer_arg_pub(font: &Font, o: &Bound<'_, PyAny>) -> PyResult<i64> {
    layer_arg(font, o)
}

fn layer_arg(font: &Font, o: &Bound<'_, PyAny>) -> PyResult<i64> {
    match o.extract::<i64>() {
        Ok(i) => Ok(i),
        Err(_) => layer_index(font, &o.extract::<String>()?).ok_or_else(|| PyKeyError::new_err("no such layer")),
    }
}

pub fn contours_to_plist(cs: &[Contour]) -> Value {
    Value::Array(
        cs.iter()
            .map(|c| Value::Array(c.points.iter().map(|p| Value::Array(vec![Value::Real(p.x as f64), Value::Real(p.y as f64), Value::Integer((p.typ as i64).into())])).collect()))
            .collect(),
    )
}

pub fn contours_from_plist(v: &Value) -> Vec<Contour> {
    let typ = |i: i64| [PointType::Move, PointType::Line, PointType::OffCurve, PointType::Curve, PointType::QCurve].into_iter().find(|t| *t as i64 == i).unwrap_or(PointType::Line);
    v.as_array().map_or_else(Vec::new, |a| {
        a.iter()
            .map(|c| Contour {
                points: c.as_array().map_or_else(Vec::new, |ps| {
                    ps.iter()
                        .filter_map(|p| {
                            let p = p.as_array()?;
                            Some(Point { x: crate::convert::real(p.first())? as f64, y: crate::convert::real(p.get(1))? as f64, typ: typ(crate::convert::int(p.get(2))?), smooth: false })
                        })
                        .collect()
                }),
            })
            .collect()
    })
}

/// Contours from a `contour` or `layer` argument.
pub fn contours_of(o: &Bound<'_, PyAny>) -> PyResult<Vec<Contour>> {
    if let Ok(c) = o.extract::<PyContour>() {
        return Ok(vec![c.to_core()]);
    }
    Ok(o.extract::<PyLayer>()?.to_core())
}

fn bbox(cs: &[Contour]) -> Option<(f64, f64)> {
    let pts = cs.iter().flat_map(|c| c.points.iter());
    let (mut x, mut y, mut any) = (f64::MAX, f64::MAX, false);
    pts.for_each(|p| {
        x = x.min(p.x);
        y = y.min(p.y);
        any = true;
    });
    any.then_some((x, y))
}

/// Where `pattern` occurs among `contours`, moved but not otherwise
/// changed: the matching contour indices and the offset.
pub fn find_pattern(contours: &[Contour], pattern: &[Contour], error: f64) -> Option<(Vec<usize>, f64, f64)> {
    let first = pattern.first()?;
    let (px, py) = bbox(pattern)?;
    contours.iter().enumerate().filter(|(_, c)| c.points.len() == first.points.len()).find_map(|(i, c)| {
        let (cx, cy) = bbox(std::slice::from_ref(c))?;
        let (fx, fy) = bbox(std::slice::from_ref(first))?;
        let (dx, dy) = (cx - fx, cy - fy);
        let moved: Vec<Contour> = pattern.iter().map(|p| Contour { points: p.points.iter().map(|q| Point { x: q.x + dx, y: q.y + dy, ..*q }).collect() }).collect();
        let mut used = vec![i];
        for m in &moved[1..] {
            let j = contours.iter().enumerate().position(|(j, c)| !used.contains(&j) && geometry::similar(std::slice::from_ref(c), std::slice::from_ref(m), error))?;
            used.push(j);
        }
        let _ = (px, py);
        geometry::similar(std::slice::from_ref(c), &moved[..1], error).then_some((used, dx, dy))
    })
}

/// CanonicalContours over the glyph's foreground layers.
pub fn canonical_contours(g: &mut Glyph) {
    splineutil::canonical_contours(g);
}

impl PyContour {
    /// A FontForge contour action: an empty contour is left alone.
    fn splines(&mut self, f: impl FnOnce(&mut Glyph, bool)) {
        if self.points.is_empty() {
            return;
        }
        let mut g = Glyph { contours: vec![self.to_core()], ..Default::default() };
        f(&mut g, self.is_quadratic);
        *self = PyContour { name: self.name.clone(), ..PyContour::from_core(&g.contours[0], self.is_quadratic) };
    }
}

/// The stroke-based weight change the generic-change approximation still
/// uses (genericGlyphChange is not yet FontForge's ChangeGlyph).
pub fn change_weight(g: &mut Glyph, width: f64, q: bool) -> Result<(), String> {
    if width >= 0.0 { fontworks_core::ops::embolden(g, width, q) } else { fontworks_core::ops::thin(g, -width, q) }
}

/// `CW_ParseArgs`: the embolden type and zones from changeWeight's
/// arguments. Without custom zones the top bound is half the ascent, the
/// zones a quarter and three quarters of it (ints, as in FontForge).
#[allow(clippy::too_many_arguments)]
pub fn cw_parse_args(f: &Font, stroke_width: f64, ty: &str, serif_height: f64, serif_fuzz: f64, counter_type: &str, removeoverlap: i32, custom_zones: Option<&Bound<'_, PyAny>>) -> PyResult<(fontworks_core::splineutil::scstyles::EmboldenType, fontworks_core::splineutil::scstyles::LcgZones)> {
    use fontworks_core::splineutil::scstyles::{CounterType, EmboldenType, LcgZones};
    let ty = match ty {
        "lcg" | "LCG" => EmboldenType::Lcg,
        "cjk" | "CJK" => EmboldenType::Cjk,
        "auto" => EmboldenType::Auto,
        "custom" => EmboldenType::Custom,
        other => return Err(pyo3::exceptions::PyTypeError::new_err(format!("Unknown embolden type: {other}"))),
    };
    let ct = match counter_type {
        "squish" => CounterType::Squish,
        "retain" => CounterType::Retain,
        "auto" => CounterType::Auto,
        other => return Err(pyo3::exceptions::PyTypeError::new_err(format!("Unknown counter type: {other}"))),
    };
    let mut z = LcgZones::new(stroke_width, ct, serif_height, serif_fuzz, removeoverlap != 0);
    let mut just_top = true;
    match custom_zones {
        None => z.top_bound = fontworks_core::pfminfo::ascent(f) / 2,
        Some(o) if o.is_instance_of::<pyo3::types::PyInt>() => z.top_bound = o.extract::<i64>()? as i32,
        Some(o) if o.is_instance_of::<PyTuple>() => {
            let (a, b, c, d): (i32, i32, i32, i32) = o.extract()?;
            (z.top_bound, z.top_zone, z.bottom_zone, z.bottom_bound) = (a, b, c, d);
            just_top = false;
        }
        Some(_) => {}
    }
    if just_top {
        z.top_zone = 3 * z.top_bound / 4;
        z.bottom_zone = z.top_bound / 4;
    }
    Ok((ty, z))
}

/// The counter info `condenseExtend` builds from its arguments.
pub fn counter_info(c_factor: f64, c_add: f64, sb_factor: Option<f64>, sb_add: Option<f64>, correct: i32, background: bool) -> fontworks_core::splineutil::scstyles::CounterInfo {
    let c_factor = c_factor * 100.0;
    fontworks_core::splineutil::scstyles::CounterInfo::new(c_factor, c_add, sb_factor.unwrap_or(c_factor), sb_add.unwrap_or(c_add), correct != 0, background)
}

/// The arguments of a PyArg format, positional in keyword order: each
/// given value by its keyword's place.
pub fn pyarg_values<'py>(keys: &[&str], args: &Bound<'py, PyTuple>, kw: Option<&Bound<'py, PyDict>>) -> PyResult<Vec<Option<Bound<'py, PyAny>>>> {
    if args.len() > keys.len() {
        return Err(PyTypeError::new_err(format!("function takes at most {} arguments ({} given)", keys.len(), args.len())));
    }
    let mut vals: Vec<Option<Bound<'py, PyAny>>> = vec![None; keys.len()];
    for (i, a) in args.iter().enumerate() {
        vals[i] = Some(a);
    }
    if let Some(kw) = kw {
        for (k, v) in kw.iter() {
            let k: String = k.extract()?;
            let Some(i) = keys.iter().position(|n| *n == k) else {
                return Err(PyTypeError::new_err(format!("'{k}' is an invalid keyword argument for this function")));
            };
            vals[i] = Some(v);
        }
    }
    Ok(vals)
}

/// `PyFFParse_genericGlyphChange`.
pub fn parse_generic_change(args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<fontworks_core::splineutil::scstyles::change::GenericChange> {
    use fontworks_core::splineutil::scstyles::change::{GenericChange, GlyphChangeType, PositionMap};
    const KEYS: [&str; 25] = [
        "stemType", "thickThreshold", "stemScale", "stemAdd", "stemHeightScale", "thinStemScale", "stemHeightAdd", "thinStemAdd", "stemWidthScale", "thickStemScale", "stemWidthAdd", "thickStemAdd", "processDiagonalStems",
        "hCounterType", "hCounterScale", "hCounterAdd", "lsbScale", "lsbAdd", "rsbScale", "rsbAdd", "vCounterType", "vCounterScale", "vCounterAdd", "vScale", "vMap",
    ];
    let vals = pyarg_values(&KEYS, args, kw)?;
    let d = |i: usize, def: f64| -> PyResult<f64> { vals[i].as_ref().map_or(Ok(def), |v| v.extract::<f64>()) };
    let st = |i: usize, def: &str| -> PyResult<String> { vals[i].as_ref().map_or(Ok(def.to_string()), |v| v.extract::<String>()) };
    let stemtype = st(0, "uniform")?;
    let thickthreshold = d(1, 0.0)?;
    let (stemscale, stemadd) = (d(2, 0.0)?, d(3, 0.0)?);
    let (stemheightscale, thinstemscale, stemheightadd, thinstemadd) = (d(4, 0.0)?, d(5, 0.0)?, d(6, 0.0)?, d(7, 0.0)?);
    let (stemwidthscale, thickstemscale, stemwidthadd, thickstemadd) = (d(8, 0.0)?, d(9, 0.0)?, d(10, 0.0)?, d(11, 0.0)?);
    let processdiagonalstems = vals[12].as_ref().map_or(Ok(1), |v| v.extract::<i64>())?;
    let hcountertype = st(13, "uniform")?;
    let (counter_scale, counter_add, lsb_scale, lsb_add, rsb_scale, rsb_add) = (d(14, 0.0)?, d(15, 0.0)?, d(16, 0.0)?, d(17, 0.0)?, d(18, 0.0)?, d(19, 0.0)?);
    let vcountertype = st(20, "mapped")?;
    let (vcounter_scale, vcounter_add, vscale) = (d(21, 0.0)?, d(22, 0.0)?, d(23, 1.0)?);
    let te = |m: String| Err(PyTypeError::new_err(m));
    let mut g = GenericChange { gc: GlyphChangeType::Generic, ..Default::default() };
    match stemtype.to_lowercase().as_str() {
        "uniform" => {
            if stemscale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for stemScale: {}.", fmt_g(stemscale)));
            }
            g.stem_width_scale = stemscale;
            g.stem_height_scale = stemscale;
            g.stem_width_add = stemadd;
            g.stem_height_add = stemadd;
        }
        "thickthin" => {
            if thinstemscale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for thinStemScale: {}.", fmt_g(thinstemscale)));
            }
            if thickstemscale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for thickStemScale: {}.", fmt_g(thickstemscale)));
            }
            if thickthreshold <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for thickThreshold: {}.", fmt_g(thickthreshold)));
            }
            g.stem_width_scale = thickstemscale;
            g.stem_width_add = thickstemadd;
            g.stem_height_scale = thinstemscale;
            g.stem_height_add = thinstemadd;
            g.stem_threshold = thickthreshold;
        }
        "horizontalvertical" => {
            if stemheightscale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for stemHeightScale: {}.", fmt_g(stemheightscale)));
            }
            if stemwidthscale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for stemWidthScale: {}.", fmt_g(stemwidthscale)));
            }
            g.stem_width_scale = stemwidthscale;
            g.stem_width_add = stemwidthadd;
            g.stem_height_scale = stemheightscale;
            g.stem_height_add = stemheightadd;
        }
        _ => return te(format!("Unexpected value for stemType: {stemtype}\n (Try: 'uniform', 'thickThin', or 'horizontalVertical')")),
    }
    g.dstem_control = processdiagonalstems != 0;
    if g.stem_height_add != g.stem_width_add {
        if (g.stem_height_add == 0.0 && g.stem_width_add != 0.0) || (g.stem_height_add != 0.0 && g.stem_width_add == 0.0) {
            return te("The horizontal and vertical stem add amounts must either both be zero, or neither may be 0".into());
        }
        // A sign difference fails this too.
        if g.stem_height_add / g.stem_width_add > 4.0 || g.stem_height_add / g.stem_width_add < 0.25 {
            return te("The horizontal and vertical stem add amounts may not differ by more than a factor of 4".into());
        }
    }
    match hcountertype.to_lowercase().as_str() {
        "uniform" => {
            if counter_scale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for hCounterScale: {}.", fmt_g(counter_scale)));
            }
            (g.hcounter_scale, g.lsb_scale, g.rsb_scale) = (counter_scale, counter_scale, counter_scale);
            (g.hcounter_add, g.lsb_add, g.rsb_add) = (counter_add, counter_add, counter_add);
        }
        "nonuniform" => {
            if counter_scale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for hCounterScale: {}.", fmt_g(counter_scale)));
            }
            if lsb_scale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for lsbScale: {}.", fmt_g(lsb_scale)));
            }
            if rsb_scale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for rsbScale: {}.", fmt_g(rsb_scale)));
            }
            (g.hcounter_scale, g.lsb_scale, g.rsb_scale) = (counter_scale, lsb_scale, rsb_scale);
            (g.hcounter_add, g.lsb_add, g.rsb_add) = (counter_add, lsb_add, rsb_add);
        }
        "center" => g.center_in_hor_advance = 1,
        "retainscale" => g.center_in_hor_advance = 2,
        _ => return te(format!("Unexpected value for hCounterType: {hcountertype}\n (Try: 'uniform', 'nonUniform', 'retain', or 'scale')")),
    }
    match vcountertype.to_lowercase().as_str() {
        "scaled" => {
            if vcounter_scale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for vCounterScale: {}.", fmt_g(vcounter_scale)));
            }
            g.vcounter_scale = vcounter_scale;
            g.vcounter_add = vcounter_add;
            g.use_vert_mapping = false;
        }
        "mapped" => {
            g.use_vert_mapping = true;
            if vscale <= 0.0 {
                return te(format!("Unexpected (or unspecified) value for vScale: {}.", fmt_g(vscale)));
            }
            g.v_scale = vscale;
            let seq = vals[24].as_ref().filter(|v| !v.is_none() && !v.is_instance_of::<PyString>() && v.cast::<pyo3::types::PySequence>().is_ok());
            let Some(seq) = seq else { return te("vMap should be a tuple (or some other sequence type).".into()) };
            let seq = seq.cast::<pyo3::types::PySequence>()?;
            for i in 0..seq.len()? {
                let sub = seq.get_item(i)?;
                let ok = !sub.is_instance_of::<PyString>() && sub.cast::<pyo3::types::PySequence>().is_ok_and(|t| t.len().is_ok_and(|n| n == 3));
                if !ok {
                    return te("vMap should be a tuple of 3-tuples.".into());
                }
                let (current, desired, cur_width): (f64, f64, f64) = sub.extract()?;
                g.m.push(PositionMap { current, desired, cur_width, ..Default::default() });
            }
        }
        _ => return te(format!("Unexpected value for vCounterType: {vcountertype}\n (Try: 'scaled', or 'mapped')")),
    }
    Ok(g)
}

/// C's `%g` for the argument errors.
fn fmt_g(v: f64) -> String {
    let s = format!("{v}");
    s.strip_suffix(".0").map_or(s.clone(), str::to_string)
}

/// `PyFFFont_addSmallCaps`'s settings.
pub fn parse_small_caps(font: &mut Font, args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<fontworks_core::splineutil::scstyles::change::GenericChange> {
    use fontworks_core::splineutil::scstyles::change::{small_caps_find_constants, GenericChange, GlyphChangeType, PositionMap};
    const KEYS: [&str; 10] = ["scheight", "capheight", "lcstem", "ucstem", "symbols", "letter_extension", "symbol_extension", "stem_height_factor", "hscale", "vscale"];
    let vals = pyarg_values(&KEYS, args, kw)?;
    let d = |i: usize| -> PyResult<f64> { vals[i].as_ref().map_or(Ok(0.0), |v| v.extract::<f64>()) };
    let (scheight, capheight, lc_width, uc_width) = (d(0)?, d(1)?, d(2)?, d(3)?);
    let dosymbols = vals[4].as_ref().map_or(Ok(0), |v| v.extract::<i64>())?;
    let letters = vals[5].as_ref().map_or(Ok("sc".to_string()), |v| v.extract::<String>())?;
    let symbols = vals[6].as_ref().map_or(Ok("taboldstyle".to_string()), |v| v.extract::<String>())?;
    let (vstem_factor, hscale, vscale) = (d(7)?, d(8)?, d(9)?);
    let mut small = small_caps_find_constants(font);
    let mut g = GenericChange {
        gc: GlyphChangeType::SmallCaps,
        extension_for_letters: letters,
        extension_for_symbols: symbols,
        hcounter_scale: 0.66,
        v_scale: 0.675,
        use_vert_mapping: true,
        dstem_control: true,
        // The baseline, down and up: InitZoneMappings keeps the first.
        m: vec![PositionMap { cur_width: -1.0, ..Default::default() }, PositionMap { cur_width: 1.0, ..Default::default() }],
        ..Default::default()
    };
    if lc_width != 0.0 {
        small.lc_stem_width = lc_width;
    }
    if uc_width != 0.0 {
        small.uc_stem_width = uc_width;
    }
    g.stem_width_scale = small.lc_stem_width / small.uc_stem_width;
    g.stem_height_scale = g.stem_width_scale;
    g.do_smallcap_symbols = dosymbols != 0;
    if vstem_factor != 0.0 {
        g.stem_height_scale = vstem_factor;
    }
    if scheight > 0.0 {
        small.scheight = scheight;
    }
    if capheight > 0.0 {
        small.capheight = capheight;
    }
    if small.capheight > 0.0 {
        g.v_scale = small.scheight / small.capheight;
        g.hcounter_scale = g.v_scale;
    }
    if hscale > 0.0 {
        g.hcounter_scale = hscale;
    }
    g.lsb_scale = g.hcounter_scale;
    g.rsb_scale = g.hcounter_scale;
    if vscale > 0.0 {
        g.v_scale = vscale;
    }
    Ok(g)
}

/// FontForge's validation_state bits for one glyph.
pub fn validation(font: &Font, i: usize) -> i64 {
    let g = &font.glyphs[i];
    let mut v = 0x1;
    if g.contours.iter().any(|c| !c.is_closed()) {
        v |= 0x2;
    }
    if geometry::self_intersects(&g.contours) {
        v |= 0x4;
    }
    let mut fixed = g.clone();
    fontworks_core::ops::correct_direction(&mut fixed, quadratic(font));
    if fixed.contours != g.contours {
        v |= 0x8;
    }
    if g.components.iter().any(|c| c.transform[0] * c.transform[3] - c.transform[1] * c.transform[2] < 0.0) {
        v |= 0x10;
    }
    let mut ext = g.clone();
    if fontworks_core::ops::add_extrema(&mut ext) > 0 {
        v |= 0x20;
    }
    if g.point_count() > 1500 {
        v |= 0x80;
    }
    if g.stems.h.len() + g.stems.v.len() > 96 {
        v |= 0x100;
    }
    if g.name.is_empty() || g.name.len() > 63 || g.name.starts_with(|c: char| c.is_ascii_digit()) || !g.name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        v |= 0x200;
    }
    if g.contours.iter().flat_map(|c| c.points.iter()).any(|p| p.x.fract() != 0.0 || p.y.fract() != 0.0) {
        v |= 0x40000;
    }
    v
}

fn math_mut(font: &mut Font) -> &mut fontworks_core::tables::MathInfo {
    if font.math.is_none() {
        font.math = Some(math_defaults(font));
    }
    font.math.as_mut().unwrap()
}

/// A new MATH table's values, measured from the font (MathTableNew in
/// mathconstants.c): the + sign's middle, the x and I heights, the
/// underline thickness and the em.
/// FontForge's names for MATH constants, as the OpenType names the model uses.
fn ot_math_name(name: &str) -> &str {
    match name {
        "FractionNumeratorDisplayStyleGapMin" => "FractionNumDisplayStyleGapMin",
        "FractionDenominatorDisplayStyleGapMin" => "FractionDenomDisplayStyleGapMin",
        n => n,
    }
}

pub fn math_defaults(font: &Font) -> fontworks_core::tables::MathInfo {
    let mut m = fontworks_core::tables::blank_math();
    let em = font.info.units_per_em as f64;
    let uw = fontworks_core::fontinfo::get(font, "postscriptUnderlineThickness").and_then(|v| v.as_signed_integer().map(|i| i as f64).or_else(|| v.as_real())).unwrap_or((em * 0.05).round());
    let bounds = |c: char| font.index_of_char(c).and_then(|i| font.bounds(i));
    let axis = bounds('+').map(|b| ((b.1 + b.3) / 2.0) as f64);
    let accent = bounds('x').map_or(0.0, |b| b.3 as f64);
    let flat = bounds('I').map(|b| b.3 as f64);
    let t = |v: f64| v.trunc() as i32;
    let set: Vec<(&str, i32)> = vec![
        ("ScriptPercentScaleDown", 80),
        ("ScriptScriptPercentScaleDown", 60),
        ("DelimitedSubFormulaMinHeight", t(em * 1.5)),
        ("AxisHeight", axis.map_or(0, t)),
        ("AccentBaseHeight", t(accent)),
        ("FlattenedAccentBaseHeight", flat.map_or(0, t)),
        ("SubscriptTopMax", t(accent)),
        ("SuperscriptBottomMin", t(accent)),
        ("SubSuperscriptGapMin", t(4.0 * uw)),
        ("SuperscriptBottomMaxWithSubscript", t(accent)),
        ("SpaceAfterScript", t(em / 24.0)),
        ("StackGapMin", t(3.0 * uw)),
        ("StackDisplayStyleGapMin", t(7.0 * uw)),
        ("FractionNumeratorGapMin", t(uw)),
        ("FractionNumeratorDisplayStyleGapMin", t(3.0 * uw)),
        ("FractionRuleThickness", t(uw)),
        ("FractionDenominatorGapMin", t(uw)),
        ("FractionDenominatorDisplayStyleGapMin", t(3.0 * uw)),
        ("OverbarVerticalGap", t(3.0 * uw)),
        ("OverbarRuleThickness", t(uw)),
        ("OverbarExtraAscender", t(uw)),
        ("UnderbarVerticalGap", t(3.0 * uw)),
        ("UnderbarRuleThickness", t(uw)),
        ("UnderbarExtraDescender", t(uw)),
        ("RadicalVerticalGap", t(uw)),
        ("RadicalDisplayStyleVerticalGap", t(uw + 0.25 * accent)),
        ("RadicalRuleThickness", t(uw)),
        ("RadicalExtraAscender", t(uw)),
        ("RadicalKernBeforeDegree", t(5.0 * em / 18.0)),
        ("RadicalKernAfterDegree", t(-10.0 * em / 18.0)),
        ("RadicalDegreeBottomRaisePercent", 60),
    ];
    m.constants.iter_mut().for_each(|(n, v)| {
        if let Some((_, d)) = set.iter().find(|(k, _)| ot_math_name(k) == n) {
            *v = *d;
        }
    });
    m.min_connector_overlap = t(em / 50.0);
    m
}

// ------------------------------------------------------------- glyph extras

const GLYPH_CLASSES: [(&str, &str); 5] = [("noclass", "unassigned"), ("baseglyph", "base"), ("baseligature", "ligature"), ("mark", "mark"), ("component", "component")];

impl PyGlyph {
    fn attr(&self, py: Python<'_>, name: &str) -> PyResult<Option<Py<PyAny>>> {
        let s = self.f.lock().unwrap();
        let font = &s.font;
        let i = font.index_of(&self.name).ok_or_else(|| PyKeyError::new_err(format!("no glyph {}", self.name)))?;
        let g = &font.glyphs[i];
        let lib = |k: &str| g.lib.get(&key(k)).cloned();
        let math = font.math.as_ref();
        Ok(Some(match name {
            "userdata" | "temporary" | "persistent" | "persistant" => {
                let k = if name == "persistant" { "persistent" } else { name };
                s.glyph_objects.get(&(self.name.clone(), k.to_string())).map_or_else(|| py.None(), |o| o.clone_ref(py))
            }
            "activeLayer" => obj(py, s.active_layer)?,
            "anchorPointsWithSel" => {
                let t: Vec<Bound<'_, PyAny>> = g
                    .anchors
                    .iter()
                    .zip(fontworks_core::anchor_kinds(g))
                    .filter(|(a, _)| !a.name.starts_with("caret_"))
                    .map(|(a, (k, idx))| {
                        let n = a.name.trim_start_matches('_').to_string();
                        if k == "ligature" { (n, k, a.x, a.y, false, idx).into_pyobject(py).map(|t| t.into_any()) } else { (n, k, a.x, a.y, false).into_pyobject(py).map(|t| t.into_any()) }
                    })
                    .collect::<PyResult<_>>()?;
                PyTuple::new(py, t)?.into_any().unbind()
            }
            "codepoint" => g.unicode().map_or_else(|| Ok(py.None()), |c| obj(py, format!("U+{:04X}", c as u32)))?,
            "altuni" => {
                let noprimary = g.lib.get(&format!("{}noprimary", fontworks_core::ATTR_PREFIX)).and_then(plist::Value::as_boolean) == Some(true);
                let alts = if noprimary { &g.unicodes[..] } else { g.unicodes.get(1..).unwrap_or(&[]) };
                if alts.is_empty() {
                    py.None()
                } else {
                    obj(py, PyTuple::new(py, alts.iter().map(|c| (*c as i64, -1i64, 0i64)))?)?
                }
            }
            "layers" => Py::new(py, PyLayerArray { f: self.f.clone(), name: self.name.clone() })?.into_any(),
            "layerrefs" => Py::new(py, PyRefArray { f: self.f.clone(), name: self.name.clone() })?.into_any(),
            "comment" => obj(py, lib("comment").and_then(|v| v.as_string().map(str::to_string)).unwrap_or_default())?,
            "user_decomp" => lib("user_decomp").and_then(|v| v.as_string().map(str::to_string)).map_or_else(|| Ok(py.None()), |c| obj(py, c))?,
            "glyphclass" => {
                let cat = font.extra.lib.get("public.openTypeCategories").and_then(|v| v.as_dictionary()).and_then(|d| d.get(&self.name)).and_then(|v| v.as_string()).map(str::to_string);
                obj(py, cat.and_then(|c| GLYPH_CLASSES.iter().find(|(_, u)| *u == c).map(|(f, _)| f.to_string())).unwrap_or_else(|| "automatic".into()))?
            }
            "italicCorrection" => obj(py, math.and_then(|m| m.italics.get(&self.name).copied()).unwrap_or(0x7fff))?,
            "topaccent" => obj(py, math.and_then(|m| m.accents.get(&self.name).copied()).unwrap_or(0x7fff))?,
            "isExtendedShape" => PyBool::new(py, math.is_some_and(|m| m.extended.contains(&self.name))).to_owned().into_any().unbind(),
            "horizontalVariants" | "verticalVariants" => {
                let c = math.and_then(|m| if name == "verticalVariants" { m.vertical.get(&self.name) } else { m.horizontal.get(&self.name) });
                c.filter(|c| !c.variants.is_empty()).map_or_else(|| Ok(py.None()), |c| obj(py, c.variants.join(" ")))?
            }
            "horizontalComponents" | "verticalComponents" => {
                let c = math.and_then(|m| if name == "verticalComponents" { m.vertical.get(&self.name) } else { m.horizontal.get(&self.name) });
                let parts: Vec<(String, bool, i32, i32, i32)> = c.map_or_else(Vec::new, |c| {
                    c.assembly.iter().map(|p| (p.glyph.clone(), p.extender, p.start, p.end, font.glyph(&p.glyph).map_or(0, |g| g.advance as i32))).collect()
                });
                obj(py, PyTuple::new(py, parts)?)?
            }
            "horizontalComponentItalicCorrection" | "verticalComponentItalicCorrection" => {
                let c = math.and_then(|m| if name.starts_with("vertical") { m.vertical.get(&self.name) } else { m.horizontal.get(&self.name) });
                obj(py, c.map_or(0, |c| c.italic))?
            }
            "mathKern" => Py::new(py, PyMathKern { f: self.f.clone(), name: self.name.clone() })?.into_any(),
            // SCScriptFromUnicode: the code point, the name's base, a uniXXXX
            // name, then the script of a lookup the glyph has entries in.
            "script" => {
                let u = g.unicode().map(|c| c as u32);
                let by_name = fontworks_core::lookups::glyph_script(&g.name, u);
                let from_lookups = || {
                    font.lookups.iter().filter(|l| l.subtables.iter().any(|st| st.rules.iter().any(|r| r.glyph() == g.name))).find_map(|l| l.features.first().and_then(|(_, s)| s.first()).map(|(s, _)| s.clone()))
                };
                let named = u.is_some_and(|u| !(0xe000..0xf8ff).contains(&u) && !(0xf0000..0x10ffff).contains(&u)) || by_name != "DFLT" || g.name.starts_with("uni");
                obj(py, if named { by_name.to_string() } else { from_lookups().unwrap_or_else(|| by_name.to_string()) })?
            }
            "texheight" | "texdepth" => obj(py, crate::convert::int(lib(name).as_ref()).unwrap_or(0x7fff))?,
            // Integers in FontForge.
            "unlinkRmOvrlpSave" | "manualHints" => obj(py, i64::from(lib(name).and_then(|v| v.as_boolean()).unwrap_or(false)))?,
            "dhints" => lib(name).map_or_else(|| Ok(PyTuple::empty(py).into_any().unbind()), |v| to_py(py, &v))?,
            "lcarets" => {
                let mut carets: Vec<(usize, i64)> = g.anchors.iter().filter_map(|a| Some((a.name.strip_prefix("caret_")?.parse().ok()?, a.x.round() as i64))).collect();
                carets.sort();
                obj(py, PyTuple::new(py, carets.into_iter().map(|c| c.1))?)?
            }
            // What the last validate() found; 0 until then.
            "validation_state" => obj(py, font.glyphs[i].lib.get(&format!("{}validated", fontworks_core::ATTR_PREFIX)).and_then(plist::Value::as_signed_integer).unwrap_or(0))?,
            _ => return Ok(None),
        }))
    }

    fn set_attr(&self, name: &str, v: &Bound<'_, PyAny>) -> PyResult<bool> {
        let set_lib = |k: &str, x: Option<Value>| {
            self.with(|f, i| {
                let g = &mut f.glyphs[i];
                match x {
                    Some(x) => drop(g.lib.insert(key(k), x)),
                    None => drop(g.lib.remove(&key(k))),
                }
                g.mark_changed();
            })
        };
        let text = || -> PyResult<Option<Value>> { Ok(if v.is_none() { None } else { Some(Value::String(v.extract()?)) }) };
        match name {
            "userdata" | "temporary" | "persistent" | "persistant" => {
                let k = if name == "persistant" { "persistent" } else { name };
                self.f.lock().unwrap().glyph_objects.insert((self.name.clone(), k.to_string()), v.clone().unbind());
            }
            "activeLayer" => {
                let i = layer_arg(&self.f.lock().unwrap().font, v)?;
                self.f.lock().unwrap().active_layer = i;
            }
            "altuni" => {
                let extra: Vec<char> = if v.is_none() {
                    Vec::new()
                } else {
                    v.try_iter()?.map(|e| {
                        let e = e?;
                        let u: u32 = match e.extract::<u32>() {
                            Ok(u) => u,
                            Err(_) => e.get_item(0)?.extract()?,
                        };
                        char::from_u32(u).ok_or_else(|| PyValueError::new_err("bad code point"))
                    }).collect::<PyResult<_>>()?
                };
                self.with(|f, i| {
                    let g = &mut f.glyphs[i];
                    g.unicodes.truncate(1);
                    g.unicodes.extend(extra);
                    g.mark_changed();
                    f.reindex();
                })?;
            }
            "comment" | "user_decomp" => set_lib(name, text()?)?,
            "glyphclass" => {
                let c: String = v.extract()?;
                let ufo = GLYPH_CLASSES.iter().find(|(f, _)| *f == c).map(|(_, u)| *u);
                if ufo.is_none() && c != "automatic" {
                    return Err(PyValueError::new_err(format!("unknown glyph class {c}")));
                }
                let mut s = self.f.lock().unwrap();
                let entry = s.font.extra.lib.entry("public.openTypeCategories".into()).or_insert_with(|| Value::Dictionary(Default::default()));
                if let Some(d) = entry.as_dictionary_mut() {
                    match ufo {
                        Some(u) => drop(d.insert(self.name.clone(), Value::String(u.into()))),
                        None => drop(d.remove(&self.name)),
                    }
                }
            }
            "italicCorrection" | "topaccent" => {
                let x: i32 = v.extract()?;
                let mut s = self.f.lock().unwrap();
                let m = math_mut(&mut s.font);
                let map = if name == "topaccent" { &mut m.accents } else { &mut m.italics };
                if x == 0x7fff {
                    map.remove(&self.name);
                } else {
                    map.insert(self.name.clone(), x);
                }
            }
            "isExtendedShape" => {
                let on = v.is_truthy()?;
                let mut s = self.f.lock().unwrap();
                let m = math_mut(&mut s.font);
                if on {
                    m.extended.insert(self.name.clone());
                } else {
                    m.extended.remove(&self.name);
                }
            }
            "horizontalVariants" | "verticalVariants" | "horizontalComponents" | "verticalComponents" | "horizontalComponentItalicCorrection" | "verticalComponentItalicCorrection" => {
                let mut s = self.f.lock().unwrap();
                let m = math_mut(&mut s.font);
                let map = if name.starts_with("vertical") { &mut m.vertical } else { &mut m.horizontal };
                let c: &mut Construction = map.entry(self.name.clone()).or_default();
                if name.ends_with("Variants") {
                    // A string of names, or a sequence of names or glyphs.
                    c.variants = if v.is_none() {
                        Vec::new()
                    } else if let Ok(t) = v.extract::<String>() {
                        t.split_whitespace().map(str::to_string).collect()
                    } else {
                        v.try_iter()?.map(|x| {
                            let x = x?;
                            match x.extract::<PyRef<PyGlyph>>() {
                                Ok(g) => Ok(g.name.clone()),
                                Err(_) => x.extract::<String>(),
                            }
                        }).collect::<PyResult<_>>()?
                    };
                } else if name.ends_with("Components") {
                    c.assembly = if v.is_none() {
                        Vec::new()
                    } else {
                        v.try_iter()?
                            .map(|p| {
                                let p = p?;
                                let glyph: String = if let Ok(n) = p.extract::<String>() {
                                    n
                                } else if let Ok(g) = p.extract::<PyRef<PyGlyph>>() {
                                    g.name.clone()
                                } else {
                                    p.get_item(0)?.extract()?
                                };
                                let at = |k: usize| -> PyResult<i32> { p.get_item(k).map_or(Ok(0), |x| x.extract::<f64>().map(|f| f as i32)) };
                                let extender = p.get_item(1).map_or(Ok(false), |x| x.is_truthy())?;
                                Ok(Part { glyph, extender, start: at(2)?, end: at(3)? })
                            })
                            .collect::<PyResult<_>>()?
                    };
                } else {
                    c.italic = v.extract()?;
                }
                if c.variants.is_empty() && c.assembly.is_empty() && c.italic == 0 {
                    map.remove(&self.name);
                }
            }
            "texheight" | "texdepth" => {
                let x: i64 = v.extract()?;
                set_lib(name, (x != 0x7fff).then_some(Value::Integer(x.into())))?;
            }
            "unlinkRmOvrlpSave" | "manualHints" => set_lib(name, Some(Value::Boolean(v.is_truthy()?)))?,
            "dhints" => set_lib(name, from_py(v))?,
            "lcarets" => {
                let xs: Vec<f64> = if v.is_none() { Vec::new() } else { v.extract()? };
                self.with(|f, i| {
                    let g = &mut f.glyphs[i];
                    g.anchors.retain(|a| !a.name.starts_with("caret_"));
                    xs.iter().enumerate().for_each(|(k, x)| g.anchors.push(fontworks_core::Anchor { name: format!("caret_{}", k + 1), x: *x, y: 0.0 }));
                    g.mark_changed();
                })?;
            }
            "codepoint" | "layers" | "layerrefs" | "mathKern" | "script" | "validation_state" | "anchorPointsWithSel" => return Err(PyAttributeError::new_err(format!("{name} is read only"))),
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn subtable_rules<R>(&self, subtable: &str, f: impl FnOnce(&mut lookups::Lookup, usize, &str) -> PyResult<R>) -> PyResult<R> {
        let mut s = self.f.lock().unwrap();
        let (l, st) = lookups::find_subtable(&s.font.lookups, subtable).ok_or_else(|| PyKeyError::new_err(format!("no subtable named {subtable}")))?;
        let name = self.name.clone();
        let r = f(&mut s.font.lookups[l], st, &name)?;
        lookups::sync(&mut s.font);
        Ok(r)
    }
}

#[pymethods]
impl PyGlyph {
    fn __getattr__(&self, py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
        self.attr(py, name)?.ok_or_else(|| PyAttributeError::new_err(format!("'fontforge.glyph' object has no attribute '{name}'")))
    }
    fn __setattr__(slf: &Bound<'_, Self>, name: &str, value: Bound<'_, PyAny>) -> PyResult<()> {
        if slf.borrow().set_attr(name, &value)? {
            return Ok(());
        }
        crate::api_font::generic_setattr(slf.as_any(), name, &value)
    }
    fn addInflections(&self) -> PyResult<()> {
        self.edit(|_, g, q| splineutil::add_inflections(g, q))
    }
    fn balance(&self) -> PyResult<()> {
        self.edit(|_, g, q| splineutil::balance(g, q))
    }
    fn harmonize(&self) -> PyResult<()> {
        self.edit(|_, g, q| splineutil::harmonize(g, q))
    }
    /// SCRoundToCluster on the foreground, hints included.
    #[pyo3(signature = (within = 0.1, max = 0.5))]
    fn cluster(&self, within: f64, max: f64) -> PyResult<()> {
        self.edit(|_, g, q| splineutil::cluster(g, false, within, max, q))
    }
    fn canonicalContours(&self) -> PyResult<()> {
        self.edit(|_, g, _| canonical_contours(g))
    }
    /// PyFFGlyph_changeWeight: ScriptSCEmbolden.
    #[pyo3(signature = (stroke_width, r#type = "auto", serif_height = -1.0, serif_fuzz = 0.9, counter_type = "auto", removeoverlap = 0, custom_zones = None))]
    #[allow(clippy::too_many_arguments)]
    fn changeWeight<'py>(slf: Bound<'py, Self>, stroke_width: f64, r#type: &str, serif_height: f64, serif_fuzz: f64, counter_type: &str, removeoverlap: i32, custom_zones: Option<&Bound<'py, PyAny>>) -> PyResult<Bound<'py, Self>> {
        slf.borrow().with(|f, i| -> PyResult<()> {
            let (ty, mut zones) = cw_parse_args(f, stroke_width, r#type, serif_height, serif_fuzz, counter_type, removeoverlap, custom_zones)?;
            zones.init(f, ty);
            fontworks_core::splineutil::scstyles::embolden(f, i, ty, &mut zones);
            Ok(())
        })??;
        Ok(slf)
    }
    /// PyFFGlyph_condenseExtend: `c_factor` is a fraction, made a percent;
    /// `sb_factor`, when given, is taken as a percent already.
    #[pyo3(signature = (c_factor, c_add, sb_factor = None, sb_add = None, correct = 1))]
    fn condenseExtend(&self, c_factor: f64, c_add: f64, sb_factor: Option<f64>, sb_add: Option<f64>, correct: i32) -> PyResult<()> {
        let mut ci = counter_info(c_factor, c_add, sb_factor, sb_add, correct, false);
        self.with(|f, i| {
            ci.init(f);
            fontworks_core::splineutil::scstyles::condense_extend(f, i, &mut ci);
        })
    }
    /// PyFFGlyph_genericGlyphChange: SmallCapsFindConstants (which may
    /// autohint the stem letters), then ChangeGlyph in place.
    #[pyo3(signature = (*args, **kw))]
    fn genericGlyphChange(&self, args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        use fontworks_core::splineutil::scstyles::change::{generic_change_glyph, small_caps_find_constants};
        let mut gc = parse_generic_change(args, kw)?;
        self.with(|f, i| {
            let small = small_caps_find_constants(f);
            generic_change_glyph(f, i, &mut gc, &small);
        })
    }
    /// Applies the expressions to the outline and anchors, clamping to
    /// FontForge's coordinate range; returns the glyph.
    fn nltransform(slf: Bound<'_, Self>, xexpr: String, yexpr: String) -> PyResult<Bound<'_, Self>> {
        use fontworks_core::splineutil::nonlineartrans as nl;
        let (xe, ye) = nl::parse_pair(&xexpr, &yexpr).map_err(|_| pyo3::exceptions::PyTypeError::new_err("Unparseable expression."))?;
        slf.borrow().edit(|f, g, q| nl::trans_glyph(g, q, &xe, &ye, nl::two_layers(f)))?;
        Ok(slf)
    }
    /// Removes the area of the glyph's background layer (or `layer`).
    #[pyo3(signature = (layer = None))]
    fn exclude(&self, layer: Option<Bound<'_, PyAny>>) -> PyResult<()> {
        let other = match layer {
            Some(l) => contours_of(&l)?,
            None => self.with(|f, i| f.glyphs[i].background.clone())?,
        };
        self.edit(|_, g, q| fontworks_core::splineutil::splineoverlap::exclude(g, &other, q))
    }
    fn selfIntersects(&self) -> PyResult<bool> {
        self.with(|f, i| geometry::self_intersects(&f.glyphs[i].contours))
    }
    #[pyo3(signature = (y1, y2 = None))]
    fn xBoundsAtY(&self, py: Python<'_>, y1: f64, y2: Option<f64>) -> PyResult<Py<PyAny>> {
        let b = self.with(|f, i| geometry::bounds_at(&all_ink(f, i), true, y1, y2))?;
        b.map_or_else(|| Ok(py.None()), |b| obj(py, b))
    }
    #[pyo3(signature = (x1, x2 = None))]
    fn yBoundsAtX(&self, py: Python<'_>, x1: f64, x2: Option<f64>) -> PyResult<Py<PyAny>> {
        let b = self.with(|f, i| geometry::bounds_at(&all_ink(f, i), false, x1, x2))?;
        b.map_or_else(|| Ok(py.None()), |b| obj(py, b))
    }
    #[pyo3(signature = (force = false))]
    fn validate(&self, force: bool) -> PyResult<i64> {
        let _ = force;
        self.with(|f, i| {
            let v = validation(f, i);
            f.glyphs[i].lib.insert(format!("{}validated", fontworks_core::ATTR_PREFIX), plist::Value::Integer(v.into()));
            v
        })
    }
    fn addHint(&self, is_vertical: bool, start: f64, width: f64) -> PyResult<()> {
        self.edit(|_, g, _| g.stems.add(!is_vertical, start as f64, width as f64))
    }
    /// Sets a layer's outlines: `setLayer(layer, name)`.
    #[pyo3(signature = (layer, name, flags = None))]
    fn setLayer<'py>(slf: Bound<'py, Self>, layer: &Bound<'py, PyAny>, name: &Bound<'py, PyAny>, flags: Option<Bound<'py, PyAny>>) -> PyResult<Bound<'py, Self>> {
        let flags = pconvert_flags(flags.as_ref())?;
        let layer: PyLayer = match layer.extract::<PyRef<PyContour>>() {
            Ok(c) => Python::attach(|py| PyLayer { contours: vec![Py::new(py, c.dup()).unwrap()], is_quadratic: c.is_quadratic }),
            Err(_) => layer.extract::<PyRef<PyLayer>>()?.clone(),
        };
        {
            let me = slf.borrow();
            let mut s = me.f.lock().unwrap();
            let li = layer_arg(&s.font, name).map_err(|_| PyValueError::new_err("Layer not found"))?;
            let font = s.font.clone();
            let i = s.font.index_of(&me.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
            store_layer(&font, &mut s.font.glyphs[i], li, &layer, flags)?;
        }
        Ok(slf)
    }
    #[pyo3(signature = (layer = None, dohints = false))]
    fn preserveLayerAsUndo(&self, layer: Option<Bound<'_, PyAny>>, dohints: bool) -> PyResult<()> {
        let _ = dohints;
        let mut s = self.f.lock().unwrap();
        let li = match &layer {
            Some(l) => layer_arg(&s.font, l)?,
            None => s.active_layer,
        };
        let i = s.font.index_of(&self.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
        let c = layer_of(&s.font, &s.font.glyphs[i], li).unwrap_or_default();
        s.undo.entry((self.name.clone(), li)).or_default().push(c);
        Ok(())
    }
    #[pyo3(signature = (layer = None, redo = false))]
    fn doUndoLayer(&self, layer: Option<Bound<'_, PyAny>>, redo: bool) -> PyResult<()> {
        let _ = redo;
        let mut s = self.f.lock().unwrap();
        let li = match &layer {
            Some(l) => layer_arg(&s.font, l)?,
            None => s.active_layer,
        };
        let Some(c) = s.undo.get_mut(&(self.name.clone(), li)).and_then(Vec::pop) else { return Ok(()) };
        let font = s.font.clone();
        let i = s.font.index_of(&self.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
        set_layer_of(&font, &mut s.font.glyphs[i], li, c)
    }
    /// Turns every reference to this glyph elsewhere into outlines.
    fn unlinkThisGlyph(&self) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let snapshot = s.font.clone();
        let me = self.name.clone();
        s.font.glyphs.iter_mut().filter(|g| g.components.iter().any(|c| c.base == me)).for_each(|g| {
            let (mine, rest): (Vec<_>, Vec<_>) = g.components.drain(..).partition(|c| c.base == me);
            let mut only = Glyph { components: mine, ..Default::default() };
            fontworks_core::ops::decompose(&snapshot, &mut only);
            g.contours.extend(only.contours);
            g.components = rest;
            g.mark_changed();
        });
        Ok(())
    }
    /// Takes the advance of the referenced glyph `name` (FontForge's
    /// "use my metrics" flag on a reference).
    #[pyo3(signature = (name, set = true))]
    fn useRefsMetrics(&self, name: String, set: bool) -> PyResult<()> {
        let width = self.with(|f, _| f.glyph(&name).map(|g| g.advance))?;
        let width = width.ok_or_else(|| PyKeyError::new_err(format!("no glyph {name}")))?;
        self.edit(|_, g, _| {
            if !g.components.iter().any(|c| c.base == name) {
                return;
            }
            if set {
                g.advance = width;
                g.lib.insert(key("useMyMetrics"), Value::String(name.clone()));
            } else {
                g.lib.remove(&key("useMyMetrics"));
            }
        })
    }
    /// Adds an accent as a reference above or below the glyph: on the
    /// matching anchors when both have them, else centred over the ink.
    #[pyo3(signature = (name = None, unicode = -1, pos = -1))]
    fn appendAccent(&self, name: Option<String>, unicode: i64, pos: i64) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let accent = match name {
            Some(n) => s.font.index_of(&n),
            None => char::from_u32(unicode as u32).and_then(|c| s.font.index_of_char(c)),
        }
        .ok_or_else(|| PyKeyError::new_err("no such accent glyph"))?;
        let base = s.font.index_of(&self.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
        let (ab, bb) = (s.font.bounds(accent).unwrap_or_default(), s.font.bounds(base).unwrap_or_default());
        let em = s.font.info.units_per_em;
        let a = &s.font.glyphs[accent];
        let anchored = a.anchors.iter().find_map(|m| {
            let class = m.name.strip_prefix('_')?;
            s.font.glyphs[base].anchors.iter().find(|b| b.name == class).map(|b| (b.x - m.x, b.y - m.y))
        });
        let below = pos >= 0 && pos & 0x200 != 0 || pos < 0 && ab.3 <= 0.0;
        let (dx, dy) = anchored.unwrap_or_else(|| {
            let dx = (bb.0 + bb.2) / 2.0 - (ab.0 + ab.2) / 2.0;
            let gap = em * 0.06;
            let dy = if below { bb.1 - gap - ab.3 } else { bb.3 + gap - ab.1 };
            (dx, dy)
        });
        let accent_name = a.name.clone();
        let g = &mut s.font.glyphs[base];
        g.components.push(fontworks_core::Component { base: accent_name, transform: [1.0, 0.0, 0.0, 1.0, dx.round(), dy.round()] });
        g.mark_changed();
        Ok(())
    }
    /// Reads SVG, EPS/PS, GLIF or an image into the glyph: outlines go to
    /// the foreground, images become the background image.
    #[pyo3(signature = (filename, flags = None, *args))]
    fn importOutlines(&self, filename: PathBuf, flags: Option<Bound<'_, PyAny>>, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = (flags, args);
        let ext = filename.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
        match ext.as_str() {
            "svg" => {
                let text = std::fs::read_to_string(&filename).map_err(err)?;
                let (asc, em) = self.with(|f, _| (f.info.typo_ascender, f.info.units_per_em))?;
                let c = fontworks_core::svgfont::import_outlines(&text, asc, em).map_err(err)?;
                self.edit(|_, g, _| g.contours.extend(c))
            }
            "eps" | "ps" | "art" => {
                let c = fontworks_core::ps_read::eps_outline(&std::fs::read(&filename).map_err(err)?);
                self.edit(|_, g, _| g.contours.extend(c))
            }
            "glif" => {
                let other = fontworks_core::from_glif(&std::fs::read_to_string(&filename).map_err(err)?).ok_or_else(|| PyValueError::new_err("not a GLIF file"))?;
                self.edit(|_, g, _| {
                    g.contours.extend(other.contours);
                    g.components.extend(other.components);
                })
            }
            _ => {
                let r = self.with(|f, i| fontworks_core::autotrace::import(f, &filename).map(|img| f.glyphs[i].image = Some(img)))?;
                r.map_err(err)
            }
        }
    }
    /// Adds this glyph's entry to a lookup subtable, in the form the
    /// subtable's lookup type takes.
    #[pyo3(signature = (subtable, *args))]
    fn addPosSub(&self, subtable: String, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let names = |from: usize| -> PyResult<Vec<String>> {
            let rest: Vec<Bound<'_, PyAny>> = args.iter().skip(from).collect();
            if let [one] = rest.as_slice() {
                if let Ok(s) = one.extract::<String>() {
                    return Ok(s.split_whitespace().map(str::to_string).collect());
                }
                if !one.is_instance_of::<PyString>() && one.try_iter().is_ok() {
                    return one.try_iter()?.map(|x| x?.extract::<String>()).collect();
                }
            }
            rest.iter().map(|x| x.extract::<String>()).collect()
        };
        let nums = |from: usize| -> PyResult<Vec<i32>> { args.iter().skip(from).map(|x| x.extract::<f64>().map(|v| v.round() as i32)).collect() };
        let four = |v: &[i32]| [0, 1, 2, 3].map(|k| v.get(k).copied().unwrap_or(0));
        let binary = matches!(self.f.lock().unwrap().font.source, fontworks_core::Source::Binary { .. });
        self.subtable_rules(&subtable, |lk, st, me| {
            let rule = match lk.kind.as_str() {
                "gsub_single" => Rule::Single { glyph: me.into(), by: names(0)?.into_iter().next().ok_or_else(|| PyValueError::new_err("a replacement glyph is needed"))? },
                "gsub_multiple" => Rule::Multiple { glyph: me.into(), by: names(0)? },
                "gsub_alternate" => Rule::Alternate { glyph: me.into(), alternates: names(0)? },
                "gsub_ligature" => Rule::Ligature { glyph: me.into(), parts: names(0)? },
                "gpos_single" => Rule::Position { glyph: me.into(), value: four(&nums(0)?) },
                "gpos_pair" => {
                    let other: String = args.get_item(0)?.extract()?;
                    let v = nums(1)?;
                    // A lone number is a kern: the first glyph's advance change.
                    let (first, second) = if v.len() == 1 { ([0, 0, v[0], 0], [0; 4]) } else { (four(&v), four(v.get(4..).unwrap_or(&[]))) };
                    Rule::Pair { glyph: me.into(), other, first, second }
                }
                other => return Err(PyTypeError::new_err(format!("{other} lookups do not take glyph entries"))),
            };
            // FontForge puts a glyph's new entry first in its list. A binary
            // font's entries are kept in file order, which FontForge lists
            // reversed, so its new entries go last.
            let rules = &mut lk.subtables[st].rules;
            let at = if binary { rules.len() } else { rules.iter().position(|r| r.glyph() == me).unwrap_or(rules.len()) };
            rules.insert(at, rule.clone());
            Ok((lk.subtables[st].kerning, lk.subtables[st].vertical || lk.features.iter().any(|(t, _)| t == "vkrn"), rule))
        })
        .map(|(kerning, vertical, rule)| {
            // A kerning-backed subtable keeps its values in the font's kerning.
            if let (true, Rule::Pair { glyph, other, first, second }) = (kerning, rule) {
                let mut s = self.f.lock().unwrap();
                let (v, rest) = if vertical { (first[3], [first[0], first[1], first[2]]) } else { (first[2], [first[0], first[1], first[3]]) };
                if rest == [0; 3] && second == [0; 4] {
                    let k = if vertical { &mut s.font.vkerning } else { &mut s.font.kerning };
                    k.set(&glyph, &other, Some(v as f64));
                }
            }
        })
    }
    fn getPosSub(&self, py: Python<'_>, subtable: String) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        // (kerning-backed, subtable, rule, when made): rules read from an
        // AAT table carry when they were made; the rest go in list order
        // before them.
        let items: Vec<(bool, String, Rule, (u32, u32))> = s
            .font
            .lookups
            .iter()
            .enumerate()
            .flat_map(|(l, lk)| lk.subtables.iter().enumerate().map(move |(st, sub)| (l, lk, st, sub)))
            .filter(|(_, _, _, st)| subtable == "*" || st.name == subtable)
            .flat_map(|(l, lk, i, st)| {
                // Kerning-backed subtables report the font's kerning.
                let rules = if st.kerning { lookups::kerning_rules(&s.font, l, i) } else { st.rules.clone() };
                let made = (st.created.len() == rules.len()).then(|| st.created.clone());
                // Rules read from GPOS or GSUB take their table's phase.
                let phase = if lk.is_gpos() { lookups::PHASE } else { 3 * lookups::PHASE };
                rules.into_iter().enumerate().filter(|(_, r)| r.glyph() == self.name).map(move |(k, r)| (st.kerning, st.name.clone(), r, (1, made.as_ref().map_or(phase, |m| m[k])))).collect::<Vec<_>>()
            })
            .collect();
        // Rules of a lookup the font no longer lists were made first.
        let orphans = s.font.extra.lib.get(lookups::ORPHAN_RULES).and_then(plist::Value::as_array).map(|a| {
            a.iter()
                .filter_map(|e| {
                    let e = e.as_array()?;
                    let t = |i: usize| e.get(i).and_then(plist::Value::as_string).map(str::to_string);
                    Some((t(0)?, t(1)?, t(2)?))
                })
                .enumerate()
                .filter(|(_, (st, g, _))| *g == self.name && (subtable == "*" || *st == subtable))
                .map(|(i, (st, glyph, by))| (false, st, Rule::Single { glyph, by }, (0, i as u32)))
                .collect::<Vec<_>>()
        });
        let items: Vec<_> = orphans.unwrap_or_default().into_iter().chain(items).collect();
        // FontForge lists a glyph's own entries, then its kerning pairs. A
        // binary font's entries come newest first: parsettfatt.c prepends.
        let (mut own, mut kerns): (Vec<_>, Vec<_>) = items.into_iter().partition(|(k, _, _, _)| !k);
        if matches!(s.font.source, fontworks_core::Source::Binary { .. }) {
            own.sort_by_key(|o| o.3);
            own.reverse();
            kerns.reverse();
        }
        let items: Vec<Py<PyAny>> = own
            .into_iter()
            .chain(kerns)
            .map(|(_, n, r, _)| crate::api_font::pos_sub_py(py, &n, &r))
            .collect::<PyResult<_>>()?;
        obj(py, PyTuple::new(py, items)?)
    }
    #[pyo3(signature = (subtable, *args))]
    fn removePosSub(&self, subtable: String, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let other: Option<String> = args.get_item(0).ok().and_then(|a| a.extract().ok());
        let mut s = self.f.lock().unwrap();
        let me = self.name.clone();
        let kerned: Vec<bool> = s.font.lookups.iter().flat_map(|l| l.subtables.iter().filter(|st| st.kerning && (subtable == "*" || st.name == subtable)).map(|st| st.vertical || l.features.iter().any(|(t, _)| t == "vkrn"))).collect();
        for vertical in [false, true].into_iter().filter(|v| kerned.contains(v)) {
            let k = if vertical { &mut s.font.vkerning } else { &mut s.font.kerning };
            let gone: Vec<(String, String)> = k.pairs().keys().filter(|(l, r)| *l == me && other.as_ref().is_none_or(|o| o == r)).cloned().collect();
            gone.iter().for_each(|(l, r)| k.set(l, r, None));
        }
        s.font.lookups.iter_mut().flat_map(|l| l.subtables.iter_mut()).filter(|st| subtable == "*" || st.name == subtable).for_each(|st| {
            st.rules.retain(|r| r.glyph() != me || other.as_ref().is_some_and(|o| !matches!(r, Rule::Pair { other: x, .. } if x == o)))
        });
        lookups::sync(&mut s.font);
        Ok(())
    }
}

// ------------------------------------------------------- layer and contour

#[pymethods]
impl PyLayer {
    fn isEmpty(&self) -> bool {
        self.contours.is_empty()
    }
    #[pyo3(signature = (other, error = 0.5))]
    fn similar(&self, other: &Bound<'_, PyAny>, error: f64) -> PyResult<bool> {
        Ok(geometry::similar(&self.to_core(), &contours_of(other)?, error))
    }
    fn selfIntersects(&self) -> bool {
        geometry::self_intersects(&self.to_core())
    }
    /// SSNLTrans: only the selected points move.
    fn nltransform(&mut self, xexpr: String, yexpr: String) -> PyResult<()> {
        use fontworks_core::splineutil::nonlineartrans as nl;
        let (xe, ye) = nl::parse_pair(&xexpr, &yexpr).map_err(|_| pyo3::exceptions::PyTypeError::new_err("Unparseable expression."))?;
        let sel = self.selection_marks();
        self.with(|g, q| {
            g.lib.insert(fontworks_core::splineutil::POINT_SELECTED.to_string(), sel);
            nl::trans_contours(g, q, &xe, &ye, false);
        });
        Ok(())
    }
    fn addInflections(&mut self) {
        self.with(|g, q| splineutil::add_inflections(g, q));
    }
    fn balance(&mut self) {
        self.with(|g, q| splineutil::balance(g, q));
    }
    fn harmonize(&mut self) {
        self.with(|g, q| splineutil::harmonize(g, q));
    }
    #[pyo3(signature = (within = 0.1, max = 0.5))]
    fn cluster(&mut self, within: f64, max: f64) {
        self.with(|g, q| splineutil::cluster(g, false, within, max, q));
    }
    fn interpolateNewLayer(&self, other: &Bound<'_, PyAny>, amount: f64) -> PyResult<PyLayer> {
        let c = geometry::interpolate(&self.to_core(), &contours_of(other)?, amount as f64).map_err(err)?;
        Ok(PyLayer::from_core(&c, self.is_quadratic))
    }
    #[pyo3(signature = (y1, y2 = None))]
    fn xBoundsAtY(&self, y1: f64, y2: Option<f64>) -> Option<(f64, f64)> {
        geometry::bounds_at(&self.to_core(), true, y1, y2)
    }
    #[pyo3(signature = (x1, x2 = None))]
    fn yBoundsAtX(&self, x1: f64, x2: Option<f64>) -> Option<(f64, f64)> {
        geometry::bounds_at(&self.to_core(), false, x1, x2)
    }
    fn exclude(&mut self, other: &Bound<'_, PyAny>) -> PyResult<()> {
        let other = contours_of(other)?;
        self.with(|g, q| fontworks_core::splineutil::splineoverlap::exclude(g, &other, q));
        Ok(())
    }
    /// Changes stem widths: FontForge's stemControl, as a weight change of
    /// `stem_width_scale` times the measured stem plus `stem_width_add`.
    #[pyo3(signature = (stem_width_scale, stem_height_scale = None, stem_width_add = 0.0, *args))]
    fn stemControl(&mut self, stem_width_scale: f64, stem_height_scale: Option<f64>, stem_width_add: f64, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = (stem_height_scale, args);
        let core = self.to_core();
        let mut g = Glyph { contours: core.clone(), ..Default::default() };
        let outline: Vec<fontworks_core::PathEl> = core.iter().flat_map(|c| c.path()).collect();
        let stems = fontworks_core::pshints::autohint(&outline, 1000.0);
        let stem = stems.v.first().map_or(80.0, |s| s.1.abs()) as f64;
        change_weight(&mut g, (stem * (stem_width_scale - 1.0) + stem_width_add) as f64, self.is_quadratic).map_err(err)?;
        *self = PyLayer::from_core(&g.contours, self.is_quadratic);
        Ok(())
    }
    fn __reduce__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        obj(py, (crate::api_module::internals(py)?.getattr("newLayer")?, (self.is_quadratic, self.items())))
    }
}

#[pymethods]
impl PyContour {
    fn isEmpty(&self) -> bool {
        self.points.is_empty()
    }
    /// Makes on-curve point `pos` the contour's start.
    fn makeFirst(&mut self, pos: usize) -> PyResult<()> {
        if pos >= self.points.len() || !self.pts()[pos].on_curve {
            return Err(pyo3::exceptions::PyTypeError::new_err("the point must be an on-curve point of the contour"));
        }
        if !self.closed {
            return Err(PyValueError::new_err("the contour must be closed"));
        }
        self.points.rotate_left(pos);
        Ok(())
    }
    #[pyo3(signature = (y1, y2 = None))]
    fn xBoundsAtY(&self, y1: f64, y2: Option<f64>) -> Option<(f64, f64)> {
        geometry::bounds_at(&[self.to_core()], true, y1, y2)
    }
    #[pyo3(signature = (x1, x2 = None))]
    fn yBoundsAtX(&self, x1: f64, x2: Option<f64>) -> Option<(f64, f64)> {
        geometry::bounds_at(&[self.to_core()], false, x1, x2)
    }
    /// Removes on-curve point `pos`, fitting one curve where it joined two.
    fn merge(&mut self, pos: usize) -> PyResult<()> {
        let mut c = self.to_core();
        let core_index = core_index(self, pos)?;
        geometry::merge_point(&mut c, core_index);
        *self = PyContour { name: self.name.clone(), ..PyContour::from_core(&c, self.is_quadratic) };
        Ok(())
    }
    fn selfIntersects(&self) -> bool {
        geometry::self_intersects(&[self.to_core()])
    }
    #[pyo3(signature = (other, error = 0.5))]
    fn similar(&self, other: &PyContour, error: f64) -> bool {
        geometry::similar(&[self.to_core()], &[other.to_core()], error)
    }
    fn addInflections(&mut self) {
        self.splines(splineutil::add_inflections);
    }
    fn balance(&mut self) {
        self.splines(splineutil::balance);
    }
    fn harmonize(&mut self) {
        self.splines(splineutil::harmonize);
    }
    #[pyo3(signature = (within = 0.1, max = 0.5))]
    fn cluster(&mut self, within: f64, max: f64) {
        self.splines(|g, q| splineutil::cluster(g, false, within, max, q));
    }
    /// The cubic polynomial of the segment starting at point `pos`:
    /// ((ax, bx, cx, dx), (ay, by, cy, dy)).
    fn getSplineAfterPoint(&self, pos: usize) -> PyResult<((f64, f64, f64, f64), (f64, f64, f64, f64))> {
        let c = self.to_core();
        let (x, y) = geometry::spline_after(&c, core_index(self, pos)?).ok_or_else(|| PyValueError::new_err("no spline follows that point"))?;
        Ok(((x[0], x[1], x[2], x[3]), (y[0], y[1], y[2], y[3])))
    }
    /// Spiro control points: (x, y, type, flags), with FontForge's type
    /// codes: 'v' corner, 'o' curve, 'c' G2 curve, '[' left, ']' right,
    /// '{' open start, '}' open end.
    #[getter]
    fn spiros(&self) -> Vec<(f64, f64, i64, i64)> {
        let pts = self.pts();
        let n = pts.len();
        pts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.on_curve)
            .map(|(i, p)| {
                let prev_off = !pts[(i + n - 1) % n].on_curve;
                let next_off = !pts[(i + 1) % n].on_curve;
                let t = match (self.closed, i, prev_off, next_off) {
                    (false, 0, ..) => "{",
                    (false, k, ..) if pts[k + 1..].iter().all(|q| !q.on_curve) => "}",
                    (_, _, true, true) => "o",
                    (_, _, true, false) => "]",
                    (_, _, false, true) => "[",
                    _ => "v",
                };
                (p.x, p.y, spiro_code(t), 0)
            })
            .collect()
    }
    /// Rebuilds the contour through spiro points: curve points get
    /// tangents from their neighbours (Catmull-Rom), corners stay sharp.
    #[setter]
    fn set_spiros(&mut self, spiros: Vec<(f64, f64, Bound<'_, PyAny>)>) {
        let spiros: Vec<(f64, f64, String)> = spiros.into_iter().map(|(x, y, t)| (x, y, t.extract::<i64>().map(|c| spiro_char(c).to_string()).or_else(|_| t.extract::<String>()).unwrap_or_else(|_| "v".into()))).collect();
        let n = spiros.len();
        let closed = !spiros.first().is_some_and(|s| s.2 == "{");
        let at = |i: usize| (spiros[i % n].0, spiros[i % n].1);
        let curvy = |i: usize| matches!(spiros[i % n].2.as_str(), "o" | "c" | "[" | "]");
        // A curve point's tangent runs between its neighbours (Catmull-Rom).
        let tangent = |k: usize| {
            let (a, b) = if closed { (at((k + n - 1) % n), at(k + 1)) } else { (at(k.saturating_sub(1)), at((k + 1).min(n - 1))) };
            ((b.0 - a.0) / 6.0, (b.1 - a.1) / 6.0)
        };
        let mut pts = Vec::new();
        (0..n).for_each(|i| {
            let (x, y) = at(i);
            pts.push(PyPoint::new(x, y, true, 0, false));
            let j = i + 1;
            if j < n || (closed && n > 1) {
                let (nx, ny) = at(j);
                if curvy(i) || curvy(j) {
                    let a = if curvy(i) { let t = tangent(i); (x + t.0, y + t.1) } else { (x + (nx - x) / 3.0, y + (ny - y) / 3.0) };
                    let b = if curvy(j) { let t = tangent(j % n); (nx - t.0, ny - t.1) } else { (nx - (nx - x) / 3.0, ny - (ny - y) / 3.0) };
                    pts.push(PyPoint::new(a.0, a.1, false, 0, false));
                    pts.push(PyPoint::new(b.0, b.1, false, 0, false));
                }
            }
        });
        self.points = PyContour::from_points(pts, closed, false).points;
        self.closed = closed;
        self.is_quadratic = false;
    }
    #[getter]
    fn spiro(&self) -> Vec<(f64, f64, i64, i64)> {
        self.spiros()
    }
    #[setter]
    fn set_spiro(&mut self, spiros: Vec<(f64, f64, Bound<'_, PyAny>)>) {
        self.set_spiros(spiros);
    }
    fn __reduce__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        obj(py, (crate::api_module::internals(py)?.getattr("newContour")?, (self.is_quadratic, self.closed, self.pts())))
    }
}

/// The index in the core contour of PyContour point `pos`: the core form
/// starts at the same point, so indices match.
fn core_index(c: &PyContour, pos: usize) -> PyResult<usize> {
    if pos >= c.points.len() {
        return Err(PyIndexError::new_err("point index out of range"));
    }
    if !c.pts()[pos].on_curve {
        return Err(PyValueError::new_err("the point must be on the curve"));
    }
    Ok(pos)
}

#[pymethods]
impl PyPoint {
    fn __reduce__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        obj(py, (crate::api_module::internals(py)?.getattr("newPoint")?, (self.x, self.y, self.on_curve, self.kind, self.selected, self.interpolated, self.name.clone())))
    }
}

// ----------------------------------------------------------- helper objects

/// `glyph.layers`: a glyph's layers by index or name, as copies.
#[pyclass(name = "glyphlayerarray", module = "fontforge")]
pub struct PyLayerArray {
    pub f: Shared,
    pub name: String,
}

#[pymethods]
impl PyLayerArray {
    fn __len__(&self) -> usize {
        2 + self.f.lock().unwrap().font.layer_names().len()
    }
    fn __getitem__(&self, key: &Bound<'_, PyAny>) -> PyResult<PyLayer> {
        crate::check_glyph(&self.f)?;
        let s = self.f.lock().unwrap();
        let li = layer_arg(&s.font, key)?;
        let g = s.font.glyph(&self.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
        load_layer(&s.font, g, li).ok_or_else(|| PyIndexError::new_err("layer index out of range"))
    }
    fn __setitem__(&self, key: &Bound<'_, PyAny>, layer: PyLayer) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let li = layer_arg(&s.font, key)?;
        let font = s.font.clone();
        let i = s.font.index_of(&self.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
        store_layer(&font, &mut s.font.glyphs[i], li, &layer, PC_ALL | PC_BY_GEOM)
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let names: Vec<String> = ["Back".to_string(), "Fore".to_string()].into_iter().chain(self.f.lock().unwrap().font.layer_names()).collect();
        Ok(PyList::new(py, names)?.call_method0("__iter__")?.unbind())
    }
}

/// `glyph.layerrefs`: references per layer (only the foreground has any).
#[pyclass(name = "glyphlayerrefarray", module = "fontforge")]
pub struct PyRefArray {
    pub f: Shared,
    name: String,
}

impl PyRefArray {
    pub fn f(&self) -> Shared {
        self.f.clone()
    }
}

#[pymethods]
impl PyRefArray {
    fn __len__(&self) -> usize {
        2 + self.f.lock().unwrap().font.layer_names().len()
    }
    fn __getitem__(&self, key: &Bound<'_, PyAny>) -> PyResult<Vec<(String, (f64, f64, f64, f64, f64, f64))>> {
        crate::check_glyph(&self.f)?;
        let s = self.f.lock().unwrap();
        let li = layer_arg(&s.font, key)?;
        let g = s.font.glyph(&self.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
        Ok(if li != 1 {
            Vec::new()
        } else {
            g.components.iter().map(|c| {
                let t = c.transform.map(|v| v as f64);
                (c.base.clone(), (t[0], t[1], t[2], t[3], t[4], t[5]))
            }).collect()
        })
    }
    fn __setitem__(&self, key: &Bound<'_, PyAny>, refs: Vec<(String, (f64, f64, f64, f64, f64, f64))>) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        if layer_arg(&s.font, key)? != 1 {
            return Err(PyValueError::new_err("only the foreground layer holds references"));
        }
        let i = s.font.index_of(&self.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
        s.font.glyphs[i].components = refs.into_iter().map(|(b, m)| fontworks_core::Component { base: b, transform: [m.0, m.1, m.2, m.3, m.4, m.5].map(|v| v as f64) }).collect();
        s.font.glyphs[i].mark_changed();
        Ok(())
    }
}

/// `font.layers`: the font's layer list.
#[pyclass(name = "layerinfoarray", module = "fontforge")]
pub struct PyLayerInfoArray {
    pub f: Shared,
}

/// One entry of `font.layers`.
#[pyclass(name = "layerinfo", module = "fontforge")]
pub struct PyLayerInfo {
    pub f: Shared,
    index: i64,
}

impl PyLayerInfo {
    pub fn shared(&self) -> Shared {
        self.f.clone()
    }
}

#[pymethods]
impl PyLayerInfoArray {
    fn __len__(&self) -> PyResult<usize> {
        // FontForge's length returns 0 with CheckIfFontClosed's error set:
        // list() then raises that RuntimeError (len() calls it SystemError).
        crate::check_open(&self.f)?;
        Ok(2 + self.f.lock().unwrap().font.layer_names().len())
    }
    fn __getitem__(&self, key: &Bound<'_, PyAny>) -> PyResult<PyLayerInfo> {
        crate::check_open(&self.f)?;
        let s = self.f.lock().unwrap();
        let index = layer_arg(&s.font, key)?;
        if index < 0 || index as usize >= 2 + s.font.layer_names().len() {
            return Err(PyIndexError::new_err("layer index out of range"));
        }
        Ok(PyLayerInfo { f: self.f.clone(), index })
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let names: Vec<String> = ["Back".to_string(), "Fore".to_string()].into_iter().chain(self.f.lock().unwrap().font.layer_names()).collect();
        Ok(PyList::new(py, names)?.call_method0("__iter__")?.unbind())
    }
    fn __delitem__(&self, key: &Bound<'_, PyAny>) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let index = layer_arg(&s.font, key)?;
        if index < 2 {
            return Err(PyValueError::new_err("the foreground and background layers cannot be removed"));
        }
        let name = layer_name(&s.font, index).ok_or_else(|| PyIndexError::new_err("layer index out of range"))?;
        s.font.layers.retain(|l| *l != name);
        s.font.glyphs.iter_mut().for_each(|g| drop(g.layers.remove(&name)));
        Ok(())
    }
    #[pyo3(signature = (name, is_quadratic = false, is_background = false))]
    fn add(&self, name: String, is_quadratic: bool, is_background: bool) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        if layer_index(&s.font, &name).is_some() {
            return Err(PyValueError::new_err(format!("a layer named {name} already exists")));
        }
        s.font.layers.push(name.clone());
        let flags = Value::Array(vec![Value::Boolean(is_quadratic), Value::Boolean(is_background)]);
        s.font.extra.lib.insert(key(&format!("layer.{name}")), flags);
        Ok(())
    }
}

impl PyLayerInfo {
    fn flags(&self) -> (bool, bool) {
        let s = self.f.lock().unwrap();
        match self.index {
            0 => (quadratic(&s.font), true),
            1 => (quadratic(&s.font), false),
            i => layer_name(&s.font, i).and_then(|n| s.font.extra.lib.get(&key(&format!("layer.{n}"))).and_then(|v| v.as_array().cloned())).map_or((false, false), |a| (a.first().and_then(Value::as_boolean).unwrap_or(false), a.get(1).and_then(Value::as_boolean).unwrap_or(false))),
        }
    }
    fn set_flags(&self, q: bool, bg: bool) {
        let mut s = self.f.lock().unwrap();
        if let Some(n) = layer_name(&s.font, self.index).filter(|_| self.index >= 2) {
            s.font.extra.lib.insert(key(&format!("layer.{n}")), Value::Array(vec![Value::Boolean(q), Value::Boolean(bg)]));
        }
    }
}

#[pymethods]
impl PyLayerInfo {
    #[getter]
    fn name(&self) -> Option<String> {
        layer_name(&self.f.lock().unwrap().font, self.index)
    }
    #[setter]
    fn set_name(&self, new: String) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        if self.index < 2 {
            return Err(PyValueError::new_err("the foreground and background layers keep their names"));
        }
        let old = layer_name(&s.font, self.index).ok_or_else(|| PyIndexError::new_err("layer index out of range"))?;
        s.font.layers.iter_mut().filter(|l| **l == old).for_each(|l| *l = new.clone());
        s.font.glyphs.iter_mut().for_each(|g| {
            if let Some(c) = g.layers.remove(&old) {
                g.layers.insert(new.clone(), c);
            }
        });
        if let Some(v) = s.font.extra.lib.remove(&key(&format!("layer.{old}"))) {
            s.font.extra.lib.insert(key(&format!("layer.{new}")), v);
        }
        Ok(())
    }
    #[getter]
    fn is_quadratic(&self) -> bool {
        self.flags().0
    }
    /// Converts the layer's outlines in every glyph when its order differs
    /// (SFConvertLayerToOrder2 / SFConvertLayerToOrder3). The foreground
    /// and background share the font's order.
    #[setter]
    fn set_is_quadratic(&self, v: &Bound<'_, PyAny>) -> PyResult<()> {
        let v = v.is_truthy()?;
        let (q, bg) = self.flags();
        if q == v {
            return Ok(());
        }
        let name = layer_name(&self.f.lock().unwrap().font, self.index).unwrap_or_default();
        let layer = match self.index {
            0 => fontworks_core::order2::Layer::Back,
            1 => fontworks_core::order2::Layer::Fore,
            _ => fontworks_core::order2::Layer::Named(&name),
        };
        fontworks_core::order2::convert_font_layer(&mut self.f.lock().unwrap().font, layer, v);
        self.set_flags(v, bg);
        Ok(())
    }
    #[getter]
    fn is_background(&self) -> bool {
        self.flags().1
    }
    #[setter]
    fn set_is_background(&self, v: &Bound<'_, PyAny>) -> PyResult<()> {
        let q = self.flags().0;
        self.set_flags(q, v.is_truthy()?);
        Ok(())
    }
}

/// `font.math`: MATH constants as attributes.
#[pyclass(name = "math", module = "fontforge")]
pub struct PyMath {
    pub f: Shared,
}

#[pymethods]
impl PyMath {
    fn exists(&self) -> bool {
        self.f.lock().unwrap().font.math.is_some()
    }
    fn clear(&self) {
        self.f.lock().unwrap().font.math = None;
    }
    fn __getattr__(&self, py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
        if let Some(base) = name.strip_suffix("DeviceTable").map(ot_math_name) {
            if !fontworks_core::tables::blank_math().constants.iter().any(|(n, _)| n == base) {
                return Err(PyAttributeError::new_err(format!("no MATH device table {name}")));
            }
            return Ok(Py::new(py, PyDeviceTable { f: self.f.clone(), name: base.to_string() })?.into_any());
        }
        obj(py, self.constant(name)?)
    }
    fn __setattr__(&self, name: &str, v: &Bound<'_, PyAny>) -> PyResult<()> {
        if let Some(base) = name.strip_suffix("DeviceTable").map(ot_math_name) {
            let table = PyDeviceTable { f: self.f.clone(), name: base.to_string() };
            if !fontworks_core::tables::blank_math().constants.iter().any(|(n, _)| n == base) {
                return Err(PyAttributeError::new_err(format!("no MATH device table {name}")));
            }
            let entries: Vec<(i64, i64)> = if v.is_none() {
                Vec::new()
            } else if let Ok(d) = v.extract::<PyRef<PyDeviceTable>>() {
                d.entries()
            } else {
                v.cast::<PyDict>()?.iter().map(|(k, x)| Ok((k.extract()?, if x.is_none() { 0 } else { x.extract()? }))).collect::<PyResult<_>>()?
            };
            table.store(entries);
            return Ok(());
        }
        self.set_constant(name, v.extract()?)
    }
}

impl PyMath {
    fn constant(&self, name: &str) -> PyResult<i32> {
        let name = ot_math_name(name);
        let s = self.f.lock().unwrap();
        let blank = math_defaults(&s.font);
        let m = s.font.math.as_ref().unwrap_or(&blank);
        if name == "MinConnectorOverlap" {
            return Ok(m.min_connector_overlap);
        }
        m.constants.iter().find(|(n, _)| n == name).map(|c| c.1).ok_or_else(|| PyAttributeError::new_err(format!("no MATH constant {name}")))
    }
    fn set_constant(&self, name: &str, v: i32) -> PyResult<()> {
        let name = ot_math_name(name);
        let mut s = self.f.lock().unwrap();
        let m = math_mut(&mut s.font);
        if name == "MinConnectorOverlap" {
            m.min_connector_overlap = v;
            return Ok(());
        }
        let c = m.constants.iter_mut().find(|(n, _)| n == name).ok_or_else(|| PyAttributeError::new_err(format!("no MATH constant {name}")))?;
        c.1 = v;
        Ok(())
    }
    fn __dir__(&self) -> Vec<String> {
        fontworks_core::tables::blank_math().constants.into_iter().map(|c| c.0).chain(["MinConnectorOverlap".to_string()]).collect()
    }
}

/// `glyph.mathKern`: the four corners' kerns as ((kern, height), ...).
#[pyclass(name = "mathKern", module = "fontforge")]
pub struct PyMathKern {
    pub f: Shared,
    name: String,
}

impl PyMathKern {
    fn get(&self, corner: usize) -> Option<Vec<(i32, i32)>> {
        let s = self.f.lock().unwrap();
        let k = s.font.math.as_ref()?.kerns.get(&self.name)?[corner].clone()?;
        Some(k.values.iter().enumerate().map(|(i, v)| (*v, k.heights.get(i).copied().unwrap_or(0))).collect())
    }
    fn set(&self, corner: usize, v: Option<Vec<(i32, i32)>>) {
        let mut s = self.f.lock().unwrap();
        let m = math_mut(&mut s.font);
        let entry = m.kerns.entry(self.name.clone()).or_default();
        entry[corner] = v.filter(|v| !v.is_empty()).map(|v| {
            let n = v.len();
            MathKern { values: v.iter().map(|p| p.0).collect(), heights: v.iter().take(n - 1).map(|p| p.1).collect() }
        });
        if entry.iter().all(Option::is_none) {
            m.kerns.remove(&self.name);
        }
    }
}

#[pymethods]
impl PyMathKern {
    #[getter]
    fn topRight(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        self.get(0).map_or_else(|| Ok(py.None()), |v| obj(py, PyTuple::new(py, v)?))
    }
    #[setter]
    fn set_topRight(&self, v: Option<Vec<(i32, i32)>>) {
        self.set(0, v)
    }
    #[getter]
    fn topLeft(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        self.get(1).map_or_else(|| Ok(py.None()), |v| obj(py, PyTuple::new(py, v)?))
    }
    #[setter]
    fn set_topLeft(&self, v: Option<Vec<(i32, i32)>>) {
        self.set(1, v)
    }
    #[getter]
    fn bottomRight(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        self.get(2).map_or_else(|| Ok(py.None()), |v| obj(py, PyTuple::new(py, v)?))
    }
    #[setter]
    fn set_bottomRight(&self, v: Option<Vec<(i32, i32)>>) {
        self.set(2, v)
    }
    #[getter]
    fn bottomLeft(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        self.get(3).map_or_else(|| Ok(py.None()), |v| obj(py, PyTuple::new(py, v)?))
    }
    #[setter]
    fn set_bottomLeft(&self, v: Option<Vec<(i32, i32)>>) {
        self.set(3, v)
    }
}

/// `font.cvt`: the control value table as a sequence.
#[pyclass(name = "cvt", module = "fontforge")]
pub struct PyCvt {
    pub f: Shared,
}

#[pymethods]
impl PyCvt {
    fn __len__(&self) -> usize {
        self.f.lock().unwrap().font.programs.as_ref().map_or(0, |p| p.cvt.len())
    }
    fn __getitem__(&self, i: usize) -> PyResult<i16> {
        crate::check_open(&self.f)?;
        self.f.lock().unwrap().font.programs.as_ref().and_then(|p| p.cvt.get(i).copied()).ok_or_else(|| PyIndexError::new_err("cvt index out of range"))
    }
    fn __setitem__(&self, i: usize, v: i16) -> PyResult<()> {
        crate::check_open(&self.f)?;
        let mut s = self.f.lock().unwrap();
        let cvt = &mut s.font.programs.get_or_insert_with(Default::default).cvt;
        *cvt.get_mut(i).ok_or_else(|| PyIndexError::new_err("cvt index out of range"))? = v;
        Ok(())
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        crate::check_open(&self.f)?;
        let v: Vec<i16> = self.f.lock().unwrap().font.programs.as_ref().map_or_else(Vec::new, |p| p.cvt.clone());
        Ok(PyList::new(py, v)?.call_method0("__iter__")?.unbind())
    }
    fn __iadd__(&self, more: Vec<i16>) -> PyResult<()> {
        crate::check_open(&self.f)?;
        self.f.lock().unwrap().font.programs.get_or_insert_with(Default::default).cvt.extend(more);
        Ok(())
    }
    /// The index of `value` in [low, high), or -1.
    #[pyo3(signature = (value, low = 0, high = None))]
    fn find(&self, value: i16, low: usize, high: Option<usize>) -> PyResult<i64> {
        crate::check_open(&self.f)?;
        let s = self.f.lock().unwrap();
        let cvt = s.font.programs.as_ref().map_or(&[][..], |p| &p.cvt[..]);
        let high = high.unwrap_or(cvt.len()).min(cvt.len());
        Ok((low..high).find(|&i| cvt[i] == value).map_or(-1, |i| i as i64))
    }
}

/// `font.private`: the PostScript Private dictionary.
#[pyclass(name = "private", module = "fontforge")]
pub struct PyPrivate {
    pub f: Shared,
}

impl PyPrivate {
    fn keys(&self) -> Vec<String> {
        fontworks_core::psdict::entries(&self.f.lock().unwrap().font).into_iter().map(|(k, _)| k).collect()
    }
}

#[pymethods]
impl PyPrivate {
    /// PyFF_PrivateIndex: a number reads as a float, a bracketed list of
    /// numbers as a tuple, anything else as its string.
    fn __getitem__(&self, py: Python<'_>, k: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        crate::check_open(&self.f)?;
        let k: String = k.extract().map_err(|_| PyTypeError::new_err("Private dictionary index must be a string"))?;
        let s = self.f.lock().unwrap();
        let list = fontworks_core::psdict::entries(&s.font);
        let v = list.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).ok_or_else(|| PyTypeError::new_err("No such dictionary entry for specified index"))?;
        if let Ok(x) = v.trim().parse::<f64>() {
            return obj(py, x);
        }
        if let Some(inner) = v.strip_prefix('[') {
            if let Some(body) = inner.trim_end().strip_suffix(']') {
                let nums: Option<Vec<f64>> = body.split_whitespace().map(|t| t.parse().ok()).collect();
                if let Some(nums) = nums {
                    return obj(py, PyTuple::new(py, nums)?);
                }
            }
        }
        obj(py, v)
    }
    /// PyFF_PrivateIndexAssign: strings stay, floats and sequences are
    /// written with "%g", integers as they are.
    fn __setitem__(&self, k: &str, v: &Bound<'_, PyAny>) -> PyResult<()> {
        crate::check_open(&self.f)?;
        let g = fontworks_core::ffscript::format_g;
        let text = if let Ok(t) = v.cast::<pyo3::types::PyString>() {
            t.to_cow()?.into_owned()
        } else if v.is_instance_of::<pyo3::types::PyFloat>() {
            g(v.extract::<f64>()?)
        } else if v.is_instance_of::<pyo3::types::PyInt>() {
            v.extract::<i64>()?.to_string()
        } else if let Ok(seq) = v.cast::<pyo3::types::PySequence>() {
            let items: Vec<String> = (0..seq.len()?).map(|i| seq.get_item(i).and_then(|x| x.extract::<f64>()).map(g)).collect::<PyResult<_>>()?;
            format!("[{}]", items.join(" "))
        } else {
            return Err(PyTypeError::new_err("Assignment value must be string, float, integer or tuple"));
        };
        fontworks_core::psdict::change(&mut self.f.lock().unwrap().font, k, &text);
        Ok(())
    }
    fn __contains__(&self, k: &str) -> bool {
        self.keys().iter().any(|x| x == k)
    }
    fn __len__(&self) -> PyResult<usize> {
        // FontForge's length returns 0 with CheckIfFontClosed's error set:
        // list() then raises that RuntimeError (len() calls it SystemError).
        crate::check_open(&self.f)?;
        Ok(self.keys().len())
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        crate::check_open(&self.f)?;
        Ok(PyList::new(py, self.keys())?.call_method0("__iter__")?.unbind())
    }
    /// Fills an entry with FontForge's guess from the outlines.
    fn guess(&self, k: &str) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let measured = fontworks_core::pshints::measure(&s.font);
        let list = |v: &[f64]| format!("[{}]", v.iter().map(|x| fontworks_core::ffscript::format_g(*x as f64)).collect::<Vec<_>>().join(" "));
        let value = match k {
            "BlueValues" => list(&measured.blue_values),
            "OtherBlues" => list(&measured.other_blues),
            "StemSnapH" => list(&measured.stem_snap_h),
            "StemSnapV" => list(&measured.stem_snap_v),
            "StdHW" => list(&measured.stem_snap_h[..measured.stem_snap_h.len().min(1)]),
            "StdVW" => list(&measured.stem_snap_v[..measured.stem_snap_v.len().min(1)]),
            other => return Err(PyKeyError::new_err(format!("FontForge cannot guess {other}"))),
        };
        fontworks_core::psdict::change(&mut s.font, k, &value);
        Ok(())
    }
}

// ------------------------------------------------- point types (splineutil.c)

const CORNER: i64 = 0;
const CURVE: i64 = 1;
const HVCURVE: i64 = 2;
const TANGENT: i64 = 3;

pub const PC_NONE: u32 = 0x01;
pub const PC_ALL: u32 = 0x02;
pub const PC_SMOOTH: u32 = 0x04;
pub const PC_INCOMPAT: u32 = 0x08;
pub const PC_BY_GEOM: u32 = 0x100;
pub const PC_FORCE: u32 = 0x200;
pub const PC_DOWNGRADE: u32 = 0x400;
pub const PC_CHECK: u32 = 0x800;
pub const PC_HVCURVE: u32 = 0x4000;

/// setLayer's flags, with FontForge's defaults and checks.
pub fn pconvert_flags(o: Option<&Bound<'_, PyAny>>) -> PyResult<u32> {
    let names: Vec<String> = match o {
        Some(o) if !o.is_none() => match o.extract::<String>() {
            Ok(s) => vec![s],
            Err(_) => o.try_iter()?.map(|x| x?.extract::<String>()).collect::<PyResult<_>>()?,
        },
        _ => Vec::new(),
    };
    let mut flags = 0;
    for n in names {
        flags |= match n.as_str() {
            "select_none" => PC_NONE,
            "select_all" => PC_ALL,
            "select_smooth" => PC_SMOOTH,
            "select_incompat" => PC_INCOMPAT,
            "by_geom" => PC_BY_GEOM,
            "force" => PC_FORCE,
            "downgrade" => PC_DOWNGRADE,
            "check" => PC_CHECK,
            "hvcurve" => PC_HVCURVE,
            other => return Err(PyValueError::new_err(format!("Unknown flag {other} in Point Conversion flags"))),
        };
    }
    let sels = PC_NONE | PC_ALL | PC_SMOOTH;
    let modes = PC_BY_GEOM | PC_FORCE | PC_DOWNGRADE | PC_CHECK;
    match (flags & sels).count_ones() {
        0 => flags |= PC_ALL,
        1 => {}
        _ => return Err(PyValueError::new_err("At most one point selection flag is allowed.")),
    }
    match (flags & modes).count_ones() {
        0 => flags |= PC_BY_GEOM,
        1 => {}
        _ => return Err(PyValueError::new_err("At most one point conversion mode flag is allowed.")),
    }
    Ok(flags)
}

/// An on-curve point's neighbourhood: its control points (the point
/// itself when it has none) and the next and previous on-curve points.
struct Hood {
    me: (f64, f64),
    nextcp: (f64, f64),
    prevcp: (f64, f64),
    next: Option<(f64, f64)>,
    prev: Option<(f64, f64)>,
    nexti: Option<usize>,
    previ: Option<usize>,
}

fn hood(pts: &[PyPoint], closed: bool, i: usize) -> Hood {
    let n = pts.len();
    let me = (pts[i].x, pts[i].y);
    let step = |k: usize, fwd: bool| if fwd { (k + 1) % n } else { (k + n - 1) % n };
    let open_end = |k: usize, fwd: bool| !closed && (fwd && k + 1 >= n || !fwd && k == 0);
    let side = |fwd: bool| -> (Option<usize>, Option<(f64, f64)>, Option<(f64, f64)>) {
        if open_end(i, fwd) {
            return (None, None, None);
        }
        let j = step(i, fwd);
        let cp = (!pts[j].on_curve).then(|| (pts[j].x, pts[j].y));
        let mut k = i;
        for _ in 0..n {
            if open_end(k, fwd) {
                return (None, None, cp);
            }
            k = step(k, fwd);
            if pts[k].on_curve {
                return (Some(k), Some((pts[k].x, pts[k].y)), cp);
            }
        }
        (None, None, cp)
    };
    let (nexti, next, ncp) = side(true);
    let (previ, prev, pcp) = side(false);
    Hood { me, nextcp: ncp.unwrap_or(me), prevcp: pcp.unwrap_or(me), next, prev, nexti, previ }
}

/// What the geometry makes a point (SplinePointCategory).
fn category(h: &Hood, current: i64) -> i64 {
    let (me, ncp, pcp) = (h.me, h.nextcp, h.prevcp);
    let nonext = ncp == me;
    let noprev = pcp == me;
    if h.next.is_none() && h.prev.is_none() {
        return CORNER;
    }
    if h.next == Some(me) || h.prev == Some(me) {
        return CORNER;
    }
    if h.next.is_none() {
        return if noprev { CORNER } else { CURVE };
    }
    if h.prev.is_none() {
        return if nonext { CORNER } else { CURVE };
    }
    if nonext && noprev {
        return CORNER;
    }
    let sub = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0, a.1 - b.1);
    let len = |v: (f64, f64)| v.0.hypot(v.1);
    let unit = |v: (f64, f64)| {
        let l = len(v);
        if l == 0.0 { v } else { (v.0 / l, v.1 / l) }
    };
    let (ncdir, pcdir) = (sub(ncp, me), sub(pcp, me));
    let (ndir, pdir) = (unit(sub(h.next.unwrap(), me)), unit(sub(h.prev.unwrap(), me)));
    let (nclen, pclen) = (len(ncdir), len(pcdir));
    let (ncunit, pcunit) = (unit(ncdir), unit(pcdir));
    let bounds = if current == CURVE { 4.0 } else { 1.0 };
    let within = |c: f64| c < bounds && c > -bounds;
    let mut pt = CORNER;
    if nclen != 0.0
        && pclen != 0.0
        && ((nclen >= pclen && within(pcdir.0 * ncunit.1 - pcdir.1 * ncunit.0)) || (pclen > nclen && within(ncdir.0 * pcunit.1 - ncdir.1 * pcunit.0)))
        && ncdir.0 * pcdir.0 + ncdir.1 * pcdir.1 < 0.0
    {
        pt = CURVE;
    } else if (nclen == 0.0 && pclen != 0.0 && within(pcdir.0 * ndir.1 - pcdir.1 * ndir.0) && pcdir.0 * ndir.0 + pcdir.1 * ndir.1 < 0.0)
        || (pclen == 0.0 && nclen != 0.0 && within(ncdir.0 * pdir.1 - ncdir.1 * pdir.0) && ncdir.0 * pdir.0 + ncdir.1 * pdir.1 < 0.0)
    {
        pt = TANGENT;
    }
    if pt == CURVE && ((ncp.0 == me.0 && pcp.0 == me.0 && ncp.1 != me.1) || (ncp.1 == me.1 && pcp.1 == me.1 && ncp.0 != me.0)) {
        pt = HVCURVE;
    }
    pt
}

fn downgrade(current: i64, geom: i64) -> i64 {
    match current {
        CURVE if geom != CURVE => if geom == HVCURVE { CURVE } else { CORNER },
        HVCURVE if geom != HVCURVE => if geom == CURVE { CURVE } else { CORNER },
        TANGENT if geom != TANGENT => CORNER,
        c => c,
    }
}

/// Moves a point's handles so it can be `kind` (SPChangePointType for
/// curves and hv curves, with SplineCharDefault*CP for handles it makes
/// up). Handles exist only where the contour has control points.
/// Returns the type the point ends with.
fn force_type(pts: &mut [PyPoint], closed: bool, i: usize, kind: i64, old: i64) -> i64 {
    const NICE: f64 = 0.39;
    let h = hood(pts, closed, i);
    let n = pts.len();
    let (ni, pi) = ((i + 1) % n, (i + n - 1) % n);
    let has_n = h.nextcp != h.me && !pts[ni].on_curve;
    let has_p = h.prevcp != h.me && !pts[pi].on_curve;
    let slot_n = !pts[ni].on_curve && h.next.is_some();
    let slot_p = !pts[pi].on_curve && h.prev.is_some();
    let colinear = {
        let (a, b) = ((h.prevcp.0 - h.me.0, h.prevcp.1 - h.me.1), (h.nextcp.0 - h.me.0, h.nextcp.1 - h.me.1));
        (a.0 * b.1 - a.1 * b.0).abs() < 1e-6 && (a != (0.0, 0.0) || b != (0.0, 0.0))
    };
    let hv_next = |pts: &[PyPoint]| {
        let c = if !pts[ni].on_curve { (pts[ni].x, pts[ni].y) } else { h.me };
        (c.0 == h.me.0 && c.1 != h.me.1) || (c.1 == h.me.1 && c.0 != h.me.0)
    };
    if kind == CORNER || kind == TANGENT {
        return kind;
    }
    if kind != CURVE && (colinear || (has_n ^ has_p)) && (kind != HVCURVE || hv_next(pts)) {
        return kind;
    }
    let (mut un, mut up) = ((h.nextcp.0 - h.me.0, h.nextcp.1 - h.me.1), (h.prevcp.0 - h.me.0, h.prevcp.1 - h.me.1));
    let (nl, pl) = (un.0.hypot(un.1), up.0.hypot(up.1));
    let mut makedflt = true;
    if nl != 0.0 && pl != 0.0 {
        un = (un.0 / nl, un.1 / nl);
        up = (up.0 / pl, up.1 / pl);
        if un.0 * up.0 + un.1 * up.1 <= -0.95 {
            makedflt = false;
        }
    }
    if kind == HVCURVE && ((un.0 != 0.0 && un.1 != 0.0) || (up.0 != 0.0 && up.1 != 0.0)) {
        if un.0.abs() + up.0.abs() > un.1.abs() + up.1.abs() {
            un = (if un.0 > 0.0 { 1.0 } else { -1.0 }, 0.0);
            up = (if up.0 > 0.0 { 1.0 } else { -1.0 }, 0.0);
        } else {
            un = (0.0, if un.1 > 0.0 { 1.0 } else { -1.0 });
            up = (0.0, if up.1 > 0.0 { 1.0 } else { -1.0 });
        }
        if has_n {
            (pts[ni].x, pts[ni].y) = (h.me.0 + un.0 * nl, h.me.1 + un.1 * nl);
        }
        if has_p {
            (pts[pi].x, pts[pi].y) = (h.me.0 + up.0 * pl, h.me.1 + up.1 * pl);
        }
        makedflt = false;
    }
    if kind == CURVE {
        if old == CORNER {
            makedflt = false;
            if nl != 0.0 && pl != 0.0 {
                let d = (un.0 - up.0, un.1 - up.1);
                (pts[ni].x, pts[ni].y) = (h.me.0 + d.0 * 0.5 * nl, h.me.1 + d.1 * 0.5 * nl);
                (pts[pi].x, pts[pi].y) = (h.me.0 - d.0 * 0.5 * pl, h.me.1 - d.1 * 0.5 * pl);
            } else if pl != 0.0 && slot_n {
                let d = h.next.map_or(0.0, |q| (q.0 - h.me.0).hypot(q.1 - h.me.1)) * NICE;
                (pts[ni].x, pts[ni].y) = (h.me.0 - up.0 * d, h.me.1 - up.1 * d);
            } else if nl != 0.0 && slot_p {
                let d = h.prev.map_or(0.0, |q| (q.0 - h.me.0).hypot(q.1 - h.me.1)) * NICE;
                (pts[pi].x, pts[pi].y) = (h.me.0 - un.0 * d, h.me.1 - un.1 * d);
            } else {
                makedflt = true;
            }
        } else if old == TANGENT || old == HVCURVE {
            makedflt = false;
        }
    }
    if makedflt {
        // Default handles: along the line from the previous point to the
        // next, NICE of the way to each neighbour.
        if let (Some(p), Some(q)) = (h.prev, h.next) {
            let mut u = (q.0 - p.0, q.1 - p.1);
            let l = u.0.hypot(u.1);
            if l != 0.0 {
                u = (u.0 / l, u.1 / l);
            }
            if kind == HVCURVE {
                u = if u.0.abs() >= u.1.abs() { (u.0.signum(), 0.0) } else { (0.0, u.1.signum()) };
            }
            if slot_n {
                let d = NICE * (q.0 - h.me.0).hypot(q.1 - h.me.1);
                (pts[ni].x, pts[ni].y) = (h.me.0 + u.0 * d, h.me.1 + u.1 * d);
            }
            if slot_p {
                let d = NICE * (p.0 - h.me.0).hypot(p.1 - h.me.1);
                (pts[pi].x, pts[pi].y) = (h.me.0 - u.0 * d, h.me.1 - u.1 * d);
            }
        }
    }
    // Adjacent hv points cannot always all be hv: such a point is a curve.
    if kind == HVCURVE && !hv_next(pts) { CURVE } else { kind }
}

/// FontForge's point categorization over one contour; false when a
/// `check` finds an incompatible type.
pub fn categorize(pts: &mut [PyPoint], closed: bool, flags: u32) -> bool {
    if flags & PC_NONE != 0 {
        return true;
    }
    for i in 0..pts.len() {
        if !pts[i].on_curve {
            continue;
        }
        if flags & PC_SMOOTH != 0 && pts[i].kind == CORNER {
            continue;
        }
        let h = hood(pts, closed, i);
        let geom = category(&h, pts[i].kind);
        let dg = downgrade(pts[i].kind, geom);
        if flags & PC_INCOMPAT != 0 && pts[i].kind == dg {
            continue;
        }
        if flags & PC_BY_GEOM != 0 {
            pts[i].kind = if flags & PC_HVCURVE == 0 && geom == HVCURVE { CURVE } else { geom };
        } else if flags & PC_DOWNGRADE != 0 {
            pts[i].kind = dg;
        } else if flags & PC_FORCE != 0 {
            if pts[i].kind != dg {
                let cur = pts[i].kind;
                pts[i].kind = force_type(pts, closed, i, cur, dg);
            }
        } else if flags & PC_CHECK != 0 && pts[i].kind != dg {
            return false;
        }
        let _ = (h.nexti, h.previ);
    }
    true
}

/// Stores a layer into a glyph: contours checked, empty ones dropped,
/// point types categorized per `flags`, types and selection kept in the
/// glyph lib so they read back.
pub fn store_layer(font: &Font, g: &mut Glyph, li: i64, layer: &PyLayer, flags: u32) -> PyResult<()> {
    layer.check()?;
    let items: Vec<PyContour> = layer.items().into_iter().filter(|c| !c.points.is_empty()).collect();
    let mut converted = Vec::new();
    for c in &items {
        let mut pts = c.pts();
        if !categorize(&mut pts, c.closed, flags) {
            return Err(PyValueError::new_err("A point's type is not compatible with its geometry"));
        }
        converted.push(PyContour::from_points(pts, c.closed, c.is_quadratic));
    }
    let made = Python::attach(|py| PyLayer { contours: converted.into_iter().map(|c| Py::new(py, c).unwrap()).collect(), is_quadratic: layer.is_quadratic });
    // Outlines of the other order are approximated in the glyph's.
    let order = quadratic(font);
    if layer.is_quadratic != order {
        set_layer_of(font, g, li, fontworks_core::order2::convert(&made.to_core(), order))?;
        g.lib.remove(&key(&format!("points.{li}")));
        return Ok(());
    }
    set_layer_of(font, g, li, made.to_core())?;
    g.lib.insert(key(&format!("points.{li}")), made.point_info());
    Ok(())
}

/// A glyph's layer with the point types and selection stored with it.
pub fn load_layer(font: &Font, g: &Glyph, li: i64) -> Option<PyLayer> {
    let c = layer_of(font, g, li)?;
    let l = PyLayer::from_core(&c, quadratic(font));
    if let Some(info) = g.lib.get(&key(&format!("points.{li}"))) {
        l.apply_point_info(info);
    } else if li == 1 {
        if let Some(sel) = g.lib.get(fontworks_core::splineutil::POINT_SELECTED) {
            l.apply_selection(sel);
        }
    }
    Some(l)
}

/// Spiro point types as FontForge's constants number them.
fn spiro_code(t: &str) -> i64 {
    match t {
        "o" => 1,
        "c" => 2,
        "v" => 3,
        "[" => 4,
        "]" => 5,
        "{" => 6,
        _ => 7,
    }
}

fn spiro_char(c: i64) -> &'static str {
    match c {
        1 => "o",
        2 => "c",
        3 => "v",
        4 => "[",
        5 => "]",
        6 => "{",
        _ => "}",
    }
}

/// Every outline a glyph draws, as FontForge measures it: the foreground
/// with references resolved and the layers past the background.
fn all_ink(f: &Font, i: usize) -> Vec<Contour> {
    let mut g = f.glyphs[i].clone();
    fontworks_core::ops::decompose(f, &mut g);
    g.contours.extend(g.layers.values().flatten().cloned());
    g.contours
}

/// One MATH constant's device table: corrections by pixel size, kept in
/// the font lib (FontForge's MathValueRecord device tables).
#[pyclass(name = "mathDeviceTable", module = "fontforge")]
pub struct PyDeviceTable {
    pub f: Shared,
    name: String,
}

impl PyDeviceTable {
    fn lib_key(&self) -> String {
        key(&format!("mathDevice.{}", self.name))
    }
    fn entries(&self) -> Vec<(i64, i64)> {
        let s = self.f.lock().unwrap();
        let mut v: Vec<(i64, i64)> = s.font.extra.lib.get(&self.lib_key()).and_then(Value::as_dictionary).map_or_else(Vec::new, |d| d.iter().filter_map(|(k, x)| Some((k.parse().ok()?, x.as_signed_integer()?))).collect());
        v.sort();
        v
    }
    fn store(&self, entries: Vec<(i64, i64)>) {
        let d: plist::Dictionary = entries.into_iter().filter(|(_, v)| *v != 0).map(|(k, v)| (k.to_string(), Value::Integer(v.into()))).collect();
        let mut s = self.f.lock().unwrap();
        if d.is_empty() {
            s.font.extra.lib.remove(&self.lib_key());
        } else {
            s.font.extra.lib.insert(self.lib_key(), Value::Dictionary(d));
        }
    }
}

#[pymethods]
impl PyDeviceTable {
    fn __getitem__(&self, ppem: i64) -> PyResult<i64> {
        crate::check_open(&self.f)?;
        Ok(self.entries().iter().find(|(k, _)| *k == ppem).map_or(0, |e| e.1))
    }
    fn __setitem__(&self, ppem: i64, v: &Bound<'_, PyAny>) -> PyResult<()> {
        crate::check_open(&self.f)?;
        let v: i64 = if v.is_none() { 0 } else { v.extract()? };
        let mut e = self.entries();
        e.retain(|(k, _)| *k != ppem);
        e.push((ppem, v));
        self.store(e);
        Ok(())
    }
    fn __len__(&self) -> PyResult<usize> {
        crate::check_open(&self.f)?;
        Ok(self.entries().len())
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        crate::check_open(&self.f)?;
        Ok(PyList::new(py, self.entries().into_iter().map(|e| e.0))?.call_method0("__iter__")?.unbind())
    }
    fn __contains__(&self, ppem: i64) -> bool {
        self.entries().iter().any(|e| e.0 == ppem)
    }
    fn __richcmp__(&self, other: &Bound<'_, PyAny>, op: pyo3::basic::CompareOp) -> PyResult<Py<PyAny>> {
        let py = other.py();
        let theirs: Vec<(i64, i64)> = if let Ok(d) = other.extract::<PyRef<PyDeviceTable>>() {
            d.entries()
        } else if let Ok(d) = other.cast::<PyDict>() {
            let mut v: Vec<(i64, i64)> = d.iter().map(|(k, x)| Ok((k.extract()?, x.extract()?))).collect::<PyResult<_>>()?;
            v.retain(|e| e.1 != 0);
            v.sort();
            v
        } else {
            return Ok(py.NotImplemented());
        };
        let eq = self.entries() == theirs;
        Ok(match op {
            pyo3::basic::CompareOp::Eq => PyBool::new(py, eq).to_owned().into_any().unbind(),
            pyo3::basic::CompareOp::Ne => PyBool::new(py, !eq).to_owned().into_any().unbind(),
            _ => py.NotImplemented(),
        })
    }
    fn __repr__(&self) -> String {
        format!("{{{}}}", self.entries().iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", "))
    }
}

/// Python point kind (corner 0, curve 1, hvcurve 2, tangent 3) to
/// FontForge's `pointtype` (curve 0, corner 1, tangent 2, hvcurve 3).
const KIND_TO_PT: [i64; 4] = [1, 0, 3, 2];

/// Gives core operations the point types Python keeps for the
/// foreground ([`fontworks_core::splineutil::POINT_TYPES`]); true when it
/// added them.
pub fn types_to_core(g: &mut Glyph) -> bool {
    let types = fontworks_core::splineutil::POINT_TYPES;
    if g.lib.contains_key(types) {
        return false;
    }
    let Some(plist::Value::Array(info)) = g.lib.get(&key("points.1")) else { return false };
    let nonempty: Vec<&fontworks_core::Contour> = g.contours.iter().filter(|c| !c.points.is_empty()).collect();
    if info.len() != nonempty.len() {
        return false;
    }
    if nonempty.iter().zip(info).any(|(c, ci)| ci.as_array().is_none_or(|ps| ps.len() != c.points.len())) {
        return false;
    }
    let info = info.clone();
    // The model's smooth flag is FontForge's "not a corner".
    for (c, ci) in g.contours.iter_mut().filter(|c| !c.points.is_empty()).zip(&info) {
        for (p, pi) in c.points.iter_mut().zip(ci.as_array().unwrap()) {
            let kind = pi.as_array().and_then(|a| a.first()).and_then(plist::Value::as_signed_integer).unwrap_or(0);
            if p.on_curve() {
                p.smooth = kind != CORNER;
            }
        }
    }
    let nonempty: Vec<&fontworks_core::Contour> = g.contours.iter().filter(|c| !c.points.is_empty()).collect();
    let mut list = Vec::new();
    for (c, ci) in nonempty.iter().zip(&info) {
        let ps = ci.as_array().unwrap();
        list.push(plist::Value::Array(
            c.points
                .iter()
                .zip(ps)
                .map(|(p, pi)| {
                    let kind = pi.as_array().and_then(|a| a.first()).and_then(plist::Value::as_signed_integer).unwrap_or(0);
                    plist::Value::Integer(if p.on_curve() { KIND_TO_PT[(kind & 3) as usize] } else { -1 }.into())
                })
                .collect(),
        ));
    }
    g.lib.insert(types.to_string(), plist::Value::Array(list));
    true
}

/// After a core operation: the point types it left become the Python
/// ones again, and the list [`types_to_core`] added goes.
pub fn types_from_core(g: &mut Glyph, added: bool) {
    if !added {
        return;
    }
    let types = fontworks_core::splineutil::POINT_TYPES;
    let Some(plist::Value::Array(list)) = g.lib.remove(types) else { return };
    let nonempty: Vec<&fontworks_core::Contour> = g.contours.iter().filter(|c| !c.points.is_empty()).collect();
    if list.len() != nonempty.len() || nonempty.iter().zip(&list).any(|(c, t)| t.as_array().is_none_or(|t| t.len() != c.points.len())) {
        g.lib.remove(&key("points.1"));
        return;
    }
    let pt_to_kind = |t: i64| KIND_TO_PT.iter().position(|&k| k == t).unwrap_or(0) as i64;
    let info = nonempty
        .iter()
        .zip(&list)
        .map(|(c, t)| {
            let t = t.as_array().unwrap();
            plist::Value::Array(
                c.points
                    .iter()
                    .zip(t)
                    .map(|(p, t)| {
                        let t = t.as_signed_integer().unwrap_or(-1);
                        let kind = if p.on_curve() && t >= 0 { pt_to_kind(t) } else { 0 };
                        plist::Value::Array(vec![plist::Value::Integer(kind.into()), plist::Value::Boolean(false)])
                    })
                    .collect(),
            )
        })
        .collect();
    g.lib.insert(key("points.1"), plist::Value::Array(info));
}
