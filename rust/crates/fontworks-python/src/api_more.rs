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
    /// NowakowskiSCAutoInstr with a context of its own; returns the glyph.
    fn autoInstr(slf: PyRef<'_, Self>) -> PyResult<PyRef<'_, Self>> {
        {
            let mut s = slf.f.lock().unwrap();
            let i = s.font.index_of(&slf.name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
            fontworks_core::splinesave::auto_instr_glyph(&mut s.font, i);
        }
        Ok(slf)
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
    /// PyFFFont_Build: FVBuildAccent on the selected encoding slots, which
    /// makes the glyph of a buildable empty slot.
    fn build(&self) {
        let mut s = self.f.lock().unwrap();
        let slots: Vec<(i64, Option<usize>, i64, String)> = crate::selected_slots(&s)
            .into_iter()
            .map(|(e, i)| match i {
                Some(i) => (e, Some(i), -1, String::new()),
                None => {
                    let (u, n) = fontworks_core::splineutil::fvcomposite::dummy_for_slot(&s.font, e);
                    (e, None, u, n)
                }
            })
            .collect();
        let crate::State { font, ref_cache, .. } = &mut *s;
        let made = fontworks_core::splineutil::fvcomposite::build_accent(font, &slots, false, ref_cache);
        // A glyph made in a selected slot is selected.
        let n = s.font.glyphs.len();
        s.selected.resize(n, false);
        made.into_iter().for_each(|(i, _)| s.selected[i] = true);
    }
    fn canonicalStart(&self) {
        self.each_selected(|_, g, q| splineutil::canonical_start(g, q));
    }
    fn intersect(&self) {
        self.each_selected(|_, g, q| fontworks_core::splineutil::splineoverlap::overlap(g, fontworks_core::splineutil::splineoverlap::Overlap::Intersect, q));
    }
    #[pyo3(signature = (*args, **kw))]
    fn stroke(&self, args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let si = stroke_args(args, kw)?;
        self.each_selected(|_, g, q| fontworks_core::splineutil::splinestroke::stroke_glyph(g, &si, q));
        Ok(())
    }
}

/// Stroke_Parse: FontForge's stroke arguments as a StrokeInfo.
pub(crate) fn stroke_args(args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<fontworks_core::splineutil::splinestroke::StrokeInfo> {
    use fontworks_core::splineutil::splinestroke::{nib_check, ArcLimit, Cap, Join, Rmov, StrokeInfo, StrokeType};
    use pyo3::exceptions::PyTypeError;
    if args.len() == 0 {
        return Err(PyTypeError::new_err("Expected a name of a pen type"));
    }
    let kind: String = args.get_item(0)?.extract()?;
    let mut si = StrokeInfo::default();
    const OPT: [&str; 11] = ["removeinternal", "removeexternal", "extrema", "simplify", "accuracy", "joinlimit", "extendcap", "jlrelative", "ecrelative", "removeoverlap", "arcsclip"];
    // PyArg_ParseTupleAndKeywords over `names` (positional or keyword,
    // `required` of them needed), then the keyword-only options when
    // `opts`. Codes: d number, s string, O object.
    let parse = |names: &[(&str, char)], required: usize, opts: bool| -> Option<Vec<Option<Bound<'_, PyAny>>>> {
        if args.len() > names.len() {
            return None;
        }
        let mut vals: Vec<Option<Bound<'_, PyAny>>> = vec![None; names.len() + if opts { OPT.len() } else { 0 }];
        for i in 0..args.len() {
            vals[i] = Some(args.get_item(i).ok()?);
        }
        if let Some(d) = kw {
            for (k, v) in d.iter() {
                let k: String = k.extract().ok()?;
                if let Some(i) = names.iter().position(|(n, _)| *n == k) {
                    if vals[i].is_some() {
                        return None;
                    }
                    vals[i] = Some(v);
                } else if let Some(i) = OPT.iter().position(|n| *n == k).filter(|_| opts) {
                    vals[names.len() + i] = Some(v);
                } else {
                    return None;
                }
            }
        }
        if vals.iter().take(required).any(|v| v.is_none()) {
            return None;
        }
        for (i, (_, code)) in names.iter().enumerate() {
            let Some(v) = &vals[i] else { continue };
            let ok = match code {
                'd' => v.extract::<f64>().is_ok(),
                's' => v.extract::<String>().is_ok(),
                _ => true,
            };
            if !ok {
                return None;
            }
        }
        if opts {
            for (i, n) in OPT.iter().enumerate() {
                let Some(v) = &vals[names.len() + i] else { continue };
                let ok = match *n {
                    "accuracy" | "joinlimit" | "extendcap" => v.extract::<f64>().is_ok(),
                    "removeoverlap" | "arcsclip" => v.extract::<String>().is_ok(),
                    _ => true,
                };
                if !ok {
                    return None;
                }
            }
        }
        Some(vals)
    };
    let f = |v: &Option<Bound<'_, PyAny>>| v.as_ref().and_then(|v| v.extract::<f64>().ok());
    let st = |v: &Option<Bound<'_, PyAny>>| v.as_ref().and_then(|v| v.extract::<String>().ok());
    let (mut cap, mut join, mut rostring, mut acstring) = ("nib".to_string(), "nib".to_string(), "layer".to_string(), "auto".to_string());
    let mut flagtuple: Option<Bound<'_, PyAny>> = None;
    let mut nib: Option<Bound<'_, PyAny>> = None;
    // The keyword options, where the new parameter set was used.
    let apply_opts = |si: &mut StrokeInfo, v: &[Option<Bound<'_, PyAny>>], ro: &mut String, ac: &mut String| -> PyResult<()> {
        let truth = |x: &Option<Bound<'_, PyAny>>, d: bool| x.as_ref().map_or(Ok(d), |x| x.is_truthy());
        si.removeinternal = truth(&v[0], si.removeinternal)?;
        si.removeexternal = truth(&v[1], si.removeexternal)?;
        si.extrema = truth(&v[2], si.extrema)?;
        si.simplify = truth(&v[3], si.simplify)?;
        if let Some(x) = f(&v[4]) {
            si.accuracy_target = x;
        }
        if let Some(x) = f(&v[5]) {
            si.joinlimit = x;
        }
        if let Some(x) = f(&v[6]) {
            si.extendcap = x;
        }
        si.jlrelative = truth(&v[7], si.jlrelative)?;
        si.ecrelative = truth(&v[8], si.ecrelative)?;
        if let Some(x) = st(&v[9]) {
            *ro = x;
        }
        if let Some(x) = st(&v[10]) {
            *ac = x;
        }
        Ok(())
    };
    let wrong = |k: &str| PyTypeError::new_err(format!("Wrong parameter set for '{k}' nib type"));
    match kind.as_str() {
        "circular" => {
            si.stroke_type = StrokeType::Round;
            let names = [("type", 's'), ("width", 'd'), ("cap", 's'), ("join", 's'), ("angle", 'd')];
            if let Some(v) = parse(&names, 2, true) {
                si.width = f(&v[1]).unwrap_or(0.0);
                if let Some(x) = st(&v[2]) {
                    cap = x;
                }
                if let Some(x) = st(&v[3]) {
                    join = x;
                }
                if let Some(x) = f(&v[4]) {
                    si.penangle = x;
                }
                apply_opts(&mut si, &v[5..], &mut rostring, &mut acstring)?;
            } else if let Some(v) = parse(&[("type", 's'), ("width", 'd'), ("cap", 's'), ("join", 's'), ("flags", 'O')], 2, false) {
                si.width = f(&v[1]).unwrap_or(0.0);
                if let Some(x) = st(&v[2]) {
                    cap = x;
                }
                if let Some(x) = st(&v[3]) {
                    join = x;
                }
                flagtuple = v[4].clone();
            } else {
                return Err(wrong("circular"));
            }
        }
        "eliptical" | "elliptical" => {
            si.stroke_type = StrokeType::Round;
            let names = [("type", 's'), ("width", 'd'), ("minorwidth", 'd'), ("angle", 'd'), ("cap", 's'), ("join", 's')];
            if let Some(v) = parse(&names, 3, true) {
                si.width = f(&v[1]).unwrap_or(0.0);
                si.height = f(&v[2]).unwrap_or(0.0);
                if let Some(x) = f(&v[3]) {
                    si.penangle = x;
                }
                if let Some(x) = st(&v[4]) {
                    cap = x;
                }
                if let Some(x) = st(&v[5]) {
                    join = x;
                }
                apply_opts(&mut si, &v[6..], &mut rostring, &mut acstring)?;
            } else if let Some(v) = parse(&[("type", 's'), ("width", 'd'), ("minorwidth", 'd'), ("angle", 'd'), ("cap", 's'), ("join", 's'), ("flags", 'O')], 4, false) {
                si.width = f(&v[1]).unwrap_or(0.0);
                si.height = f(&v[2]).unwrap_or(0.0);
                si.penangle = f(&v[3]).unwrap_or(0.0);
                if let Some(x) = st(&v[4]) {
                    cap = x;
                }
                if let Some(x) = st(&v[5]) {
                    join = x;
                }
                flagtuple = v[6].clone();
            } else {
                return Err(wrong("elliptical"));
            }
        }
        "calligraphic" | "rectangular" | "caligraphic" | "square" => {
            si.stroke_type = StrokeType::Calligraphic;
            let names = [("type", 's'), ("width", 'd'), ("height", 'd'), ("angle", 'd'), ("cap", 's'), ("join", 's')];
            if let Some(v) = parse(&names, 3, true) {
                si.width = f(&v[1]).unwrap_or(0.0);
                si.height = f(&v[2]).unwrap_or(0.0);
                if let Some(x) = f(&v[3]) {
                    si.penangle = x;
                }
                if let Some(x) = st(&v[4]) {
                    cap = x;
                }
                if let Some(x) = st(&v[5]) {
                    join = x;
                }
                apply_opts(&mut si, &v[6..], &mut rostring, &mut acstring)?;
            } else if let Some(v) = parse(&[("type", 's'), ("width", 'd'), ("height", 'd'), ("angle", 'd'), ("flags", 'O')], 4, false) {
                si.width = f(&v[1]).unwrap_or(0.0);
                si.height = f(&v[2]).unwrap_or(0.0);
                si.penangle = f(&v[3]).unwrap_or(0.0);
                flagtuple = v[4].clone();
            } else {
                return Err(wrong("calligraphic"));
            }
        }
        "convex" | "poly" | "polygonal" => {
            si.stroke_type = StrokeType::Nib;
            let names = [("type", 's'), ("contour", 'O'), ("angle", 'd'), ("cap", 's'), ("join", 's')];
            if let Some(v) = parse(&names, 2, true) {
                nib = v[1].clone();
                if let Some(x) = f(&v[2]) {
                    si.penangle = x;
                }
                if let Some(x) = st(&v[3]) {
                    cap = x;
                }
                if let Some(x) = st(&v[4]) {
                    join = x;
                }
                apply_opts(&mut si, &v[5..], &mut rostring, &mut acstring)?;
            } else if let Some(v) = parse(&[("type", 's'), ("contour", 'O'), ("flags", 'O')], 2, false) {
                nib = v[1].clone();
                flagtuple = v[2].clone();
            } else {
                return Err(wrong("convex"));
            }
        }
        _ => return Err(PyTypeError::new_err("Unrecognized stroke type")),
    }
    if si.stroke_type == StrokeType::Nib {
        let nib = nib.expect("a nib argument");
        let contours: Vec<fontworks_core::Contour> = if let Ok(c) = nib.extract::<PyRef<PyContour>>() {
            if c.points.is_empty() {
                return Err(pyo3::exceptions::PyAttributeError::new_err("Empty Contour"));
            }
            vec![c.to_core()]
        } else if let Ok(l) = nib.extract::<PyRef<PyLayer>>() {
            if l.contours.is_empty() {
                return Err(pyo3::exceptions::PyAttributeError::new_err("Empty Layer"));
            }
            l.to_core()
        } else if let Ok(tok) = nib.extract::<String>() {
            if !matches!(tok.as_str(), "default" | "freehand" | "ui") {
                return Err(PyTypeError::new_err("Unrecognized convex nib context name"));
            }
            let got = if tok == "default" { fontworks_core::splineutil::splinestroke::get_convex() } else { None };
            got.ok_or_else(|| PyTypeError::new_err("Nib context empty (never initialized?)"))?
        } else {
            return Err(PyTypeError::new_err("Second argument must be a (fontforge) Contour or Layer or a nib context identifier string"));
        };
        nib_check(&contours).map_err(|e| PyValueError::new_err(e.message()))?;
        si.nib = Some(contours);
    } else if si.width <= 0.0 || si.height < 0.0 {
        return Err(PyValueError::new_err("Stroke dimensions must be positive"));
    }
    si.cap = match cap.as_str() {
        "nib" => Cap::Nib,
        "butt" => Cap::Butt,
        "round" => Cap::Round,
        "square" => {
            if si.extendcap != 0.0 {
                si.extendcap = 0.5;
            }
            Cap::Butt
        }
        other => return Err(PyValueError::new_err(format!("Unknown linecap type \"{other}\""))),
    };
    si.join = match join.as_str() {
        "nib" => Join::Nib,
        "miter" => Join::Miter,
        "miterclip" => Join::MiterClip,
        "round" => Join::Round,
        "bevel" => Join::Bevel,
        "arcs" => Join::Arcs,
        other => return Err(PyValueError::new_err(format!("Unknown linejoin type \"{other}\""))),
    };
    si.rmov = match rostring.as_str() {
        "layer" => Rmov::Layer,
        "contour" => Rmov::Contour,
        "none" => Rmov::None,
        other => return Err(PyValueError::new_err(format!("Unknown removeoverlap type \"{other}\""))),
    };
    si.al = match acstring.as_str() {
        "svg2" => ArcLimit::Svg2,
        "ratio" => ArcLimit::Ratio,
        "auto" => ArcLimit::Auto,
        other => return Err(PyValueError::new_err(format!("Unknown arcsclip type \"{other}\""))),
    };
    if let Some(t) = flagtuple {
        let mut flags = 0;
        for x in t.try_iter()? {
            let name: String = x?.extract()?;
            flags |= match name.as_str() {
                "removeinternal" => 1,
                "removeexternal" => 2,
                "cleanup" => 4,
                other => return Err(PyValueError::new_err(format!("Unknown stroke flag \"{other}\""))),
            };
        }
        si.removeinternal = flags & 1 != 0;
        si.removeexternal = flags & 2 != 0;
        si.simplify = flags & 4 != 0;
    }
    Ok(si)
}
