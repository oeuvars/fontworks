//! The rest of python.cpp's per-class tables: contour and layer drawing
//! and clean-ups, `font` back-references on helper objects, and the
//! font-wide outline operations on the selection.

use super::*;
use crate::api_glyph::{PyCvt, PyLayerArray, PyLayerInfo, PyLayerInfoArray, PyRefArray};
use crate::api_module::PyAWContext;
use fontworks_core::splineutil;

/// Draws contours to a FontTools-style pen.
fn draw_contours(contours: &[Contour], pen: &Bound<'_, PyAny>) -> PyResult<()> {
    for e in contours.iter().flat_map(|c| c.path()) {
        use fontworks_core::PathEl::*;
        match e {
            MoveTo(x, y) => pen.call_method1("moveTo", ((x, y),))?,
            LineTo(x, y) => pen.call_method1("lineTo", ((x, y),))?,
            QuadTo(a, b, x, y) => pen.call_method1("qCurveTo", ((a, b), (x, y)))?,
            CubicTo(a, b, c, d, x, y) => pen.call_method1("curveTo", ((a, b), (c, d), (x, y)))?,
            Close => pen.call_method0("closePath")?,
        };
    }
    // An open contour ends its path without closing it.
    if contours.iter().any(|c| !c.is_closed()) && pen.hasattr("endPath")? {
        pen.call_method0("endPath")?;
    }
    Ok(())
}

/// The simplify entry points of python.cpp, each keeping a static
/// `simplifyinfo`: its flags and tangent bound carry over to the next call
/// that leaves them out, while the error and line lengths reset.
#[derive(Clone, Copy)]
pub(crate) enum SimplifyAt {
    Contour,
    Layer,
    Glyph,
    Font,
}

static SIMPLIFY_KEPT: [Mutex<(i32, f64)>; 4] = [Mutex::new((0, 0.2)), Mutex::new((0, 0.2)), Mutex::new((0, 0.2)), Mutex::new((0, 0.2))];

/// FlagsFromTuple with python.cpp's `simplifyflags`.
fn simplify_flags(o: &Bound<'_, PyAny>) -> PyResult<i32> {
    let one = |w: &str| splineutil::sf::from_name(w).ok_or_else(|| PyValueError::new_err(format!("Unknown simplify flag \"{w}\"")));
    if let Ok(s) = o.cast::<PyString>() {
        return one(&s.to_string());
    }
    if o.cast::<pyo3::types::PySequence>().is_err() {
        return Err(pyo3::exceptions::PyTypeError::new_err("Bad simplify flag list, must be a single string or a sequence (tuple/list) of strings"));
    }
    o.try_iter()?.try_fold(0, |acc, w| {
        let w = w?;
        if w.is_none() {
            return Ok(acc);
        }
        let s = w.extract::<String>().map_err(|_| pyo3::exceptions::PyTypeError::new_err("Bad simplify flag list, must consist of strings only"))?;
        Ok(acc | one(&s)?)
    })
}

/// The arguments `(error_bound, flags, tan_bounds, linefixup, linelenmax)`
/// over `base`, the entry point's defaults.
pub(crate) fn simplify_info(args: &Bound<'_, PyTuple>, base: splineutil::Simplify, at: SimplifyAt) -> PyResult<splineutil::Simplify> {
    let mut kept = SIMPLIFY_KEPT[at as usize].lock().unwrap();
    let mut s = splineutil::Simplify { flags: kept.0, tan_bounds: kept.1, ..base };
    let n = args.len();
    if n >= 1 {
        s.err = args.get_item(0)?.extract()?;
    }
    if n >= 2 {
        s.flags = simplify_flags(&args.get_item(1)?)?;
        kept.0 = s.flags;
    }
    if n >= 3 {
        s.tan_bounds = args.get_item(2)?.extract()?;
        kept.1 = s.tan_bounds;
    }
    if n >= 4 {
        s.linefixup = args.get_item(3)?.extract()?;
    }
    if n >= 5 {
        s.linelenmax = args.get_item(4)?.extract()?;
    }
    Ok(s)
}

/// The contour and layer defaults: an error of 1, lines fixed up within 2
/// and merged up to 10 units.
pub(crate) const SIMPLIFY_UNITS: splineutil::Simplify = splineutil::Simplify { flags: 0, err: 1.0, tan_bounds: 0.2, linefixup: 2.0, linelenmax: 10.0 };

/// `addExtrema(flags, emsize)`: one of `addextremaflags`, and an em size
/// that defaults to 1000.
pub(crate) fn extrema_args(args: &Bound<'_, PyTuple>) -> PyResult<(splineutil::Extrema, f64)> {
    let flag: Option<String> = args.get_item(0).ok().map(|f| f.extract()).transpose()?;
    let emsize: i64 = args.get_item(1).ok().map(|e| e.extract()).transpose()?.unwrap_or(1000);
    let mode = match flag {
        Some(f) => splineutil::Extrema::from_name(&f).ok_or_else(|| PyValueError::new_err(format!("Unknown extrema flag \"{f}\"")))?,
        None => splineutil::Extrema::OnlyGood,
    };
    Ok((mode, emsize as f64))
}

/// FontForge's em size for its clean-ups: ascent plus descent.
pub(crate) fn em_of(font: &Font) -> f64 {
    font.metrics.units_per_em as f64
}

/// Runs a core operation on one contour as a glyph.
fn on_contour(c: &mut PyContour, f: impl FnOnce(&mut Glyph)) -> PyResult<()> {
    c.check()?;
    let mut g = Glyph { contours: vec![c.to_core()], ..Default::default() };
    f(&mut g);
    let made = g.contours.first().map(|x| PyContour::from_core(x, c.is_quadratic)).unwrap_or_default();
    c.points = made.points;
    Ok(())
}

#[pymethods]
impl PyContour {
    #[pyo3(signature = (*args))]
    fn addExtrema(&mut self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let (mode, emsize) = extrema_args(args)?;
        let q = self.is_quadratic;
        on_contour(self, |g| splineutil::add_extrema(g, mode, emsize, q))
    }
    #[pyo3(signature = (factor = 1.0))]
    fn round(&mut self, factor: f64) -> PyResult<()> {
        Python::attach(|py| {
            self.points.iter().for_each(|p| {
                let mut p = p.borrow_mut(py);
                p.x = (p.x * factor).round_ties_even() / factor;
                p.y = (p.y * factor).round_ties_even() / factor;
            })
        });
        Ok(())
    }
    fn draw(&self, pen: &Bound<'_, PyAny>) -> PyResult<()> {
        self.check()?;
        draw_contours(&[self.to_core()], pen)
    }
}

#[pymethods]
impl PyLayer {
    fn reverseDirection(&mut self) {
        Python::attach(|py| self.contours.iter().for_each(|c| c.borrow_mut(py).reverseDirection()));
    }
    fn intersect(&mut self) -> PyResult<()> {
        self.check()?;
        self.with(|g, q| fontworks_core::splineutil::splineoverlap::overlap(g, fontworks_core::splineutil::splineoverlap::Overlap::Intersect, q));
        Ok(())
    }
    fn draw(&self, pen: &Bound<'_, PyAny>) -> PyResult<()> {
        self.check()?;
        draw_contours(&self.to_core(), pen)
    }
    /// Writes the layer as an SVG, EPS or GLIF drawing, as FontForge's
    /// layer.export does.
    #[pyo3(signature = (filename, *args))]
    fn export(&self, filename: PathBuf, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = args;
        let contours = self.to_core();
        let path: String = contours.iter().flat_map(|c| c.path()).map(|e| {
            use fontworks_core::PathEl::*;
            match e {
                MoveTo(x, y) => format!("M{x} {y} "),
                LineTo(x, y) => format!("L{x} {y} "),
                QuadTo(a, b, x, y) => format!("Q{a} {b} {x} {y} "),
                CubicTo(a, b, c, d, x, y) => format!("C{a} {b} {c} {d} {x} {y} "),
                Close => "Z ".into(),
            }
        }).collect();
        let ext = filename.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
        let text = match ext.as_str() {
            "eps" | "ps" => {
                let body: String = contours.iter().flat_map(|c| c.path()).map(|e| {
                    use fontworks_core::PathEl::*;
                    match e {
                        MoveTo(x, y) => format!("{x} {y} moveto\n"),
                        LineTo(x, y) => format!("{x} {y} lineto\n"),
                        QuadTo(a, b, x, y) => format!("{a} {b} {a} {b} {x} {y} curveto\n"),
                        CubicTo(a, b, c, d, x, y) => format!("{a} {b} {c} {d} {x} {y} curveto\n"),
                        Close => "closepath\n".into(),
                    }
                }).collect();
                format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: {:.0} {:.0} {:.0} {:.0}\nnewpath\n{body}fill\nshowpage\n%%EOF\n", self.boundingBox().0, self.boundingBox().1, self.boundingBox().2, self.boundingBox().3)
            }
            "glif" => fontworks_core::to_glif(&Glyph { name: "layer".into(), contours: contours.clone(), ..Default::default() }).unwrap_or_default(),
            _ => format!("<?xml version=\"1.0\" standalone=\"no\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1000 1000\">\n  <g transform=\"matrix(1 0 0 -1 0 800)\">\n   <path fill=\"currentColor\" d=\"{}\"/>\n  </g>\n</svg>\n", path.trim()),
        };
        std::fs::write(filename, text).map_err(err)
    }
}

#[pymethods]
impl PyLayerArray {
    #[getter]
    fn font(&self, py: Python<'_>) -> PyResult<Py<PyFont>> {
        crate::font_obj(py, &self.f)
    }
    #[getter]
    fn glyph(&self) -> PyGlyph {
        PyGlyph { f: self.f.clone(), name: self.name.clone() }
    }
}

#[pymethods]
impl PyRefArray {
    #[getter]
    fn font(&self, py: Python<'_>) -> PyResult<Py<PyFont>> {
        crate::font_obj(py, &self.f())
    }
}

#[pymethods]
impl PyCvt {
    #[getter]
    fn font(&self, py: Python<'_>) -> PyResult<Py<PyFont>> {
        crate::font_obj(py, &self.f)
    }
}

#[pymethods]
impl PyLayerInfo {
    #[getter]
    fn font(&self, py: Python<'_>) -> PyResult<Py<PyFont>> {
        crate::font_obj(py, &self.shared())
    }
}

#[pymethods]
impl PyLayerInfoArray {
    #[getter]
    fn font(&self, py: Python<'_>) -> PyResult<Py<PyFont>> {
        crate::font_obj(py, &self.f)
    }
}

#[pymethods]
impl PySelection {
    #[getter]
    fn font(&self, py: Python<'_>) -> PyResult<Py<PyFont>> {
        crate::font_obj(py, &self.f)
    }
    /// Selects the glyphs changed since the font was opened.
    fn changed(&self) {
        let mut s = self.f.lock().unwrap();
        let flags: Vec<bool> = s.font.glyphs.iter().map(|g| g.edited).collect();
        s.selected = flags;
    }
}

#[pymethods]
impl PyAWContext {
    #[getter]
    fn layer(&self) -> i64 {
        1
    }
}

#[pymethods]
impl PyGlyph {
    /// TrueType instructions for this glyph from the font's autohinter.
    fn autoInstr(&self) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let i = s.font.index_of(&self.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
        let mut hinted = s.font.clone();
        let (programs, _) = fontworks_core::autohint::autohint(&mut hinted).map_err(err)?;
        let code = hinted.glyphs[i].instructions.clone().unwrap_or_else(|| fontworks_core::hinting::glyph_program(&hinted, i));
        if s.font.programs.is_none() {
            s.font.programs = Some(programs);
        }
        s.font.glyphs[i].instructions = Some(code);
        Ok(())
    }
}

#[pymethods]
impl PyFont {
    #[getter]
    fn layer_cnt(&self) -> usize {
        2 + self.f.lock().unwrap().font.layer_names().len()
    }
    #[getter]
    fn changed(&self) -> bool {
        self.f.lock().unwrap().font.glyphs.iter().any(|g| g.edited)
    }
    #[setter]
    fn set_changed(&self, v: bool) {
        if !v {
            self.f.lock().unwrap().font.glyphs.iter_mut().for_each(|g| g.edited = false);
        }
    }
    fn clear(&self) {
        self.each_selected(|_, g, _| {
            g.contours.clear();
            g.components.clear();
        });
    }
    fn autoTrace(&self) -> PyResult<()> {
        let out = std::cell::RefCell::new(Ok(()));
        self.each_selected(|_, g, q| {
            if let Some(img) = &g.image {
                match fontworks_core::autotrace::trace(img, q) {
                    Ok(c) => g.contours.extend(c),
                    Err(e) => *out.borrow_mut() = Err(err(e)),
                }
            }
        });
        out.into_inner()
    }
    fn build(&self) {
        let targets: Vec<String> = {
            let s = self.f.lock().unwrap();
            let any = s.selected.iter().any(|b| *b);
            s.font.glyphs.iter().enumerate().filter(|(i, _)| !any || s.selected[*i]).map(|(_, g)| g.name.clone()).collect()
        };
        let mut s = self.f.lock().unwrap();
        let snapshot = s.font.clone();
        targets.iter().for_each(|n| {
            if let Some(b) = fontworks_core::ops::build_composite(&snapshot, n) {
                let i = s.font.index_of(n).unwrap();
                let g = &mut s.font.glyphs[i];
                (g.contours, g.components, g.advance) = (b.contours, b.components, b.advance);
                    g.mark_changed();
            }
        });
    }
    fn canonicalStart(&self) {
        self.each_selected(|_, g, q| splineutil::canonical_start(g, q));
    }
    fn intersect(&self) {
        self.each_selected(|_, g, q| fontworks_core::splineutil::splineoverlap::overlap(g, fontworks_core::splineutil::splineoverlap::Overlap::Intersect, q));
    }
    #[pyo3(signature = (*args, **kw))]
    fn stroke(&self, args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let (nib, opts) = stroke_args(args, kw)?;
        let out = std::cell::RefCell::new(Ok(()));
        self.each_selected(|_, g, q| {
            if let Err(e) = fontworks_core::ops::stroke_nib(g, &nib, &opts, q) {
                *out.borrow_mut() = Err(err(e));
            }
        });
        out.into_inner()
    }
}

/// FontForge's stroke arguments: the nib type, its sizes (or a contour
/// for polygonal and convex nibs), then optional cap and join, with the
/// keyword options.
pub(crate) fn stroke_args(args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<(fontworks_core::ops::Nib, fontworks_core::ops::StrokeOptions)> {
    use fontworks_core::ops::{Nib, StrokeCap, StrokeJoin, StrokeOptions};
    let kind: String = args.get_item(0)?.extract()?;
    let get = |k: &str| kw.and_then(|d| d.get_item(k).ok().flatten());
    let num = |i: usize| args.get_item(i).ok().and_then(|a| a.extract::<f64>().ok());
    let kwnum = |k: &str| get(k).and_then(|v| v.extract::<f64>().ok());
    let angle_at = |i: usize| kwnum("angle").or_else(|| num(i)).unwrap_or(0.0);
    let (nib, next) = match kind.as_str() {
        "circular" => (Nib::Circular { width: num(1).ok_or_else(|| PyValueError::new_err("a circular stroke needs a width"))? }, 2),
        "elliptical" | "eliptical" => {
            let (w, m) = (num(1).unwrap_or(1.0), num(2).unwrap_or(1.0));
            (Nib::Elliptical { width: w, minor: m, angle: angle_at(3) }, 4)
        }
        "calligraphic" | "caligraphic" | "rectangular" | "square" => {
            let (w, h) = (num(1).unwrap_or(1.0), num(2).unwrap_or(1.0));
            let has_angle = num(3).is_some();
            (Nib::Rectangular { width: w, height: h, angle: angle_at(3) }, if has_angle { 4 } else { 3 })
        }
        "polygonal" | "convex" => {
            let shape = args.get_item(1)?;
            let pts: Vec<(f64, f64)> = match shape.extract::<PyRef<PyContour>>() {
                Ok(c) => c.pts().iter().filter(|p| p.on_curve).map(|p| (p.x, p.y)).collect(),
                Err(_) => shape.extract::<PyRef<PyLayer>>()?.items().iter().flat_map(|c| c.pts()).filter(|p| p.on_curve).map(|p| (p.x, p.y)).collect(),
            };
            let has_angle = num(2).is_some();
            (Nib::Polygonal { points: pts, angle: angle_at(2) }, if has_angle { 3 } else { 2 })
        }
        other => return Err(PyValueError::new_err(format!("Unknown stroke type {other}"))),
    };
    let word = |i: usize| args.get_item(i).ok().and_then(|a| a.extract::<String>().ok());
    let cap_name = get("cap").and_then(|v| v.extract::<String>().ok()).or_else(|| word(next));
    let join_name = get("join").and_then(|v| v.extract::<String>().ok()).or_else(|| word(next + 1));
    let cap = match cap_name.as_deref() {
        Some("butt") => StrokeCap::Butt,
        Some("round") => StrokeCap::Round,
        Some("square") => StrokeCap::Square,
        Some("nib") | None => StrokeCap::Nib,
        Some(other) => return Err(PyValueError::new_err(format!("Unknown cap {other}"))),
    };
    let join = match join_name.as_deref() {
        Some("miter") => StrokeJoin::Miter,
        Some("miterclip") => StrokeJoin::MiterClip,
        Some("round") => StrokeJoin::Round,
        Some("bevel") => StrokeJoin::Bevel,
        Some("arcs") => StrokeJoin::Arcs,
        Some("nib") | None => StrokeJoin::Nib,
        Some(other) => return Err(PyValueError::new_err(format!("Unknown join {other}"))),
    };
    let flag = |k: &str, d: bool| get(k).map_or(Ok(d), |v| v.is_truthy());
    let overlap = get("removeoverlap").and_then(|v| v.extract::<String>().ok());
    let opts = StrokeOptions {
        cap,
        join,
        join_limit: kwnum("joinlimit").unwrap_or(20.0),
        remove_internal: flag("removeinternal", false)?,
        remove_external: flag("removeexternal", false)?,
        remove_overlap: overlap.as_deref() != Some("none"),
        extrema: flag("extrema", true)?,
        simplify: flag("simplify", true)?,
        accuracy: kwnum("accuracy").unwrap_or(0.25),
    };
    Ok((nib, opts))
}
