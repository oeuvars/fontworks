//! Module-level functions of `fontforge` beyond lib.rs, the autowidth
//! hook's glyph and context objects, and the pickling internals module.

use std::collections::HashMap;
use std::sync::{Mutex, Weak};

use pyo3::exceptions::PyEnvironmentError;
use pyo3::types::PyModule;

use super::*;

/// Fonts open in this interpreter, for `fontforge.fonts()`.
pub(crate) static OPEN: Mutex<Vec<Weak<Mutex<State>>>> = Mutex::new(Vec::new());
static PREFS: Mutex<Option<HashMap<String, Py<PyAny>>>> = Mutex::new(None);
static HOOKS: Mutex<Option<HashMap<String, Py<PyAny>>>> = Mutex::new(None);

pub(crate) fn register(f: &Shared) {
    let mut open = OPEN.lock().unwrap();
    open.retain(|w| w.strong_count() > 0);
    open.push(Arc::downgrade(f));
}

pub(crate) fn unregister(f: &Shared) {
    OPEN.lock().unwrap().retain(|w| w.upgrade().is_some_and(|s| !Arc::ptr_eq(&s, f)));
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
    let open: Vec<Shared> = OPEN.lock().unwrap().iter().filter_map(Weak::upgrade).collect();
    let items = open.into_iter().map(|f| Py::new(py, PyFont { f })).collect::<PyResult<Vec<_>>>()?;
    Ok(PyTuple::new(py, items)?.into_any().unbind())
}

/// A regular n-gon inscribed in the unit circle (circumscribed for
/// negative n); n = 0 is a unit circle of four curves.
#[pyfunction]
#[pyo3(signature = (n = 0))]
pub fn unitShape(n: i64) -> PyContour {
    let mut c = PyContour { closed: true, ..Default::default() };
    if n == 0 {
        let k = 0.552_284_75;
        let pts = [(1.0, 0.0), (1.0, k), (k, 1.0), (0.0, 1.0), (-k, 1.0), (-1.0, k), (-1.0, 0.0), (-1.0, -k), (-k, -1.0), (0.0, -1.0), (k, -1.0), (1.0, -k)];
        c.points = PyContour::from_points(pts.iter().enumerate().map(|(i, p)| PyPoint::new(p.0, p.1, i % 3 == 0, 1, false)).collect(), true, false).points;
        return c;
    }
    let sides = n.unsigned_abs().max(3) as usize;
    let r = if n < 0 { 1.0 / (std::f64::consts::PI / sides as f64).cos() } else { 1.0 };
    c.points = PyContour::from_points((0..sides).map(|i| {
        let a = std::f64::consts::TAU * i as f64 / sides as f64;
        PyPoint::new(r * a.cos(), r * a.sin(), true, 0, false)
    }).collect(), true, false).points;
    c
}

#[pyfunction]
pub fn activeFontInUI() -> Option<PyFont> {
    None
}

#[pyfunction]
pub fn activeLayer() -> i64 {
    1
}

#[pyfunction]
pub fn registerGlyphSeparationHook(hook: Py<PyAny>) {
    set_hook("separation", Some(hook));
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
    let k = format!("nib.{}", nib_token(tok)?);
    Ok(hook(&k).unwrap_or_else(|| py.None()))
}

#[pyfunction]
#[pyo3(signature = (nib, tok = "default"))]
pub fn setConvexNib(nib: Py<PyAny>, tok: &str) -> PyResult<bool> {
    set_hook(&format!("nib.{}", nib_token(tok)?), Some(nib));
    Ok(true)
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

/// A glyph as a separation hook sees it (python.cpp's AWGlyph).
#[pyclass(name = "awglyph", module = "fontforge")]
pub struct PyAWGlyph {
    f: Shared,
    name: String,
}

impl PyAWGlyph {
    pub fn new(f: Shared, name: &str) -> Self {
        PyAWGlyph { f, name: name.to_string() }
    }
    fn bounds(&self) -> (f32, f32, f32, f32) {
        let s = self.f.lock().unwrap();
        s.font.index_of(&self.name).and_then(|i| s.font.bounds(i)).unwrap_or_default()
    }
}

#[pymethods]
impl PyAWGlyph {
    #[getter]
    fn glyph(&self) -> PyGlyph {
        PyGlyph { f: self.f.clone(), name: self.name.clone() }
    }
    #[getter]
    fn boundingbox(&self) -> (f64, f64, f64, f64) {
        let b = self.bounds();
        (b.0 as f64, b.1 as f64, b.2 as f64, b.3 as f64)
    }
    #[getter]
    fn iminY(&self) -> i64 {
        self.bounds().1.floor() as i64
    }
    #[getter]
    fn imaxY(&self) -> i64 {
        self.bounds().3.ceil() as i64
    }
    /// The ink's left edge at each unit height from iminY to imaxY.
    #[getter]
    fn left(&self) -> Vec<f64> {
        self.edges(true)
    }
    #[getter]
    fn right(&self) -> Vec<f64> {
        self.edges(false)
    }
}

impl PyAWGlyph {
    fn edges(&self, left: bool) -> Vec<f64> {
        let s = self.f.lock().unwrap();
        let Some(g) = s.font.glyph(&self.name) else { return Vec::new() };
        let b = self.bounds();
        let step = (s.font.info.units_per_em / 100.0).max(1.0);
        let mut y = b.1.floor();
        let mut out = Vec::new();
        while y <= b.3.ceil() {
            let edge = fontworks_core::geometry::bounds_at(&g.contours, true, y as f64, None);
            out.push(edge.map_or(if left { f64::MAX } else { f64::MIN }, |e| if left { e.0 } else { e.1 }));
            y += step;
        }
        out
    }
}

/// The context a separation hook gets (python.cpp's AWContext).
#[pyclass(name = "awcontext", module = "fontforge")]
pub struct PyAWContext {
    #[pyo3(get)]
    emSize: f64,
    #[pyo3(get)]
    regionHeight: f64,
    #[pyo3(get)]
    denom: f64,
    #[pyo3(get)]
    font: Option<Py<PyFont>>,
}

impl PyAWContext {
    pub fn new(font: &fontworks_core::Font) -> Self {
        let em = font.info.units_per_em as f64;
        PyAWContext { emSize: em, regionHeight: (em / 100.0).max(1.0), denom: em / 50.0, font: None }
    }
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
        if let Ok(font) = Py::new(py, PyFont { f: f.clone() }) {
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
