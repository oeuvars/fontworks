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

/// A stored coordinate as the decimal it was written as: the model keeps
/// f64, FontForge doubles, so 174.4 must not come back as 174.39999….
fn err(e: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// The font's encoding name: as set or read from an SFD, else what
/// FontForge gives a font of its kind.
fn encoding_name(f: &Font) -> String {
    fontworks_core::encoding::encoding_name(f)
}

/// Each glyph's slot in the font's encoding (FontForge's glyph.encoding):
/// the glyph index for Custom and Original, the code point for Unicode,
/// the code-page position for 8-bit encodings; glyphs the encoding has
/// no slot for follow in glyph order.
/// A stem as FontForge's python reports it: a ghost (kept here with a
/// negative width) moves its start past its width and reports the width
/// negative (PyFF_Glyph_get_hints).
fn hint_py(at: f64, w: f64) -> (f64, f64) {
    if w < 0.0 { (at - w, w) } else { (at, w) }
}

/// The reverse, as PyFF_Glyph_set_hints takes stems: widths -20 and -21
/// are ghosts, and any negative width runs back from its start.
fn hint_in(start: f64, width: f64) -> (f64, f64) {
    let ghost = width == -20.0 || width == -21.0;
    let (start, width) = if width < 0.0 { (start + width, -width) } else { (start, width) };
    (start as f64, if ghost { -width as f64 } else { width as f64 })
}

/// An anchor point from FontForge's (class, type, x, y[, selected][, lig index])
/// tuple, checked as APFromTuple checks it.
fn anchor_from_tuple(t: &Bound<'_, PyTuple>) -> PyResult<(fontworks_core::Anchor, (String, i64))> {
    let class: String = t.get_item(0)?.extract()?;
    let kind: String = t.get_item(1)?.extract()?;
    let (x, y): (f64, f64) = (t.get_item(2)?.extract()?, t.get_item(3)?.extract()?);
    // A fifth item is the selection when it is a bool, else the index.
    let rest: Vec<Bound<'_, PyAny>> = (4..t.len()).map(|k| t.get_item(k)).collect::<PyResult<_>>()?;
    let lig = rest.iter().find(|v| !v.is_instance_of::<pyo3::types::PyBool>()).map(|v| v.extract::<i64>()).transpose()?.unwrap_or(-1);
    let kind = match kind.as_str() {
        "mark" | "base" | "ligature" | "basemark" | "entry" | "exit" => kind,
        "baselig" => "ligature".to_string(),
        other => return Err(pyo3::exceptions::PyValueError::new_err(format!("Unknown anchor type: {other}"))),
    };
    if lig == -1 && kind == "ligature" {
        return Err(pyo3::exceptions::PyTypeError::new_err("You must specify a ligature index for a ligature anchor point"));
    }
    if lig != -1 && kind != "ligature" {
        return Err(pyo3::exceptions::PyTypeError::new_err("You may not specify a ligature index for a non-ligature anchor point"));
    }
    let name = if kind == "mark" { format!("_{class}") } else { class };
    Ok((fontworks_core::Anchor { name, x: x as f64, y: y as f64 }, (kind, lig)))
}

/// A transformation flag tuple, each name checked against `known`.
fn trans_flags(o: Option<&Bound<'_, PyAny>>, known: &[&str]) -> PyResult<Vec<String>> {
    let Some(o) = o.filter(|o| !o.is_none()) else { return Ok(Vec::new()) };
    let words: Vec<String> = if let Ok(w) = o.extract::<String>() { vec![w] } else { o.try_iter()?.filter(|w| w.as_ref().map_or(true, |w| !w.is_none())).map(|w| w?.extract::<String>()).collect::<PyResult<_>>()? };
    if let Some(bad) = words.iter().find(|w| !known.contains(&w.as_str())) {
        return Err(PyValueError::new_err(format!("Unknown transformation flag: {bad}")));
    }
    Ok(words)
}

fn encoding_slots(f: &Font) -> Vec<i64> {
    fontworks_core::encoding::encoding_slots(f)
}

/// Selected empty encoding slots: all of them (`all`) except those in
/// `flip`, or only those in `flip`.
#[derive(Default)]
struct EmptySelection {
    all: bool,
    flip: std::collections::BTreeSet<i64>,
}

impl EmptySelection {
    fn get(&self, slot: i64) -> bool {
        self.all != self.flip.contains(&slot)
    }
    fn set(&mut self, slot: i64, on: bool) {
        if self.all != on {
            self.flip.insert(slot);
        } else {
            self.flip.remove(&slot);
        }
    }
    fn clear(&mut self, all: bool) {
        self.all = all;
        self.flip.clear();
    }
}

/// An open font, its selection, and what the Python API keeps beside it.
struct State {
    font: Font,
    selected: Vec<bool>,
    /// The selection of encoding slots no glyph fills (FontForge selects
    /// slots, glyph or not).
    empty_selected: EmptySelection,
    /// The splines references hold (FontForge makes them when a reference
    /// is read or made, not when its glyph changes).
    ref_cache: fontworks_core::splineutil::fvcomposite::RefCache,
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
    /// `font.close()` was called: objects of the font no longer work.
    closed: bool,
    /// The font's one Python object (FontForge keeps fv->python_fv_object),
    /// held weakly so the object and this state do not keep each other.
    py_font: Option<Py<pyo3::types::PyWeakrefReference>>,
}

/// Fonts compare by the font they are, so a constructor-made object
/// equals the one its helpers return.
#[pymethods]
impl PyFont {
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other.extract::<PyRef<PyFont>>().is_ok_and(|o| Arc::ptr_eq(&o.f, &self.f))
    }
    fn __hash__(&self) -> u64 {
        Arc::as_ptr(&self.f) as u64
    }
}

/// The font's Python object: the same one each time while it lives.
fn font_obj(py: Python<'_>, f: &Shared) -> PyResult<Py<PyFont>> {
    use pyo3::types::PyWeakrefMethods;
    let cached = f.lock().unwrap().py_font.as_ref().map(|w| w.clone_ref(py));
    if let Some(obj) = cached.map(|w| w.bind(py).upgrade_as::<PyFont>()).transpose()?.flatten() {
        return Ok(obj.unbind());
    }
    let obj = Py::new(py, PyFont { f: f.clone() })?;
    let weak = pyo3::types::PyWeakrefReference::new(obj.bind(py).as_any())?;
    f.lock().unwrap().py_font = Some(weak.unbind());
    Ok(obj)
}

/// CheckIfFontClosed: the font and its font-level helpers.
fn check_open(f: &Shared) -> PyResult<()> {
    if f.lock().unwrap().closed {
        return Err(pyo3::exceptions::PyRuntimeError::new_err("Operation is not allowed after font has been closed"));
    }
    Ok(())
}

/// PyFF_Glyph_GetSC: a glyph and the objects reached through it.
fn check_glyph(f: &Shared) -> PyResult<()> {
    if f.lock().unwrap().closed {
        return Err(pyo3::exceptions::PyRuntimeError::new_err("Glyph object is not valid, the font may have been closed"));
    }
    Ok(())
}

/// Attribute access on a font's objects checks the font is open, with the
/// check FontForge makes for that kind of object.
macro_rules! guarded {
    ($check:path; $($t:ty),*) => {$(
        #[pymethods]
        impl $t {
            fn __getattribute__(slf: &Bound<'_, Self>, name: Bound<'_, PyString>) -> PyResult<Py<PyAny>> {
                $check(&slf.borrow().f)?;
                // SAFETY: both are live objects; the call returns a new reference or raises.
                let r = unsafe { pyo3::ffi::PyObject_GenericGetAttr(slf.as_ptr(), name.as_ptr()) };
                if r.is_null() { Err(PyErr::fetch(slf.py())) } else { Ok(unsafe { Bound::from_owned_ptr(slf.py(), r) }.unbind()) }
            }
        }
    )*};
}
pub(crate) use guarded;

type Shared = Arc<Mutex<State>>;

/// Whether the font's outlines are quadratic: as `font.is_quadratic` set
/// it, else as the format and outlines say.
fn quadratic(f: &Font) -> bool {
    fontworks_core::order2::is_quadratic_font(f)
}

// ---------------------------------------------------------------- points

#[pyclass(name = "point", module = "fontforge", from_py_object)]
#[derive(Clone)]
struct PyPoint {
    #[pyo3(get, set)]
    x: f64,
    #[pyo3(get, set)]
    y: f64,
    on_curve: bool,
    selected: bool,
    #[pyo3(get, set)]
    name: Option<String>,
    /// FontForge's point type: 0 corner, 1 curve, 2 hv curve, 3 tangent.
    #[pyo3(get, set, name = "type")]
    kind: i64,
    #[pyo3(get, set)]
    interpolated: bool,
}

impl PyPoint {
    fn new(x: f64, y: f64, on_curve: bool, kind: i64, selected: bool) -> Self {
        PyPoint { x, y, on_curve, selected, name: None, kind, interpolated: false }
    }
    /// A point from a point, or a (x, y[, on_curve[, type[, selected]]])
    /// tuple or list, as FontForge's contour and point calls take them.
    fn from_any(o: &Bound<'_, PyAny>) -> PyResult<PyPoint> {
        if let Ok(p) = o.extract::<PyRef<PyPoint>>() {
            return Ok(p.clone());
        }
        let v: Vec<Bound<'_, PyAny>> = o.try_iter().map_err(|_| pyo3::exceptions::PyTypeError::new_err("expected a point or a coordinate tuple"))?.collect::<PyResult<_>>()?;
        if v.len() < 2 {
            return Err(pyo3::exceptions::PyTypeError::new_err("a point needs x and y"));
        }
        Ok(PyPoint::new(v[0].extract()?, v[1].extract()?, v.get(2).map_or(Ok(true), |b| b.is_truthy())?, v.get(3).map_or(Ok(0), |t| t.extract())?, v.get(4).map_or(Ok(false), |b| b.is_truthy())?))
    }
}

#[pymethods]
impl PyPoint {
    // FontForge's on_curve and selected are byte members: they read as ints.
    #[getter]
    fn on_curve(&self) -> u8 {
        u8::from(self.on_curve)
    }
    #[setter]
    fn set_on_curve(&mut self, v: &Bound<'_, PyAny>) -> PyResult<()> {
        self.on_curve = v.is_truthy()?;
        Ok(())
    }
    #[getter]
    fn selected(&self) -> u8 {
        u8::from(self.selected)
    }
    #[setter]
    fn set_selected(&mut self, v: &Bound<'_, PyAny>) -> PyResult<()> {
        self.selected = v.is_truthy()?;
        Ok(())
    }

    #[new]
    #[pyo3(signature = (*args))]
    fn py_new(args: &Bound<'_, PyTuple>) -> PyResult<Self> {
        // point(x, y[, on, type, sel]) or point((x, y[, on]), [on, type, sel]).
        let first = args.get_item(0).ok();
        let (mut p, rest) = match &first {
            Some(f) if f.is_instance_of::<PyTuple>() || f.is_instance_of::<PyList>() => (PyPoint::from_any(f)?, 1),
            Some(f) => (PyPoint::new(f.extract()?, args.get_item(1).map_or(Ok(0.0), |y| y.extract())?, true, 0, false), 2),
            None => (PyPoint::new(0.0, 0.0, true, 0, false), 0),
        };
        if let Ok(on) = args.get_item(rest) {
            p.on_curve = on.is_truthy()?;
        }
        if let Ok(t) = args.get_item(rest + 1) {
            p.kind = t.extract()?;
        }
        if let Ok(sel) = args.get_item(rest + 2) {
            p.selected = sel.is_truthy()?;
        }
        Ok(p)
    }
    /// PyFF_TransformPoint: the result rounds to 1/1024.
    fn transform(&mut self, m: (f64, f64, f64, f64, f64, f64)) {
        let (x, y) = (self.x, self.y);
        self.x = (1024.0 * (m.0 * x + m.2 * y + m.4)).round_ties_even() / 1024.0;
        self.y = (1024.0 * (m.1 * x + m.3 * y + m.5)).round_ties_even() / 1024.0;
    }
    fn dup(&self) -> Self {
        self.clone()
    }
    /// Points compare by position, with other points or (x, y) tuples.
    fn __richcmp__(&self, other: &Bound<'_, PyAny>, op: pyo3::basic::CompareOp) -> PyResult<Py<PyAny>> {
        let py = other.py();
        let Ok(o) = PyPoint::from_any(other) else { return Ok(py.NotImplemented()) };
        let eq = (self.x - o.x).abs() < 1e-6 && (self.y - o.y).abs() < 1e-6;
        Ok(match op {
            pyo3::basic::CompareOp::Eq => PyBool::new(py, eq).to_owned().into_any().unbind(),
            pyo3::basic::CompareOp::Ne => PyBool::new(py, !eq).to_owned().into_any().unbind(),
            _ => py.NotImplemented(),
        })
    }
    fn __repr__(&self) -> String {
        format!("<fontforge.point ({},{}) {}>", self.x, self.y, if self.on_curve { "on" } else { "off" })
    }
}

// --------------------------------------------------------------- contours

/// A contour: its points are shared objects, so `c[0].x = 1` changes it.
#[pyclass(name = "contour", module = "fontforge", from_py_object)]
#[derive(Clone, Default)]
struct PyContour {
    points: Vec<Py<PyPoint>>,
    closed: bool,
    #[pyo3(get)]
    is_quadratic: bool,
    #[pyo3(get, set)]
    name: Option<String>,
}

/// The FontForge type a core point gets: smooth points are curves, or hv
/// curves when both handles are horizontal or vertical.
fn point_kind(c: &Contour, i: usize) -> i64 {
    let p = c.points[i];
    if !p.on_curve() || !p.smooth {
        return 0;
    }
    let n = c.points.len();
    let (a, b) = (c.points[(i + n - 1) % n], c.points[(i + 1) % n]);
    let hv = |q: &Point| (q.x - p.x).abs() < 1e-3 || (q.y - p.y).abs() < 1e-3;
    match (a.on_curve(), b.on_curve()) {
        (false, false) if hv(&a) && hv(&b) => 2,
        (false, false) => 1,
        _ => 3,
    }
}

impl PyContour {
    fn from_core(c: &Contour, quadratic: bool) -> Self {
        // FontForge lists a closed contour from an on-curve start point, and
        // a quadratic one with its implied on-curve points.
        let closed = c.is_closed();
        let listed = fontworks_core::order2::with_implied(c, quadratic);
        let c = Contour { points: listed.iter().map(|(p, _)| *p).collect() };
        Python::attach(|py| PyContour {
            points: (0..c.points.len())
                .map(|i| {
                    let p = c.points[i];
                    let point = PyPoint { interpolated: listed[i].1.is_none(), ..PyPoint::new(p.x, p.y, p.typ != PointType::OffCurve, point_kind(&c, i), false) };
                    Py::new(py, point).unwrap()
                })
                .collect(),
            closed,
            is_quadratic: quadratic,
            name: None,
        })
    }
    fn pts(&self) -> Vec<PyPoint> {
        Python::attach(|py| self.points.iter().map(|p| p.borrow(py).clone()).collect())
    }
    fn from_points(pts: Vec<PyPoint>, closed: bool, is_quadratic: bool) -> Self {
        Python::attach(|py| PyContour { points: pts.into_iter().map(|p| Py::new(py, p).unwrap()).collect(), closed, is_quadratic, name: None })
    }
    fn to_core(&self) -> Contour {
        let mut pts = self.pts();
        if self.is_quadratic {
            // Implied points still where TrueType implies them go back to
            // being implied, so TrueType output keeps the source's points.
            let n = pts.len();
            let implied: Vec<bool> = (0..n)
                .map(|i| {
                    let (p, a, b) = (&pts[i], &pts[(i + n - 1) % n], &pts[(i + 1) % n]);
                    p.interpolated && p.on_curve && n > 2 && (self.closed || (i > 0 && i + 1 < n)) && !a.on_curve && !b.on_curve && p.x == (a.x + b.x) / 2.0 && p.y == (a.y + b.y) / 2.0
                })
                .collect();
            let mut k = 0;
            pts.retain(|_| {
                k += 1;
                !implied[k - 1]
            });
            // A contour FontForge starts on an implied point starts on the
            // control before it, so the point comes back first.
            if self.closed && implied.first() == Some(&true) {
                pts.rotate_right(1);
            }
        }
        let n = pts.len();
        let points = pts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let typ = if !p.on_curve {
                    PointType::OffCurve
                } else if !self.closed && i == 0 {
                    PointType::Move
                } else {
                    // The kind of segment that ends here: off-curve points before it.
                    let prev = pts[(i + n - 1) % n].on_curve;
                    if prev || (!self.closed && i == 0) { PointType::Line } else if self.is_quadratic { PointType::QCurve } else { PointType::Curve }
                };
                Point { x: p.x as f64, y: p.y as f64, typ, smooth: p.on_curve && p.kind != 0 }
            })
            .collect();
        Contour { points }
    }
    /// FontForge's check before a contour becomes splines: an empty or
    /// single on-curve contour is fine; otherwise it needs an on-curve
    /// point, an open one must start on the curve, and cubic contours
    /// have at most two control points in a row.
    fn check(&self) -> PyResult<()> {
        let pts = self.pts();
        if pts.is_empty() {
            return Ok(());
        }
        let bad = || PyValueError::new_err("the contour cannot be converted to splines");
        if !pts.iter().any(|p| p.on_curve) || (!self.closed && !pts[0].on_curve) {
            return Err(bad());
        }
        if !self.is_quadratic {
            let n = pts.len();
            let start = pts.iter().position(|p| p.on_curve).unwrap();
            let mut run = 0;
            for k in 0..n {
                if pts[(start + k) % n].on_curve {
                    run = 0;
                } else {
                    run += 1;
                    if run > 2 {
                        return Err(bad());
                    }
                }
            }
        }
        Ok(())
    }
    /// Point objects from a contour, a point, or an iterable of point-likes.
    fn points_of(o: &Bound<'_, PyAny>) -> PyResult<Vec<PyPoint>> {
        if let Ok(c) = o.extract::<PyRef<PyContour>>() {
            return Ok(c.pts());
        }
        if o.extract::<PyRef<PyPoint>>().is_ok() {
            return Ok(vec![PyPoint::from_any(o)?]);
        }
        o.try_iter()?.map(|x| PyPoint::from_any(&x?)).collect()
    }
    /// Runs a Python list operation on the points, for exact sequence semantics.
    fn list_op<R>(&mut self, py: Python<'_>, f: impl FnOnce(&Bound<'_, PyList>) -> PyResult<R>) -> PyResult<R> {
        let list = PyList::new(py, self.points.iter().map(|p| p.clone_ref(py)))?;
        let r = f(&list)?;
        self.points = list.iter().map(|x| x.extract::<Py<PyPoint>>().map_err(Into::into)).collect::<PyResult<_>>()?;
        Ok(r)
    }
}

#[pymethods]
impl PyContour {
    /// PyFF_Contour_get_closed: an int, as Py_BuildValue("i").
    #[getter(closed)]
    fn get_closed(&self) -> i32 {
        self.closed as i32
    }
    /// PyFF_Contour_set_closed: opening repeats the first on-curve point at
    /// the end; closing drops an end point that repeats the first.
    #[setter(closed)]
    fn set_closed(&mut self, py: Python<'_>, value: i64) {
        let val = value != 0;
        if val == self.closed {
            return;
        }
        let n = self.points.len();
        if !val {
            self.closed = false;
            let first = self.points.first().map(|p| p.borrow(py).clone());
            if let Some(f) = first.filter(|f| n > 1 && f.on_curve) {
                self.points.push(Py::new(py, PyPoint::new(f.x, f.y, true, 0, false)).unwrap());
            }
        } else {
            self.closed = true;
            if n > 1 {
                let (a, b) = (self.points[0].borrow(py).clone(), self.points[n - 1].borrow(py).clone());
                if a.on_curve && b.on_curve && a.x == b.x && a.y == b.y {
                    self.points.pop();
                }
            }
        }
    }
    #[new]
    #[pyo3(signature = (is_quadratic = false))]
    fn new(is_quadratic: bool) -> Self {
        PyContour { is_quadratic, ..Default::default() }
    }
    fn __len__(&self) -> usize {
        self.points.len()
    }
    fn __getitem__(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let list = PyList::new(py, self.points.iter().map(|p| p.clone_ref(py)))?;
        let got = list.as_any().get_item(key)?;
        if key.is_instance_of::<pyo3::types::PySlice>() {
            let pts = got.try_iter()?.map(|x| Ok(x?.extract::<PyRef<PyPoint>>()?.clone())).collect::<PyResult<Vec<_>>>()?;
            return Ok(Py::new(py, PyContour::from_points(pts, false, self.is_quadratic))?.into_any());
        }
        Ok(got.unbind())
    }
    fn __setitem__(&mut self, py: Python<'_>, key: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<()> {
        let new: Py<PyAny> = if key.is_instance_of::<pyo3::types::PySlice>() {
            PyList::new(py, PyContour::points_of(value)?.into_iter().map(|p| Py::new(py, p).unwrap()))?.into_any().unbind()
        } else {
            Py::new(py, PyPoint::from_any(value)?)?.into_any()
        };
        self.list_op(py, |l| l.as_any().set_item(key, new))
    }
    fn __delitem__(&mut self, py: Python<'_>, key: &Bound<'_, PyAny>) -> PyResult<()> {
        self.list_op(py, |l| l.as_any().del_item(key))
    }
    fn __contains__(&self, py: Python<'_>, p: &Bound<'_, PyAny>) -> PyResult<bool> {
        let Ok(q) = PyPoint::from_any(p) else { return Ok(false) };
        Ok(self.points.iter().any(|x| {
            let x = x.borrow(py);
            (x.x - q.x).abs() < 1e-6 && (x.y - q.y).abs() < 1e-6
        }))
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        Ok(PyList::new(py, self.points.iter().map(|p| p.clone_ref(py)))?.call_method0("__iter__")?.unbind())
    }
    fn __iadd__(&mut self, more: &Bound<'_, PyAny>) -> PyResult<()> {
        let py = more.py();
        PyContour::points_of(more)?.into_iter().for_each(|p| self.points.push(Py::new(py, p).unwrap()));
        Ok(())
    }
    fn __add__(&self, more: &Bound<'_, PyAny>) -> PyResult<PyContour> {
        let mut pts = self.pts();
        pts.extend(PyContour::points_of(more)?);
        Ok(PyContour { name: self.name.clone(), ..PyContour::from_points(pts, self.closed, self.is_quadratic) })
    }
    fn __richcmp__(&self, other: &Bound<'_, PyAny>, op: pyo3::basic::CompareOp) -> PyResult<Py<PyAny>> {
        let py = other.py();
        let Ok(o) = other.extract::<PyRef<PyContour>>() else { return Ok(py.NotImplemented()) };
        let (a, b) = (self.pts(), o.pts());
        // FontForge compares the curves, within a unit, not the points.
        let same_points = a.len() == b.len() && a.iter().zip(&b).all(|(p, q)| (p.x - q.x).abs() < 1e-6 && (p.y - q.y).abs() < 1e-6 && p.on_curve == q.on_curve);
        let eq = self.closed == o.closed && (same_points || (a.len() > 1 && b.len() > 1 && fontworks_core::geometry::similar(&[self.to_core()], &[o.to_core()], 1.0)));
        Ok(match op {
            pyo3::basic::CompareOp::Eq => PyBool::new(py, eq).to_owned().into_any().unbind(),
            pyo3::basic::CompareOp::Ne => PyBool::new(py, !eq).to_owned().into_any().unbind(),
            _ => py.NotImplemented(),
        })
    }
    fn moveTo(slf: Bound<'_, Self>, x: f64, y: f64) -> Bound<'_, Self> {
        let py = slf.py();
        slf.borrow_mut().points = vec![Py::new(py, PyPoint::new(x, y, true, 0, false)).unwrap()];
        slf
    }
    fn lineTo(slf: Bound<'_, Self>, x: f64, y: f64) -> Bound<'_, Self> {
        let py = slf.py();
        slf.borrow_mut().points.push(Py::new(py, PyPoint::new(x, y, true, 0, false)).unwrap());
        slf
    }
    #[pyo3(signature = (*args))]
    fn cubicTo<'py>(slf: Bound<'py, Self>, args: &Bound<'py, PyTuple>) -> PyResult<Bound<'py, Self>> {
        // cubicTo((x,y), (x,y), (x,y)) or cubicTo(x, y, x, y, x, y).
        let v: Vec<f64> = if args.len() == 6 { args.extract()? } else { args.iter().map(|p| p.extract::<(f64, f64)>()).collect::<PyResult<Vec<_>>>()?.into_iter().flat_map(|(a, b)| [a, b]).collect() };
        let py = slf.py();
        {
            let mut c = slf.borrow_mut();
            [(v[0], v[1], false), (v[2], v[3], false), (v[4], v[5], true)].into_iter().for_each(|(x, y, on)| c.points.push(Py::new(py, PyPoint::new(x, y, on, 0, false)).unwrap()));
        }
        Ok(slf)
    }
    #[pyo3(signature = (*args))]
    fn quadraticTo<'py>(slf: Bound<'py, Self>, args: &Bound<'py, PyTuple>) -> PyResult<Bound<'py, Self>> {
        let v: Vec<f64> = if args.len() == 4 { args.extract()? } else { args.iter().map(|p| p.extract::<(f64, f64)>()).collect::<PyResult<Vec<_>>>()?.into_iter().flat_map(|(a, b)| [a, b]).collect() };
        let py = slf.py();
        {
            let mut c = slf.borrow_mut();
            [(v[0], v[1], false), (v[2], v[3], true)].into_iter().for_each(|(x, y, on)| c.points.push(Py::new(py, PyPoint::new(x, y, on, 0, false)).unwrap()));
        }
        Ok(slf)
    }
    /// Inserts a point after index `pos` (at the end by default).
    #[pyo3(signature = (p, pos = -1))]
    fn insertPoint(&mut self, py: Python<'_>, p: &Bound<'_, PyAny>, pos: i64) -> PyResult<()> {
        let point = Py::new(py, PyPoint::from_any(p)?)?;
        let at = if pos < 0 { self.points.len() } else { (pos as usize + 1).min(self.points.len()) };
        self.points.insert(at, point);
        Ok(())
    }
    fn reverseDirection(&mut self) {
        self.points.reverse();
        if self.closed {
            if let Some(i) = Python::attach(|py| self.points.iter().position(|p| p.borrow(py).on_curve)) {
                self.points.rotate_left(i);
            }
        }
    }
    /// True when clockwise, False when counter-clockwise, -1 when the
    /// direction cannot be told (open or flat).
    fn isClockwise(&self, py: Python<'_>) -> Py<PyAny> {
        let core = self.to_core();
        let area = fontworks_core::geometry::signed_area(&core);
        if !self.closed || self.points.len() < 3 || area.abs() < 1e-9 || fontworks_core::geometry::self_intersects(std::slice::from_ref(&core)) {
            return (-1i64).into_pyobject(py).unwrap().into_any().unbind();
        }
        PyBool::new(py, area < 0.0).to_owned().into_any().unbind()
    }
    fn boundingBox(&self) -> (f64, f64, f64, f64) {
        if self.pts().is_empty() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        self.pts().iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| (b.0.min(p.x), b.1.min(p.y), b.2.max(p.x), b.3.max(p.y)))
    }
    fn transform<'py>(slf: Bound<'py, Self>, m: (f64, f64, f64, f64, f64, f64)) -> Bound<'py, Self> {
        let py = slf.py();
        slf.borrow().points.iter().for_each(|p| p.borrow_mut(py).transform(m));
        slf
    }
    #[pyo3(signature = (*args))]
    fn simplify<'py>(slf: Bound<'py, Self>, args: &Bound<'py, PyTuple>) -> PyResult<Bound<'py, Self>> {
        slf.borrow().check()?;
        let mut g = Glyph { contours: vec![slf.borrow().to_core()], ..Default::default() };
        // An empty contour is as simple as it can be: FontForge returns
        // before it reads the arguments.
        if !g.contours[0].points.is_empty() {
            let smpl = api_more::simplify_info(args, api_more::SIMPLIFY_UNITS, api_more::SimplifyAt::Contour)?;
            let q = slf.borrow().is_quadratic;
            fontworks_core::splineutil::simplify_contour(&mut g, &smpl, q);
            let made = g.contours.first().map(|c| PyContour::from_core(c, q)).unwrap_or_default();
            let mut c = slf.borrow_mut();
            c.points = made.points;
        }
        Ok(slf)
    }
    /// Converts the points to quadratic or cubic splines, as FontForge
    /// approximates them.
    #[setter]
    fn set_is_quadratic(&mut self, v: &Bound<'_, PyAny>) -> PyResult<()> {
        let v = v.is_truthy()?;
        if v == self.is_quadratic {
            return Ok(());
        }
        if !self.points.is_empty() {
            self.check()?;
            let c = fontworks_core::order2::convert(&[self.to_core()], v).remove(0);
            self.points = PyContour::from_core(&c, v).points;
        }
        self.is_quadratic = v;
        Ok(())
    }
    fn dup(&self) -> Self {
        PyContour { name: self.name.clone(), ..PyContour::from_points(self.pts(), self.closed, self.is_quadratic) }
    }
    fn __repr__(&self) -> String {
        format!("<fontforge.contour {} points{}>", self.points.len(), if self.closed { ", closed" } else { "" })
    }
}

// ----------------------------------------------------------------- layers

/// A layer: its contours are shared objects.
#[pyclass(name = "layer", module = "fontforge", from_py_object)]
#[derive(Clone, Default)]
struct PyLayer {
    contours: Vec<Py<PyContour>>,
    #[pyo3(get)]
    is_quadratic: bool,
}

impl PyLayer {
    fn from_core(cs: &[Contour], quadratic: bool) -> Self {
        Python::attach(|py| PyLayer { contours: cs.iter().map(|c| Py::new(py, PyContour::from_core(c, quadratic)).unwrap()).collect(), is_quadratic: quadratic })
    }
    fn items(&self) -> Vec<PyContour> {
        Python::attach(|py| self.contours.iter().map(|c| c.borrow(py).clone()).collect())
    }
    /// The non-empty contours as core contours.
    fn to_core(&self) -> Vec<Contour> {
        self.items().iter().filter(|c| !c.points.is_empty()).map(PyContour::to_core).collect()
    }
    fn check(&self) -> PyResult<()> {
        self.items().iter().try_for_each(PyContour::check)
    }
    /// Per contour, each point's type and selection, for the glyph lib.
    fn point_info(&self) -> plist::Value {
        plist::Value::Array(
            self.items()
                .iter()
                .filter(|c| !c.points.is_empty())
                .map(|c| plist::Value::Array(c.pts().iter().map(|p| plist::Value::Array(vec![plist::Value::Integer(p.kind.into()), plist::Value::Boolean(p.selected)])).collect()))
                .collect(),
        )
    }
    /// Applies `point_info` saved with the glyph, where the counts match.
    fn apply_point_info(&self, info: &plist::Value) {
        let Some(cs) = info.as_array() else { return };
        Python::attach(|py| {
            self.contours.iter().zip(cs).for_each(|(c, ci)| {
                let Some(ps) = ci.as_array() else { return };
                let c = c.borrow(py);
                if ps.len() != c.points.len() {
                    return;
                }
                c.points.iter().zip(ps).for_each(|(p, pi)| {
                    let Some(pi) = pi.as_array() else { return };
                    let mut p = p.borrow_mut(py);
                    p.kind = pi.first().and_then(plist::Value::as_signed_integer).unwrap_or(p.kind);
                    p.selected = pi.get(1).and_then(plist::Value::as_boolean).unwrap_or(false);
                });
            })
        });
    }
    /// Marks the points an SFD saved as selected: per contour its point
    /// count, then the indices.
    fn apply_selection(&self, sel: &plist::Value) {
        let Some(cs) = sel.as_array() else { return };
        Python::attach(|py| {
            self.contours.iter().zip(cs).for_each(|(c, ci)| {
                let Some(v) = ci.as_array() else { return };
                let idx: Vec<usize> = v.iter().filter_map(plist::Value::as_unsigned_integer).map(|i| i as usize).collect();
                let c = c.borrow(py);
                if idx.first() != Some(&c.points.len()) {
                    return;
                }
                idx[1..].iter().filter_map(|&i| c.points.get(i)).for_each(|p| p.borrow_mut(py).selected = true);
            })
        });
    }
    /// The points' selection as [`fontworks_core::splineutil::POINT_SELECTED`]
    /// keeps it: per contour its point count, then the indices.
    fn selection_marks(&self) -> plist::Value {
        Python::attach(|py| {
            plist::Value::Array(
                self.contours
                    .iter()
                    .map(|c| {
                        let c = c.borrow(py);
                        let n = c.points.len() as u64;
                        let idx = c.points.iter().enumerate().filter(|(_, p)| p.borrow(py).selected).map(|(i, _)| plist::Value::Integer((i as u64).into()));
                        plist::Value::Array(std::iter::once(plist::Value::Integer(n.into())).chain(idx).collect())
                    })
                    .collect(),
            )
        })
    }
    /// Runs a core operation on the layer as a glyph.
    fn with(&mut self, f: impl FnOnce(&mut Glyph, bool)) {
        let mut g = Glyph { contours: self.to_core(), ..Default::default() };
        f(&mut g, self.is_quadratic);
        *self = PyLayer::from_core(&g.contours, self.is_quadratic);
    }
    /// The contour objects a layer operation adds: shared, as FontForge
    /// appends the objects themselves. Their order must match the layer's.
    fn contours_of(o: &Bound<'_, PyAny>, quadratic: bool) -> PyResult<Vec<Py<PyContour>>> {
        let py = o.py();
        let one = |c: Py<PyContour>| -> PyResult<Py<PyContour>> {
            if c.borrow(py).is_quadratic != quadratic {
                return Err(pyo3::exceptions::PyTypeError::new_err("the contour's order differs from the layer's"));
            }
            Ok(c)
        };
        if let Ok(c) = o.extract::<Py<PyContour>>() {
            return Ok(vec![one(c)?]);
        }
        if let Ok(l) = o.extract::<PyRef<PyLayer>>() {
            return l.contours.iter().map(|c| one(c.clone_ref(py))).collect();
        }
        o.try_iter()?.map(|c| one(c?.extract::<Py<PyContour>>()?)).collect()
    }
}

#[pymethods]
impl PyLayer {
    #[new]
    #[pyo3(signature = (is_quadratic = false))]
    fn new(is_quadratic: bool) -> Self {
        PyLayer { is_quadratic, ..Default::default() }
    }
    fn __len__(&self) -> usize {
        self.contours.len()
    }
    fn __getitem__(&self, py: Python<'_>, i: isize) -> PyResult<Py<PyContour>> {
        let n = self.contours.len() as isize;
        let i = if i < 0 { i + n } else { i };
        self.contours.get(i as usize).map(|c| c.clone_ref(py)).ok_or_else(|| PyIndexError::new_err("contour index out of range"))
    }
    fn __setitem__(&mut self, py: Python<'_>, i: usize, c: &Bound<'_, PyAny>) -> PyResult<()> {
        let _ = py;
        let mut v = PyLayer::contours_of(c, self.is_quadratic)?;
        let slot = self.contours.get_mut(i).ok_or_else(|| PyIndexError::new_err("contour index out of range"))?;
        *slot = v.remove(0);
        Ok(())
    }
    fn __delitem__(&mut self, i: usize) -> PyResult<()> {
        if i >= self.contours.len() {
            return Err(PyIndexError::new_err("contour index out of range"));
        }
        self.contours.remove(i);
        Ok(())
    }
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        Ok(PyList::new(py, self.contours.iter().map(|c| c.clone_ref(py)))?.call_method0("__iter__")?.unbind())
    }
    fn __iadd__(&mut self, more: &Bound<'_, PyAny>) -> PyResult<()> {
        self.contours.extend(PyLayer::contours_of(more, self.is_quadratic)?);
        Ok(())
    }
    fn __add__(&self, more: &Bound<'_, PyAny>) -> PyResult<PyLayer> {
        let py = more.py();
        let mut out = PyLayer { contours: self.contours.iter().map(|c| c.clone_ref(py)).collect(), is_quadratic: self.is_quadratic };
        out.__iadd__(more)?;
        Ok(out)
    }
    fn boundingBox(&self) -> (f64, f64, f64, f64) {
        self.items().iter().filter(|c| !c.points.is_empty()).map(|c| c.boundingBox()).fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, c| (b.0.min(c.0), b.1.min(c.1), b.2.max(c.2), b.3.max(c.3)))
    }
    fn transform(&mut self, m: (f64, f64, f64, f64, f64, f64)) {
        Python::attach(|py| self.contours.iter().for_each(|c| c.borrow(py).points.iter().for_each(|p| p.borrow_mut(py).transform(m))));
    }
    fn removeOverlap(&mut self) -> PyResult<()> {
        self.check()?;
        self.with(|g, q| fontworks_core::splineutil::splineoverlap::overlap(g, fontworks_core::splineutil::splineoverlap::Overlap::Remove, q));
        Ok(())
    }
    #[pyo3(signature = (*args))]
    fn simplify(&mut self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        self.check()?;
        if self.to_core().is_empty() {
            return Ok(());
        }
        let smpl = api_more::simplify_info(args, api_more::SIMPLIFY_UNITS, api_more::SimplifyAt::Layer)?;
        self.with(|g, q| fontworks_core::splineutil::simplify(g, &smpl, None, q));
        Ok(())
    }
    /// Rounds every point by itself, as PyFFLayer_Round does.
    #[pyo3(signature = (factor = 1.0))]
    fn round(&mut self, factor: f64) -> PyResult<()> {
        Python::attach(|py| {
            self.contours.iter().for_each(|c| {
                c.borrow(py).points.iter().for_each(|p| {
                    let mut p = p.borrow_mut(py);
                    p.x = (p.x * factor).round_ties_even() / factor;
                    p.y = (p.y * factor).round_ties_even() / factor;
                })
            })
        });
        Ok(())
    }
    #[pyo3(signature = (*args))]
    fn addExtrema(&mut self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let (mode, emsize) = api_more::extrema_args(args)?;
        self.check()?;
        self.with(|g, q| fontworks_core::splineutil::add_extrema(g, mode, emsize, q));
        Ok(())
    }
    /// Round-trips the layer through splines: empty contours drop out, and
    /// one that cannot become splines is an error (the layer is left as is).
    fn correctDirection(&mut self) -> PyResult<()> {
        self.check()?;
        self.with(|g, q| drop(fontworks_core::ops::ff_correct_direction(g, q)));
        Ok(())
    }
    #[pyo3(signature = (*args, **kw))]
    fn stroke<'py>(slf: Bound<'py, Self>, args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<Bound<'py, Self>> {
        let si = api_more::stroke_args(args, kw)?;
        slf.borrow().check()?;
        slf.borrow_mut().with(|g, q| fontworks_core::splineutil::splinestroke::stroke_glyph(g, &si, q));
        Ok(slf)
    }
    /// Converts every contour to quadratic or cubic splines; empty ones
    /// drop out, as FontForge rebuilds the layer from its splines.
    #[setter]
    fn set_is_quadratic(&mut self, v: &Bound<'_, PyAny>) -> PyResult<()> {
        let v = v.is_truthy()?;
        if v == self.is_quadratic {
            return Ok(());
        }
        let names: Vec<Option<String>> = self.items().iter().filter(|c| !c.points.is_empty()).map(|c| c.name.clone()).collect();
        let cs = fontworks_core::order2::convert(&self.to_core(), v);
        *self = PyLayer::from_core(&cs, v);
        Python::attach(|py| self.contours.iter().zip(names).for_each(|(c, n)| c.borrow_mut(py).name = n));
        Ok(())
    }
    fn dup(&self) -> Self {
        Python::attach(|py| PyLayer { contours: self.items().iter().map(|c| Py::new(py, c.dup()).unwrap()).collect(), is_quadratic: self.is_quadratic })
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
            let bridged = api_glyph::types_to_core(&mut font.glyphs[i]);
            f(&snapshot, &mut font.glyphs[i], q);
            api_glyph::types_from_core(&mut font.glyphs[i], bridged);
            font.glyphs[i].mark_changed();
            // A change makes an earlier validation stale (SCCharChangedUpdate).
            font.glyphs[i].lib.remove(&format!("{}validated", fontworks_core::ATTR_PREFIX));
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
        // A glyph holding only alternates has no code point of its own.
        self.with(|f, i| if f.glyphs[i].lib.get(&format!("{}noprimary", fontworks_core::ATTR_PREFIX)).and_then(plist::Value::as_boolean) == Some(true) { -1 } else { f.glyphs[i].unicode().map_or(-1, |c| c as i64) })
    }
    #[setter]
    fn set_unicode(&self, u: i64) -> PyResult<()> {
        self.edit(|_, g, _| g.unicodes = char::from_u32(u as u32).filter(|_| u >= 0).into_iter().collect())?;
        self.with(|f, _| f.reindex())
    }
    #[getter]
    fn width(&self) -> PyResult<i64> {
        // FontForge keeps widths as integers.
        self.with(|f, i| f.glyphs[i].advance.round() as i64)
    }
    #[setter]
    fn set_width(&self, w: f64) -> PyResult<()> {
        self.edit(|_, g, _| {
            g.advance = w as f64;
            g.lib.remove(&format!("{}widthset", fontworks_core::ATTR_PREFIX));
        })
    }
    #[getter]
    fn vwidth(&self) -> PyResult<i64> {
        self.with(|f, i| f.glyphs[i].height.unwrap_or(f.metrics.units_per_em).round() as i64)
    }
    #[setter]
    fn set_vwidth(&self, h: f64) -> PyResult<()> {
        self.edit(|_, g, _| g.height = Some(h as f64))
    }
    #[getter]
    fn left_side_bearing(&self) -> PyResult<f64> {
        self.with(|f, i| f.exact_bounds(i).map_or(0.0, |b| b.0))
    }
    #[setter]
    fn set_left_side_bearing(&self, v: f64) -> PyResult<()> {
        self.edit(|f, g, _| {
            let lsb = f.index_of(&g.name).and_then(|i| f.bounds(i)).map_or(0.0, |b| b.0);
            let d = v as f64 - lsb;
            fontworks_core::ops::transform(g, [1.0, 0.0, 0.0, 1.0, d, 0.0]);
            g.advance += d;
        })
    }
    #[getter]
    fn right_side_bearing(&self) -> PyResult<f64> {
        self.with(|f, i| f.exact_bounds(i).map_or(f.glyphs[i].advance as f64, |b| f.glyphs[i].advance as f64 - b.2))
    }
    #[setter]
    fn set_right_side_bearing(&self, v: f64) -> PyResult<()> {
        self.edit(|f, g, _| {
            let right = f.index_of(&g.name).and_then(|i| f.bounds(i)).map_or(0.0, |b| b.2);
            g.advance = right + v as f64;
        })
    }
    #[getter]
    fn foreground(&self) -> PyResult<PyLayer> {
        self.with(|f, i| api_glyph::load_layer(f, &f.glyphs[i], 1).unwrap_or_default())
    }
    #[setter]
    fn set_foreground(&self, l: PyLayer) -> PyResult<()> {
        self.with(|f, i| {
            let font = f.clone();
            api_glyph::store_layer(&font, &mut f.glyphs[i], 1, &l, api_glyph::PC_ALL | api_glyph::PC_BY_GEOM)
        })?
    }
    #[getter]
    fn background(&self) -> PyResult<PyLayer> {
        self.with(|f, i| api_glyph::load_layer(f, &f.glyphs[i], 0).unwrap_or_default())
    }
    #[setter]
    fn set_background(&self, l: PyLayer) -> PyResult<()> {
        self.with(|f, i| {
            let font = f.clone();
            api_glyph::store_layer(&font, &mut f.glyphs[i], 0, &l, api_glyph::PC_ALL | api_glyph::PC_BY_GEOM)
        })?
    }
    #[getter]
    fn layer_cnt(&self) -> PyResult<usize> {
        // Every glyph has the font's layers (sc->layer_cnt).
        self.with(|f, i| 2 + f.layer_names().len().max(f.glyphs[i].layers.len()))
    }
    #[getter]
    fn references(&self) -> PyResult<Vec<(String, (f64, f64, f64, f64, f64, f64), bool)>> {
        // (name, transform, selected), as FontForge reports them.
        self.with(|f, i| {
            let sel = f.glyphs[i].lib.get(&format!("{}refselected", fontworks_core::ATTR_PREFIX)).and_then(plist::Value::as_array).cloned().unwrap_or_default();
            f.glyphs[i].components.iter().enumerate().map(|(k, c)| (c.base.clone(), {
                let t = c.transform;
                (t[0], t[1], t[2], t[3], t[4], t[5])
            }, sel.get(k).and_then(plist::Value::as_boolean).unwrap_or(false))).collect()
        })
    }
    #[setter]
    fn set_references(&self, refs: Vec<Bound<'_, PyTuple>>) -> PyResult<()> {
        let refs: Vec<(String, (f64, f64, f64, f64, f64, f64))> = refs.iter().map(|t| Ok((t.get_item(0)?.extract()?, t.get_item(1)?.extract()?))).collect::<PyResult<_>>()?;
        self.edit(|_, g, _| {
            g.components = refs.iter().map(|(b, m)| fontworks_core::Component { base: b.clone(), transform: [m.0, m.1, m.2, m.3, m.4, m.5].map(|v| v as f64) }).collect()
        })
    }
    #[pyo3(signature = (name, matrix = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)))]
    fn addReference(&self, name: String, matrix: (f64, f64, f64, f64, f64, f64)) -> PyResult<()> {
        self.edit(|_, g, _| g.components.push(fontworks_core::Component { base: name, transform: [matrix.0, matrix.1, matrix.2, matrix.3, matrix.4, matrix.5].map(|v| v as f64) }))
    }
    /// (class, type, x, y), plus the ligature index for ligature anchors,
    /// as FontForge reports them.
    #[getter]
    fn anchorPoints(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let items = self.with(|f, i| {
            let g = &f.glyphs[i];
            // Ligature carets (caret_N anchors) are not anchor points.
            g.anchors.iter().zip(fontworks_core::anchor_kinds(g)).filter(|(a, _)| !a.name.starts_with("caret_")).map(|(a, (k, idx))| (a.name.trim_start_matches('_').to_string(), k, a.x, a.y, idx)).collect::<Vec<_>>()
        })?;
        let t: Vec<Bound<'_, PyAny>> = items
            .into_iter()
            .map(|(n, k, x, y, idx)| if k == "ligature" { (n, k, x, y, idx).into_pyobject(py).map(|t| t.into_any()) } else { (n, k, x, y).into_pyobject(py).map(|t| t.into_any()) })
            .collect::<PyResult<_>>()?;
        Ok(PyTuple::new(py, t)?.into_any().unbind())
    }
    #[setter]
    fn set_anchorPoints(&self, value: Vec<Bound<'_, PyTuple>>) -> PyResult<()> {
        let parsed: Vec<(fontworks_core::Anchor, (String, i64))> = value.iter().map(anchor_from_tuple).collect::<PyResult<_>>()?;
        self.edit(|_, g, _| {
            // Ligature carets stay; they are not anchor points.
            let carets: Vec<fontworks_core::Anchor> = g.anchors.iter().filter(|a| a.name.starts_with("caret_")).cloned().collect();
            g.anchors = parsed.iter().map(|(a, _)| a.clone()).collect();
            fontworks_core::set_anchor_kinds(g, &parsed.iter().map(|(_, k)| k.clone()).collect::<Vec<_>>());
            g.anchors.extend(carets);
        })
    }
    #[pyo3(signature = (class, kind, x, y, lig_index = -1))]
    fn addAnchorPoint(&self, py: Python<'_>, class: String, kind: String, x: f64, y: f64, lig_index: i64) -> PyResult<()> {
        let (a, k) = anchor_from_tuple(&PyTuple::new(py, [class.into_pyobject(py)?.into_any(), kind.into_pyobject(py)?.into_any(), x.into_pyobject(py)?.into_any(), y.into_pyobject(py)?.into_any(), lig_index.into_pyobject(py)?.into_any()])?)?;
        // FontForge puts a new anchor point first.
        self.edit(|_, g, _| {
            let mut kinds = fontworks_core::anchor_kinds(g);
            g.anchors.insert(0, a);
            kinds.insert(0, k);
            fontworks_core::set_anchor_kinds(g, &kinds);
        })
    }
    #[getter]
    fn hhints<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        // A tuple of (start, width) tuples, as FontForge gives them.
        let h = self.with(|f, i| fontworks_core::splinesave::glyph_hint_tuples(&f.glyphs[i]).0)?;
        PyTuple::new(py, h)
    }
    #[getter]
    fn vhints<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        let v = self.with(|f, i| fontworks_core::splinesave::glyph_hint_tuples(&f.glyphs[i]).1)?;
        PyTuple::new(py, v)
    }
    #[setter]
    fn set_hhints(&self, h: Vec<(f64, f64)>) -> PyResult<()> {
        self.edit(|_, g, _| g.stems.h = h.iter().map(|(a, w)| hint_in(*a, *w)).collect())
    }
    #[setter]
    fn set_vhints(&self, v: Vec<(f64, f64)>) -> PyResult<()> {
        self.edit(|_, g, _| g.stems.v = v.iter().map(|(a, w)| hint_in(*a, *w)).collect())
    }
    #[getter]
    fn ttinstrs<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> {
        // Only instructions the glyph has; none for an unhinted glyph.
        let code = self.with(|f, i| if f.glyphs[i].instructions.is_some() || f.programs.is_some() { fontworks_core::hinting::glyph_program(f, i) } else { Vec::new() })?;
        Ok(PyBytes::new(py, &code))
    }
    #[setter]
    fn set_ttinstrs(&self, code: Vec<u8>) -> PyResult<()> {
        self.edit(|_, g, _| g.instructions = Some(code))
    }
    #[getter]
    fn color(&self) -> PyResult<i64> {
        self.with(|f, i| {
            // FontForge's COLOR_DEFAULT reads as -2.
            let raw = f.glyphs[i].lib.get(&format!("{}color", fontworks_core::ATTR_PREFIX)).and_then(plist::Value::as_signed_integer);
            f.glyphs[i].mark.as_deref().map_or(raw.unwrap_or(-2), |m| {
                let v: Vec<f64> = m.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                v.iter().take(3).fold(0i64, |acc, c| acc << 8 | (c * 255.0).round() as i64)
            })
        })
    }
    #[setter]
    fn set_color(&self, c: i64) -> PyResult<()> {
        self.edit(|_, g, _| {
            g.mark = (c >= 0).then(|| format!("{},{},{},1", ((c >> 16) & 255) as f64 / 255.0, ((c >> 8) & 255) as f64 / 255.0, (c & 255) as f64 / 255.0));
            let key = format!("{}color", fontworks_core::ATTR_PREFIX);
            if c < 0 && c != -2 {
                g.lib.insert(key, plist::Value::Integer(c.into()));
            } else {
                g.lib.remove(&key);
            }
        })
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
    fn encoding(&self) -> PyResult<i64> {
        self.with(|f, i| encoding_slots(f)[i])
    }
    #[getter]
    fn originalgid(&self) -> PyResult<usize> {
        // orig_pos: an SFD's own numbering, else the glyph's index.
        self.with(|f, i| f.glyphs[i].lib.get(&format!("{}orig", fontworks_core::ATTR_PREFIX)).and_then(plist::Value::as_signed_integer).map_or(i, |o| o as usize))
    }
    #[getter]
    fn font(&self, py: Python<'_>) -> PyResult<Py<PyFont>> {
        font_obj(py, &self.f)
    }
    #[pyo3(signature = (layer = None))]
    fn boundingBox(&self, layer: Option<Bound<'_, PyAny>>) -> PyResult<(f64, f64, f64, f64)> {
        // The foreground with its references, and, with no layer named,
        // every other layer but the background too.
        let fore = |f: &Font, i: usize| f.exact_bounds(i);
        let union = |a: Option<(f64, f64, f64, f64)>, b: Option<(f64, f64, f64, f64)>| match (a, b) {
            (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))),
            (a, b) => a.or(b),
        };
        let of_layer = |f: &Font, i: usize, li: i64| -> Option<(f64, f64, f64, f64)> {
            if li == 1 {
                return fore(f, i);
            }
            let l = api_glyph::load_layer(f, &f.glyphs[i], li)?;
            fontworks_core::path_bounds(&l.to_core().iter().flat_map(|c| c.path()).collect::<Vec<_>>())
        };
        let b = match layer {
            Some(layer) => self.with(|f, i| api_glyph::layer_arg_pub(f, &layer).map(|li| of_layer(f, i, li)))??,
            None => self.with(|f, i| (2..2 + f.layer_names().len() as i64).fold(fore(f, i), |acc, li| union(acc, of_layer(f, i, li))))?,
        };
        Ok(b.unwrap_or((0.0, 0.0, 0.0, 0.0)))
    }
    #[pyo3(signature = (matrix, flags = None))]
    /// PyFFGlyph_Transform: FVTrans on every layer, references taking the
    /// whole transform; flags "partialRefs" and "round".
    fn transform(&self, matrix: (f64, f64, f64, f64, f64, f64), flags: Option<Bound<'_, PyAny>>) -> PyResult<()> {
        let words = trans_flags(flags.as_ref(), &["partialRefs", "round"])?;
        let flags = fontworks_core::fvtrans::Flags { all_layers: true, partial_refs: words.contains(&"partialRefs".to_string()), round: words.contains(&"round".to_string()), ..Default::default() };
        let m = [matrix.0, matrix.1, matrix.2, matrix.3, matrix.4, matrix.5];
        let name = self.name.clone();
        let mut s = self.f.lock().unwrap();
        let i = s.font.index_of(&name).ok_or_else(|| PyKeyError::new_err("no such glyph"))?;
        fontworks_core::fvtrans::trans_glyph(&mut s.font, i, m, &[], flags);
        Ok(())
    }
    fn removeOverlap(&self) -> PyResult<()> {
        self.edit(|_, g, q| fontworks_core::splineutil::splineoverlap::overlap(g, fontworks_core::splineutil::splineoverlap::Overlap::Remove, q))
    }
    fn intersect(&self) -> PyResult<()> {
        self.edit(|_, g, q| fontworks_core::splineutil::splineoverlap::overlap(g, fontworks_core::splineutil::splineoverlap::Overlap::Intersect, q))
    }
    #[pyo3(signature = (*args))]
    fn simplify(&self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let em = self.with(|f, _| api_more::em_of(f))?;
        let smpl = api_more::simplify_info(args, fontworks_core::splineutil::Simplify::for_em(em), api_more::SimplifyAt::Glyph)?;
        self.edit(|_, g, q| fontworks_core::splineutil::simplify(g, &smpl, Some(em), q))
    }
    #[pyo3(signature = (factor = 1.0))]
    fn round(&self, factor: f64) -> PyResult<()> {
        self.edit(|_, g, q| fontworks_core::splineutil::round_glyph(g, factor, q))
    }
    /// The glyph's own em size, whatever `emsize` says (PyFFGlyph_AddExtrema).
    #[pyo3(signature = (*args))]
    fn addExtrema(&self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let (mode, _) = api_more::extrema_args(args)?;
        self.edit(|f, g, q| fontworks_core::splineutil::add_extrema(g, mode, api_more::em_of(f), q))
    }
    fn correctDirection(&self) -> PyResult<()> {
        self.edit(|_, g, q| drop(fontworks_core::ops::ff_correct_direction(g, q)))
    }
    fn canonicalStart(&self) -> PyResult<()> {
        self.edit(|_, g, q| fontworks_core::splineutil::canonical_start(g, q))
    }
    /// PyFFGlyph_autoHint: SplineCharAutoHint, returning the glyph.
    fn autoHint(slf: Bound<'_, Self>) -> PyResult<Bound<'_, Self>> {
        slf.borrow().with(|f, i| fontworks_core::splinesave::autohint_glyph(f, i))?;
        Ok(slf)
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
    #[pyo3(signature = (*args, **kw))]
    fn stroke<'py>(slf: Bound<'py, Self>, args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<Bound<'py, Self>> {
        let si = api_more::stroke_args(args, kw)?;
        slf.borrow().edit(|_, g, q| fontworks_core::splineutil::splinestroke::stroke_glyph(g, &si, q))?;
        Ok(slf)
    }
    #[pyo3(signature = (name = None))]
    fn unlinkRef(&self, name: Option<String>) -> PyResult<()> {
        let mut found = true;
        self.edit(|f, g, _| found = fontworks_core::ops::unlink_refs(f, g, name.as_deref()))?;
        match name {
            Some(n) if !found => Err(pyo3::exceptions::PyEnvironmentError::new_err(format!("No reference named {n} found in glyph {}", self.name))),
            _ => Ok(()),
        }
    }
    /// PyFFGlyph_Build: SCBuildComposit when the glyph is buildable.
    #[pyo3(signature = (accent_hint = None))]
    fn build(&self, accent_hint: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
        // Only True itself asks for the user decomposition's accents.
        let hint = accent_hint.is_some_and(|h| h.is(&*pyo3::types::PyBool::new(h.py(), true)));
        let mut s = self.f.lock().unwrap();
        let i = s.font.index_of(&self.name).ok_or_else(|| PyKeyError::new_err(format!("no glyph {}", self.name)))?;
        let State { font, ref_cache, .. } = &mut *s;
        fontworks_core::splineutil::fvcomposite::glyph_build(font, i, hint, ref_cache);
        Ok(())
    }
    fn clear(&self) -> PyResult<()> {
        self.edit(|_, g, _| {
            g.contours.clear();
            g.components.clear();
        })
    }
    fn isWorthOutputting(&self) -> PyResult<bool> {
        // SCWorthOutputting: it draws, its width was set, it has anchors,
        // or other glyphs use it.
        self.with(|f, i| f.worth_outputting(i))
    }
    #[pyo3(name = "import")]
    fn import_(&self, file: PathBuf) -> PyResult<()> {
        let r = self.with(|f, i| fontworks_core::autotrace::import(f, &file).map(|img| f.glyphs[i].image = Some(img)))?;
        r.map_err(err)
    }
    /// `glyph.export(filename, [pixelsize, bitdepth])` or with keywords
    /// `layer`, `pixelsize`, `bitdepth`, `usetransform`, `usesystem`,
    /// `asksystem` (PyFFGlyph_export): an image by extension (`.xbm`
    /// always 1-bit, `.bmp`, `.png`) through FontForge's rasterizer, else
    /// a drawing (`.eps` `.ps` `.art`, `.pdf`, `.svg`, `.glif` `.glif2`
    /// `.glif3`). As in FontForge, the `layer` keyword is read but only
    /// the positional form chooses the layer of a drawing.
    #[pyo3(signature = (file, *args, **kw))]
    fn export(&self, py: Python<'_>, file: PathBuf, args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let _ = py;
        let (mut pixels, mut bits) = (100i64, 8i64);
        let (mut obj1, mut obj2) = (None, None);
        // "s|$Oiippp" with keywords; on failure the positional "s|OO".
        let keyword_form = args.is_empty()
            && kw.is_none_or(|kw| {
                kw.iter().all(|(k, v)| match k.extract::<String>().unwrap_or_default().as_str() {
                    "layer" => true,
                    "pixelsize" | "bitdepth" => v.extract::<i64>().is_ok(),
                    "usetransform" | "usesystem" | "asksystem" => v.is_truthy().is_ok(),
                    _ => false,
                })
            });
        if keyword_form {
            if let Some(kw) = kw {
                if let Some(v) = kw.get_item("pixelsize")? {
                    pixels = v.extract()?;
                }
                if let Some(v) = kw.get_item("bitdepth")? {
                    bits = v.extract()?;
                }
            }
        } else {
            if args.len() > 2 {
                return Err(pyo3::exceptions::PyTypeError::new_err(format!("export() takes at most 3 arguments ({} given)", args.len() + 1)));
            }
            obj1 = args.get_item(0).ok();
            obj2 = args.get_item(1).ok();
        }
        let name = file.to_string_lossy().to_string();
        let ext = name.rfind('.').map_or(name.clone(), |p| name[p..].to_string());
        let lower = ext.to_lowercase();
        let format = match lower.as_str() {
            ".xbm" => {
                bits = 1;
                Some(fontworks_core::cvexport::ImageFormat::Xbm)
            }
            ".bmp" => Some(fontworks_core::cvexport::ImageFormat::Bmp),
            ".png" => Some(fontworks_core::cvexport::ImageFormat::Png),
            _ => None,
        };
        let active = self.f.lock().unwrap().active_layer;
        let to_layer = |l: i64| if l == 0 { fontworks_core::cvexport::Layer::Back } else { fontworks_core::cvexport::Layer::Fore };
        if let Some(format) = format {
            let int = |o: &Bound<'_, PyAny>| -> PyResult<i64> {
                if o.is_instance_of::<pyo3::types::PyInt>() { o.extract() } else { Err(pyo3::exceptions::PySystemError::new_err("error return without exception set")) }
            };
            if let Some(o) = &obj1 {
                pixels = int(o)?;
            }
            if let Some(o) = &obj2 {
                bits = int(o)?;
            }
            let ok = self.with(|f, i| fontworks_core::cvexport::export_image(&name, f, i, to_layer(active), format, pixels as i32, bits as i32))?;
            if !ok {
                return Err(pyo3::exceptions::PyEnvironmentError::new_err(format!("Could not create image file \"{name}\"")));
            }
            return Ok(());
        }
        std::fs::File::create(&file).map_err(|e| pyo3::exceptions::PyIOError::new_err(format!("[Errno {}] {}: '{name}'", e.raw_os_error().unwrap_or(0), e)))?;
        let mut layer = active;
        if let Some(o) = &obj1 {
            layer = self.with(|f, _| api_glyph::layer_arg_pub(f, o))??;
        }
        let layer_cnt = self.with(|f, _| 2 + f.layer_names().len() as i64)?;
        if layer < 0 || layer >= layer_cnt {
            return Err(PyValueError::new_err("Layer is out of range"));
        }
        let l = to_layer(layer);
        let bytes: Vec<u8> = match lower.as_str() {
            ".eps" | ".ps" | ".art" => self.with(|f, i| fontworks_core::cvexport::eps(f, i, l, true))?.into_bytes(),
            ".pdf" => self.with(|f, i| fontworks_core::cvexport::pdf(f, i, l))?,
            ".svg" => self.with(|f, i| fontworks_core::svgexport::export(f, i))?.into_bytes(),
            ".glif" | ".glif3" => self.with(|f, i| fontworks_core::cvexport::glif(f, i, l, 3))?.into_bytes(),
            ".glif2" => self.with(|f, i| fontworks_core::cvexport::glif(f, i, l, 2))?.into_bytes(),
            _ => return Err(pyo3::exceptions::PyTypeError::new_err(format!("Unknown extension to export: {ext}"))),
        };
        std::fs::write(&file, bytes).map_err(err)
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
        // The pen draws into the glyph's active layer.
        let layer = self.f.lock().unwrap().active_layer;
        if replace {
            match layer {
                1 => self.clear()?,
                0 => self.edit(|_, g, _| g.background.clear())?,
                n => self.edit(|f, g, _| {
                    if let Some(name) = usize::try_from(n - 2).ok().and_then(|i| f.layers.get(i)) {
                        g.layers.remove(name);
                    }
                })?,
            }
        }
        Ok(PyPen { f: self.f.clone(), name: self.name.clone(), current: Vec::new(), quadratic: false, layer })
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
    /// The layer the pen was made for: 0 background, 1 foreground, then
    /// `font.layers` in order.
    layer: i64,
}

impl PyPen {
    fn finish(&mut self, closed: bool) {
        let mut pts = std::mem::take(&mut self.current);
        // A closed contour may be a single point; an open one needs two.
        if pts.is_empty() || pts.len() < 2 && !closed {
            return;
        }
        if closed {
            let last = pts[pts.len() - 1];
            if pts.len() > 1 && (pts[0].x - last.x).abs() < 1e-4 && (pts[0].y - last.y).abs() < 1e-4 {
                pts.pop();
                pts[0].typ = last.typ;
            } else {
                pts[0].typ = PointType::Line;
            }
        }
        let mut s = self.f.lock().unwrap();
        let font = &mut s.font;
        let Some(i) = font.index_of(&self.name) else { return };
        let contour = Contour { points: pts };
        match self.layer {
            0 => font.glyphs[i].background.push(contour),
            1 => {
                // The pen makes every point pt_curve (SplinePointCreate)
                // and categorizes none.
                let before = api_glyph::load_layer(font, &font.glyphs[i], 1).map(|l| l.point_info());
                font.glyphs[i].contours.push(contour.clone());
                if let Some(plist::Value::Array(mut info)) = before {
                    info.push(plist::Value::Array(contour.points.iter().map(|p| plist::Value::Array(vec![plist::Value::Integer(if p.on_curve() { 1 } else { 0 }.into()), plist::Value::Boolean(false)])).collect()));
                    font.glyphs[i].lib.insert(format!("{}points.1", fontworks_core::ATTR_PREFIX), plist::Value::Array(info));
                }
            }
            n => match usize::try_from(n - 2).ok().and_then(|l| font.layers.get(l)).cloned() {
                Some(name) => font.glyphs[i].layers.entry(name).or_default().push(contour),
                None => return,
            },
        }
        font.glyphs[i].mark_changed();
    }
}

/// Pen coordinates as (x, y) tuples or as plain numbers in pairs.
fn pen_points(args: &Bound<'_, PyTuple>) -> PyResult<Vec<(f64, f64)>> {
    let pts: Vec<(f64, f64)> = if args.iter().all(|a| a.extract::<f64>().is_ok()) {
        let v: Vec<f64> = args.extract()?;
        v.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect()
    } else {
        args.extract()?
    };
    if pts.is_empty() {
        return Err(PyValueError::new_err("a pen call needs a point"));
    }
    Ok(pts)
}

#[pymethods]
impl PyPen {
    #[pyo3(signature = (*args))]
    fn moveTo(&mut self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let p = pen_points(args)?[0];
        self.finish(false);
        self.current.push(Point { x: p.0 as f64, y: p.1 as f64, typ: PointType::Move, smooth: false });
        Ok(())
    }
    #[pyo3(signature = (*args))]
    fn lineTo(&mut self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let p = pen_points(args)?[0];
        self.current.push(Point { x: p.0 as f64, y: p.1 as f64, typ: PointType::Line, smooth: false });
        Ok(())
    }
    #[pyo3(signature = (*args))]
    fn curveTo(&mut self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let pts = pen_points(args)?;
        let n = pts.len();
        pts.iter().enumerate().for_each(|(i, p)| self.current.push(Point { x: p.0 as f64, y: p.1 as f64, typ: if i + 1 == n { PointType::Curve } else { PointType::OffCurve }, smooth: false }));
        Ok(())
    }
    #[pyo3(signature = (*args))]
    fn qCurveTo(&mut self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let pts: Vec<Option<(f64, f64)>> = if args.iter().any(|a| a.is_none()) { args.extract()? } else { pen_points(args)?.into_iter().map(Some).collect() };
        self.quadratic = true;
        let n = pts.len();
        pts.iter().flatten().enumerate().for_each(|(i, p)| self.current.push(Point { x: p.0 as f64, y: p.1 as f64, typ: if i + 1 == n { PointType::QCurve } else { PointType::OffCurve }, smooth: false }));
        Ok(())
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
            s.font.glyphs[i].components.push(fontworks_core::Component { base: name, transform: [m.0, m.1, m.2, m.3, m.4, m.5].map(|v| v as f64) });
        }
    }
}

// ------------------------------------------------------------------ fonts

#[pyclass(name = "font", module = "fontforge", weakref)]
struct PyFont {
    f: Shared,
}

fn shared(font: Font) -> Shared {
    let n = font.glyphs.len();
    let f = Arc::new(Mutex::new(State { ref_cache: fontworks_core::splineutil::fvcomposite::RefCache::of(&font), font, selected: vec![false; n], empty_selected: EmptySelection::default(), objects: Default::default(), glyph_objects: Default::default(), undo: Default::default(), active_layer: 1, cid_subfont: 0, new: false, closed: false, py_font: None }));
    api_module::register(&f);
    f
}

impl PyFont {
    fn glyph(&self, key: &Bound<'_, PyAny>) -> PyResult<PyGlyph> {
        let s = self.f.lock().unwrap();
        let i = if let Ok(name) = key.extract::<String>() {
            s.font.index_of(&name)
        } else {
            // An integer is an encoding slot (PyFF_FontIndex).
            let slot: i64 = key.extract().map_err(|_| pyo3::exceptions::PyTypeError::new_err("Index must be an integer or a string"))?;
            if slot < 0 || slot >= fontworks_core::encoding::enc_count(&s.font) {
                return Err(pyo3::exceptions::PyTypeError::new_err("Index out of bounds"));
            }
            encoding_slots(&s.font).iter().position(|v| *v == slot)
        };
        let i = i.ok_or_else(|| pyo3::exceptions::PyTypeError::new_err("No such glyph"))?;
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
            s.font.glyphs[i].mark_changed();
        });
    }
}

#[pymethods]
impl PyFont {
    #[new]
    fn new() -> Self {
        // FontForge's new fonts are empty, with an ISO 8859-1 encoding.
        let f = shared(Font::ff_new());
        f.lock().unwrap().new = true;
        api_module::call_hook("newFontHook", &f);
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
    /// `sf->weight`, the PostScript weight name.
    #[getter]
    fn weight(&self) -> String {
        let s = self.f.lock().unwrap();
        fontworks_core::pfminfo::weight_name(&s.font).unwrap_or_else(|| s.font.info.style.clone())
    }
    #[setter]
    fn set_weight(&self, v: String) {
        let mut s = self.f.lock().unwrap();
        fontworks_core::fontinfo::set(&mut s.font, "postscriptWeightName", Some(plist::Value::String(v.clone())));
        let mut info = s.font.info.clone();
        info.style = v;
        s.font.set_info(info);
    }
    /// A binary font's copyright is ASCII, as SFFillFromTTF strips it.
    #[getter]
    fn copyright(&self) -> String {
        let s = self.f.lock().unwrap();
        match s.font.source {
            fontworks_core::Source::Binary { .. } => fontworks_core::sfntnames::strip_to_ascii(&s.font.info.copyright),
            _ => s.font.info.copyright.clone(),
        }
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
        info.italic_angle = v as f64;
        s.font.set_info(info);
    }
    /// SFCapHeight: from the capitals' tops, -1e23 when there are none.
    #[getter]
    fn capHeight(&self) -> f64 {
        fontworks_core::metricsfiles::cap_and_x_height(&self.f.lock().unwrap().font).0.unwrap_or(-1e23)
    }
    #[setter]
    fn set_capHeight(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.cap_height = v as f64;
        s.font.set_info(info);
    }
    /// SFXHeight: from the lowercase tops, -1e23 when there are none.
    #[getter]
    fn xHeight(&self) -> f64 {
        fontworks_core::metricsfiles::cap_and_x_height(&self.f.lock().unwrap().font).1.unwrap_or(-1e23)
    }
    #[setter]
    fn set_xHeight(&self, v: f64) {
        let mut s = self.f.lock().unwrap();
        let mut info = s.font.info.clone();
        info.x_height = v as f64;
        s.font.set_info(info);
    }
    #[getter]
    fn fullname(&self) -> String {
        let s = self.f.lock().unwrap();
        let text = |v: Option<plist::Value>| v.and_then(|v| v.as_string().map(str::to_string));
        text(fontworks_core::fontinfo::get(&s.font, "postscriptFullName"))
            .or_else(|| text(s.font.extra.lib.get(&format!("{}fullname", fontworks_core::ATTR_PREFIX)).cloned()))
            .unwrap_or_else(|| format!("{} {}", s.font.info.family, s.font.info.style))
    }
    #[setter]
    fn set_fullname(&self, v: String) {
        let mut s = self.f.lock().unwrap();
        s.font.extra.lib.insert(format!("{}fullname", fontworks_core::ATTR_PREFIX), plist::Value::String(v.clone()));
        fontworks_core::fontinfo::set(&mut s.font, "postscriptFullName", Some(plist::Value::String(v.clone())));
        fontworks_core::fontinfo::set(&mut s.font, "openTypeNamePreferredFamilyName", None);
        let _ = v;
    }
    #[getter]
    fn em(&self) -> i64 {
        let s = self.f.lock().unwrap();
        (fontworks_core::pfminfo::ascent(&s.font) + fontworks_core::pfminfo::descent(&s.font)) as i64
    }
    /// Scales the font to a new em, as FontForge's em setter does.
    #[setter]
    fn set_em(&self, em: f64) {
        let mut s = self.f.lock().unwrap();
        let k = em as f64 / s.font.info.units_per_em;
        if (k - 1.0).abs() < 1e-6 {
            return;
        }
        let pfm = fontworks_core::pfminfo::scale_to_em(&mut s.font, em as i32);
        s.font.glyphs.iter_mut().for_each(|g| {
            fontworks_core::ops::transform(g, [k, 0.0, 0.0, k, 0.0, 0.0]);
            g.advance *= k;
            g.height = g.height.map(|h| h * k);
            g.anchors.iter_mut().for_each(|a| (a.x, a.y) = (a.x * k, a.y * k));
            g.mark_changed();
        });
        let mut info = s.font.info.clone();
        info.units_per_em = em as f64;
        for v in [&mut info.typo_ascender, &mut info.typo_descender, &mut info.typo_line_gap, &mut info.hhea_ascender, &mut info.hhea_descender, &mut info.hhea_line_gap, &mut info.win_ascent, &mut info.win_descent, &mut info.cap_height, &mut info.x_height] {
            *v *= k;
        }
        s.font.set_info(info);
        fontworks_core::pfminfo::store(&mut s.font, &pfm);
    }
    /// `sf->ascent`: the em's split, not the typo ascender.
    #[getter]
    fn ascent(&self) -> i64 {
        fontworks_core::pfminfo::ascent(&self.f.lock().unwrap().font) as i64
    }
    #[getter]
    fn descent(&self) -> i64 {
        fontworks_core::pfminfo::descent(&self.f.lock().unwrap().font) as i64
    }
    #[getter]
    fn path(&self) -> String {
        self.f.lock().unwrap().font.path.to_string_lossy().into_owned()
    }
    #[getter]
    fn is_quadratic(&self) -> bool {
        quadratic(&self.f.lock().unwrap().font)
    }
    /// Converts every layer to quadratic or cubic splines when the font's
    /// order differs (SFConvertToOrder2 / SFConvertToOrder3).
    #[setter]
    fn set_is_quadratic(&self, q: bool) {
        let mut s = self.f.lock().unwrap();
        if quadratic(&s.font) != q {
            fontworks_core::order2::convert_font(&mut s.font, q);
        }
        s.font.extra.lib.insert(format!("{}order2", fontworks_core::ATTR_PREFIX), plist::Value::Boolean(q));
    }
    /// The font's name strings, English first with FontForge's defaults
    /// for those it lacks (DefaultTTFEnglishNames).
    #[getter]
    fn sfnt_names(&self) -> Vec<(String, String, String)> {
        let s = self.f.lock().unwrap();
        const IDS: [&str; 26] = [
            "Copyright", "Family", "SubFamily", "UniqueID", "Fullname", "Version", "PostScriptName", "Trademark", "Manufacturer", "Designer", "Descriptor", "Vendor URL", "Designer URL", "License",
            "License URL", "", "Preferred Family", "Preferred Styles", "Compatible Full", "Sample Text", "CID findfont Name", "WWS Family", "WWS Subfamily", "Light Background", "Dark Background",
            "Variations PostScript Name Prefix",
        ];
        fontworks_core::sfntnames::sfnt_names(&s.font)
            .into_iter()
            .map(|(lang, id, text)| (langs::LANGUAGES.iter().find(|(_, l)| *l == lang).map_or(format!("{lang:#x}"), |(n, _)| n.to_string()), IDS[id].to_string(), text))
            .collect()
    }
    #[getter]
    fn encoding(&self) -> String {
        encoding_name(&self.f.lock().unwrap().font)
    }
    /// Changes the encoding: the slots glyphs sit in, not the glyphs.
    #[setter]
    fn set_encoding(&self, e: String) {
        let mut s = self.f.lock().unwrap();
        s.font.extra.lib.insert(format!("{}encoding", fontworks_core::ATTR_PREFIX), plist::Value::String(e));
        s.font.glyphs.iter_mut().for_each(|g| drop(g.lib.remove(&format!("{}slot", fontworks_core::ATTR_PREFIX))));
    }
    #[getter]
    fn selection(&self) -> PySelection {
        PySelection { f: self.f.clone() }
    }
    fn __len__(&self) -> usize {
        // PyFF_FontLength: the encoding map's slot count.
        fontworks_core::encoding::enc_count(&self.f.lock().unwrap().font) as usize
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
        // ("encoding") lists glyphs in slot order; the default is glyph order.
        let kind = args.get_item(0).ok().map(|a| a.extract::<String>()).transpose()?.unwrap_or_else(|| "GID".into());
        let by_encoding = match kind.to_lowercase().as_str() {
            "gid" => false,
            "encoding" => true,
            _ => return Err(pyo3::exceptions::PyTypeError::new_err("Unexpected type")),
        };
        let names: Vec<String> = {
            let s = self.f.lock().unwrap();
            // Only glyphs worth outputting (fontiter_iternextkey).
            let mut order: Vec<usize> = (0..s.font.glyphs.len()).filter(|&i| s.font.worth_outputting(i)).collect();
            if by_encoding {
                let slots = encoding_slots(&s.font);
                order.sort_by_key(|i| slots[*i]);
            }
            order.into_iter().map(|i| s.font.glyphs[i].name.clone()).collect()
        };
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
        // A new glyph is an em wide with its width not yet set (SFMakeChar).
        let width = s.font.info.units_per_em;
        s.font.add_glyph(&name, c, width).map_err(err)?;
        if let Some(i) = s.font.index_of(&name) {
            s.font.glyphs[i].lib.insert(format!("{}widthset", fontworks_core::ATTR_PREFIX), plist::Value::Boolean(false));
        }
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
        let _ = (bitmap_resolution, args);
        // One flag name or a sequence of them, as FontForge's gen_flags.
        let names: Vec<String> = match &flags {
            None => Vec::new(),
            Some(f) if f.is_none() => Vec::new(),
            Some(f) if f.is_instance_of::<PyString>() => vec![f.extract()?],
            Some(f) => f
                .try_iter()?
                .filter(|o| o.as_ref().map_or(true, |o| !o.is_none()))
                .map(|o| o?.extract::<String>().map_err(|_| pyo3::exceptions::PyTypeError::new_err("Bad flag list, must consist of strings only")))
                .collect::<PyResult<_>>()?,
        };
        let mut pfed = fontworks_core::pfed::Flags::default();
        // FontForge's fm_flags; no flags at all means its defaults (-1).
        let fm: i64 = if flags.as_ref().is_none_or(|f| f.is_none()) { -1 } else { names.iter().filter_map(|n| fontworks_core::metricsfiles::MetricsFlags::fm_flag(n)).fold(0, |a, b| a | b) };
        names.iter().try_for_each(|n| {
            match n.as_str() {
                "PfEd-comments" => pfed.comments = true,
                "PfEd-colors" => pfed.colors = true,
                "PfEd-lookups" => pfed.lookups = true,
                "PfEd-guides" | "PfEd-guidelines" => pfed.guides = true,
                "PfEd-background" => pfed.background = true,
                "PfEd-layers" => pfed.layers = true,
                "no-FFTM-table" => pfed.no_fftm = true,
                "afm" | "pfm" | "short-post" | "omit-instructions" | "apple" | "opentype" | "winkern" | "glyph-map-file" | "TeX-table" | "ofm" | "old-kern" | "symbol" | "dummy-dsig" | "dummy-DSIG" | "tfm" | "no-flex" | "no-hints" | "round" | "composites-in-afm"
                | "no-mac-names" | "no-special-null-cr" => {}
                other => return Err(PyValueError::new_err(format!("Unknown flag \"{other}\""))),
            }
            Ok(())
        })?;
        let mut s = self.f.lock().unwrap();
        let sizes: Vec<u16> = s.font.strikes.keys().copied().collect();
        // A name ending in "." takes its extension from the bitmap type.
        let file = if file.to_string_lossy().ends_with('.') {
            let ext = match bitmap_type.as_deref() {
                Some("otb") => "otb",
                Some("bdf") => "bdf",
                Some("pcf") => "pcf",
                Some("fnt") => "fnt",
                Some("palm") => "pdb",
                _ => return Err(PyValueError::new_err("an output name needs an extension")),
            };
            PathBuf::from(format!("{}{ext}", file.display()))
        } else {
            file
        };
        let metrics = fontworks_core::metricsfiles::MetricsFlags::from_fm_flags(fm, &file);
        fontworks_core::generate::prepare(&mut s.font, &file);
        fontworks_core::generate::generate_all(&s.font, &file, &sizes, &pfed, &metrics).map_err(err)?;
        // bitmap_type "bdf" also writes each strike beside the font, as <name>-<pixels>.bdf.
        if bitmap_type.as_deref() == Some("bdf") && file.extension().is_some_and(|e| e != "bdf") {
            let stem = file.with_extension("");
            for p in &sizes {
                let strike = fontworks_core::bitfonts::Strike::from_font(&s.font, *p);
                std::fs::write(format!("{}-{p}.bdf", stem.display()), fontworks_core::bitfonts::to_bdf(&strike)).map_err(err)?;
            }
        }
        Ok(())
    }
    #[pyo3(signature = (file = None))]
    fn save(&self, py: Python<'_>, file: Option<PathBuf>) -> PyResult<()> {
        self.store_persistent(py)?;
        let s = self.f.lock().unwrap();
        let path = file.unwrap_or_else(|| s.font.path.with_extension("sfd"));
        fontworks_core::generate::generate(&s.font, &path, &[]).map_err(err)
    }
    fn close(&self) {
        self.f.lock().unwrap().closed = true;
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
    fn interpolateFonts(&self, py: Python<'_>, fraction: f64, file: PathBuf) -> PyResult<Py<PyFont>> {
        let other = fontworks_core::open(&file).map_err(err)?;
        let (made, _) = fontworks_core::compare::interpolate(&self.f.lock().unwrap().font, &other, fraction as f64);
        font_obj(py, &shared(made))
    }
    #[pyo3(signature = (file, ignore_invalid = false))]
    fn mergeFeature(&self, file: PathBuf, ignore_invalid: bool) -> PyResult<()> {
        let fea = std::fs::read_to_string(&file).map_err(err)?;
        let mut s = self.f.lock().unwrap();
        fontworks_core::ot_read::merge_feature(&mut s.font, &fea, ignore_invalid).map_err(err)
    }
    /// The font's lookups, or one lookup, as FontForge writes a feature
    /// file.
    #[pyo3(signature = (file, lookup = None))]
    fn generateFeatureFile(&self, file: PathBuf, lookup: Option<String>) -> PyResult<()> {
        let fea = {
            let s = self.f.lock().unwrap();
            match lookup {
                Some(name) => fontworks_core::fea_write::write_lookup(&s.font, &name).ok_or_else(|| pyo3::exceptions::PyEnvironmentError::new_err(format!("No lookup named {name}")))?,
                None => fontworks_core::fea_write::write(&s.font),
            }
        };
        std::fs::write(file, fea).map_err(err)
    }
    fn mergeKern(&self, file: PathBuf) -> PyResult<()> {
        // An AFM, AMFM, TFM, OFM, PFM, feature or Mac resource file, as
        // FontForge's LoadKerningDataFromMetricsFile reads them.
        if !fontworks_core::metricsfiles::merge_kern(&mut self.f.lock().unwrap().font, &file) {
            return Err(pyo3::exceptions::PyEnvironmentError::new_err("No metrics data found"));
        }
        Ok(())
    }
    /// PyFFFont_Transform: FVTransFunc over the selection, on every layer
    /// unless "activeLayer"; "noWidth", "round", "simplePos", "kernClasses".
    #[pyo3(signature = (matrix, flags = None))]
    fn transform(&self, matrix: (f64, f64, f64, f64, f64, f64), flags: Option<Bound<'_, PyAny>>) -> PyResult<()> {
        let words = trans_flags(flags.as_ref(), &["activeLayer", "guide", "noWidth", "round", "simplePos", "kernClasses"])?;
        let has = |w: &str| words.iter().any(|x| x == w);
        let flags = fontworks_core::fvtrans::Flags { all_layers: !has("activeLayer"), keep_width: has("noWidth"), round: has("round"), scale_positioning: has("simplePos"), scale_kern_classes: has("kernClasses"), partial_refs: false };
        let mut s = self.f.lock().unwrap();
        let selected = s.selected.clone();
        fontworks_core::fvtrans::trans_font(&mut s.font, &selected, [matrix.0, matrix.1, matrix.2, matrix.3, matrix.4, matrix.5], false, flags);
        Ok(())
    }
    fn removeOverlap(&self) {
        self.each_selected(|_, g, q| fontworks_core::splineutil::splineoverlap::overlap(g, fontworks_core::splineutil::splineoverlap::Overlap::Remove, q));
    }
    /// _FVSimplify: glyphs worth outputting only.
    #[pyo3(signature = (*args))]
    fn simplify(&self, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let em = api_more::em_of(&self.f.lock().unwrap().font);
        let smpl = api_more::simplify_info(args, fontworks_core::splineutil::Simplify::for_em(em), api_more::SimplifyAt::Font)?;
        self.each_selected(|f, g, q| {
            if f.index_of(&g.name).is_some_and(|i| f.worth_outputting(i)) {
                fontworks_core::splineutil::simplify(g, &smpl, Some(em), q);
            }
        });
        Ok(())
    }
    #[pyo3(signature = (factor = 1.0))]
    fn round(&self, factor: f64) {
        self.each_selected(|_, g, q| fontworks_core::splineutil::round_glyph(g, factor, q));
    }
    /// FVAddExtrema: the arguments are ignored, only good extrema are added
    /// to glyphs worth outputting.
    #[pyo3(signature = (*args))]
    fn addExtrema(&self, args: &Bound<'_, PyTuple>) {
        let _ = args;
        self.each_selected(|f, g, q| {
            if f.index_of(&g.name).is_some_and(|i| f.worth_outputting(i)) {
                fontworks_core::splineutil::add_extrema(g, fontworks_core::splineutil::Extrema::OnlyGood, api_more::em_of(f), q);
            }
        });
    }
    fn correctDirection(&self) {
        self.each_selected(|f, g, q| fontworks_core::ops::ff_correct_direction_unlinking(f, g, q));
    }
    /// FVAutoHint: the selected glyphs worth outputting.
    fn autoHint(&self) {
        let mut s = self.f.lock().unwrap();
        let sel = s.selected.clone();
        fontworks_core::splinesave::autohint_selected(&mut s.font, &sel);
    }
    /// FVAutoInstr: FontForge's instructions for the selected glyphs.
    fn autoInstr(&self) {
        let mut s = self.f.lock().unwrap();
        let sel = s.selected.clone();
        let all = !sel.is_empty() && sel.iter().all(|b| *b);
        fontworks_core::splinesave::auto_instr_selected(&mut s.font, &sel, all);
    }
    /// MakeItalic with Parse_ItalicArgs's arguments (positional in its
    /// keyword order; FontForge binds `descent_serifs` to the diagonal
    /// serif flag and `diagonal_serifs` to deserifing descenders).
    #[pyo3(signature = (*args, **kw))]
    fn italicize(&self, args: &Bound<'_, pyo3::types::PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        use fontworks_core::splineutil::scstyles::italic::{make_italic, ItalicInfo, SerifType, Squash};
        const KEYS: [&str; 26] = [
            "italic_angle", "ia", "lc_condense", "lc", "uc_condense", "uc", "symbol_condense", "symbol", "deserif_flat", "deserif_slant", "deserif_pen", "baseline_serifs", "xheight_serifs", "ascent_serifs", "descent_serifs",
            "diagonal_serifs", "a", "f", "u0444", "u0438", "u043f", "u0442", "u0448", "u0452", "u045f", "xheight_percent",
        ];
        if args.len() > KEYS.len() {
            return Err(pyo3::exceptions::PyTypeError::new_err(format!("function takes at most {} arguments ({} given)", KEYS.len(), args.len())));
        }
        let mut vals: Vec<Option<Bound<'_, PyAny>>> = vec![None; KEYS.len()];
        for (i, a) in args.iter().enumerate() {
            vals[i] = Some(a);
        }
        if let Some(kw) = kw {
            for (k, v) in kw.iter() {
                let k: String = k.extract()?;
                let Some(i) = KEYS.iter().position(|n| *n == k) else {
                    return Err(pyo3::exceptions::PyTypeError::new_err(format!("'{k}' is an invalid keyword argument for this function")));
                };
                vals[i] = Some(v);
            }
        }
        let mut ii = ItalicInfo::default();
        let get_f = |i: usize| -> PyResult<Option<f64>> { vals[i].as_ref().map(|v| v.extract::<f64>()).transpose() };
        let get_i = |i: usize| -> PyResult<Option<i64>> { vals[i].as_ref().map(|v| v.extract::<i64>()).transpose() };
        for i in [0, 1] {
            if let Some(v) = get_f(i)? {
                ii.italic_angle = v;
            }
        }
        let squash = |v: &Bound<'_, PyAny>| -> PyResult<Squash> {
            if let Ok(f) = v.cast::<pyo3::types::PyFloat>() {
                return Ok(Squash::all(f.value()));
            }
            let (lsb, stem, counter, rsb): (f64, f64, f64, f64) = v.extract()?;
            Ok(Squash { lsb, stem, counter, rsb })
        };
        for (pair, slot) in [((2, 3), 0), ((4, 5), 1), ((6, 7), 2)] {
            let v = vals[pair.1].as_ref().or(vals[pair.0].as_ref());
            if let Some(v) = v {
                let q = squash(v)?;
                match slot {
                    0 => ii.lc = q,
                    1 => ii.uc = q,
                    _ => ii.neither = q,
                }
            }
        }
        let flag = |i: usize, d: bool| -> PyResult<bool> { Ok(get_i(i)?.map_or(d, |v| v != 0)) };
        let (flat, slant, pen) = (flag(8, false)?, flag(9, false)?, flag(10, false)?);
        if flat {
            ii.secondary_serif = SerifType::Flat;
        } else if slant {
            ii.secondary_serif = SerifType::SimpleSlant;
        } else if pen {
            ii.secondary_serif = SerifType::ComplexSlant;
        }
        let d = ItalicInfo::default();
        ii.transform_bottom_serifs = flag(11, d.transform_bottom_serifs)?;
        ii.transform_top_xh_serifs = flag(12, d.transform_top_xh_serifs)?;
        ii.transform_top_as_serifs = flag(13, d.transform_top_as_serifs)?;
        ii.transform_diagon_serifs = flag(14, d.transform_diagon_serifs)?;
        ii.pq_deserif = flag(15, d.pq_deserif)?;
        ii.a_from_d = flag(16, d.a_from_d)?;
        let f = get_i(17)?.unwrap_or(if d.f_long_tail { 2 } else if d.f_rotate_top { 1 } else { 0 });
        ii.f_long_tail = f == 2;
        ii.f_rotate_top = f == 1;
        ii.cyrl_phi = flag(18, d.cyrl_phi)?;
        ii.cyrl_i = flag(19, d.cyrl_i)?;
        ii.cyrl_pi = flag(20, d.cyrl_pi)?;
        ii.cyrl_te = flag(21, d.cyrl_te)?;
        ii.cyrl_sha = flag(22, d.cyrl_sha)?;
        ii.cyrl_dje = flag(23, d.cyrl_dje)?;
        ii.cyrl_dzhe = flag(24, d.cyrl_dzhe)?;
        if let Some(v) = get_f(25)? {
            ii.xheight_percent = v;
        }
        let mut s = self.f.lock().unwrap();
        let sel = s.selected.clone();
        // References keep the outlines they were made with (see RefSnapshot).
        let snap = fontworks_core::splineutil::scstyles::change::reference_snapshot(&s.font);
        fontworks_core::splineutil::scstyles::change::with_reference_snapshot(snap, || make_italic(&mut s.font, &sel, &mut ii));
        Ok(())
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
        let mut s = self.f.lock().unwrap();
        s.selected.iter_mut().for_each(|b| *b = true);
        s.empty_selected.clear(true);
    }
    fn none(&self) {
        let mut s = self.f.lock().unwrap();
        s.selected.iter_mut().for_each(|b| *b = false);
        s.empty_selected.clear(false);
    }
    fn invert(&self) {
        let mut s = self.f.lock().unwrap();
        s.selected.iter_mut().for_each(|b| *b = !*b);
        s.empty_selected.all = !s.empty_selected.all;
    }
    /// PyFFSelection_select: names, glyphs and integers (encoding slots, or
    /// code points after the "unicode" flag), with flag tuples ("more",
    /// "less", "unicode", "encoding", "singletons", "ranges") changing how
    /// what follows is taken. The selection is by encoding slot.
    #[pyo3(signature = (*items))]
    fn select(&self, items: &Bound<'_, PyTuple>) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let slots = encoding_slots(&s.font);
        let enc_count = fontworks_core::encoding::enc_count(&s.font);
        let (mut less, mut unicode, mut ranges) = (false, false, false);
        let mut range_first: Option<i64> = None;
        let mut mark = |s: &mut State, enc: i64, less: bool| {
            match slots.iter().position(|e| *e == enc) {
                Some(i) => s.selected[i] = !less,
                None => s.empty_selected.set(enc, !less),
            }
        };
        for (k, item) in items.iter().enumerate() {
            if !item.is_instance_of::<pyo3::types::PyString>() && item.cast::<pyo3::types::PySequence>().is_ok() {
                // FlagsFromTuple skips None entries.
                let words: Vec<String> = item.try_iter()?.filter(|w| w.as_ref().map_or(true, |w| !w.is_none())).map(|w| w?.extract::<String>()).collect::<PyResult<_>>()?;
                let has = |w: &str| words.iter().any(|x| x == w);
                if let Some(bad) = words.iter().find(|w| !["more", "less", "unicode", "encoding", "singletons", "ranges"].contains(&w.as_str())) {
                    return Err(PyValueError::new_err(format!("Unknown select flag: {bad}")));
                }
                if has("more") || has("less") {
                    less = has("less");
                } else if k == 0 {
                    s.selected.iter_mut().for_each(|b| *b = false);
                    s.empty_selected.clear(false);
                }
                if has("unicode") || has("encoding") {
                    unicode = has("unicode");
                }
                if has("singletons") || has("ranges") {
                    ranges = has("ranges");
                }
                range_first = None;
                continue;
            }
            if k == 0 {
                s.selected.iter_mut().for_each(|b| *b = false);
                s.empty_selected.clear(false);
            }
            // SFFindSlot: a glyph's slot, else the slot of the name's (or
            // number's) code point.
            let enc: i64 = if let Ok(name) = item.extract::<String>() {
                s.font.index_of(&name).map_or_else(|| fontworks_core::agl_unicode(&name).map_or(-1, |c| slot_of_unicode(&s.font, &slots, c as i64)), |i| slots[i])
            } else if let Ok(g) = item.extract::<PyRef<PyGlyph>>() {
                s.font.index_of(&g.name).map_or(-1, |i| slots[i])
            } else if let Ok(n) = item.extract::<i64>() {
                if unicode { char::from_u32(n as u32).and_then(|c| s.font.index_of_char(c)).map_or_else(|| slot_of_unicode(&s.font, &slots, n), |i| slots[i]) } else { n }
            } else {
                return Err(pyo3::exceptions::PyTypeError::new_err("Unexpected argument type"));
            };
            if enc < 0 || enc >= enc_count {
                return Err(PyValueError::new_err("Encoding is out of range"));
            }
            mark(&mut s, enc, less);
            if ranges {
                match range_first {
                    None => range_first = Some(enc),
                    Some(first) => (first.min(enc)..=first.max(enc)).for_each(|e| mark(&mut s, e, less)),
                }
            }
        }
        Ok(())
    }
    #[getter]
    fn byGlyphs(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        let glyphs = selected_by_slot(&s).into_iter().map(|(_, i)| Py::new(py, PyGlyph { f: self.f.clone(), name: s.font.glyphs[i].name.clone() })).collect::<PyResult<Vec<_>>>()?;
        Ok(pyo3::types::PyList::new(py, glyphs)?.call_method0("__iter__")?.unbind())
    }
    /// The selected encoding slots, in order.
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        let idx: Vec<i64> = selected_slots(&s).into_iter().map(|(e, _)| e).collect();
        Ok(pyo3::types::PyList::new(py, idx)?.call_method0("__iter__")?.unbind())
    }
}

/// The empty slot an encoding has for a code point (SFFindSlot), or -1.
fn slot_of_unicode(f: &Font, slots: &[i64], uni: i64) -> i64 {
    let size = encoding_size(f);
    // A Unicode encoding's slot is the code point.
    let candidates: Vec<i64> = if size > 256 { vec![uni] } else { (0..size).collect() };
    candidates.into_iter().find(|e| (0..size).contains(e) && fontworks_core::encoding::slot_unicode(f, *e) == uni && !slots.contains(e)).unwrap_or(-1)
}

/// The selected encoding slots in order, with their glyph (None for an
/// empty slot).
fn selected_slots(s: &State) -> Vec<(i64, Option<usize>)> {
    let slots = encoding_slots(&s.font);
    let mut v: Vec<(i64, Option<usize>)> = s.selected.iter().enumerate().filter(|(_, b)| **b).map(|(i, _)| (slots[i], Some(i))).collect();
    let used: std::collections::HashSet<i64> = slots.iter().copied().collect();
    let count = fontworks_core::encoding::enc_count(&s.font);
    if s.empty_selected.all {
        v.extend((0..count).filter(|e| !used.contains(e) && s.empty_selected.get(*e)).map(|e| (e, None)));
    } else {
        v.extend(s.empty_selected.flip.iter().filter(|e| (0..count).contains(*e) && !used.contains(e)).map(|e| (*e, None)));
    }
    v.sort();
    v
}

/// Selected glyphs as (encoding slot, glyph index), by slot.
fn selected_by_slot(s: &State) -> Vec<(i64, usize)> {
    let slots = encoding_slots(&s.font);
    let mut v: Vec<(i64, usize)> = s.selected.iter().enumerate().filter(|(_, b)| **b).map(|(i, _)| (slots[i], i)).collect();
    v.sort();
    v
}

/// The number of slots the font's encoding has before unencoded glyphs.
fn encoding_size(f: &Font) -> i64 {
    fontworks_core::encoding::encoding_size(f)
}

// ------------------------------------------------------- module functions

#[pyfunction]
#[pyo3(signature = (path, flags = None))]
fn open(py: Python<'_>, path: PathBuf, flags: Option<i64>) -> PyResult<Py<PyFont>> {
    let _ = flags;
    // LoadSplineFont: a file already open (FontOfFilename) is that font.
    let abs = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
    let already = api_module::OPEN.lock().unwrap().iter().find(|f| f.lock().is_ok_and(|s| !s.closed && std::path::absolute(&s.font.path).is_ok_and(|p| p == abs))).cloned();
    if let Some(f) = already {
        return font_obj(py, &f);
    }
    // FontForge reports a file it cannot open as an OSError.
    let f = shared(fontworks_core::open(&path).map_err(|e| pyo3::exceptions::PyOSError::new_err(e.to_string()))?);
    let font = font_obj(py, &f)?;
    font.borrow(py).load_persistent(py);
    api_module::call_hook("loadFontHook", &f);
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
#[pyo3(signature = (u, namelist = None))]
fn nameFromUnicode(u: i64, namelist: Option<String>) -> String {
    fontworks_core::namelist::name(namelist.as_deref().unwrap_or(fontworks_core::namelist::FOR_NEW_FONTS), u as u32)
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
fn parseTTInstrs<'py>(py: Python<'py>, text: &str) -> PyResult<Bound<'py, PyBytes>> {
    Ok(PyBytes::new(py, &fontworks_core::hinting::ff_parse(text, &[]).map_err(err)?))
}

#[pyfunction]
fn unParseTTInstrs<'py>(py: Python<'py>, code: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyBytes>> {
    let bytes: Vec<u8> = match code.extract::<Vec<u8>>() {
        Ok(b) => b,
        Err(_) => code.try_iter()?.map(|x| x?.extract::<u8>()).collect::<PyResult<_>>()?,
    };
    // PyBytes_FromString of _IVUnParseInstrs's text.
    Ok(PyBytes::new(py, fontworks_core::hinting::ff_unparse(&bytes).as_bytes()))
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
mod langs;
mod api_more;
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

guarded!(check_glyph; PyGlyph, PyPen, crate::api_glyph::PyLayerArray, crate::api_glyph::PyRefArray, crate::api_glyph::PyMathKern);
// The cvt object checks per method: its length and + do not (PyFFCvt_*).
guarded!(check_open; PyFont, PySelection, crate::api_glyph::PyLayerInfoArray, crate::api_glyph::PyLayerInfo, crate::api_glyph::PyPrivate, crate::api_glyph::PyMath, crate::api_glyph::PyDeviceTable);
