#![allow(non_snake_case, dropping_copy_types, private_interfaces)]
//! FontForge's Python API (`import fontforge`, `import psMat`) over the
//! Fontworks core, after python.cpp. `font` and `glyph` objects refer to a
//! shared open font; `layer`, `contour` and `point` are values, as in
//! FontForge, so a changed layer is assigned back (`g.foreground = l`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fontworks_core::outline::{Contour, Point, PointType};
use fontworks_core::{Font, Glyph};
use pyo3::exceptions::{PyIndexError, PyKeyError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyDict, PyList, PyString, PyTuple};

fn err(e: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// An open font, its selection, and what the Python API keeps beside it.
struct State {
    font: Font,
    selected: Vec<bool>,
    /// `font.temporary`, `font.persistent` and `font.userdata`.
    objects: std::collections::HashMap<String, Py<PyAny>>,
    /// The same per glyph: (glyph, attribute).
    glyph_objects: std::collections::HashMap<(String, String), Py<PyAny>>,
    /// `glyph.preserveLayerAsUndo` snapshots: (glyph, layer) to outlines.
    undo: std::collections::HashMap<(String, i64), Vec<Vec<Contour>>>,
    active_layer: i64,
    cid_subfont: usize,
    /// Made with `fontforge.font()`, not opened.
    new: bool,
}

type Shared = Arc<Mutex<State>>;

fn quadratic(f: &Font) -> bool {
    f.format == fontworks_core::Format::TrueType || f.glyphs.iter().any(fontworks_core::edit::is_quadratic)
}

// ---------------------------------------------------------------- points

#[pyclass(name = "point", module = "fontforge", from_py_object)]
#[derive(Clone)]
struct PyPoint {
    #[pyo3(get, set)]
    x: f64,
    #[pyo3(get, set)]
    y: f64,
    #[pyo3(get, set)]
    on_curve: bool,
    #[pyo3(get, set)]
    selected: bool,
    #[pyo3(get, set)]
    name: Option<String>,
    /// FontForge's point type: 0 corner, 1 curve, 2 hv curve, 3 tangent.
    #[pyo3(get, set, name = "type")]
    kind: i64,
    #[pyo3(get, set)]
    interpolated: bool,
}

#[pymethods]
impl PyPoint {
    #[new]
    #[pyo3(signature = (x = 0.0, y = 0.0, on_curve = true, kind = 0, selected = false))]
    fn new(x: f64, y: f64, on_curve: bool, kind: i64, selected: bool) -> Self {
        PyPoint { x, y, on_curve, selected, name: None, kind, interpolated: false }
    }
    fn transform(&mut self, m: (f64, f64, f64, f64, f64, f64)) {
        let (x, y) = (self.x, self.y);
        self.x = m.0 * x + m.2 * y + m.4;
        self.y = m.1 * x + m.3 * y + m.5;
    }
    fn dup(&self) -> Self {
        self.clone()
    }
    fn __repr__(&self) -> String {
        format!("<fontforge.point ({},{}) {}>", self.x, self.y, if self.on_curve { "on" } else { "off" })
    }
}

// --------------------------------------------------------------- contours

#[pyclass(name = "contour", module = "fontforge", from_py_object)]
#[derive(Clone, Default)]
struct PyContour {
    points: Vec<PyPoint>,
    #[pyo3(get, set)]
    closed: bool,
    #[pyo3(get, set)]
    is_quadratic: bool,
    #[pyo3(get, set)]
    name: Option<String>,
}

impl PyContour {
    fn from_core(c: &Contour, quadratic: bool) -> Self {
        // FontForge lists a closed contour from an on-curve start point.
        let mut pts = c.points.clone();
        if let Some(i) = pts.iter().position(|p| p.typ != PointType::OffCurve) {
            pts.rotate_left(i);
        }
        PyContour {
            points: pts.iter().map(|p| PyPoint { x: p.x as f64, y: p.y as f64, on_curve: p.typ != PointType::OffCurve, selected: false, name: None, kind: p.smooth as i64, interpolated: false }).collect(),
            closed: c.is_closed(),
            is_quadratic: quadratic,
            name: None,
        }
    }
    fn to_core(&self) -> Contour {
        let n = self.points.len();
        let points = self
            .points
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let typ = if !p.on_curve {
                    PointType::OffCurve
                } else if !self.closed && i == 0 {
                    PointType::Move
                } else {
                    // The kind of segment that ends here: off-curve points before it.
                    let prev = self.points[(i + n - 1) % n].on_curve;
                    if prev { PointType::Line } else if self.is_quadratic { PointType::QCurve } else { PointType::Curve }
                };
                Point { x: p.x as f32, y: p.y as f32, typ, smooth: false }
            })
            .collect();
        let mut c = Contour { points };
        fontworks_core::outline::infer_smooth(&mut c);
        c
    }
}

#[pymethods]
impl PyContour {
    #[new]
    #[pyo3(signature = (is_quadratic = false))]
    fn new(is_quadratic: bool) -> Self {
        PyContour { is_quadratic, ..Default::default() }
    }
    fn __len__(&self) -> usize {
        self.points.len()
    }
    fn __getitem__(&self, i: isize) -> PyResult<PyPoint> {
        let n = self.points.len() as isize;
        let i = if i < 0 { i + n } else { i };
        self.points.get(i as usize).cloned().ok_or_else(|| PyIndexError::new_err("point index out of range"))
    }
    fn __setitem__(&mut self, i: usize, p: PyPoint) -> PyResult<()> {
        *self.points.get_mut(i).ok_or_else(|| PyIndexError::new_err("point index out of range"))? = p;
        Ok(())
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let list = pyo3::types::PyList::new(py, self.points.iter().map(|p| Py::new(py, p.clone())).collect::<PyResult<Vec<_>>>()?)?;
        Ok(list.call_method0("__iter__")?.unbind())
    }
    fn __iadd__(&mut self, p: PyPoint) {
        self.points.push(p);
    }
    fn moveTo(&mut self, x: f64, y: f64) {
        self.points = vec![PyPoint::new(x, y, true, 0, false)];
    }
    fn lineTo(&mut self, x: f64, y: f64) {
        self.points.push(PyPoint::new(x, y, true, 0, false));
    }
    fn cubicTo(&mut self, a: (f64, f64), b: (f64, f64), c: (f64, f64)) {
        self.points.push(PyPoint::new(a.0, a.1, false, 0, false));
        self.points.push(PyPoint::new(b.0, b.1, false, 0, false));
        self.points.push(PyPoint::new(c.0, c.1, true, 0, false));
    }
    fn quadraticTo(&mut self, a: (f64, f64), b: (f64, f64)) {
        self.points.push(PyPoint::new(a.0, a.1, false, 0, false));
        self.points.push(PyPoint::new(b.0, b.1, true, 0, false));
    }
    fn insertPoint(&mut self, p: PyPoint, at: usize) {
        self.points.insert(at.min(self.points.len()), p);
    }
    fn reverseDirection(&mut self) {
        self.points.reverse();
        if let Some(i) = self.points.iter().position(|p| p.on_curve) {
            self.points.rotate_left(i);
        }
    }
    fn isClockwise(&self) -> bool {
        let n = self.points.len();
        (0..n).map(|i| self.points[i].x * self.points[(i + 1) % n].y - self.points[(i + 1) % n].x * self.points[i].y).sum::<f64>() < 0.0
    }
    fn boundingBox(&self) -> (f64, f64, f64, f64) {
        self.points.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| (b.0.min(p.x), b.1.min(p.y), b.2.max(p.x), b.3.max(p.y)))
    }
    fn transform(&mut self, m: (f64, f64, f64, f64, f64, f64)) {
        self.points.iter_mut().for_each(|p| p.transform(m));
    }
    fn dup(&self) -> Self {
        self.clone()
    }
    fn __repr__(&self) -> String {
        format!("<fontforge.contour {} points{}>", self.points.len(), if self.closed { ", closed" } else { "" })
    }
}

// ----------------------------------------------------------------- layers

#[pyclass(name = "layer", module = "fontforge", from_py_object)]
#[derive(Clone, Default)]
struct PyLayer {
    contours: Vec<PyContour>,
    #[pyo3(get, set)]
    is_quadratic: bool,
}

impl PyLayer {
    fn from_core(cs: &[Contour], quadratic: bool) -> Self {
        PyLayer { contours: cs.iter().map(|c| PyContour::from_core(c, quadratic)).collect(), is_quadratic: quadratic }
    }
    fn to_core(&self) -> Vec<Contour> {
        self.contours.iter().map(PyContour::to_core).collect()
    }
    /// Runs a core operation on the layer as a glyph.
    fn with(&mut self, f: impl FnOnce(&mut Glyph, bool)) {
        let mut g = Glyph { contours: self.to_core(), ..Default::default() };
        f(&mut g, self.is_quadratic);
        *self = PyLayer::from_core(&g.contours, self.is_quadratic);
    }
}

#[pymethods]
impl PyLayer {
    #[new]
    fn new() -> Self {
        PyLayer::default()
    }
    fn __len__(&self) -> usize {
        self.contours.len()
    }
    fn __getitem__(&self, i: usize) -> PyResult<PyContour> {
        self.contours.get(i).cloned().ok_or_else(|| PyIndexError::new_err("contour index out of range"))
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let list = pyo3::types::PyList::new(py, self.contours.iter().map(|c| Py::new(py, c.clone())).collect::<PyResult<Vec<_>>>()?)?;
        Ok(list.call_method0("__iter__")?.unbind())
    }
    fn __iadd__(&mut self, c: PyContour) {
        self.contours.push(c);
    }
    fn boundingBox(&self) -> (f64, f64, f64, f64) {
        self.contours.iter().map(|c| c.boundingBox()).fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, c| (b.0.min(c.0), b.1.min(c.1), b.2.max(c.2), b.3.max(c.3)))
    }
    fn transform(&mut self, m: (f64, f64, f64, f64, f64, f64)) {
        self.contours.iter_mut().for_each(|c| c.transform(m));
    }
    fn removeOverlap(&mut self) {
        self.with(|g, q| drop(fontworks_core::ops::remove_overlap(g, q)));
    }
    fn simplify(&mut self) {
        self.with(|g, _| drop(fontworks_core::ops::simplify(g)));
    }
    fn round(&mut self) {
        self.with(|g, _| fontworks_core::ops::round(g));
    }
    fn addExtrema(&mut self) {
        self.with(|g, _| drop(fontworks_core::ops::add_extrema(g)));
    }
    fn correctDirection(&mut self) {
        self.with(fontworks_core::ops::correct_direction);
    }
    fn stroke(&mut self, _kind: &str, width: f64) {
        self.with(|g, q| drop(fontworks_core::ops::expand_stroke(g, width as f32, q)));
    }
    fn dup(&self) -> Self {
        self.clone()
    }
}

// ----------------------------------------------------------------- glyphs

#[pyclass(name = "glyph", module = "fontforge")]
struct PyGlyph {
    f: Shared,
    name: String,
}

impl PyGlyph {
    fn with<R>(&self, f: impl FnOnce(&mut Font, usize) -> R) -> PyResult<R> {
        let mut s = self.f.lock().unwrap();
        let i = s.font.index_of(&self.name).ok_or_else(|| PyKeyError::new_err(format!("no glyph {}", self.name)))?;
        let r = f(&mut s.font, i);
        Ok(r)
    }
    fn edit(&self, f: impl FnOnce(&Font, &mut Glyph, bool)) -> PyResult<()> {
        self.with(|font, i| {
            let snapshot = font.clone();
            let q = quadratic(font);
            f(&snapshot, &mut font.glyphs[i], q);
            font.glyphs[i].edited = true;
        })
    }
}

#[pymethods]
impl PyGlyph {
    #[getter]
    fn glyphname(&self) -> String {
        self.name.clone()
    }
    #[setter]
    fn set_glyphname(&mut self, new: String) -> PyResult<()> {
        let old = self.name.clone();
        self.f.lock().unwrap().font.rename_glyph(&old, &new).map_err(err)?;
        self.name = new;
        Ok(())
    }
    #[getter]
    fn unicode(&self) -> PyResult<i64> {
        self.with(|f, i| f.glyphs[i].unicode().map_or(-1, |c| c as i64))
    }
    #[setter]
    fn set_unicode(&self, u: i64) -> PyResult<()> {
        self.edit(|_, g, _| g.unicodes = char::from_u32(u as u32).filter(|_| u >= 0).into_iter().collect())?;
        self.with(|f, _| f.reindex())
    }
    #[getter]
    fn width(&self) -> PyResult<f64> {
        self.with(|f, i| f.glyphs[i].advance as f64)
    }
    #[setter]
    fn set_width(&self, w: f64) -> PyResult<()> {
        self.edit(|_, g, _| g.advance = w as f32)
    }
    #[getter]
    fn vwidth(&self) -> PyResult<f64> {
        self.with(|f, i| f.glyphs[i].height.unwrap_or(f.metrics.units_per_em) as f64)
    }
    #[setter]
    fn set_vwidth(&self, h: f64) -> PyResult<()> {
        self.edit(|_, g, _| g.height = Some(h as f32))
    }
    #[getter]
    fn left_side_bearing(&self) -> PyResult<f64> {
        self.with(|f, i| f.bounds(i).map_or(0.0, |b| b.0 as f64))
    }
    #[setter]
    fn set_left_side_bearing(&self, v: f64) -> PyResult<()> {
        self.edit(|f, g, _| {
            let lsb = f.index_of(&g.name).and_then(|i| f.bounds(i)).map_or(0.0, |b| b.0);
            let d = v as f32 - lsb;
            fontworks_core::ops::transform(g, [1.0, 0.0, 0.0, 1.0, d, 0.0]);
            g.advance += d;
        })
    }
    #[getter]
    fn right_side_bearing(&self) -> PyResult<f64> {
        self.with(|f, i| f.bounds(i).map_or(f.glyphs[i].advance as f64, |b| (f.glyphs[i].advance - b.2) as f64))
    }
    #[setter]
    fn set_right_side_bearing(&self, v: f64) -> PyResult<()> {
        self.edit(|f, g, _| {
            let right = f.index_of(&g.name).and_then(|i| f.bounds(i)).map_or(0.0, |b| b.2);
            g.advance = right + v as f32;
        })
    }
    #[getter]
    fn foreground(&self) -> PyResult<PyLayer> {
        self.with(|f, i| PyLayer::from_core(&f.glyphs[i].contours, quadratic(f)))
    }
    #[setter]
    fn set_foreground(&self, l: PyLayer) -> PyResult<()> {
        self.edit(|_, g, _| g.contours = l.to_core())
    }
    #[getter]
    fn background(&self) -> PyResult<PyLayer> {
        self.with(|f, i| PyLayer::from_core(&f.glyphs[i].background, quadratic(f)))
    }
    #[setter]
    fn set_background(&self, l: PyLayer) -> PyResult<()> {
        self.edit(|_, g, _| g.background = l.to_core())
    }
    #[getter]
    fn layer_cnt(&self) -> PyResult<usize> {
        self.with(|f, i| 2 + f.glyphs[i].layers.len())
    }
    #[getter]
    fn references(&self) -> PyResult<Vec<(String, (f64, f64, f64, f64, f64, f64))>> {
        self.with(|f, i| f.glyphs[i].components.iter().map(|c| (c.base.clone(), {
            let t = c.transform.map(|v| v as f64);
            (t[0], t[1], t[2], t[3], t[4], t[5])
        })).collect())
    }
    #[setter]
    fn set_references(&self, refs: Vec<(String, (f64, f64, f64, f64, f64, f64))>) -> PyResult<()> {
        self.edit(|_, g, _| {
            g.components = refs.iter().map(|(b, m)| fontworks_core::Component { base: b.clone(), transform: [m.0, m.1, m.2, m.3, m.4, m.5].map(|v| v as f32) }).collect()
        })
    }
    #[pyo3(signature = (name, matrix = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)))]
    fn addReference(&self, name: String, matrix: (f64, f64, f64, f64, f64, f64)) -> PyResult<()> {
        self.edit(|_, g, _| g.components.push(fontworks_core::Component { base: name, transform: [matrix.0, matrix.1, matrix.2, matrix.3, matrix.4, matrix.5].map(|v| v as f32) }))
    }
    #[getter]
    fn anchorPoints(&self) -> PyResult<Vec<(String, String, f64, f64)>> {
        self.with(|f, i| f.glyphs[i].anchors.iter().map(|a| (a.name.trim_start_matches('_').to_string(), if a.name.starts_with('_') { "mark" } else { "base" }.to_string(), a.x as f64, a.y as f64)).collect())
    }
    fn addAnchorPoint(&self, class: String, kind: String, x: f64, y: f64) -> PyResult<()> {
        self.edit(|_, g, _| g.anchors.push(fontworks_core::Anchor { name: if kind == "mark" { format!("_{class}") } else { class }, x: x as f32, y: y as f32 }))
    }
    #[getter]
    fn hhints(&self) -> PyResult<Vec<(f64, f64)>> {
        self.with(|f, i| f.glyphs[i].stems.h.iter().map(|(a, w)| (*a as f64, *w as f64)).collect())
    }
    #[getter]
    fn vhints(&self) -> PyResult<Vec<(f64, f64)>> {
        self.with(|f, i| f.glyphs[i].stems.v.iter().map(|(a, w)| (*a as f64, *w as f64)).collect())
    }
    #[setter]
    fn set_hhints(&self, h: Vec<(f64, f64)>) -> PyResult<()> {
        self.edit(|_, g, _| g.stems.h = h.iter().map(|(a, w)| (*a as f32, *w as f32)).collect())
    }
    #[setter]
    fn set_vhints(&self, v: Vec<(f64, f64)>) -> PyResult<()> {
        self.edit(|_, g, _| g.stems.v = v.iter().map(|(a, w)| (*a as f32, *w as f32)).collect())
    }
    #[getter]
    fn ttinstrs(&self) -> PyResult<Vec<u8>> {
        self.with(|f, i| fontworks_core::hinting::glyph_program(f, i))
    }
    #[setter]
    fn set_ttinstrs(&self, code: Vec<u8>) -> PyResult<()> {
        self.edit(|_, g, _| g.instructions = Some(code))
    }
    #[getter]
    fn color(&self) -> PyResult<i64> {
        self.with(|f, i| {
            f.glyphs[i].mark.as_deref().map_or(-1, |m| {
                let v: Vec<f64> = m.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                v.iter().take(3).fold(0i64, |acc, c| acc << 8 | (c * 255.0).round() as i64)
            })
        })
    }
    #[setter]
    fn set_color(&self, c: i64) -> PyResult<()> {
        self.edit(|_, g, _| g.mark = (c >= 0).then(|| format!("{},{},{},1", ((c >> 16) & 255) as f64 / 255.0, ((c >> 8) & 255) as f64 / 255.0, (c & 255) as f64 / 255.0)))
    }
    #[getter]
    fn changed(&self) -> PyResult<bool> {
        self.with(|f, i| f.glyphs[i].edited)
    }
    #[setter]
    fn set_changed(&self, v: bool) -> PyResult<()> {
        self.with(|f, i| f.glyphs[i].edited = v)
    }
    #[getter]
    fn encoding(&self) -> PyResult<usize> {
        self.with(|_, i| i)
    }
    #[getter]
    fn originalgid(&self) -> PyResult<usize> {
        self.with(|_, i| i)
    }
    #[getter]
    fn font(&self) -> PyFont {
        PyFont { f: self.f.clone() }
    }
    fn boundingBox(&self) -> PyResult<(f64, f64, f64, f64)> {
        self.with(|f, i| f.bounds(i).map_or((0.0, 0.0, 0.0, 0.0), |b| (b.0 as f64, b.1 as f64, b.2 as f64, b.3 as f64)))
    }
    #[pyo3(signature = (matrix, flags = None))]
    fn transform(&self, matrix: (f64, f64, f64, f64, f64, f64), flags: Option<Bound<'_, PyAny>>) -> PyResult<()> {
        let _ = flags;
        self.edit(|_, g, _| fontworks_core::ops::transform(g, [matrix.0, matrix.1, matrix.2, matrix.3, matrix.4, matrix.5].map(|v| v as f32)))
    }
    fn removeOverlap(&self) -> PyResult<()> {
        self.edit(|_, g, q| drop(fontworks_core::ops::remove_overlap(g, q)))
    }
    fn intersect(&self) -> PyResult<()> {
        self.edit(|_, g, q| drop(fontworks_core::ops::intersect(g, q)))
    }
    #[pyo3(signature = (*args))]
    fn simplify(&self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = args;
        self.edit(|_, g, _| drop(fontworks_core::ops::simplify(g)))
    }
    #[pyo3(signature = (factor = None))]
    fn round(&self, factor: Option<f64>) -> PyResult<()> {
        let _ = factor;
        self.edit(|_, g, _| fontworks_core::ops::round(g))
    }
    #[pyo3(signature = (*args))]
    fn addExtrema(&self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = args;
        self.edit(|_, g, _| drop(fontworks_core::ops::add_extrema(g)))
    }
    fn correctDirection(&self) -> PyResult<()> {
        self.edit(|_, g, q| fontworks_core::ops::correct_direction(g, q))
    }
    fn canonicalStart(&self) -> PyResult<()> {
        self.edit(|_, g, _| fontworks_core::ops::canonical_start(g))
    }
    fn autoHint(&self) -> PyResult<()> {
        self.with(|f, i| {
            let outline = f.outline(i);
            f.glyphs[i].stems = fontworks_core::pshints::autohint(&outline, f.metrics.units_per_em);
        })
    }
    fn autoTrace(&self) -> PyResult<()> {
        let r = self.with(|f, i| {
            let q = quadratic(f);
            let g = &mut f.glyphs[i];
            g.image.as_ref().map(|img| fontworks_core::autotrace::trace(img, q)).transpose().map(|c| {
                if let Some(c) = c {
                    g.contours.extend(c);
                }
            })
        })?;
        r.map_err(err)
    }
    #[pyo3(signature = (kind, width, *args))]
    fn stroke(&self, kind: &str, width: f64, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = (kind, args);
        self.edit(|_, g, q| drop(fontworks_core::ops::expand_stroke(g, width as f32, q)))
    }
    fn unlinkRef(&self) -> PyResult<()> {
        self.edit(|f, g, _| fontworks_core::ops::decompose(f, g))
    }
    fn build(&self) -> PyResult<()> {
        let built = self.with(|f, i| fontworks_core::ops::build_composite(f, &f.glyphs[i].name.clone()))?;
        if let Some(b) = built {
            self.edit(|_, g, _| (g.contours, g.components, g.advance) = (b.contours, b.components, b.advance))?;
        }
        Ok(())
    }
    fn clear(&self) -> PyResult<()> {
        self.edit(|_, g, _| {
            g.contours.clear();
            g.components.clear();
        })
    }
    fn isWorthOutputting(&self) -> PyResult<bool> {
        self.with(|f, i| !f.glyphs[i].contours.is_empty() || !f.glyphs[i].components.is_empty() || f.glyphs[i].advance != 0.0)
    }
    #[pyo3(name = "import")]
    fn import_(&self, file: PathBuf) -> PyResult<()> {
        let r = self.with(|f, i| fontworks_core::autotrace::import(f, &file).map(|img| f.glyphs[i].image = Some(img)))?;
        r.map_err(err)
    }
    #[pyo3(signature = (file, *args))]
    fn export(&self, file: PathBuf, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = args;
        let one = self.with(|f, i| {
            let mut one = f.clone();
            one.glyphs = vec![f.glyphs[i].clone()];
            one.reindex();
            one
        })?;
        std::fs::write(&file, fontworks_core::svgfont::save(&one)).map_err(err)
    }
    /// Draws the glyph to a FontTools-style pen.
    fn draw(&self, pen: &Bound<'_, PyAny>) -> PyResult<()> {
        let (outline, comps) = self.with(|f, i| (f.glyphs[i].contours.iter().flat_map(|c| c.path()).collect::<Vec<_>>(), f.glyphs[i].components.clone()))?;
        for e in outline {
            use fontworks_core::PathEl::*;
            match e {
                MoveTo(x, y) => pen.call_method1("moveTo", ((x, y),))?,
                LineTo(x, y) => pen.call_method1("lineTo", ((x, y),))?,
                QuadTo(a, b, x, y) => pen.call_method1("qCurveTo", ((a, b), (x, y)))?,
                CubicTo(a, b, c, d, x, y) => pen.call_method1("curveTo", ((a, b), (c, d), (x, y)))?,
                Close => pen.call_method0("closePath")?,
            };
        }
        for c in comps {
            let t = c.transform;
            pen.call_method1("addComponent", (c.base, (t[0], t[1], t[2], t[3], t[4], t[5])))?;
        }
        Ok(())
    }
    /// A pen that replaces the outline as it draws.
    #[pyo3(signature = (replace = true))]
    fn glyphPen(&self, replace: bool) -> PyResult<PyPen> {
        if replace {
            self.clear()?;
        }
        Ok(PyPen { f: self.f.clone(), name: self.name.clone(), current: Vec::new(), quadratic: false })
    }
    fn __repr__(&self) -> String {
        format!("<fontforge.glyph {}>", self.name)
    }
}

/// The pen `glyph.glyphPen()` returns.
#[pyclass(name = "glyphPen", module = "fontforge")]
struct PyPen {
    f: Shared,
    name: String,
    current: Vec<Point>,
    quadratic: bool,
}

impl PyPen {
    fn finish(&mut self, closed: bool) {
        let mut pts = std::mem::take(&mut self.current);
        if pts.len() < 2 {
            return;
        }
        if closed {
            let last = pts[pts.len() - 1];
            if (pts[0].x - last.x).abs() < 1e-4 && (pts[0].y - last.y).abs() < 1e-4 {
                pts.pop();
                pts[0].typ = last.typ;
            } else {
                pts[0].typ = PointType::Line;
            }
        }
        let mut s = self.f.lock().unwrap();
        if let Some(i) = s.font.index_of(&self.name) {
            s.font.glyphs[i].contours.push(Contour { points: pts });
            s.font.glyphs[i].edited = true;
        }
    }
}

#[pymethods]
impl PyPen {
    fn moveTo(&mut self, p: (f64, f64)) {
        self.finish(false);
        self.current.push(Point { x: p.0 as f32, y: p.1 as f32, typ: PointType::Move, smooth: false });
    }
    fn lineTo(&mut self, p: (f64, f64)) {
        self.current.push(Point { x: p.0 as f32, y: p.1 as f32, typ: PointType::Line, smooth: false });
    }
    #[pyo3(signature = (*pts))]
    fn curveTo(&mut self, pts: Vec<(f64, f64)>) {
        let n = pts.len();
        pts.iter().enumerate().for_each(|(i, p)| self.current.push(Point { x: p.0 as f32, y: p.1 as f32, typ: if i + 1 == n { PointType::Curve } else { PointType::OffCurve }, smooth: false }));
    }
    #[pyo3(signature = (*pts))]
    fn qCurveTo(&mut self, pts: Vec<Option<(f64, f64)>>) {
        self.quadratic = true;
        let n = pts.len();
        pts.iter().flatten().enumerate().for_each(|(i, p)| self.current.push(Point { x: p.0 as f32, y: p.1 as f32, typ: if i + 1 == n { PointType::QCurve } else { PointType::OffCurve }, smooth: false }));
    }
    fn closePath(&mut self) {
        self.finish(true);
    }
    fn endPath(&mut self) {
        self.finish(false);
    }
    fn addComponent(&mut self, name: String, m: (f64, f64, f64, f64, f64, f64)) {
        let mut s = self.f.lock().unwrap();
        if let Some(i) = s.font.index_of(&self.name) {
            s.font.glyphs[i].components.push(fontworks_core::Component { base: name, transform: [m.0, m.1, m.2, m.3, m.4, m.5].map(|v| v as f32) });
        }
    }
}

// ------------------------------------------------------------------ fonts

#[pyclass(name = "font", module = "fontforge")]
struct PyFont {
    f: Shared,
}

fn shared(font: Font) -> Shared {
    let n = font.glyphs.len();
    let f = Arc::new(Mutex::new(State { font, selected: vec![false; n], objects: Default::default(), glyph_objects: Default::default(), undo: Default::default(), active_layer: 1, cid_subfont: 0, new: false }));
    api_module::register(&f);
    f
}

impl PyFont {
    fn glyph(&self, key: &Bound<'_, PyAny>) -> PyResult<PyGlyph> {
        let s = self.f.lock().unwrap();
        let i = if let Ok(name) = key.extract::<String>() {
            s.font.index_of(&name)
        } else {
            key.extract::<u32>().ok().and_then(char::from_u32).and_then(|c| s.font.index_of_char(c))
        };
        let i = i.ok_or_else(|| PyKeyError::new_err(format!("no glyph {key}")))?;
        Ok(PyGlyph { f: self.f.clone(), name: s.font.glyphs[i].name.clone() })
    }
    fn each_selected(&self, op: impl Fn(&Font, &mut Glyph, bool)) {
        let mut s = self.f.lock().unwrap();
        let snapshot = s.font.clone();
        let q = quadratic(&snapshot);
        let any = s.selected.iter().any(|b| *b);
        // FontForge applies font-level operations to the selection, or to
        // every glyph when nothing is selected.
        let targets: Vec<usize> = (0..s.font.glyphs.len()).filter(|&i| !any || s.selected[i]).collect();
        targets.into_iter().for_each(|i| {
            op(&snapshot, &mut s.font.glyphs[i], q);
            s.font.glyphs[i].edited = true;
        });
    }
}

#[pymethods]
impl PyFont {
    #[new]
    fn new() -> Self {
        let f = shared(Font::blank(PathBuf::from("Untitled1.sfd")));
        f.lock().unwrap().new = true;
        PyFont { f }
    }
    #[getter]
    fn fontname(&self) -> String {
        self.f.lock().unwrap().font.info.postscript_name.clone()
    }
    #[setter]
    fn set_fontname(&self, v: String) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.postscript_name = v;
        s.font.set_info(info);
    }
    #[getter]
    fn familyname(&self) -> String {
        self.f.lock().unwrap().font.info.family.clone()
    }
    #[setter]
    fn set_familyname(&self, v: String) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.family = v;
        s.font.set_info(info);
    }
    #[getter]
    fn weight(&self) -> String {
        self.f.lock().unwrap().font.info.style.clone()
    }
    #[setter]
    fn set_weight(&self, v: String) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.style = v;
        s.font.set_info(info);
    }
    #[getter]
    fn copyright(&self) -> String {
        self.f.lock().unwrap().font.info.copyright.clone()
    }
    #[setter]
    fn set_copyright(&self, v: String) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.copyright = v;
        s.font.set_info(info);
    }
    #[getter]
    fn version(&self) -> String {
        self.f.lock().unwrap().font.info.version.clone()
    }
    #[setter]
    fn set_version(&self, v: String) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.version = v;
        s.font.set_info(info);
    }
    #[getter]
    fn italicangle(&self) -> f64 {
        self.f.lock().unwrap().font.info.italic_angle as f64
    }
    #[setter]
    fn set_italicangle(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.italic_angle = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn capHeight(&self) -> f64 {
        self.f.lock().unwrap().font.info.cap_height as f64
    }
    #[setter]
    fn set_capHeight(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.cap_height = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn xHeight(&self) -> f64 {
        self.f.lock().unwrap().font.info.x_height as f64
    }
    #[setter]
    fn set_xHeight(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.x_height = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn os2_weight(&self) -> f64 {
        self.f.lock().unwrap().font.info.weight_class as f64
    }
    #[setter]
    fn set_os2_weight(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.weight_class = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn os2_typoascent(&self) -> f64 {
        self.f.lock().unwrap().font.info.typo_ascender as f64
    }
    #[setter]
    fn set_os2_typoascent(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.typo_ascender = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn os2_typodescent(&self) -> f64 {
        self.f.lock().unwrap().font.info.typo_descender as f64
    }
    #[setter]
    fn set_os2_typodescent(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.typo_descender = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn os2_typolinegap(&self) -> f64 {
        self.f.lock().unwrap().font.info.typo_line_gap as f64
    }
    #[setter]
    fn set_os2_typolinegap(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.typo_line_gap = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn os2_winascent(&self) -> f64 {
        self.f.lock().unwrap().font.info.win_ascent as f64
    }
    #[setter]
    fn set_os2_winascent(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.win_ascent = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn os2_windescent(&self) -> f64 {
        self.f.lock().unwrap().font.info.win_descent as f64
    }
    #[setter]
    fn set_os2_windescent(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.win_descent = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn hhea_ascent(&self) -> f64 {
        self.f.lock().unwrap().font.info.hhea_ascender as f64
    }
    #[setter]
    fn set_hhea_ascent(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.hhea_ascender = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn hhea_descent(&self) -> f64 {
        self.f.lock().unwrap().font.info.hhea_descender as f64
    }
    #[setter]
    fn set_hhea_descent(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.hhea_descender = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn hhea_linegap(&self) -> f64 {
        self.f.lock().unwrap().font.info.hhea_line_gap as f64
    }
    #[setter]
    fn set_hhea_linegap(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.hhea_line_gap = v as f32;
        s.font.set_info(info);
    }
    #[getter]
    fn fullname(&self) -> String {
        let s = self.f.lock().unwrap();
        format!("{} {}", s.font.info.family, s.font.info.style)
    }
    #[getter]
    fn em(&self) -> f64 {
        self.f.lock().unwrap().font.info.units_per_em as f64
    }
    #[getter]
    fn ascent(&self) -> f64 {
        self.f.lock().unwrap().font.info.typo_ascender as f64
    }
    #[getter]
    fn descent(&self) -> f64 {
        -self.f.lock().unwrap().font.info.typo_descender as f64
    }
    #[getter]
    fn path(&self) -> String {
        self.f.lock().unwrap().font.path.to_string_lossy().into_owned()
    }
    #[getter]
    fn is_quadratic(&self) -> bool {
        quadratic(&self.f.lock().unwrap().font)
    }
    #[getter]
    fn sfnt_names(&self) -> Vec<(String, String, String)> {
        let s = self.f.lock().unwrap();
        let i = &s.font.info;
        [("Copyright", &i.copyright), ("Family", &i.family), ("SubFamily", &i.style), ("Version", &i.version), ("PostScriptName", &i.postscript_name), ("Designer", &i.designer), ("License", &i.license)]
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| ("English (US)".to_string(), k.to_string(), v.to_string()))
            .chain(fontworks_core::fontinfo::get(&s.font, "openTypeNameRecords").and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|r| {
                let d = r.as_dictionary()?;
                let id = d.get("nameID")?.as_signed_integer()?;
                let lang = d.get("languageID")?.as_signed_integer()?;
                let name = ["Copyright", "Family", "SubFamily", "UniqueID", "Fullname", "Version", "PostScriptName", "Trademark", "Manufacturer", "Designer", "Descriptor", "Vendor URL", "Designer URL", "License", "License URL", "", "Preferred Family", "Preferred Styles", "Compatible Full", "Sample Text", "CID findfont Name", "WWS Family", "WWS Subfamily"].get(id as usize).map_or(id.to_string(), |n| n.to_string());
                Some((if lang == 0x409 { "English (US)".to_string() } else { format!("{lang:#x}") }, name, d.get("string")?.as_string()?.to_string()))
            }))
            .collect()
    }
    #[getter]
    fn encoding(&self) -> &'static str {
        "UnicodeBmp"
    }
    #[setter]
    fn set_encoding(&self, e: String) {
        let mut s = self.f.lock().unwrap();
        match fontworks_core::encoding::code_page(&e) {
            Some((_, enc)) => drop(fontworks_core::encoding::reencode(&mut s.font, enc)),
            None => fontworks_core::encoding::sort_by_unicode(&mut s.font),
        }
        let n = s.font.glyphs.len();
        s.selected = vec![false; n];
    }
    #[getter]
    fn selection(&self) -> PySelection {
        PySelection { f: self.f.clone() }
    }
    fn __len__(&self) -> usize {
        self.f.lock().unwrap().font.glyphs.len()
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let names: Vec<String> = self.f.lock().unwrap().font.glyphs.iter().map(|g| g.name.clone()).collect();
        Ok(pyo3::types::PyList::new(py, names)?.call_method0("__iter__")?.unbind())
    }
    fn __contains__(&self, key: &Bound<'_, PyAny>) -> bool {
        self.glyph(key).is_ok()
    }
    fn __getitem__(&self, key: &Bound<'_, PyAny>) -> PyResult<PyGlyph> {
        self.glyph(key)
    }
    #[pyo3(signature = (*args))]
    fn glyphs(&self, py: Python<'_>, args: &Bound<'_, PyTuple>) -> PyResult<Py<PyAny>> {
        let _ = args;
        let names: Vec<String> = self.f.lock().unwrap().font.glyphs.iter().map(|g| g.name.clone()).collect();
        let glyphs = names.into_iter().map(|name| Py::new(py, PyGlyph { f: self.f.clone(), name })).collect::<PyResult<Vec<_>>>()?;
        Ok(pyo3::types::PyList::new(py, glyphs)?.call_method0("__iter__")?.unbind())
    }
    #[pyo3(signature = (unicode, name = None))]
    fn createChar(&self, unicode: i64, name: Option<String>) -> PyResult<PyGlyph> {
        let mut s = self.f.lock().unwrap();
        let c = char::from_u32(unicode as u32).filter(|_| unicode >= 0);
        if let Some(i) = c.and_then(|c| s.font.index_of_char(c)).or_else(|| name.as_ref().and_then(|n| s.font.index_of(n))) {
            return Ok(PyGlyph { f: self.f.clone(), name: s.font.glyphs[i].name.clone() });
        }
        let name = name.unwrap_or_else(|| c.map_or_else(|| format!("glyph{}", s.font.glyphs.len()), |c| fontworks_core::encoding::name_for(c, fontworks_core::encoding::Names::Friendly)));
        let width = s.font.info.units_per_em / 2.0;
        s.font.add_glyph(&name, c, width).map_err(err)?;
        s.selected.push(false);
        Ok(PyGlyph { f: self.f.clone(), name })
    }
    fn createMappedChar(&self, key: &Bound<'_, PyAny>) -> PyResult<PyGlyph> {
        match key.extract::<String>() {
            Ok(n) => self.createChar(fontworks_core::agl_unicode(&n).map_or(-1, |c| c as i64), Some(n)),
            Err(_) => self.createChar(key.extract()?, None),
        }
    }
    fn removeGlyph(&self, key: &Bound<'_, PyAny>) -> PyResult<()> {
        let name = match key.extract::<PyRef<PyGlyph>>() {
            Ok(g) => g.name.clone(),
            Err(_) => self.glyph(key)?.name,
        };
        let mut s = self.f.lock().unwrap();
        s.font.remove_glyph(&name).map_err(err)?;
        let n = s.font.glyphs.len();
        s.selected.truncate(n);
        Ok(())
    }
    #[pyo3(signature = (file, bitmap_type = None, flags = None, bitmap_resolution = None, *args))]
    fn generate(&self, file: PathBuf, bitmap_type: Option<String>, flags: Option<Bound<'_, PyAny>>, bitmap_resolution: Option<i64>, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = (bitmap_type, flags, bitmap_resolution, args);
        let s = self.f.lock().unwrap();
        let sizes: Vec<u16> = s.font.strikes.keys().copied().collect();
        fontworks_core::generate::generate(&s.font, &file, &sizes).map_err(err)
    }
    #[pyo3(signature = (file = None))]
    fn save(&self, py: Python<'_>, file: Option<PathBuf>) -> PyResult<()> {
        self.store_persistent(py)?;
        let s = self.f.lock().unwrap();
        let path = file.unwrap_or_else(|| s.font.path.with_extension("sfd"));
        fontworks_core::generate::generate(&s.font, &path, &[]).map_err(err)
    }
    fn close(&self) {
        api_module::unregister(&self.f);
    }
    fn mergeFonts(&self, file: PathBuf) -> PyResult<()> {
        let other = fontworks_core::open(&file).map_err(err)?;
        let mut s = self.f.lock().unwrap();
        s.font.merge_from(&other);
        let n = s.font.glyphs.len();
        s.selected.resize(n, false);
        Ok(())
    }
    fn interpolateFonts(&self, fraction: f64, file: PathBuf) -> PyResult<PyFont> {
        let other = fontworks_core::open(&file).map_err(err)?;
        let (made, _) = fontworks_core::compare::interpolate(&self.f.lock().unwrap().font, &other, fraction as f32);
        Ok(PyFont { f: shared(made) })
    }
    fn mergeFeature(&self, file: PathBuf) -> PyResult<()> {
        let fea = std::fs::read_to_string(&file).map_err(err)?;
        let mut s = self.f.lock().unwrap();
        s.font.features.push('\n');
        s.font.features += &fea;
        Ok(())
    }
    fn generateFeatureFile(&self, file: PathBuf) -> PyResult<()> {
        std::fs::write(file, self.f.lock().unwrap().font.features.clone()).map_err(err)
    }
    fn mergeKern(&self, file: PathBuf) -> PyResult<()> {
        let other = fontworks_core::open(&file).map_err(err)?;
        let mut s = self.f.lock().unwrap();
        other.kerning.pairs().iter().for_each(|((l, r), v)| s.font.kerning.set(l, r, Some(*v)));
        Ok(())
    }
    #[pyo3(signature = (matrix, *args))]
    fn transform(&self, matrix: (f64, f64, f64, f64, f64, f64), args: &Bound<'_, PyTuple>) {
        let _ = args;
        self.each_selected(|_, g, _| fontworks_core::ops::transform(g, [matrix.0, matrix.1, matrix.2, matrix.3, matrix.4, matrix.5].map(|v| v as f32)));
    }
    fn removeOverlap(&self) {
        self.each_selected(|_, g, q| drop(fontworks_core::ops::remove_overlap(g, q)));
    }
    #[pyo3(signature = (*args))]
    fn simplify(&self, args: &Bound<'_, PyTuple>) {
        let _ = args;
        self.each_selected(|_, g, _| drop(fontworks_core::ops::simplify(g)));
    }
    #[pyo3(signature = (factor = None))]
    fn round(&self, factor: Option<f64>) {
        let _ = factor;
        self.each_selected(|_, g, _| fontworks_core::ops::round(g));
    }
    #[pyo3(signature = (*args))]
    fn addExtrema(&self, args: &Bound<'_, PyTuple>) {
        let _ = args;
        self.each_selected(|_, g, _| drop(fontworks_core::ops::add_extrema(g)));
    }
    fn correctDirection(&self) {
        self.each_selected(|_, g, q| fontworks_core::ops::correct_direction(g, q));
    }
    fn autoHint(&self) {
        let mut s = self.f.lock().unwrap();
        let upm = s.font.metrics.units_per_em;
        (0..s.font.glyphs.len()).for_each(|i| {
            let o = s.font.outline(i);
            s.font.glyphs[i].stems = fontworks_core::pshints::autohint(&o, upm);
        });
    }
    fn autoInstr(&self) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let (p, _) = fontworks_core::autohint::autohint(&mut s.font).map_err(err)?;
        s.font.programs = Some(p);
        Ok(())
    }
    #[pyo3(signature = (angle = 13.0))]
    fn italicize(&self, angle: f64) {
        let mut s = self.f.lock().unwrap();
        let (glyphs, info) = fontworks_core::italic::italicize(&s.font, angle as f32);
        s.font.glyphs = glyphs;
        s.font.set_info(info);
    }
    fn __repr__(&self) -> String {
        format!("<fontforge.font {}>", self.f.lock().unwrap().font.info.postscript_name)
    }
}


// -------------------------------------------------------------- selection

#[pyclass(name = "selection", module = "fontforge")]
struct PySelection {
    f: Shared,
}

#[pymethods]
impl PySelection {
    fn all(&self) {
        self.f.lock().unwrap().selected.iter_mut().for_each(|b| *b = true);
    }
    fn none(&self) {
        self.f.lock().unwrap().selected.iter_mut().for_each(|b| *b = false);
    }
    fn invert(&self) {
        self.f.lock().unwrap().selected.iter_mut().for_each(|b| *b = !*b);
    }
    /// Selects glyphs by name, Unicode or glyph object; flag strings
    /// ("more", "less", "unicode", "ranges") as FontForge takes them.
    #[pyo3(signature = (*items))]
    fn select(&self, items: &Bound<'_, PyTuple>) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let mut value = true;
        let mut merge = false;
        let mut picked = Vec::new();
        for item in items.iter() {
            let things: Vec<Bound<'_, PyAny>> = if item.is_instance_of::<PyTuple>() { item.try_iter()?.collect::<PyResult<_>>()? } else { vec![item.clone()] };
            for t in things {
                if let Ok(word) = t.extract::<String>() {
                    match word.as_str() {
                        "more" => merge = true,
                        "less" => {
                            merge = true;
                            value = false;
                        }
                        "unicode" | "encoding" | "singletons" | "ranges" => {}
                        name => picked.extend(s.font.index_of(name)),
                    }
                } else if let Ok(g) = t.extract::<PyRef<PyGlyph>>() {
                    picked.extend(s.font.index_of(&g.name));
                } else if let Ok(u) = t.extract::<u32>() {
                    picked.extend(char::from_u32(u).and_then(|c| s.font.index_of_char(c)));
                }
            }
        }
        if !merge {
            s.selected.iter_mut().for_each(|b| *b = false);
        }
        picked.into_iter().for_each(|i| s.selected[i] = value);
        Ok(())
    }
    fn byGlyphs(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        let glyphs = s.selected.iter().enumerate().filter(|(_, b)| **b).map(|(i, _)| Py::new(py, PyGlyph { f: self.f.clone(), name: s.font.glyphs[i].name.clone() })).collect::<PyResult<Vec<_>>>()?;
        Ok(pyo3::types::PyList::new(py, glyphs)?.call_method0("__iter__")?.unbind())
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        let idx: Vec<usize> = s.selected.iter().enumerate().filter(|(_, b)| **b).map(|(i, _)| i).collect();
        Ok(pyo3::types::PyList::new(py, idx)?.call_method0("__iter__")?.unbind())
    }
}

// ------------------------------------------------------- module functions

#[pyfunction]
#[pyo3(signature = (path, flags = None))]
fn open(py: Python<'_>, path: PathBuf, flags: Option<i64>) -> PyResult<PyFont> {
    let _ = flags;
    let font = PyFont { f: shared(fontworks_core::open(&path).map_err(err)?) };
    font.load_persistent(py);
    Ok(font)
}

#[pyfunction]
fn fontsInFile(path: PathBuf) -> PyResult<Vec<String>> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        return Ok(fontworks_core::pdf::fonts(&path).map_err(err)?.into_iter().map(|(_, n)| n).collect());
    }
    Ok(fontworks_core::open(&path).map(|f| vec![f.info.postscript_name]).unwrap_or_default())
}

#[pyfunction]
fn unicodeFromName(name: &str) -> i64 {
    fontworks_core::agl_unicode(name).map_or(-1, |c| c as i64)
}

#[pyfunction]
fn nameFromUnicode(u: i64) -> String {
    char::from_u32(u as u32).map_or(String::new(), |c| fontworks_core::encoding::name_for(c, fontworks_core::encoding::Names::Friendly))
}

#[pyfunction]
fn version() -> &'static str {
    "20230101"
}

#[pyfunction]
fn hasUserInterface() -> bool {
    false
}

#[pyfunction]
fn activeFont() -> Option<PyFont> {
    None
}

#[pyfunction]
fn parseTTInstrs(text: &str) -> PyResult<Vec<u8>> {
    fontworks_core::hinting::assemble(text).map_err(err)
}

#[pyfunction]
fn unParseTTInstrs(code: Vec<u8>) -> String {
    fontworks_core::hinting::disassemble(&code)
}

#[pyfunction]
#[pyo3(signature = (*args))]
fn logWarning(args: &Bound<'_, PyTuple>) {
    eprintln!("{}", args.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" "));
}

#[pyfunction]
#[pyo3(signature = (*args))]
fn noop(args: &Bound<'_, PyTuple>) {
    let _ = args;
}

// ---------------------------------------------------------------- psMat

mod api_font;
mod api_glyph;
mod api_module;
mod convert;

mod ps_mat {
    use pyo3::prelude::*;
    type M = (f64, f64, f64, f64, f64, f64);
    #[pyfunction]
    pub fn identity() -> M {
        (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)
    }
    #[pyfunction]
    pub fn compose(a: M, b: M) -> M {
        (a.0 * b.0 + a.1 * b.2, a.0 * b.1 + a.1 * b.3, a.2 * b.0 + a.3 * b.2, a.2 * b.1 + a.3 * b.3, a.4 * b.0 + a.5 * b.2 + b.4, a.4 * b.1 + a.5 * b.3 + b.5)
    }
    #[pyfunction]
    pub fn inverse(m: M) -> M {
        let d = m.0 * m.3 - m.1 * m.2;
        let (a, b, c, e) = (m.3 / d, -m.1 / d, -m.2 / d, m.0 / d);
        (a, b, c, e, -(m.4 * a + m.5 * c), -(m.4 * b + m.5 * e))
    }
    #[pyfunction]
    pub fn rotate(theta: f64) -> M {
        (theta.cos(), theta.sin(), -theta.sin(), theta.cos(), 0.0, 0.0)
    }
    #[pyfunction]
    #[pyo3(signature = (x, y = None))]
    pub fn scale(x: f64, y: Option<f64>) -> M {
        (x, 0.0, 0.0, y.unwrap_or(x), 0.0, 0.0)
    }
    #[pyfunction]
    pub fn skew(theta: f64) -> M {
        (1.0, 0.0, theta.tan(), 1.0, 0.0, 0.0)
    }
    #[pyfunction]
    pub fn translate(x: f64, y: f64) -> M {
        (1.0, 0.0, 0.0, 1.0, x, y)
    }
}

#[pymodule]
fn fontforge(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyFont>()?;
    m.add_class::<PyGlyph>()?;
    m.add_class::<PyLayer>()?;
    m.add_class::<PyContour>()?;
    m.add_class::<PyPoint>()?;
    m.add_class::<PySelection>()?;
    m.add_class::<PyPen>()?;
    m.add_function(wrap_pyfunction!(open, m)?)?;
    m.add_function(wrap_pyfunction!(fontsInFile, m)?)?;
    m.add_function(wrap_pyfunction!(unicodeFromName, m)?)?;
    m.add_function(wrap_pyfunction!(nameFromUnicode, m)?)?;
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(hasUserInterface, m)?)?;
    m.add_function(wrap_pyfunction!(activeFont, m)?)?;
    m.add_function(wrap_pyfunction!(parseTTInstrs, m)?)?;
    m.add_function(wrap_pyfunction!(unParseTTInstrs, m)?)?;
    m.add_function(wrap_pyfunction!(logWarning, m)?)?;
    // Interface and preference calls that do nothing without a window.
    let noop = wrap_pyfunction!(noop, m)?;
    for name in ["loadNamelist", "loadNamelistDir", "loadEncodingFile", "preloadCidmap", "printSetup", "defaultOtherSubrs", "readOtherSubrsFile", "registerMenuItem", "registerImportExport", "postNotice", "postError"] {
        m.add(name, noop.clone())?;
    }
    m.add("activeGlyph", m.getattr("activeFont")?)?;
    api_module::add_to(m)?;
    let ps = PyModule::new(m.py(), "psMat")?;
    ps.add_function(wrap_pyfunction!(ps_mat::identity, &ps)?)?;
    ps.add_function(wrap_pyfunction!(ps_mat::compose, &ps)?)?;
    ps.add_function(wrap_pyfunction!(ps_mat::inverse, &ps)?)?;
    ps.add_function(wrap_pyfunction!(ps_mat::rotate, &ps)?)?;
    ps.add_function(wrap_pyfunction!(ps_mat::scale, &ps)?)?;
    ps.add_function(wrap_pyfunction!(ps_mat::skew, &ps)?)?;
    ps.add_function(wrap_pyfunction!(ps_mat::translate, &ps)?)?;
    m.add_submodule(&ps)?;
    Ok(())
}
