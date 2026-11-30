//! Module-level functions of `fontforge` beyond lib.rs, the autowidth
//! hook's glyph and context objects, and the pickling internals module.

use std::collections::HashMap;
use std::sync::Mutex;

use pyo3::exceptions::{PyEnvironmentError, PyTypeError};
use pyo3::types::PyModule;

use super::*;

/// Fonts open in this interpreter, for `fontforge.fonts()`.
/// Every font opened or made, as FontForge's fv_list keeps them until
/// they are closed.
pub(crate) static OPEN: Mutex<Vec<Shared>> = Mutex::new(Vec::new());
static PREFS: Mutex<Option<HashMap<String, Py<PyAny>>>> = Mutex::new(None);
static HOOKS: Mutex<Option<HashMap<String, Py<PyAny>>>> = Mutex::new(None);

pub(crate) fn register(f: &Shared) {
    OPEN.lock().unwrap().push(f.clone());
}

pub(crate) fn unregister(f: &Shared) {
    OPEN.lock().unwrap().retain(|s| !Arc::ptr_eq(s, f));
}

fn hook(name: &str) -> Option<Py<PyAny>> {
    Python::attach(|py| HOOKS.lock().unwrap().as_ref().and_then(|h| h.get(name).map(|o| o.clone_ref(py))))
}

fn set_hook(name: &str, o: Option<Py<PyAny>>) {
    let mut h = HOOKS.lock().unwrap();
    let h = h.get_or_insert_with(HashMap::new);
    match o {
        Some(o) => drop(h.insert(name.to_string(), o)),
        None => drop(h.remove(name)),
    }
}

pub(crate) fn separation_hook(_py: Python<'_>) -> Option<Py<PyAny>> {
    hook("separation")
}

fn hook_value(name: &str) -> Option<Py<PyAny>> {
    hook(name)
}

/// The OpenType script tag of a character (ISO 15924, lower case, with
/// OpenType's exceptions); `DFLT` for common and inherited characters.
pub fn script_tag(c: char) -> String {
    use unicode_script::UnicodeScript;
    let iso = c.script().short_name().to_lowercase();
    match iso.as_str() {
        "zyyy" | "zinh" | "zzzz" => "DFLT".into(),
        "hira" | "kana" => "kana".into(),
        "laoo" => "lao ".into(),
        "yiii" => "yi  ".into(),
        "nkoo" => "nko ".into(),
        "vaii" => "vai ".into(),
        "hani" => "hani".into(),
        other => other.to_string(),
    }
}

#[pyfunction]
pub fn scriptFromUnicode(u: u32) -> String {
    char::from_u32(u).map_or_else(|| "DFLT".into(), script_tag)
}

#[pyfunction]
pub fn hasSpiro() -> bool {
    false
}

#[pyfunction]
pub fn SpiroVersion() -> &'static str {
    ""
}

#[pyfunction]
pub fn getPrefs(py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
    use fontworks_core::prefs::Pref;
    let v = fontworks_core::prefs::get(name).ok_or_else(|| PyValueError::new_err(format!("Unknown preference item in getPrefs: {name}")))?;
    Ok(match v {
        Pref::Int(i) => i.into_pyobject(py)?.into_any().unbind(),
        Pref::Real(r) => r.into_pyobject(py)?.into_any().unbind(),
        Pref::Str(t) => t.into_pyobject(py)?.into_any().unbind(),
    })
}

#[pyfunction]
pub fn setPrefs(name: String, value: &Bound<'_, PyAny>) -> PyResult<()> {
    use fontworks_core::prefs::Pref;
    let v = if let Ok(i) = value.extract::<i64>() { Pref::Int(i) } else if let Ok(r) = value.extract::<f64>() { Pref::Real(r) } else { Pref::Str(value.extract()?) };
    if !fontworks_core::prefs::set(&name, v) {
        return Err(PyValueError::new_err(format!("Unknown preference item in setPrefs: {name}")));
    }
    PREFS.lock().unwrap().get_or_insert_with(HashMap::new).insert(name, value.clone().unbind());
    Ok(())
}

fn prefs_file() -> PathBuf {
    PathBuf::from(userConfigPath()).join("prefs")
}

#[pyfunction]
pub fn savePrefs(py: Python<'_>) -> PyResult<()> {
    let text: String = PREFS.lock().unwrap().as_ref().map_or_else(String::new, |p| {
        let mut keys: Vec<&String> = p.keys().collect();
        keys.sort();
        keys.into_iter().filter_map(|k| Some(format!("{k}:\t{}\n", p[k].bind(py).repr().ok()?))).collect()
    });
    std::fs::create_dir_all(userConfigPath()).map_err(err)?;
    std::fs::write(prefs_file(), text).map_err(err)
}

#[pyfunction]
pub fn loadPrefs(py: Python<'_>) -> PyResult<()> {
    let Ok(text) = std::fs::read_to_string(prefs_file()) else { return Ok(()) };
    let eval = py.import("ast")?.getattr("literal_eval")?;
    let mut p = PREFS.lock().unwrap();
    let p = p.get_or_insert_with(HashMap::new);
    text.lines().filter_map(|l| l.split_once(":\t")).for_each(|(k, v)| {
        if let Ok(o) = eval.call1((v,)) {
            p.insert(k.to_string(), o.unbind());
        }
    });
    Ok(())
}

#[pyfunction]
pub fn onAppClosing(py: Python<'_>, f: Py<PyAny>) -> PyResult<()> {
    py.import("atexit")?.call_method1("register", (f,))?;
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (n = 0))]
pub fn UnicodeNameFromLib(n: i64) -> String {
    fontworks_core::uninames::name(n as u32).unwrap_or_default()
}

#[pyfunction]
#[pyo3(signature = (n = 0))]
pub fn UnicodeAnnotationFromLib(n: i64) -> String {
    fontworks_core::uninames::annotation(n as u32).unwrap_or_default()
}

#[pyfunction]
#[pyo3(signature = (n = 0))]
pub fn UnicodeNames2FromLib(n: i64) -> String {
    fontworks_core::uninames::formal_alias(n as u32).unwrap_or_default()
}

#[pyfunction]
pub fn UnicodeBlockCountFromLib() -> i64 {
    fontworks_core::uninames::blocks().len() as i64
}

#[pyfunction]
#[pyo3(signature = (n = 0))]
pub fn UnicodeBlockStartFromLib(n: i64) -> i64 {
    usize::try_from(n).ok().and_then(|i| fontworks_core::uninames::blocks().get(i)).map_or(-1, |b| b.0 as i64)
}

#[pyfunction]
#[pyo3(signature = (n = 0))]
pub fn UnicodeBlockEndFromLib(n: i64) -> i64 {
    usize::try_from(n).ok().and_then(|i| fontworks_core::uninames::blocks().get(i)).map_or(-1, |b| b.1 as i64)
}

#[pyfunction]
#[pyo3(signature = (n = 0))]
pub fn UnicodeBlockNameFromLib(n: i64) -> String {
    usize::try_from(n).ok().and_then(|i| fontworks_core::uninames::blocks().get(i)).map_or(String::new(), |b| b.2.clone())
}

#[pyfunction]
pub fn UnicodeNamesListVersion() -> String {
    format!("NamesList-Version: {}", fontworks_core::uninames::UNICODE_VERSION)
}

/// Runs the `.py` files in the user's and the system's init folders, as
/// FontForge does at start.
#[pyfunction]
pub fn runInitScripts(py: Python<'_>) -> PyResult<()> {
    let dirs = [PathBuf::from(userConfigPath()).join("python")];
    for d in dirs {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        let mut files: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "py")).collect();
        files.sort();
        for f in files {
            let code = std::fs::read_to_string(&f).map_err(err)?;
            let code = std::ffi::CString::new(code).map_err(err)?;
            py.run(&code, None, None)?;
        }
    }
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args))]
pub fn loadPlugins(args: &Bound<'_, PyTuple>) {
    let _ = args;
}

#[pyfunction]
pub fn getPluginInfo(py: Python<'_>) -> Py<PyAny> {
    PyList::empty(py).into_any().unbind()
}

#[pyfunction]
#[pyo3(signature = (*args))]
pub fn configurePlugins(args: &Bound<'_, PyTuple>) {
    let _ = args;
}

#[pyfunction]
pub fn scriptPath() -> Vec<String> {
    [PathBuf::from(userConfigPath()).join("python")].iter().map(|p| p.to_string_lossy().into_owned()).collect()
}

#[pyfunction]
pub fn userConfigPath() -> String {
    std::env::var("FONTFORGE_CONFIG").unwrap_or_else(|_| format!("{}/.config/fontforge", std::env::var("HOME").unwrap_or_default()))
}

#[pyfunction]
pub fn fonts(py: Python<'_>) -> PyResult<Py<PyAny>> {
    let open: Vec<Shared> = OPEN.lock().unwrap().clone();
    let items = open.iter().map(|f| font_obj(py, f)).collect::<PyResult<Vec<_>>>()?;
    Ok(PyTuple::new(py, items)?.into_any().unbind())
}

/// A regular n-gon inscribed in the unit circle (circumscribed for
/// negative n); n = 0 is a unit circle of four curves.
#[pyfunction]
#[pyo3(signature = (n = 0))]
pub fn unitShape(n: i64) -> PyContour {
    let c = fontworks_core::splineutil::splinestroke::unit_shape(n as i32);
    let mut l = crate::PyLayer::from_core(&[c], false);
    Python::attach(|py| {
        let c = l.contours.remove(0).borrow(py).clone();
        // SpOnCircle makes pt_curve points and nothing categorizes them.
        if n == 0 {
            c.points.iter().filter(|p| p.borrow(py).on_curve).for_each(|p| p.borrow_mut(py).kind = 1);
        }
        c
    })
}

#[pyfunction]
pub fn activeFontInUI() -> Option<PyFont> {
    None
}

#[pyfunction]
pub fn activeLayer() -> i64 {
    1
}

/// `(hook[, arg[, name]])`: `hook(glyph1, glyph2, context[, arg])` gives
/// the visual separation of two glyphs for autoWidth and autoKern; None
/// removes it. The name is ignored, as in FontForge.
#[pyfunction]
#[pyo3(signature = (hook, arg = None, name = None))]
pub fn registerGlyphSeparationHook(py: Python<'_>, hook: Py<PyAny>, arg: Option<Py<PyAny>>, name: Option<Py<PyAny>>) -> PyResult<()> {
    let _ = name;
    if hook.is_none(py) {
        set_hook("separation", None);
        set_hook("separation_arg", None);
        return Ok(());
    }
    if !hook.bind(py).is_callable() {
        return Err(PyTypeError::new_err("First argument is not callable"));
    }
    set_hook("separation", Some(hook));
    set_hook("separation_arg", arg.filter(|a| !a.is_none(py)));
    Ok(())
}

fn nib_token(tok: &str) -> PyResult<String> {
    match tok {
        "default" | "freehand" | "ui" => Ok(tok.to_string()),
        _ => Err(pyo3::exceptions::PyTypeError::new_err("Unrecognized convex nib context name")),
    }
}

#[pyfunction]
#[pyo3(signature = (tok = "default"))]
pub fn getConvexNib(py: Python<'_>, tok: &str) -> PyResult<Py<PyAny>> {
    let tok = nib_token(tok)?;
    let got = if tok == "default" { fontworks_core::splineutil::splinestroke::get_convex() } else { None };
    match got {
        Some(c) => Ok(Py::new(py, crate::PyLayer::from_core(&c, false))?.into_any()),
        None => Ok(py.None()),
    }
}

#[pyfunction]
#[pyo3(signature = (nib, tok = "default"))]
pub fn setConvexNib(nib: &Bound<'_, PyAny>, tok: &str) -> PyResult<()> {
    let tok = nib_token(tok)?;
    let contours = if let Ok(l) = nib.extract::<PyRef<crate::PyLayer>>() {
        l.to_core()
    } else if let Ok(c) = nib.extract::<PyRef<crate::PyContour>>() {
        vec![c.to_core()]
    } else {
        return Err(pyo3::exceptions::PyTypeError::new_err("Argument must be a layer or a contour"));
    };
    fontworks_core::splineutil::splinestroke::nib_check(&contours).map_err(|e| pyo3::exceptions::PyValueError::new_err(e.message()))?;
    if tok != "default" {
        return Err(pyo3::exceptions::PyTypeError::new_err("No user interface"));
    }
    fontworks_core::splineutil::splinestroke::set_convex(contours);
    Ok(())
}

fn no_ui() -> PyErr {
    PyEnvironmentError::new_err("No user interface")
}

#[pyfunction]
#[pyo3(signature = (*args, **kw))]
pub fn openFilename(args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let _ = (args, kw);
    Err(no_ui())
}

#[pyfunction]
#[pyo3(signature = (*args, **kw))]
pub fn saveFilename(args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let _ = (args, kw);
    Err(no_ui())
}

#[pyfunction]
#[pyo3(signature = (*args, **kw))]
pub fn ask(args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let _ = (args, kw);
    Err(no_ui())
}

#[pyfunction]
#[pyo3(signature = (*args, **kw))]
pub fn askChoices(args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let _ = (args, kw);
    Err(no_ui())
}

#[pyfunction]
#[pyo3(signature = (*args, **kw))]
pub fn askString(args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let _ = (args, kw);
    Err(no_ui())
}

#[pyfunction]
#[pyo3(signature = (*args, **kw))]
pub fn askMulti(args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let _ = (args, kw);
    Err(no_ui())
}

// ------------------------------------------------------ autowidth objects

/// A glyph as a separation hook sees it (python.cpp's AWGlyph): its box
/// and edge samples as the autowidth code measured them.
#[pyclass(name = "awglyph", module = "fontforge")]
pub struct PyAWGlyph {
    glyph: Option<PyGlyph>,
    bb: (f64, f64, f64, f64),
    imin_y: i32,
    imax_y: i32,
    left: Py<PyAWGlyphIndex>,
    right: Py<PyAWGlyphIndex>,
}

#[pymethods]
impl PyAWGlyph {
    #[getter]
    fn glyph(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        match &self.glyph {
            Some(g) => Ok(Py::new(py, PyGlyph { f: g.f.clone(), name: g.name.clone() })?.into_any()),
            None => Ok(py.None()),
        }
    }
    #[getter]
    fn boundingbox(&self) -> (f64, f64, f64, f64) {
        self.bb
    }
    #[getter]
    fn iminY(&self) -> i32 {
        self.imin_y
    }
    #[getter]
    fn imaxY(&self) -> i32 {
        self.imax_y
    }
    #[getter]
    fn left(&self, py: Python<'_>) -> Py<PyAWGlyphIndex> {
        self.left.clone_ref(py)
    }
    #[getter]
    fn right(&self, py: Python<'_>) -> Py<PyAWGlyphIndex> {
        self.right.clone_ref(py)
    }
}

/// An AWGlyph's left or right edge, indexed by band from iminY to imaxY.
#[pyclass(name = "awglyphIndex", module = "fontforge")]
pub struct PyAWGlyphIndex {
    imin_y: i32,
    values: Vec<i16>,
}

#[pymethods]
impl PyAWGlyphIndex {
    fn __len__(&self) -> usize {
        self.values.len()
    }
    fn __getitem__(&self, index: &Bound<'_, PyAny>) -> PyResult<i32> {
        let pos: i64 = index.extract().map_err(|_| PyTypeError::new_err("Index must be an integer"))?;
        let at = pos - self.imin_y as i64;
        if at < 0 || at as usize >= self.values.len() {
            return Err(PyTypeError::new_err("Index out of bounds"));
        }
        Ok(self.values[at as usize] as i32)
    }
}

/// The context a separation hook gets (python.cpp's AWContext).
#[pyclass(name = "awcontext", module = "fontforge")]
pub struct PyAWContext {
    #[pyo3(get)]
    emSize: i32,
    #[pyo3(get)]
    regionHeight: i32,
    #[pyo3(get)]
    denom: f64,
    #[pyo3(get)]
    font: Option<Py<PyFont>>,
}

/// Runs `run` with the registered glyph separation hook, if any, as the
/// autowidth code's separation. Each glyph gets one AWGlyph object for the
/// run, as in FontForge. A hook that raises or returns a non-integer
/// prints the error and counts as -1.
pub(crate) fn with_separation_hook<R>(py: Python<'_>, f: &Shared, names: &[String], run: impl FnOnce(Option<fontworks_core::autowidth::SeparationHook>) -> R) -> R {
    let Some(hook) = separation_hook(py) else { return run(None) };
    let arg = hook_value("separation_arg");
    let mut cache: HashMap<(Option<usize>, i32, i32), Py<PyAWGlyph>> = HashMap::new();
    let mut ctx: Option<Py<PyAWContext>> = None;
    let mut object = |g: &fontworks_core::autowidth::AwGlyph| -> PyResult<Py<PyAWGlyph>> {
        let key = (g.glyph, g.imin_y, g.imax_y);
        if let Some(o) = cache.get(&key) {
            return Ok(o.clone_ref(py));
        }
        let side = |values: &[i16]| Py::new(py, PyAWGlyphIndex { imin_y: g.imin_y, values: values.to_vec() });
        let o = Py::new(py, PyAWGlyph {
            glyph: g.glyph.and_then(|i| names.get(i)).map(|n| PyGlyph { f: f.clone(), name: n.clone() }),
            bb: (g.bb.min_x, g.bb.min_y, g.bb.max_x, g.bb.max_y),
            imin_y: g.imin_y,
            imax_y: g.imax_y,
            left: side(&g.left)?,
            right: side(&g.right)?,
        })?;
        cache.insert(key, o.clone_ref(py));
        Ok(o)
    };
    let mut call = |a: &fontworks_core::autowidth::AwGlyph, b: &fontworks_core::autowidth::AwGlyph, c: &fontworks_core::autowidth::AwContext| -> i32 {
        let result = (|| -> PyResult<i32> {
            let (ga, gb) = (object(a)?, object(b)?);
            if ctx.is_none() {
                let font = if c.has_font { Some(font_obj(py, f)?) } else { None };
                ctx = Some(Py::new(py, PyAWContext { emSize: c.em_size, regionHeight: c.region_height, denom: c.denom, font })?);
            }
            let cx = ctx.as_ref().unwrap().clone_ref(py);
            let r = match &arg {
                Some(extra) => hook.call1(py, (ga, gb, cx, extra.clone_ref(py)))?,
                None => hook.call1(py, (ga, gb, cx))?,
            };
            r.extract::<i64>(py).map(|v| v as i32)
        })();
        result.unwrap_or_else(|e| {
            e.print(py);
            -1
        })
    };
    run(Some(&mut call))
}

// ------------------------------------------------------ pickling internals

#[pyfunction]
#[pyo3(signature = (*args))]
fn initPickles(args: &Bound<'_, PyTuple>) {
    let _ = args;
}

#[pyfunction]
#[pyo3(signature = (*args))]
fn initPickleTypes(args: &Bound<'_, PyTuple>) {
    let _ = args;
}

#[pyfunction]
#[pyo3(signature = (x, y, on_curve, kind = 0, selected = false, interpolated = false, name = None))]
fn newPoint(x: f64, y: f64, on_curve: bool, kind: i64, selected: bool, interpolated: bool, name: Option<String>) -> PyPoint {
    PyPoint { interpolated, name, ..PyPoint::new(x, y, on_curve, kind, selected) }
}

#[pyfunction]
fn newContour(is_quadratic: bool, closed: bool, points: Vec<PyPoint>) -> PyContour {
    PyContour::from_points(points, closed, is_quadratic)
}

#[pyfunction]
fn newLayer(is_quadratic: bool, contours: Vec<PyContour>) -> PyLayer {
    Python::attach(|py| PyLayer { contours: contours.into_iter().map(|c| Py::new(py, c).unwrap()).collect(), is_quadratic })
}

/// The internals module, made once and kept in `sys.modules`.
pub fn internals(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    const NAME: &str = "__FontForge_Internals___";
    let modules = py.import("sys")?.getattr("modules")?;
    if let Ok(m) = modules.get_item(NAME) {
        return Ok(m.cast_into()?);
    }
    let m = PyModule::new(py, NAME)?;
    m.add_function(wrap_pyfunction!(initPickles, &m)?)?;
    m.add_function(wrap_pyfunction!(initPickleTypes, &m)?)?;
    m.add_function(wrap_pyfunction!(newPoint, &m)?)?;
    m.add_function(wrap_pyfunction!(newContour, &m)?)?;
    m.add_function(wrap_pyfunction!(newLayer, &m)?)?;
    modules.set_item(NAME, &m)?;
    Ok(m)
}

/// Calls `fontforge.hooks[name](font)` when the user has set one.
pub fn call_hook(name: &str, f: &Shared) {
    Python::attach(|py| {
        let Ok(m) = py.import("fontforge") else { return };
        let Ok(hooks) = m.getattr("hooks") else { return };
        let Ok(Some(hook)) = hooks.cast::<PyDict>().map(|d| d.get_item(name).ok().flatten()) else { return };
        if let Ok(font) = font_obj(py, f) {
            if let Err(e) = hook.call1((font,)) {
                e.print(py);
            }
        }
    });
}

#[pyfunction]
pub fn loadNamelist(file: PathBuf) {
    // FontForge posts a problem with the file and carries on.
    if let Err(e) = fontworks_core::namelist::load(&file) {
        eprintln!("{e}");
    }
}

#[pyfunction]
pub fn loadNamelistDir(dir: PathBuf) {
    if let Err(e) = fontworks_core::namelist::load_dir(&dir) {
        eprintln!("{e}");
    }
}


#[pyfunction]
pub fn defaultOtherSubrs() {
    fontworks_core::ps_write::default_other_subrs();
}

#[pyfunction]
pub fn readOtherSubrsFile(file: PathBuf) -> PyResult<()> {
    fontworks_core::ps_write::read_other_subrs_file(&file).map_err(err)
}

pub fn add_to(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("hooks", PyDict::new(m.py()))?;
    m.add_function(wrap_pyfunction!(loadNamelist, m)?)?;
    m.add_function(wrap_pyfunction!(loadNamelistDir, m)?)?;
    m.add_function(wrap_pyfunction!(defaultOtherSubrs, m)?)?;
    m.add_function(wrap_pyfunction!(readOtherSubrsFile, m)?)?;
    m.add("unspecifiedMathValue", 0x7fff)?;
    m.add("__version__", "20230101 git:fontworks")?;
    m.add("__date__", "2023-01-01")?;
    ["spiroG4", "spiroG2", "spiroCorner", "spiroLeft", "spiroRight", "spiroOpen"].iter().enumerate().try_for_each(|(i, n)| m.add(*n, i + 1))?;
    m.add_class::<PyAWGlyph>()?;
    m.add_class::<PyAWContext>()?;
    m.add_class::<crate::api_glyph::PyLayerArray>()?;
    m.add_class::<crate::api_glyph::PyRefArray>()?;
    m.add_class::<crate::api_glyph::PyLayerInfoArray>()?;
    m.add_class::<crate::api_glyph::PyLayerInfo>()?;
    m.add_class::<crate::api_glyph::PyMath>()?;
    m.add_class::<crate::api_glyph::PyMathKern>()?;
    m.add_class::<crate::api_glyph::PyCvt>()?;
    m.add_class::<crate::api_glyph::PyPrivate>()?;
    m.add_class::<crate::api_glyph::PyDeviceTable>()?;
    ["splineCorner", "splineCurve", "splineHVCurve", "splineTangent"].iter().enumerate().try_for_each(|(i, n)| m.add(*n, i))?;
    m.add_function(wrap_pyfunction!(scriptFromUnicode, m)?)?;
    m.add_function(wrap_pyfunction!(hasSpiro, m)?)?;
    m.add_function(wrap_pyfunction!(SpiroVersion, m)?)?;
    m.add_function(wrap_pyfunction!(getPrefs, m)?)?;
    m.add_function(wrap_pyfunction!(setPrefs, m)?)?;
    m.add_function(wrap_pyfunction!(savePrefs, m)?)?;
    m.add_function(wrap_pyfunction!(loadPrefs, m)?)?;
    m.add_function(wrap_pyfunction!(onAppClosing, m)?)?;
    m.add_function(wrap_pyfunction!(UnicodeNameFromLib, m)?)?;
    m.add_function(wrap_pyfunction!(UnicodeAnnotationFromLib, m)?)?;
    m.add_function(wrap_pyfunction!(UnicodeNames2FromLib, m)?)?;
    m.add_function(wrap_pyfunction!(UnicodeBlockCountFromLib, m)?)?;
    m.add_function(wrap_pyfunction!(UnicodeBlockStartFromLib, m)?)?;
    m.add_function(wrap_pyfunction!(UnicodeBlockEndFromLib, m)?)?;
    m.add_function(wrap_pyfunction!(UnicodeBlockNameFromLib, m)?)?;
    m.add_function(wrap_pyfunction!(UnicodeNamesListVersion, m)?)?;
    m.add_function(wrap_pyfunction!(runInitScripts, m)?)?;
    m.add_function(wrap_pyfunction!(loadPlugins, m)?)?;
    m.add_function(wrap_pyfunction!(getPluginInfo, m)?)?;
    m.add_function(wrap_pyfunction!(configurePlugins, m)?)?;
    m.add_function(wrap_pyfunction!(scriptPath, m)?)?;
    m.add_function(wrap_pyfunction!(userConfigPath, m)?)?;
    m.add_function(wrap_pyfunction!(fonts, m)?)?;
    m.add_function(wrap_pyfunction!(unitShape, m)?)?;
    m.add_function(wrap_pyfunction!(activeFontInUI, m)?)?;
    m.add_function(wrap_pyfunction!(activeLayer, m)?)?;
    m.add_function(wrap_pyfunction!(registerGlyphSeparationHook, m)?)?;
    m.add_function(wrap_pyfunction!(getConvexNib, m)?)?;
    m.add_function(wrap_pyfunction!(setConvexNib, m)?)?;
    m.add_function(wrap_pyfunction!(openFilename, m)?)?;
    m.add_function(wrap_pyfunction!(saveFilename, m)?)?;
    m.add_function(wrap_pyfunction!(ask, m)?)?;
    m.add_function(wrap_pyfunction!(askChoices, m)?)?;
    m.add_function(wrap_pyfunction!(askString, m)?)?;
    m.add_function(wrap_pyfunction!(askMulti, m)?)?;
    internals(m.py())?;
    Ok(())
}
