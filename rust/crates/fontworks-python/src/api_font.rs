//! `fontforge.font`: the attributes and methods beyond the basics in
//! lib.rs, after python.cpp's `PyFF_Font_getset` and `PyFF_Font_methods`.

use std::path::PathBuf;
use std::sync::Mutex;

use fontworks_core::lookups::{self, Context, KernClass, Lookup, Rule, Subtable};
use fontworks_core::{fontinfo, pfminfo, Font, Glyph, ATTR_PREFIX};
use plist::Value;
use pyo3::exceptions::{PyAttributeError, PyEnvironmentError, PyTypeError};
use pyo3::types::{PyList, PyString};

use super::*;
use crate::convert::{bit_list, bits, from_py, int, real, to_py};

/// The glyph clipboard `copy`, `cut` and `paste` share, as FontForge's is.
pub(crate) static CLIPBOARD: Mutex<Vec<Glyph>> = Mutex::new(Vec::new());

/// fontinfo integers with FontForge's defaults as fractions of the em.
const INFO_INTS: [(&str, &str, f64); 1] = [("uniqueid", "postscriptUniqueID", 0.0)];

/// python.cpp's OS/2, hhea and vhea attributes over pfminfo fields.
const PFM_INTS: [(&str, &str); 26] = [
    ("os2_weight", "weight"),
    ("os2_width", "width"),
    ("os2_stylemap", "stylemap"),
    ("os2_fstype", "fstype"),
    ("hhea_linegap", "linegap"),
    ("vhea_linegap", "vlinegap"),
    ("hhea_ascent", "hhead_ascent"),
    ("hhea_descent", "hhead_descent"),
    ("os2_typoascent", "os2_typoascent"),
    ("os2_typodescent", "os2_typodescent"),
    ("os2_typolinegap", "os2_typolinegap"),
    ("os2_winascent", "os2_winascent"),
    ("os2_windescent", "os2_windescent"),
    ("os2_subxsize", "os2_subxsize"),
    ("os2_subxoff", "os2_subxoff"),
    ("os2_subysize", "os2_subysize"),
    ("os2_subyoff", "os2_subyoff"),
    ("os2_supxsize", "os2_supxsize"),
    ("os2_supxoff", "os2_supxoff"),
    ("os2_supysize", "os2_supysize"),
    ("os2_supyoff", "os2_supyoff"),
    ("os2_strikeysize", "os2_strikeysize"),
    ("os2_strikeypos", "os2_strikeypos"),
    ("os2_capheight", "os2_capheight"),
    ("os2_xheight", "os2_xheight"),
    ("os2_family_class", "os2_family_class"),
];

/// The offset flags, as ints the way python.cpp's ff_gs_os2bit gives them.
const PFM_FLAGS: [(&str, &str); 6] = [
    ("os2_winascent_add", "winascent_add"),
    ("os2_windescent_add", "windescent_add"),
    ("hhea_ascent_add", "hheadascent_add"),
    ("hhea_descent_add", "hheaddescent_add"),
    ("os2_typoascent_add", "typoascent_add"),
    ("os2_typodescent_add", "typodescent_add"),
];

/// Attributes kept in the font lib, with no effect on the model.
const LIB_ATTRS: [&str; 19] = [
    "fontlog", "xuid", "woffMetadata", "sfntRevision", "vertical_origin", "design_size", "size_feature", "gasp_version", "os2_version",
    "strokedfont", "strokewidth", "multilayer", "style_set_names", "markSets", "default_base_filename", "texparameters", "macstyle", "guide", "persistent",
];

/// OpenType `name` IDs by FontForge's string names.
const NAME_IDS: [&str; 26] = [
    "Copyright", "Family", "SubFamily", "UniqueID", "Fullname", "Version", "PostScriptName", "Trademark", "Manufacturer", "Designer", "Descriptor",
    "Vendor URL", "Designer URL", "License", "License URL", "", "Preferred Family", "Preferred Styles", "Compatible Full", "Sample Text",
    "CID findfont Name", "WWS Family", "WWS Subfamily", "Light Background", "Dark Background", "Variations PostScript Name Prefix",
];

const GASP_FLAGS: [&str; 4] = ["gridfit", "antialias", "symmetric-gridfit", "symmetric-smoothing"];

fn key(name: &str) -> String {
    format!("{ATTR_PREFIX}{name}")
}

fn tuple_of<'py, T: pyo3::IntoPyObject<'py>>(py: Python<'py>, items: impl IntoIterator<Item = T>) -> PyResult<Py<PyAny>> {
    Ok(PyTuple::new(py, items.into_iter().collect::<Vec<_>>())?.into_any().unbind())
}

fn strings(o: &Bound<'_, PyAny>) -> PyResult<Vec<String>> {
    if o.is_none() {
        return Ok(Vec::new());
    }
    if let Ok(s) = o.extract::<String>() {
        return Ok(s.split_whitespace().map(str::to_string).collect());
    }
    o.try_iter()?.map(|x| x?.extract::<String>()).collect()
}

/// FontForge's feature-script-language tuple.
fn fsl(o: &Bound<'_, PyAny>) -> PyResult<Vec<(String, Vec<(String, Vec<String>)>)>> {
    if o.is_none() {
        return Ok(Vec::new());
    }
    o.try_iter()?
        .map(|f| {
            let f = f?;
            let tag: String = f.get_item(0)?.extract()?;
            let scripts = f
                .get_item(1)?
                .try_iter()?
                .map(|s| {
                    let s = s?;
                    Ok((s.get_item(0)?.extract::<String>()?, strings(&s.get_item(1)?)?))
                })
                .collect::<PyResult<Vec<_>>>()?;
            Ok((tag, scripts))
        })
        .collect()
}

fn fsl_py(py: Python<'_>, f: &[(String, Vec<(String, Vec<String>)>)]) -> PyResult<Py<PyAny>> {
    tuple_of(py, f.iter().map(|(t, s)| PyTuple::new(py, [t.into_pyobject(py).unwrap().into_any(), PyTuple::new(py, s.iter().map(|(sc, ls)| PyTuple::new(py, [sc.into_pyobject(py).unwrap().into_any(), PyTuple::new(py, ls).unwrap().into_any()]).unwrap())).unwrap().into_any()]).unwrap()))
}

fn classes(o: &Bound<'_, PyAny>) -> PyResult<Vec<Vec<String>>> {
    if o.is_none() {
        return Ok(Vec::new());
    }
    o.try_iter()?.map(|c| strings(&c?)).collect()
}

fn classes_py(py: Python<'_>, c: &[Vec<String>]) -> PyResult<Py<PyAny>> {
    tuple_of(py, c.iter().map(|g| if g.is_empty() { py.None().into_bound(py) } else { PyTuple::new(py, g).unwrap().into_any() }))
}

impl PyFont {
    fn lib(&self, name: &str) -> Option<Value> {
        self.f.lock().unwrap().font.extra.lib.get(&key(name)).cloned()
    }
    fn set_lib(&self, name: &str, v: Option<Value>) {
        let mut s = self.f.lock().unwrap();
        match v {
            Some(v) => drop(s.font.extra.lib.insert(key(name), v)),
            None => drop(s.font.extra.lib.remove(&key(name))),
        }
    }
    fn info_value(&self, k: &str) -> Option<Value> {
        fontinfo::get(&self.f.lock().unwrap().font, k)
    }
    fn set_info_value(&self, k: &str, v: Option<Value>) {
        fontinfo::set(&mut self.f.lock().unwrap().font, k, v)
    }
    pub(crate) fn lookups_edit<R>(&self, f: impl FnOnce(&mut Vec<Lookup>) -> PyResult<R>) -> PyResult<R> {
        let mut s = self.f.lock().unwrap();
        let r = f(&mut s.font.lookups)?;
        lookups::sync(&mut s.font);
        Ok(r)
    }
    fn subtable<R>(&self, name: &str, f: impl FnOnce(&mut Lookup, usize) -> PyResult<R>) -> PyResult<R> {
        self.lookups_edit(|ls| {
            let (l, s) = lookups::find_subtable(ls, name).ok_or_else(|| PyKeyError::new_err(format!("no subtable named {name}")))?;
            f(&mut ls[l], s)
        })
    }
    fn targets(&self) -> Vec<usize> {
        let s = self.f.lock().unwrap();
        let any = s.selected.iter().any(|b| *b);
        (0..s.font.glyphs.len()).filter(|&i| !any || s.selected[i]).collect()
    }
    fn selected_only(&self) -> Vec<usize> {
        let s = self.f.lock().unwrap();
        (0..s.font.glyphs.len()).filter(|&i| s.selected[i]).collect()
    }
    fn each_try(&self, op: impl Fn(&Font, &mut Glyph, bool) -> Result<(), String>) -> PyResult<()> {
        let targets = self.targets();
        let mut s = self.f.lock().unwrap();
        let snapshot = s.font.clone();
        let q = quadratic(&snapshot);
        for i in targets {
            op(&snapshot, &mut s.font.glyphs[i], q).map_err(err)?;
            s.font.glyphs[i].mark_changed();
        }
        Ok(())
    }

    /// The attributes python.cpp lists that have no method of their own.
    fn attr(&self, py: Python<'_>, name: &str) -> PyResult<Option<Py<PyAny>>> {
        let em = self.f.lock().unwrap().font.info.units_per_em as f64;
        if let Some((_, k, d)) = INFO_INTS.iter().find(|(n, _, _)| *n == name) {
            return Ok(Some(int(self.info_value(k).as_ref()).unwrap_or((d * em).round() as i64).into_pyobject(py)?.into_any().unbind()));
        }
        // SFDefaultOS2 first, as every OS/2 getter in python.cpp does.
        if let Some((_, field)) = PFM_INTS.iter().find(|(n, _)| *n == name) {
            let mut p = pfminfo::ensure(&mut self.f.lock().unwrap().font);
            return Ok(Some((*p.int_mut(field).unwrap() as i64).into_pyobject(py)?.into_any().unbind()));
        }
        if let Some((_, field)) = PFM_FLAGS.iter().find(|(n, _)| *n == name) {
            let mut p = pfminfo::ensure(&mut self.f.lock().unwrap().font);
            return Ok(Some((*p.flag_mut(field).unwrap() as i64).into_pyobject(py)?.into_any().unbind()));
        }
        let s_info = |k: &str| self.info_value(k);
        Ok(Some(match name {
            "os2_vendor" => {
                let p = pfminfo::ensure(&mut self.f.lock().unwrap().font);
                p.os2_vendor.iter().take_while(|c| **c != 0).map(|c| *c as char).collect::<String>().into_pyobject(py)?.into_any().unbind()
            }
            "os2_panose" => {
                let p = {
                    let mut s = self.f.lock().unwrap();
                    let p = pfminfo::state(&s.font);
                    if p.panose_set { p } else { pfminfo::ensure(&mut s.font) }
                };
                tuple_of(py, p.panose.iter().map(|v| *v as i64))?
            }
            // Figured from the glyphs when unset, without setting them; C
            // builds the unsigned words as ints.
            "os2_codepages" => {
                let s = self.f.lock().unwrap();
                let p = pfminfo::state(&s.font);
                tuple_of(py, (if p.hascodepages { p.codepages } else { pfminfo::code_pages(&s.font) }).map(|v| v as i32))?
            }
            "os2_unicoderanges" => {
                let s = self.f.lock().unwrap();
                let p = pfminfo::state(&s.font);
                tuple_of(py, (if p.hasunicoderanges { p.unicoderanges } else { pfminfo::unicode_ranges(&s.font) }).map(|v| v as i32))?
            }
            "upos" | "uwidth" => {
                let (upos, uwidth) = pfminfo::underline(&self.f.lock().unwrap().font);
                (if name == "upos" { upos } else { uwidth }).into_pyobject(py)?.into_any().unbind()
            }
            "fondname" => match s_info("macintoshFONDName") {
                Some(Value::String(s)) => s.into_pyobject(py)?.into_any().unbind(),
                _ => py.None(),
            },
            "comment" => match s_info("note") {
                Some(Value::String(s)) => s.into_pyobject(py)?.into_any().unbind(),
                _ => py.None(),
            },
            "creationtime" => s_info("openTypeHeadCreated")
                .and_then(|v| v.as_string().map(str::to_string))
                .unwrap_or_else(|| fontinfo::date(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)))
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "woffMajor" | "woffMinor" => match int(s_info(if name == "woffMajor" { "woffMajorVersion" } else { "woffMinorVersion" }).as_ref()) {
                Some(v) => v.into_pyobject(py)?.into_any().unbind(),
                None => py.None(),
            },
            "os2_weight_width_slope_only" => PyBool::new(py, bits(s_info("openTypeOS2Selection").as_ref()) >> 8 & 1 == 1).to_owned().into_any().unbind(),
            "head_optimized_for_cleartype" => PyBool::new(py, bits(s_info("openTypeHeadFlags").as_ref()) >> 13 & 1 == 1).to_owned().into_any().unbind(),
            "gasp" => {
                let records = s_info("openTypeGaspRangeRecords").and_then(|v| v.as_array().cloned()).unwrap_or_default();
                tuple_of(
                    py,
                    records.iter().filter_map(|r| {
                        let d = r.as_dictionary()?;
                        let b = bits(d.get("rangeGaspBehavior"));
                        let flags: Vec<&str> = GASP_FLAGS.iter().enumerate().filter(|(i, _)| b >> i & 1 == 1).map(|(_, f)| *f).collect();
                        Some(PyTuple::new(py, [int(d.get("rangeMaxPPEM")).unwrap_or(0).into_pyobject(py).ok()?.into_any(), PyTuple::new(py, flags).ok()?.into_any()]).ok()?)
                    }),
                )?
            }
            "os2_use_typo_metrics" => PyBool::new(py, self.f.lock().unwrap().font.info.use_typo_metrics).to_owned().into_any().unbind(),
            "hasvmetrics" => PyBool::new(py, self.f.lock().unwrap().font.info.vhea.is_some()).to_owned().into_any().unbind(),
            "maxp_zones" | "maxp_twilightPtCnt" | "maxp_storageCnt" | "maxp_FDEFs" | "maxp_IDEFs" | "maxp_maxStackDepth" => {
                let i = ["maxp_zones", "maxp_twilightPtCnt", "maxp_storageCnt", "maxp_FDEFs", "maxp_IDEFs", "maxp_maxStackDepth"].iter().position(|n| *n == name).unwrap();
                let v = self.f.lock().unwrap().font.programs.as_ref().map_or(if i == 0 { 2 } else { 0 }, |p| p.limits[i]);
                v.into_pyobject(py)?.into_any().unbind()
            }
            "activeLayer" => self.f.lock().unwrap().active_layer.into_pyobject(py)?.into_any().unbind(),
            // Pixel sizes, with a greymap's depth in the high word.
            "bitmapSizes" => match self.lib("bitmapSizes") {
                Some(v) => to_py(py, &v)?,
                None => tuple_of(py, self.f.lock().unwrap().font.strikes.keys().copied().collect::<Vec<_>>())?,
            },
            "horizontalBaseline" | "verticalBaseline" => {
                let s = self.f.lock().unwrap();
                let axis = s.font.base.as_ref().and_then(|b| if name == "horizontalBaseline" { b.horizontal.clone() } else { b.vertical.clone() });
                match axis {
                    None => py.None(),
                    Some(a) => PyTuple::new(
                        py,
                        [
                            PyTuple::new(py, &a.tags)?.into_any(),
                            PyTuple::new(py, a.scripts.iter().map(|(sc, d, c)| {
                                // Per-language extents, kept beside the BASE model.
                                let minmax = s.font.extra.lib.get(&key(&format!("{name}.minmax.{sc}"))).map_or_else(|| PyTuple::empty(py).into_any(), |v| to_py(py, v).unwrap().into_bound(py));
                                PyTuple::new(py, [sc.into_pyobject(py).unwrap().into_any(), d.into_pyobject(py).unwrap().into_any(), PyTuple::new(py, c).unwrap().into_any(), minmax]).unwrap()
                            }))?.into_any(),
                        ],
                    )?
                    .into_any()
                    .unbind(),
                }
            }
            "math" => Py::new(py, crate::api_glyph::PyMath { f: self.f.clone() })?.into_any(),
            "cvt" => Py::new(py, crate::api_glyph::PyCvt { f: self.f.clone() })?.into_any(),
            "private" => Py::new(py, crate::api_glyph::PyPrivate { f: self.f.clone() })?.into_any(),
            "layers" => Py::new(py, crate::api_glyph::PyLayerInfoArray { f: self.f.clone() })?.into_any(),
            "style_set_names" => {
                let stored = self.lib("style_set_names").and_then(|v| v.as_array().cloned()).unwrap_or_default();
                let items = stored.iter().filter_map(|e| {
                    let e = e.as_array()?;
                    let lang = e.first()?.as_signed_integer()?;
                    let lang_obj: Py<PyAny> = match crate::langs::LANGUAGES.iter().find(|(_, id)| *id as i64 == lang) {
                        Some((n, _)) => n.into_pyobject(py).ok()?.into_any().unbind(),
                        None => lang.into_pyobject(py).ok()?.into_any().unbind(),
                    };
                    // A cv's empty strings stand for None.
                    let none_if_empty = |v: &Value| -> Py<PyAny> { match v.as_string() { Some("") | None => py.None(), Some(t) => t.into_pyobject(py).unwrap().into_any().unbind() } };
                    let value: Py<PyAny> = match e.get(2)? {
                        Value::Array(cv) => {
                            let params: Vec<Py<PyAny>> = cv.get(3).and_then(Value::as_array).map_or_else(Vec::new, |p| p.iter().map(none_if_empty).collect());
                            PyTuple::new(py, [none_if_empty(cv.first()?), none_if_empty(cv.get(1)?), none_if_empty(cv.get(2)?), PyTuple::new(py, params).ok()?.into_any().unbind(), py.None()]).ok()?.into_any().unbind()
                        }
                        other => to_py(py, other).ok()?,
                    };
                    Some(PyTuple::new(py, [lang_obj, to_py(py, e.get(1)?).ok()?, value]).ok()?)
                });
                tuple_of(py, items.collect::<Vec<_>>())?
            }
            "markSets" => match self.lib("markSets") {
                Some(v) => to_py(py, &v)?,
                None => py.None(),
            },
            "markClasses" => {
                let marks = lookups::mark_classes(&self.f.lock().unwrap().font);
                // A font with only class 0 has an empty tuple, not None.
                if marks.is_empty() && self.lib("markClasses").is_some() {
                    PyTuple::empty(py).into_any().unbind()
                } else if marks.is_empty() {
                    py.None()
                } else {
                    tuple_of(py, marks.iter().map(|(n, g)| PyTuple::new(py, [n.into_pyobject(py).unwrap().into_any(), PyTuple::new(py, g).unwrap().into_any()]).unwrap()))?
                }
            }
            "gsub_lookups" | "gpos_lookups" => {
                let s = self.f.lock().unwrap();
                let gpos = name == "gpos_lookups";
                let mut names: Vec<String> = s.font.lookups.iter().filter(|l| l.is_gpos() == gpos).map(|l| l.name.clone()).collect();
                names.extend(lookups::fea_lookups(&s.font.features, gpos));
                tuple_of(py, names)?
            }
            "iscid" | "is_cid" => PyBool::new(py, self.f.lock().unwrap().font.cid.is_some()).to_owned().into_any().unbind(),
            "cidregistry" | "cidordering" | "cidsupplement" | "cidsubfontcnt" | "cidsubfontnames" | "cidsubfont" | "cidfontname" | "cidfamilyname" | "cidfullname" | "cidweight" | "cidcopyright" | "cidversion" => {
                let s = self.f.lock().unwrap();
                let Some(cid) = s.font.cid.clone() else { return Ok(Some(py.None())) };
                let i = &s.font.info;
                let named = |k: &str, default: String| s.font.extra.lib.get(&key(k)).and_then(|v| v.as_string().map(str::to_string)).unwrap_or(default);
                match name {
                    "cidregistry" => cid.registry.into_pyobject(py)?.into_any().unbind(),
                    "cidordering" => cid.ordering.into_pyobject(py)?.into_any().unbind(),
                    "cidsupplement" => cid.supplement.into_pyobject(py)?.into_any().unbind(),
                    "cidsubfontcnt" => cid.fds.len().into_pyobject(py)?.into_any().unbind(),
                    "cidsubfontnames" => tuple_of(py, cid.fds)?,
                    "cidsubfont" => s.cid_subfont.into_pyobject(py)?.into_any().unbind(),
                    "cidfontname" => named(name, i.postscript_name.clone()).into_pyobject(py)?.into_any().unbind(),
                    "cidfamilyname" => named(name, i.family.clone()).into_pyobject(py)?.into_any().unbind(),
                    "cidfullname" => named(name, format!("{} {}", i.family, i.style)).into_pyobject(py)?.into_any().unbind(),
                    "cidweight" => named(name, i.style.clone()).into_pyobject(py)?.into_any().unbind(),
                    "cidcopyright" => named(name, i.copyright.clone()).into_pyobject(py)?.into_any().unbind(),
                    _ => s.font.extra.lib.get(&key(name)).and_then(|v| real(Some(v))).unwrap_or_else(|| i.version.parse().unwrap_or(1.0)).into_pyobject(py)?.into_any().unbind(),
                }
            }
            "sfd_path" => {
                let p = self.f.lock().unwrap().font.path.clone();
                if p.extension().is_some_and(|e| e == "sfd") { p.to_string_lossy().into_owned().into_pyobject(py)?.into_any().unbind() } else { py.None() }
            }
            "loadState" | "privateState" => 0i64.into_pyobject(py)?.into_any().unbind(),
            "isnew" => PyBool::new(py, self.f.lock().unwrap().new).to_owned().into_any().unbind(),
            "onlybitmaps" if self.lib("onlybitmaps").is_some() => to_py(py, &self.lib("onlybitmaps").unwrap())?,
            "onlybitmaps" => {
                let s = self.f.lock().unwrap();
                PyBool::new(py, !s.font.strikes.is_empty() && s.font.glyphs.iter().all(|g| g.contours.is_empty() && g.components.is_empty())).to_owned().into_any().unbind()
            }
            "userdata" | "temporary" | "persistent" | "persistant" => {
                let k = if name == "persistant" { "persistent" } else { name };
                self.f.lock().unwrap().objects.get(k).map_or_else(|| py.None(), |o| o.clone_ref(py))
            }
            "guide" => {
                let s = self.f.lock().unwrap();
                let contours = s.font.extra.lib.get(&key("guide")).map(crate::api_glyph::contours_from_plist).unwrap_or_default();
                Py::new(py, PyLayer::from_core(&contours, quadratic(&s.font)))?.into_any()
            }
            // The kind, then 22 values in font units; TeXDefaultParams
            // fills an unset font's.
            "texparameters" => {
                let s = self.f.lock().unwrap();
                let (kind, params, _) = fontworks_core::metricsfiles::tex_data(&s.font);
                let em = (pfminfo::ascent(&s.font) + pfminfo::descent(&s.font)) as f64;
                let name = ["unset", "text", "mathsym", "mathext"].get(kind as usize).copied().unwrap_or("unset");
                let mut items: Vec<Py<PyAny>> = vec![name.into_pyobject(py)?.into_any().unbind()];
                items.extend(params.iter().map(|p| (*p as f64 * em / (1 << 20) as f64).round_ties_even().into_pyobject(py).unwrap().into_any().unbind()));
                tuple_of(py, items)?
            }
            n if LIB_ATTRS.contains(&n) => match self.lib(n) {
                Some(v) => to_py(py, &v)?,
                None => {
                    let s = self.f.lock().unwrap();
                    let binary = |k: &str| match &s.font.source {
                        fontworks_core::Source::Binary { data } => fontinfo::from_binary(data).get(k).cloned(),
                        _ => None,
                    };
                    match n {
                        "sfntRevision" => binary("com.fontworks.sfntRevision").map_or_else(|| Ok(py.None()), |v| to_py(py, &v))?,
                        "gasp_version" => binary("com.fontworks.gaspVersion").map_or_else(|| Ok(0i64.into_pyobject(py)?.into_any().unbind()), |v| to_py(py, &v))?,
                        "os2_version" => binary("com.fontworks.os2Version").map_or_else(|| Ok(0i64.into_pyobject(py)?.into_any().unbind()), |v| to_py(py, &v))?,
                        "vertical_origin" => 0i64.into_pyobject(py)?.into_any().unbind(),
                        "macstyle" => (-1i64).into_pyobject(py)?.into_any().unbind(),
                        "design_size" | "strokewidth" => 0.0f64.into_pyobject(py)?.into_any().unbind(),
                        "strokedfont" | "multilayer" => PyBool::new(py, false).to_owned().into_any().unbind(),
                        "style_set_names" => PyTuple::empty(py).into_any().unbind(),
                        _ => py.None(),
                    }
                }
            },
            _ => return Ok(None),
        }))
    }

    /// Sets one of [`attr`]'s attributes; false when `name` is not one.
    fn set_attr(&self, name: &str, v: &Bound<'_, PyAny>) -> PyResult<bool> {
        if let Some((_, k, _)) = INFO_INTS.iter().find(|(n, _, _)| *n == name) {
            self.set_info_value(k, Some(Value::Integer((v.extract::<f64>()?.round() as i64).into())));
            return Ok(true);
        }
        // SFDefaultOS2, then the C field takes the value as its int16 (or
        // its one-bit flag) does.
        let pfm_edit = |f: &dyn Fn(&mut pfminfo::PfmInfo)| {
            let mut s = self.f.lock().unwrap();
            let mut p = pfminfo::ensure(&mut s.font);
            f(&mut p);
            pfminfo::store(&mut s.font, &p);
        };
        if let Some((_, field)) = PFM_INTS.iter().find(|(n, _)| *n == name) {
            let x = v.extract::<i64>()? as i16;
            pfm_edit(&|p| *p.int_mut(field).unwrap() = x);
            return Ok(true);
        }
        if let Some((_, field)) = PFM_FLAGS.iter().find(|(n, _)| *n == name) {
            let x = v.extract::<i64>()? & 1 == 1;
            pfm_edit(&|p| *p.flag_mut(field).unwrap() = x);
            return Ok(true);
        }
        let set_info = |f: &dyn Fn(&mut fontworks_core::info::Info)| {
            let mut s = self.f.lock().unwrap();
            let mut info = s.font.info.clone();
            f(&mut info);
            s.font.set_info(info);
        };
        let text = |v: &Bound<'_, PyAny>| -> PyResult<Option<Value>> { Ok(if v.is_none() { None } else { Some(Value::String(v.extract::<String>()?)) }) };
        match name {
            // FontForge's centre-line position: fixed in the fontinfo first,
            // so a binary font's post reading no longer applies.
            "upos" | "uwidth" => {
                let x: f64 = v.extract()?;
                let (upos, _) = pfminfo::underline(&self.f.lock().unwrap().font);
                self.set_info_value("postscriptUnderlinePosition", Some(Value::Real(if name == "upos" { x } else { upos })));
                if name == "uwidth" {
                    self.set_info_value("postscriptUnderlineThickness", Some(Value::Real(x)));
                }
            }
            "sfnt_names" => {
                // Replaces every name record not kept in the font info.
                fontinfo::set(&mut self.f.lock().unwrap().font, "openTypeNameRecords", Some(Value::Array(Vec::new())));
                for e in v.try_iter()? {
                    let e = e?;
                    self.appendSFNTName(&e.get_item(0)?, &e.get_item(1)?, e.get_item(2)?.extract()?)?;
                }
            }
            "os2_vendor" => {
                let vendor: String = v.extract()?;
                if vendor.len() > 4 {
                    return Err(PyTypeError::new_err("OS2 vendor is limited to 4 characters"));
                }
                // python.cpp marks panose set here too.
                pfm_edit(&|p| {
                    p.os2_vendor = [0; 4];
                    vendor.bytes().enumerate().for_each(|(k, b)| p.os2_vendor[k] = b);
                    p.panose_set = true;
                });
            }
            "fondname" => self.set_info_value("macintoshFONDName", text(v)?),
            "comment" => self.set_info_value("note", text(v)?),
            "creationtime" => {
                let t = match v.extract::<i64>() {
                    Ok(secs) => fontinfo::date(secs),
                    Err(_) => v.extract::<String>()?,
                };
                self.set_info_value("openTypeHeadCreated", Some(Value::String(t)));
            }
            "woffMajor" => self.set_info_value("woffMajorVersion", if v.is_none() { None } else { Some(Value::Integer(v.extract::<i64>()?.into())) }),
            "woffMinor" => self.set_info_value("woffMinorVersion", if v.is_none() { None } else { Some(Value::Integer(v.extract::<i64>()?.into())) }),
            "os2_panose" => {
                let pan: Vec<i64> = v.extract()?;
                if pan.len() != 10 {
                    return Err(PyTypeError::new_err("panose takes 10 integers"));
                }
                let mut s = self.f.lock().unwrap();
                let mut p = pfminfo::state(&s.font);
                if !p.panose_set {
                    p = pfminfo::ensure(&mut s.font);
                }
                pan.iter().enumerate().for_each(|(k, x)| p.panose[k] = *x as i8);
                p.panose_set = true;
                pfminfo::store(&mut s.font, &p);
            }
            "os2_codepages" | "os2_unicoderanges" => {
                let words: Vec<i64> = v.extract()?;
                let mut s = self.f.lock().unwrap();
                let mut p = pfminfo::state(&s.font);
                if name == "os2_codepages" {
                    (0..2).for_each(|k| p.codepages[k] = words.get(k).copied().unwrap_or(0) as u32);
                    p.hascodepages = true;
                } else {
                    (0..4).for_each(|k| p.unicoderanges[k] = words.get(k).copied().unwrap_or(0) as u32);
                    p.hasunicoderanges = true;
                }
                pfminfo::store(&mut s.font, &p);
            }
            "os2_weight_width_slope_only" | "head_optimized_for_cleartype" => {
                let (k, bit) = if name == "head_optimized_for_cleartype" { ("openTypeHeadFlags", 13) } else { ("openTypeOS2Selection", 8) };
                let mut b = bits(self.info_value(k).as_ref());
                b = if v.is_truthy()? { b | 1 << bit } else { b & !(1 << bit) };
                self.set_info_value(k, Some(bit_list(b, 16)));
            }
            "gasp" => {
                let records = v
                    .try_iter()?
                    .map(|r| {
                        let r = r?;
                        let ppem: i64 = r.get_item(0)?.extract()?;
                        let flags = strings(&r.get_item(1)?)?;
                        let b = GASP_FLAGS.iter().enumerate().filter(|(_, f)| flags.iter().any(|x| x == *f)).fold(0u64, |acc, (i, _)| acc | 1 << i);
                        let mut d = plist::Dictionary::new();
                        d.insert("rangeMaxPPEM".into(), Value::Integer(ppem.into()));
                        d.insert("rangeGaspBehavior".into(), bit_list(b, 4));
                        Ok(Value::Dictionary(d))
                    })
                    .collect::<PyResult<Vec<_>>>()?;
                self.set_info_value("openTypeGaspRangeRecords", Some(Value::Array(records)));
            }
            "os2_use_typo_metrics" => {
                let x = v.is_truthy()?;
                set_info(&|i| i.use_typo_metrics = x);
            }
            "hasvmetrics" => {
                let on = v.is_truthy()?;
                set_info(&|i| i.vhea = if on { Some(i.vhea.unwrap_or([i.units_per_em / 2.0, -i.units_per_em / 2.0, 0.0])) } else { None });
            }
            "maxp_zones" | "maxp_twilightPtCnt" | "maxp_storageCnt" | "maxp_FDEFs" | "maxp_IDEFs" | "maxp_maxStackDepth" => {
                let i = ["maxp_zones", "maxp_twilightPtCnt", "maxp_storageCnt", "maxp_FDEFs", "maxp_IDEFs", "maxp_maxStackDepth"].iter().position(|n| *n == name).unwrap();
                let x: u16 = v.extract()?;
                self.f.lock().unwrap().font.programs.get_or_insert_with(Default::default).limits[i] = x;
            }
            "activeLayer" => {
                let i = match v.extract::<i64>() {
                    Ok(i) => i,
                    Err(_) => crate::api_glyph::layer_index(&self.f.lock().unwrap().font, &v.extract::<String>()?).ok_or_else(|| PyKeyError::new_err("no such layer"))?,
                };
                self.f.lock().unwrap().active_layer = i;
            }
            "bitmapSizes" => {
                let sizes: Vec<u16> = v.extract::<Vec<i64>>()?.into_iter().map(|p| (p & 0xFFFF) as u16).collect();
                self.set_lib("bitmapSizes", None);
                let mut s = self.f.lock().unwrap();
                s.font.strikes.retain(|p, _| sizes.contains(p));
                sizes.iter().for_each(|p| {
                    s.font.strikes.entry(*p).or_default();
                });
            }
            "horizontalBaseline" | "verticalBaseline" => {
                let axis = if v.is_none() {
                    None
                } else {
                    let tags = strings(&v.get_item(0)?)?;
                    let mut minmax = Vec::new();
                    let scripts = v
                        .get_item(1)?
                        .try_iter()?
                        .map(|sc| {
                            let sc = sc?;
                            let script: String = sc.get_item(0)?.extract()?;
                            if let Some(m) = sc.get_item(3).ok().and_then(|m| from_py(&m)).filter(|m| m.as_array().is_some_and(|a| !a.is_empty())) {
                                minmax.push((script.clone(), m));
                            }
                            Ok((script, sc.get_item(1)?.extract::<String>()?, sc.get_item(2)?.extract::<Vec<i32>>()?))
                        })
                        .collect::<PyResult<Vec<_>>>()?;
                    {
                        let mut s = self.f.lock().unwrap();
                        let prefix = key(&format!("{name}.minmax."));
                        s.font.extra.lib.retain(|k, _| !k.starts_with(&prefix));
                        minmax.into_iter().for_each(|(sc, m)| drop(s.font.extra.lib.insert(format!("{prefix}{sc}"), m)));
                    }
                    Some(fontworks_core::tables::BaseAxis { tags, scripts })
                };
                let mut s = self.f.lock().unwrap();
                let base = s.font.base.get_or_insert_with(Default::default);
                if name == "horizontalBaseline" {
                    base.horizontal = axis;
                } else {
                    base.vertical = axis;
                }
            }
            "cvt" => {
                let cvt: Vec<i16> = v.extract()?;
                self.f.lock().unwrap().font.programs.get_or_insert_with(Default::default).cvt = cvt;
            }
            "style_set_names" => {
                let stored = style_set_names(v)?;
                self.set_lib("style_set_names", (!stored.is_empty()).then_some(Value::Array(stored)));
                lookups::sync(&mut self.f.lock().unwrap().font);
            }
            "markClasses" | "markSets" => {
                let list = if v.is_none() || v.len().unwrap_or(0) == 0 {
                    Vec::new()
                } else {
                    v.try_iter()?
                        .map(|e| {
                            let e = e?;
                            Ok(Value::Array(vec![Value::String(e.get_item(0)?.extract()?), Value::Array(strings(&e.get_item(1)?)?.into_iter().map(Value::String).collect())]))
                        })
                        .collect::<PyResult<Vec<_>>>()?
                };
                self.set_lib(name, (!list.is_empty()).then_some(Value::Array(list)));
                lookups::sync(&mut self.f.lock().unwrap().font);
            }
            "cidregistry" | "cidordering" | "cidsupplement" | "cidfontname" | "cidfamilyname" | "cidfullname" | "cidweight" | "cidcopyright" | "cidversion" | "cidsubfont" => {
                let mut s = self.f.lock().unwrap();
                let Some(cid) = s.font.cid.as_mut() else { return Err(PyEnvironmentError::new_err("Not a cid-keyed font")) };
                match name {
                    "cidregistry" => cid.registry = v.extract()?,
                    "cidordering" => cid.ordering = v.extract()?,
                    "cidsupplement" => cid.supplement = v.extract()?,
                    "cidsubfont" => {
                        let i = match v.extract::<usize>() {
                            Ok(i) => i,
                            Err(_) => cid.fds.iter().position(|n| *n == v.extract::<String>().unwrap_or_default()).ok_or_else(|| PyKeyError::new_err("no such subfont"))?,
                        };
                        if i >= cid.fds.len() {
                            return Err(PyIndexError::new_err("subfont index out of range"));
                        }
                        s.cid_subfont = i;
                    }
                    "cidversion" => drop(s.font.extra.lib.insert(key(name), Value::Real(v.extract()?))),
                    _ => drop(s.font.extra.lib.insert(key(name), Value::String(v.extract()?))),
                }
            }
            "userdata" | "temporary" | "persistent" | "persistant" => {
                let k = if name == "persistant" { "persistent" } else { name };
                self.f.lock().unwrap().objects.insert(k.to_string(), v.clone().unbind());
            }
            "guide" => {
                let l: PyLayer = v.extract()?;
                self.set_lib("guide", Some(crate::api_glyph::contours_to_plist(&l.to_core())));
            }
            n if LIB_ATTRS.contains(&n) => {
                self.set_lib(n, from_py(v));
                if n == "design_size" || n == "size_feature" {
                    lookups::sync(&mut self.f.lock().unwrap().font);
                }
            }
            "onlybitmaps" => self.set_lib("onlybitmaps", Some(Value::Boolean(v.is_truthy()?))),
            "isnew" | "iscid" | "is_cid" | "cidsubfontcnt" | "cidsubfontnames" | "sfd_path" | "loadState" | "privateState" | "gsub_lookups" | "gpos_lookups" | "math" | "layers" | "private" => {
                return Err(PyAttributeError::new_err(format!("{name} is read only")));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Pickles `persistent` into the lib before a save, as FontForge keeps
    /// it in the SFD.
    pub(crate) fn store_persistent(&self, py: Python<'_>) -> PyResult<()> {
        // Protocol 0, ASCII, as FontForge pickles for the SFD.
        let dumps = |o: &Py<PyAny>| -> PyResult<Vec<u8>> { py.import("pickle")?.call_method1("dumps", (o, 0))?.extract() };
        let o = self.f.lock().unwrap().objects.get("persistent").map(|o| o.clone_ref(py));
        if let Some(o) = o {
            self.set_lib("persistent", Some(Value::Data(dumps(&o)?)));
        }
        let glyphs: Vec<(String, Py<PyAny>)> = self.f.lock().unwrap().glyph_objects.iter().filter(|((_, k), _)| k == "persistent").map(|((g, _), o)| (g.clone(), o.clone_ref(py))).collect();
        for (g, o) in glyphs {
            let d = dumps(&o)?;
            let mut s = self.f.lock().unwrap();
            if let Some(i) = s.font.index_of(&g) {
                s.font.glyphs[i].lib.insert(key("persistent"), Value::Data(d));
            }
        }
        Ok(())
    }

    /// Unpickles `persistent` from a font's lib after opening.
    pub(crate) fn load_persistent(&self, py: Python<'_>) {
        let data = self.lib("persistent").and_then(|v| v.as_data().map(<[u8]>::to_vec));
        if let Some(d) = data {
            if let Ok(o) = py.import("pickle").and_then(|p| p.call_method1("loads", (PyBytes::new(py, &d),))) {
                self.f.lock().unwrap().objects.insert("persistent".into(), o.unbind());
            }
        }
        let glyphs: Vec<(String, Vec<u8>)> = self.f.lock().unwrap().font.glyphs.iter().filter_map(|g| Some((g.name.clone(), g.lib.get(&key("persistent"))?.as_data()?.to_vec()))).collect();
        for (g, d) in glyphs {
            if let Ok(o) = py.import("pickle").and_then(|p| p.call_method1("loads", (PyBytes::new(py, &d),))) {
                self.f.lock().unwrap().glyph_objects.insert((g, "persistent".into()), o.unbind());
            }
        }
    }
}

pub(crate) fn generic_setattr(o: &Bound<'_, PyAny>, name: &str, v: &Bound<'_, PyAny>) -> PyResult<()> {
    let n = PyString::new(o.py(), name);
    // SAFETY: all three are live objects; the call sets or raises.
    let r = unsafe { pyo3::ffi::PyObject_GenericSetAttr(o.as_ptr(), n.as_ptr(), v.as_ptr()) };
    if r == 0 { Ok(()) } else { Err(PyErr::fetch(o.py())) }
}

pub(crate) fn pos_sub_py(py: Python<'_>, sub: &str, r: &Rule) -> PyResult<Py<PyAny>> {
    let mut items: Vec<Bound<'_, PyAny>> = vec![sub.into_pyobject(py)?.into_any()];
    let s = |x: &str| x.into_pyobject(py).unwrap().into_any();
    let i = |x: i32| x.into_pyobject(py).unwrap().into_any();
    match r {
        Rule::Single { by, .. } => items.extend([s("Substitution"), s(by)]),
        Rule::Multiple { by, .. } => items.extend(std::iter::once(s("MultSubs")).chain(by.iter().map(|b| s(b)))),
        Rule::Alternate { alternates, .. } => items.extend(std::iter::once(s("AltSubs")).chain(alternates.iter().map(|b| s(b)))),
        Rule::Ligature { parts, .. } => items.extend(std::iter::once(s("Ligature")).chain(parts.iter().map(|b| s(b)))),
        Rule::Position { value, .. } => items.extend(std::iter::once(s("Position")).chain(value.iter().map(|v| i(*v)))),
        Rule::Pair { other, first, second, .. } => items.extend([s("Pair"), s(other)].into_iter().chain(first.iter().chain(second).map(|v| i(*v)))),
    }
    tuple_of(py, items)
}


#[pymethods]
impl PyFont {
    fn __getattr__(&self, py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
        self.attr(py, name)?.ok_or_else(|| PyAttributeError::new_err(format!("'fontforge.font' object has no attribute '{name}'")))
    }
    fn __setattr__(slf: &Bound<'_, Self>, name: &str, value: Bound<'_, PyAny>) -> PyResult<()> {
        if slf.borrow().set_attr(name, &value)? {
            return Ok(());
        }
        generic_setattr(slf.as_any(), name, &value)
    }
    fn __delattr__(&self, name: &str) -> PyResult<()> {
        match name {
            "markClasses" | "markSets" | "temporary" | "userdata" | "persistent" | "persistant" | "comment" | "fontlog" => {
                let py_none = Python::attach(|py| py.None().into_bound(py).unbind());
                Python::attach(|py| self.set_attr(name, py_none.bind(py)))?;
                if name.starts_with("persist") || name == "temporary" || name == "userdata" {
                    self.f.lock().unwrap().objects.remove(if name == "persistant" { "persistent" } else { name });
                }
                Ok(())
            }
            other => Err(PyAttributeError::new_err(format!("cannot delete {other}"))),
        }
    }
    fn __enter__(slf: Py<Self>) -> Py<Self> {
        slf
    }
    #[pyo3(signature = (*args))]
    fn __exit__(&self, args: &Bound<'_, PyTuple>) -> bool {
        let _ = args;
        self.close();
        false
    }

    // ---- names, tables and whole-font changes ----

    fn appendSFNTName(&self, lang: &Bound<'_, PyAny>, strid: &Bound<'_, PyAny>, string: String) -> PyResult<()> {
        let lang_id: i64 = match lang.extract::<i64>() {
            Ok(l) => l,
            Err(_) => {
                let l: String = lang.extract()?;
                crate::langs::LANGUAGES.iter().find(|(n, _)| *n == l).map(|(_, id)| *id as i64).ok_or_else(|| PyValueError::new_err(format!("Unknown language {l}")))?
            }
        };
        let id: usize = match strid.extract::<usize>() {
            Ok(i) => i,
            Err(_) => {
                let n: String = strid.extract()?;
                NAME_IDS.iter().position(|x| x.eq_ignore_ascii_case(&n)).ok_or_else(|| PyValueError::new_err(format!("unknown string id {n}")))?
            }
        };
        let mut s = self.f.lock().unwrap();
        // The English subfamily is also kept as a name of its own: the
        // default sfnt_names gives in its place comes from the font name.
        if lang_id == 0x409 && id == 2 {
            let mut info = s.font.info.clone();
            info.style = string.clone();
            s.font.set_info(info);
        }
        if lang_id == 0x409 && [0, 1, 5, 6, 9, 13].contains(&id) {
            let mut info = s.font.info.clone();
            match id {
                0 => info.copyright = string,
                1 => info.family = string,
                5 => info.version = string.trim_start_matches("Version ").split_whitespace().next().unwrap_or("1.000").to_string(),
                6 => info.postscript_name = string,
                9 => info.designer = string,
                _ => info.license = string,
            }
            s.font.set_info(info);
            return Ok(());
        }
        let mut records = fontinfo::get(&s.font, "openTypeNameRecords").and_then(|v| v.as_array().cloned()).unwrap_or_default();
        records.retain(|r| !r.as_dictionary().is_some_and(|d| int(d.get("nameID")) == Some(id as i64) && int(d.get("languageID")) == Some(lang_id)));
        let mut d = plist::Dictionary::new();
        [("nameID", id as i64), ("platformID", 3), ("encodingID", 1), ("languageID", lang_id)].iter().for_each(|(k, v)| drop(d.insert((*k).into(), Value::Integer((*v).into()))));
        d.insert("string".into(), Value::String(string));
        records.push(Value::Dictionary(d));
        fontinfo::set(&mut s.font, "openTypeNameRecords", Some(Value::Array(records)));
        Ok(())
    }
    fn getTableData(&self, py: Python<'_>, tag: &str) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        if let Some(d) = s.font.extra.tables.get(tag) {
            return Ok(PyBytes::new(py, d).into_any().unbind());
        }
        // The TrueType programs and maxp FontForge keeps among its tables.
        if let Some(p) = &s.font.programs {
            let d: Option<Vec<u8>> = match tag.trim_end() {
                "fpgm" => Some(p.fpgm.clone()),
                "prep" => Some(p.prep.clone()),
                "cvt" => Some(p.cvt.iter().flat_map(|v| v.to_be_bytes()).collect()),
                _ => None,
            };
            if let Some(d) = d.filter(|d| !d.is_empty()) {
                return Ok(PyBytes::new(py, &d).into_any().unbind());
            }
        }
        if tag == "maxp" {
            if let Some(d) = s.font.extra.lib.get(&format!("{}ttf.maxp", fontworks_core::ATTR_PREFIX)).and_then(plist::Value::as_data) {
                return Ok(PyBytes::new(py, d).into_any().unbind());
            }
        }
        if let fontworks_core::Source::Binary { data } = &s.font.source {
            let mut b = [b' '; 4];
            tag.bytes().take(4).enumerate().for_each(|(i, c)| b[i] = c);
            let t = u32::from_be_bytes(b);
            // Find the table in the sfnt directory.
            let n = data.get(4..6).map_or(0, |x| u16::from_be_bytes([x[0], x[1]]) as usize);
            for k in 0..n {
                let r = &data[12 + 16 * k..28 + 16 * k];
                if u32::from_be_bytes([r[0], r[1], r[2], r[3]]) == t {
                    let (off, len) = (u32::from_be_bytes([r[8], r[9], r[10], r[11]]) as usize, u32::from_be_bytes([r[12], r[13], r[14], r[15]]) as usize);
                    return Ok(data.get(off..off + len).map_or_else(|| py.None(), |d| PyBytes::new(py, d).into_any().unbind()));
                }
            }
        }
        Ok(py.None())
    }
    fn setTableData(&self, tag: String, data: &Bound<'_, PyAny>) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        if data.is_none() {
            s.font.extra.tables.remove(&tag);
            // The programs and cvt are the font's programs.
            if let Some(p) = s.font.programs.as_mut() {
                match tag.trim_end() {
                    "fpgm" => p.fpgm.clear(),
                    "prep" => p.prep.clear(),
                    "cvt" => p.cvt.clear(),
                    _ => {}
                }
            }
            if tag == "maxp" {
                s.font.extra.lib.remove(&format!("{}ttf.maxp", fontworks_core::ATTR_PREFIX));
            }
        } else {
            let bytes: Vec<u8> = match data.extract::<String>() {
                Ok(t) => t.into_bytes(),
                Err(_) => data.extract()?,
            };
            // The programs and cvt are the font's programs.
            if ["fpgm", "prep", "cvt ", "cvt"].contains(&tag.as_str()) {
                let p = s.font.programs.get_or_insert_with(Default::default);
                match tag.trim_end() {
                    "fpgm" => p.fpgm = bytes,
                    "prep" => p.prep = bytes,
                    _ => p.cvt = bytes.chunks(2).filter(|c| c.len() == 2).map(|c| i16::from_be_bytes([c[0], c[1]])).collect(),
                }
                return Ok(());
            }
            // An empty table removes it, as FontForge drops empty tables.
            if bytes.is_empty() {
                s.font.extra.tables.remove(&tag);
            } else {
                s.font.extra.tables.insert(tag, bytes);
            }
        }
        Ok(())
    }
    #[pyo3(signature = (other, filename, flags = None))]
    fn compareFonts(&self, other: &PyFont, filename: String, flags: Option<Bound<'_, PyAny>>) -> PyResult<usize> {
        let _ = flags;
        let theirs = other.f.lock().unwrap().font.clone();
        let problems = fontworks_core::compare::compare(&self.f.lock().unwrap().font, &theirs);
        let text: String = problems.iter().map(|p| format!("{}{}\n", p.glyph.as_ref().map_or(String::new(), |g| format!("{g}: ")), p.message)).collect();
        if filename == "-" || filename.is_empty() {
            print!("{text}");
        } else {
            std::fs::write(filename, text).map_err(err)?;
        }
        Ok(problems.len())
    }
    #[pyo3(signature = (filename, others, *args))]
    fn generateTtc(&self, filename: PathBuf, others: &Bound<'_, PyAny>, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = args;
        let mut fonts = vec![self.f.lock().unwrap().font.clone()];
        if !others.is_none() {
            if let Ok(one) = others.extract::<PyRef<PyFont>>() {
                fonts.push(one.f.lock().unwrap().font.clone());
            } else {
                for o in others.try_iter()? {
                    fonts.push(o?.extract::<PyRef<PyFont>>()?.f.lock().unwrap().font.clone());
                }
            }
        }
        let dir = std::env::temp_dir().join(format!("fontworks-ttc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(err)?;
        let ttfs = fonts
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let p = dir.join(format!("{i}.ttf"));
                fontworks_core::generate::generate(f, &p, &[]).map_err(err)?;
                std::fs::read(&p).map_err(err)
            })
            .collect::<PyResult<Vec<_>>>()?;
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::write(filename, fontworks_core::sfnt::collection(&ttfs).map_err(err)?).map_err(err)
    }
    fn revert(&self) -> PyResult<()> {
        let path = self.f.lock().unwrap().font.path.clone();
        let font = fontworks_core::open(&path).map_err(err)?;
        let mut s = self.f.lock().unwrap();
        s.selected = vec![false; font.glyphs.len()];
        s.font = font;
        Ok(())
    }
    fn revertFromBackup(&self) -> PyResult<()> {
        let path = self.f.lock().unwrap().font.path.clone();
        let backup = PathBuf::from(format!("{}~", path.display()));
        let font = fontworks_core::open(&backup).map_err(err)?;
        let mut s = self.f.lock().unwrap();
        s.selected = vec![false; font.glyphs.len()];
        s.font = font;
        s.font.path = path;
        Ok(())
    }
    fn createInterpolatedGlyph(&self, font2: &PyFont, glyphname: String, amount: f64) -> PyResult<PyGlyph> {
        let other = font2.f.lock().unwrap().font.clone();
        let (a, b) = {
            let s = self.f.lock().unwrap();
            (s.font.glyph(&glyphname).cloned(), other.glyph(&glyphname).cloned())
        };
        let (Some(a), Some(b)) = (a, b) else { return Err(PyKeyError::new_err(format!("{glyphname} is not in both fonts"))) };
        let contours = fontworks_core::geometry::interpolate(&a.contours, &b.contours, amount as f64).map_err(err)?;
        let mut s = self.f.lock().unwrap();
        let i = s.font.index_of(&glyphname).unwrap();
        let g = &mut s.font.glyphs[i];
        g.contours = contours;
        g.advance = a.advance + (b.advance - a.advance) * amount as f64;
        g.mark_changed();
        Ok(PyGlyph { f: self.f.clone(), name: glyphname })
    }
    fn reencode(&self, encoding: String) {
        let mut s = self.f.lock().unwrap();
        match fontworks_core::encoding::code_page(&encoding) {
            Some((_, enc)) => drop(fontworks_core::encoding::reencode(&mut s.font, enc)),
            None => fontworks_core::encoding::sort_by_unicode(&mut s.font),
        }
        let n = s.font.glyphs.len();
        s.selected = vec![false; n];
    }
    /// Drops what FontForge calls special data: preserved tables, TTF
    /// programs and the lib's FontForge attributes.
    fn clearSpecialData(&self) {
        let mut s = self.f.lock().unwrap();
        s.font.extra.tables.clear();
        s.font.extra.lib.clear();
        s.font.glyphs.iter_mut().for_each(|g| g.lib.clear());
    }
    fn findEncodingSlot(&self, key: &Bound<'_, PyAny>) -> i64 {
        self.glyph(key).ok().and_then(|g| self.f.lock().unwrap().font.index_of(&g.name)).map_or(-1, |i| i as i64)
    }
    fn saveNamelist(&self, filename: PathBuf) -> PyResult<()> {
        let s = self.f.lock().unwrap();
        let text: String = s.font.glyphs.iter().filter_map(|g| g.unicode().map(|c| format!("0x{:04X} {}\n", c as u32, g.name))).collect();
        std::fs::write(filename, text).map_err(err)
    }
    #[pyo3(signature = (sheet, pointsize, sample = None, output = None))]
    fn printSample(&self, sheet: String, pointsize: &Bound<'_, PyAny>, sample: Option<String>, output: Option<PathBuf>) -> PyResult<()> {
        let sizes: Vec<f64> = match pointsize.extract::<f64>() {
            Ok(p) => vec![p],
            Err(_) => pointsize.extract()?,
        };
        let s = self.f.lock().unwrap();
        let names: Vec<String> = {
            let sel: Vec<String> = s.selected.iter().enumerate().filter(|(_, b)| **b).map(|(i, _)| s.font.glyphs[i].name.clone()).collect();
            if sel.is_empty() { s.font.glyphs.iter().map(|g| g.name.clone()).collect() } else { sel }
        };
        let sheet = match sheet.as_str() {
            "fontdisplay" => fontworks_core::print::Sheet::FontDisplay { size: sizes[0] },
            "chars" => fontworks_core::print::Sheet::Glyphs(names),
            "waterfall" => fontworks_core::print::Sheet::MultiSize(names),
            "fontsample" | "fontsampleinfile" => {
                let text = match (sheet.as_str(), sample) {
                    ("fontsampleinfile", Some(f)) => std::fs::read_to_string(f).map_err(err)?,
                    (_, Some(t)) => t,
                    _ => "The quick brown fox jumps over the lazy dog.".into(),
                };
                fontworks_core::print::Sheet::Sample { text, sizes }
            }
            other => return Err(PyValueError::new_err(format!("unknown sample type {other}"))),
        };
        let out = output.unwrap_or_else(|| PathBuf::from("pr-sample.pdf"));
        let bytes = if out.extension().is_some_and(|e| e == "ps") { fontworks_core::print::postscript(&s.font, &sheet) } else { fontworks_core::print::pdf(&s.font, &sheet) };
        std::fs::write(&out, bytes).map_err(err)
    }
    #[pyo3(signature = (script, lang = None, *args))]
    fn randomText(&self, script: String, lang: Option<String>, args: &Bound<'_, PyTuple>) -> String {
        // FontForge's frequency tables (langfreq.c), else the font's letters.
        let _ = args;
        let s = self.f.lock().unwrap();
        fontworks_core::langfreq::paragraph(&script, lang.as_deref(), Some(&s.font))
    }
    /// `font.regenBitmaps(size, ...)`: the selected glyphs rendered again
    /// into existing strikes (bitmapper, FVRegenBitmaps). Each argument is
    /// a pixel size, with the bit depth in its upper 16 bits.
    #[pyo3(signature = (*args))]
    fn regenBitmaps<'py>(slf: Bound<'py, Self>, args: &Bound<'py, pyo3::types::PyTuple>) -> PyResult<Bound<'py, Self>> {
        let sizes = args
            .iter()
            .map(|a| {
                a.extract::<i64>().or_else(|_| match a.cast::<pyo3::types::PyTuple>() {
                    Ok(t) if t.len() == 1 => t.get_item(0)?.extract::<i64>(),
                    Ok(t) => Err(pyo3::exceptions::PyTypeError::new_err(format!("function takes exactly 1 argument ({} given)", t.len()))),
                    Err(_) => Err(pyo3::exceptions::PyTypeError::new_err("an integer is required")),
                })
            })
            .map(|v| v.map(|v| if (v >> 16) == 0 { v | 0x10000 } else { v } as i32))
            .collect::<PyResult<Vec<i32>>>()?;
        {
            let me = slf.borrow();
            let mut s = me.f.lock().unwrap();
            let selected: Vec<usize> = (0..s.font.glyphs.len()).filter(|&i| s.selected[i]).collect();
            if let Err(e) = fontworks_core::bitmapcontrol::regen_bitmaps(&mut s.font, &sizes, &selected) {
                eprintln!("{e}");
                return Err(pyo3::exceptions::PyEnvironmentError::new_err("Bitmap operation failed"));
            }
        }
        Ok(slf)
    }
    #[pyo3(signature = (filename, to_background = false))]
    fn importBitmaps(&self, filename: PathBuf, to_background: bool) -> PyResult<()> {
        let _ = to_background;
        let other = fontworks_core::open(&filename).map_err(err)?;
        let mut s = self.f.lock().unwrap();
        other.strikes.into_iter().for_each(|(p, glyphs)| s.font.strikes.entry(p).or_default().extend(glyphs));
        Ok(())
    }
    fn buildOrReplaceAALTFeatures(&self) -> PyResult<()> {
        self.lookups_edit(|ls| {
            ls.retain(|l| !l.features.iter().any(|(t, _)| t.trim() == "aalt"));
            let mut alts: std::collections::BTreeMap<String, Vec<String>> = Default::default();
            let mut scripts: Vec<(String, Vec<String>)> = Vec::new();
            ls.iter().filter(|l| l.kind == "gsub_single" || l.kind == "gsub_alternate").for_each(|l| {
                l.features.iter().flat_map(|(_, s)| s.iter()).for_each(|sc| {
                    if !scripts.contains(sc) {
                        scripts.push(sc.clone());
                    }
                });
                l.subtables.iter().flat_map(|s| s.rules.iter()).for_each(|r| match r {
                    Rule::Single { glyph, by } => alts.entry(glyph.clone()).or_default().push(by.clone()),
                    Rule::Alternate { glyph, alternates } => alts.entry(glyph.clone()).or_default().extend(alternates.iter().cloned()),
                    _ => {}
                });
            });
            if alts.is_empty() {
                return Ok(());
            }
            let rules = alts.into_iter().map(|(glyph, mut a)| {
                a.dedup();
                Rule::Alternate { glyph, alternates: a }
            });
            if scripts.is_empty() {
                scripts.push(("DFLT".into(), vec!["dflt".into()]));
            }
            ls.insert(0, Lookup { name: "aalt".into(), kind: "gsub_alternate".into(), features: vec![("aalt".into(), scripts)], subtables: vec![Subtable { name: "aalt-1".into(), rules: rules.collect(), ..Default::default() }], ..Default::default() });
            Ok(())
        })
    }

    // ---- lookups ----

    #[pyo3(signature = (name, kind, flags, features, after = None))]
    fn addLookup(&self, name: String, kind: String, flags: &Bound<'_, PyAny>, features: &Bound<'_, PyAny>, after: Option<String>) -> PyResult<()> {
        let kind = if kind == "gpos_kern" { "gpos_pair".to_string() } else { kind };
        if !lookups::KINDS.contains(&kind.as_str()) {
            return Err(PyValueError::new_err(format!("unknown lookup type {kind}")));
        }
        let lk = Lookup { name: name.clone(), kind, flags: strings(flags)?, features: fsl(features)?, ..Default::default() };
        self.lookups_edit(|ls| {
            if ls.iter().any(|l| l.name == name) {
                return Err(PyValueError::new_err(format!("a lookup named {name} already exists")));
            }
            let at = after.and_then(|a| ls.iter().position(|l| l.name == a)).map_or(ls.len(), |i| i + 1);
            ls.insert(at, lk);
            Ok(())
        })
    }
    #[pyo3(signature = (lookup, subtable, after = None))]
    fn addLookupSubtable(&self, lookup: String, subtable: String, after: Option<String>) -> PyResult<()> {
        self.lookups_edit(|ls| {
            let env = |m: String| PyEnvironmentError::new_err(m);
            let li = ls.iter().position(|l| l.name == lookup).ok_or_else(|| env(format!("No lookup named {lookup}")))?;
            // A subtable named as `after` goes after it; else the new one is first.
            let at = match &after {
                Some(a) => match lookups::find_subtable(ls, a) {
                    None => return Err(env(format!("No lookup subtable named {a}"))),
                    Some((l, _)) if l != li => return Err(env(format!("Subtable, {a}, is not in lookup {lookup}."))),
                    Some((_, s)) => s + 1,
                },
                None => 0,
            };
            if lookups::find_subtable(ls, &subtable).is_some() {
                return Err(env(format!("A lookup subtable named {subtable} already exists")));
            }
            let lk = &mut ls[li];
            lk.subtables.insert(at, Subtable { name: subtable, ..Default::default() });
            Ok(())
        })
    }
    #[pyo3(signature = (lookup, subtable, kind, rule, after = None, **kw))]
    fn addContextualSubtable(&self, lookup: String, subtable: String, kind: String, rule: &Bound<'_, PyAny>, after: Option<String>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let kw_item = |k: &str| kw.and_then(|d| d.get_item(k).ok().flatten()).filter(|v| !v.is_none());
        let get = |k: &str| -> PyResult<Vec<Vec<String>>> { kw_item(k).map_or(Ok(Vec::new()), |v| classes(&v)) };
        let (lk_kind, chain) = {
            let s = self.f.lock().unwrap();
            let lk = s.font.lookups.iter().find(|l| l.name == lookup).ok_or_else(|| PyKeyError::new_err(format!("no lookup named {lookup}")))?;
            (lk.kind.clone(), lk.kind.ends_with("contextchain") || lk.kind == "gsub_reversecchain")
        };
        let te = |m: String| Err(PyTypeError::new_err(m));
        if !["glyph", "class", "coverage", "reversecoverage"].contains(&kind.as_str()) {
            return te(format!("Bad format, {kind}, for contextual lookup (must be one of \"glyph\", \"class\" or \"coverage\" (or, rarely, \"reversecoverage\"))"));
        }
        if !lk_kind.contains("context") && lk_kind != "gsub_reversecchain" {
            return te(format!("The lookup, {lookup}, may not contain a contextual subtable.\nUse addLookupSubtable() instead"));
        }
        if lk_kind == "gsub_reversecchain" && kind != "reversecoverage" {
            return te(format!("Bad format, {kind}, for reverse context chaining lookup (must be \"reversecoverage\")"));
        }
        if lk_kind != "gsub_reversecchain" && kind == "reversecoverage" {
            return te(format!("Bad format, {kind}, for this lookup (must be one of \"glyph\", \"class\" or \"coverage\")"));
        }
        // A string or a sequence of strings, one rule each.
        let rules: Vec<String> = if let Ok(r) = rule.cast::<pyo3::types::PyString>() {
            vec![r.to_cow()?.into_owned()]
        } else {
            let seq = rule.cast::<pyo3::types::PySequence>().map_err(|_| PyTypeError::new_err("rule must be a string or a sequence of strings"))?;
            let n = seq.len()?;
            if n == 0 {
                return Err(PyValueError::new_err("rule sequence may not be empty"));
            }
            if n > 0xffff {
                return Err(pyo3::exceptions::PyOverflowError::new_err("too many contextual rules in one subtable"));
            }
            (0..n).map(|i| seq.get_item(i).and_then(|r| r.cast::<pyo3::types::PyString>().map_err(|_| PyTypeError::new_err(format!("rule {i} must be a string"))).and_then(|r| Ok(r.to_cow()?.into_owned())))).collect::<PyResult<_>>()?
        };
        if rules.len() > 1 && (kind == "coverage" || kind == "reversecoverage") {
            return te("multiple contextual rules are only supported for glyph or class subtables".into());
        }
        let (has_m, has_b, has_f) = (kw_item("mclasses").is_some(), kw_item("bclasses").is_some(), kw_item("fclasses").is_some());
        if kind == "class" && !has_m {
            return te("When using the class format, you must specify some classes".into());
        }
        if kind != "class" && (has_m || has_b || has_f) {
            return te("When not using the class format, you may not specify any classes".into());
        }
        if !chain && (has_b || has_f) {
            return te("You may only specify backtracking or forward-looking classes when building a contextual chaining lookup (this one is merely contextual).".into());
        }
        let ctx = Context { format: kind, rule: String::new(), back: get("bclasses")?, classes: get("mclasses")?, ahead: get("fclasses")? };
        // Each rule is checked as FPSTRule_From_Str parses it.
        {
            let s = self.f.lock().unwrap();
            for (i, r) in rules.iter().enumerate() {
                match check_context_rule(&s.font, &lk_kind, &ctx, r) {
                    Err(m) => return te(format!("Error in rule {i}: \"{m}\"")),
                    Ok(Some(w)) => eprintln!("Warning in rule {i}: \"{w}\""),
                    Ok(None) => {}
                }
            }
        }
        let ctx = Context { rule: rules.join(";\n"), ..ctx };
        self.addLookupSubtable(lookup, subtable.clone(), after)?;
        self.subtable(&subtable, |lk, s| {
            lk.subtables[s].context = Some(ctx);
            Ok(())
        })
    }
    #[pyo3(signature = (name, remove_acs = false))]
    fn removeLookup(&self, name: String, remove_acs: bool) -> PyResult<()> {
        let _ = remove_acs;
        let removed = self.lookups_edit(|ls| {
            let n = ls.len();
            ls.retain(|l| l.name != name);
            Ok(n != ls.len())
        })?;
        if !removed {
            // A lookup written in the feature code.
            let mut s = self.f.lock().unwrap();
            let fea = s.font.features.clone();
            match (fea.find(&format!("lookup {name} {{")), fea.find(&format!("}} {name};"))) {
                (Some(a), Some(b)) => s.font.features = format!("{}{}", &fea[..a], &fea[(b + name.len() + 3).min(fea.len())..]),
                _ => return Err(PyKeyError::new_err(format!("no lookup named {name}"))),
            }
        }
        Ok(())
    }
    #[pyo3(signature = (name, remove_acs = false))]
    fn removeLookupSubtable(&self, name: String, remove_acs: bool) -> PyResult<()> {
        let _ = remove_acs;
        self.subtable(&name, |lk, s| {
            lk.subtables.remove(s);
            Ok(())
        })
    }
    fn getLookupInfo(&self, py: Python<'_>, name: String) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        let lk = s.font.lookups.iter().find(|l| l.name == name).ok_or_else(|| PyKeyError::new_err(format!("no lookup named {name}")))?;
        tuple_of(py, [lk.kind.clone().into_pyobject(py)?.into_any(), PyTuple::new(py, &lk.flags)?.into_any(), fsl_py(py, &lk.features)?.into_bound(py)])
    }
    fn getLookupSubtables(&self, py: Python<'_>, name: String) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        let lk = s.font.lookups.iter().find(|l| l.name == name).ok_or_else(|| PyKeyError::new_err(format!("no lookup named {name}")))?;
        tuple_of(py, lk.subtables.iter().map(|s| s.name.clone()))
    }
    fn getLookupOfSubtable(&self, name: String) -> PyResult<String> {
        let s = self.f.lock().unwrap();
        lookups::find_subtable(&s.font.lookups, &name).map(|(l, _)| s.font.lookups[l].name.clone()).ok_or_else(|| PyKeyError::new_err(format!("no subtable named {name}")))
    }
    fn getLookupSubtableAnchorClasses(&self, py: Python<'_>, name: String) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        let (l, st) = lookups::find_subtable(&s.font.lookups, &name).ok_or_else(|| PyKeyError::new_err(format!("no subtable named {name}")))?;
        tuple_of(py, s.font.lookups[l].subtables[st].anchor_classes.clone())
    }
    fn getSubtableOfAnchor(&self, name: String) -> PyResult<String> {
        let s = self.f.lock().unwrap();
        lookups::anchor_subtable(&s.font.lookups, &name).map(|(l, st)| s.font.lookups[l].subtables[st].name.clone()).ok_or_else(|| PyKeyError::new_err(format!("no anchor class named {name}")))
    }
    fn addAnchorClass(&self, subtable: String, name: String) -> PyResult<()> {
        self.subtable(&subtable, |lk, s| {
            if !lk.kind.starts_with("gpos_mark") && lk.kind != "gpos_cursive" {
                return Err(PyTypeError::new_err("anchor classes belong in mark or cursive lookups"));
            }
            lk.subtables[s].anchor_classes.push(name);
            Ok(())
        })
    }
    fn removeAnchorClass(&self, name: String) -> PyResult<()> {
        self.lookups_edit(|ls| {
            ls.iter_mut().flat_map(|l| l.subtables.iter_mut()).for_each(|s| s.anchor_classes.retain(|a| *a != name));
            Ok(())
        })?;
        let mut s = self.f.lock().unwrap();
        s.font.glyphs.iter_mut().for_each(|g| g.anchors.retain(|a| a.name.trim_start_matches('_') != name));
        Ok(())
    }
    /// The four forms python.cpp takes after the lookup and subtable names:
    /// (classes1, classes2, offsets[, after]); (separation, classes1,
    /// classes2[, onlyCloser[, autoKern], after]), kerned; (separation,
    /// error, glyphs1, glyphs2[, onlyCloser[, autoKern], after]) and
    /// (separation, error[, onlyCloser[, autoKern], after]) on the
    /// selection, grouped into classes and kerned.
    #[pyo3(signature = (lookup, subtable, *args))]
    fn addKerningClass(&self, py: Python<'_>, lookup: String, subtable: String, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        if args.len() + 2 < 4 {
            return Err(PyEnvironmentError::new_err("Too few arguments."));
        }
        let arg = |i: usize| args.get_item(i).ok();
        let is_int = |o: &Option<Bound<'_, PyAny>>| o.as_ref().is_some_and(|o| o.is_instance_of::<pyo3::types::PyInt>());
        let int_at = |i: usize| -> PyResult<i32> { arg(i).map_or(Ok(0), |o| o.extract()) };
        let after_at = |i: usize| -> PyResult<Option<String>> { arg(i).map_or(Ok(None), |o| o.extract().map(Some)) };
        // [only_closer[, autokern], after] from position `at`.
        let tail = |at: usize| -> PyResult<(bool, bool, Option<String>)> {
            if is_int(&arg(at + 1)) {
                Ok((int_at(at)? != 0, int_at(at + 1)? != 0, after_at(at + 2)?))
            } else {
                Ok((int_at(at)? != 0, true, after_at(at + 1)?))
            }
        };
        let r2l = self.f.lock().unwrap().font.lookups.iter().find(|l| l.name == lookup).is_some_and(|l| l.flags.iter().any(|f| f == "right_to_left"));
        let snapshot = || {
            let s = self.f.lock().unwrap();
            (s.font.glyphs.iter().map(|g| g.name.clone()).collect::<Vec<String>>(), s.font.clone())
        };
        let (first, second, offsets, after) = if !is_int(&arg(0)) {
            let (first, second) = (classes(&args.get_item(0)?)?, classes(&args.get_item(1)?)?);
            let offsets = args.get_item(2)?;
            let n = first.len() * second.len();
            if offsets.len()? != n {
                return Err(PyValueError::new_err(format!("There aren't enough kerning offsets for the number of kerning classes. Should be {n}")));
            }
            (first, second, offsets.extract::<Vec<i32>>()?, after_at(3)?)
        } else {
            let separation: i32 = args.get_item(0)?.extract()?;
            let touch = separation == 0;
            let error_given = arg(1).is_some_and(|o| o.is_instance_of::<pyo3::types::PyInt>() || o.is_instance_of::<pyo3::types::PyFloat>());
            if !error_given {
                // Classes given: kerned as they are, whatever autoKern says.
                let (first, second) = (classes(&args.get_item(1)?)?, classes(&args.get_item(2)?)?);
                let (only_closer, _, after) = tail(3)?;
                let (names, font) = snapshot();
                let (lefts, rights) = if r2l { (&second, &first) } else { (&first, &second) };
                let kerns = crate::api_module::with_separation_hook(py, &self.f, &names, |hook| fontworks_core::autowidth::auto_kern2_new_class(&font, lefts, rights, separation, 0, touch, only_closer, 0, hook));
                // Right to left, the kerns come second-class major.
                let (fc, sc) = (first.len(), second.len());
                let offsets = if r2l { (0..fc * sc).map(|at| kerns[(at % sc) * fc + at / sc]).collect() } else { kerns };
                (first, second, offsets, after)
            } else {
                let error: f64 = args.get_item(1)?.extract()?;
                let lists = arg(2).filter(|o| args.len() + 2 > 5 && o.is_instance_of::<PyTuple>());
                let ((left, right), at) = match lists {
                    Some(l1) => {
                        let s = self.f.lock().unwrap();
                        ((glyphs_from_tuple(&self.f, &s.font, Some(&l1))?, glyphs_from_tuple(&self.f, &s.font, arg(3).as_ref())?), 4)
                    }
                    None => {
                        let list = self.glyphs_from_selection()?;
                        ((list.clone(), list), 2)
                    }
                };
                let (only_closer, autokern, after) = tail(at)?;
                let (names, font) = snapshot();
                let kc = crate::api_module::with_separation_hook(py, &self.f, &names, |hook| fontworks_core::autowidth::auto_kern2_build_classes(&font, &left, &right, r2l, separation, 0, touch, only_closer, autokern, error, hook));
                (kc.first, kc.second, kc.offsets, after)
            }
        };
        self.addLookupSubtable(lookup.clone(), subtable.clone(), after)?;
        let kind = self.f.lock().unwrap().font.lookups.iter().find(|l| l.name == lookup).map(|l| l.kind.clone()).unwrap_or_default();
        if kind != "gpos_pair" {
            return Err(PyEnvironmentError::new_err(format!("Cannot add kerning data to {lookup}, it has the wrong lookup type")));
        }
        self.subtable(&subtable, |lk, s| {
            lk.subtables[s].kern_class = Some(KernClass { first, second, offsets });
            Ok(())
        })
    }
    fn alterKerningClass(&self, subtable: String, first: &Bound<'_, PyAny>, second: &Bound<'_, PyAny>, offsets: Vec<i32>) -> PyResult<()> {
        let (first, second) = (classes(first)?, classes(second)?);
        if offsets.len() != first.len() * second.len() {
            return Err(PyValueError::new_err("there must be one offset for each pair of classes"));
        }
        {
            let mut s = self.f.lock().unwrap();
            if let Some((l, st)) = lookups::find_subtable(&s.font.lookups, &subtable).filter(|(l, st)| s.font.lookups[*l].subtables[*st].kerning) {
                lookups::set_kerning_class(&mut s.font, l, st, KernClass { first, second, offsets });
                lookups::sync(&mut s.font);
                return Ok(());
            }
        }
        self.subtable(&subtable, |lk, s| {
            lk.subtables[s].kern_class = Some(KernClass { first, second, offsets });
            Ok(())
        })
    }
    fn getKerningClass(&self, py: Python<'_>, subtable: String) -> PyResult<Py<PyAny>> {
        let s = self.f.lock().unwrap();
        let (l, st) = lookups::find_subtable(&s.font.lookups, &subtable).ok_or_else(|| PyKeyError::new_err(format!("no subtable named {subtable}")))?;
        let kc = if s.font.lookups[l].subtables[st].kerning { lookups::kerning_class(&s.font, l, st) } else { s.font.lookups[l].subtables[st].kern_class.clone() };
        let kc = kc.ok_or_else(|| PyTypeError::new_err(format!("{subtable} is not a kerning class subtable")))?;
        tuple_of(py, [classes_py(py, &kc.first)?.into_bound(py), classes_py(py, &kc.second)?.into_bound(py), PyTuple::new(py, kc.offsets)?.into_any()])
    }
    fn isKerningClass(&self, subtable: String) -> PyResult<bool> {
        let s = self.f.lock().unwrap();
        let (l, st) = lookups::find_subtable(&s.font.lookups, &subtable).ok_or_else(|| PyKeyError::new_err(format!("no subtable named {subtable}")))?;
        Ok(s.font.lookups[l].subtables[st].kern_class.is_some())
    }
    fn isVerticalKerning(&self, subtable: String) -> PyResult<bool> {
        let s = self.f.lock().unwrap();
        let (l, st) = lookups::find_subtable(&s.font.lookups, &subtable).ok_or_else(|| PyKeyError::new_err(format!("no subtable named {subtable}")))?;
        Ok(s.font.lookups[l].subtables[st].vertical || s.font.lookups[l].features.iter().any(|(t, _)| t.trim() == "vkrn"))
    }
    fn lookupSetFeatureList(&self, lookup: String, features: &Bound<'_, PyAny>) -> PyResult<()> {
        let f = fsl(features)?;
        self.lookups_edit(|ls| {
            ls.iter_mut().find(|l| l.name == lookup).ok_or_else(|| PyKeyError::new_err(format!("no lookup named {lookup}")))?.features = f;
            Ok(())
        })
    }
    fn lookupSetFlags(&self, lookup: String, flags: &Bound<'_, PyAny>) -> PyResult<()> {
        let f = strings(flags)?;
        self.lookups_edit(|ls| {
            ls.iter_mut().find(|l| l.name == lookup).ok_or_else(|| PyKeyError::new_err(format!("no lookup named {lookup}")))?.flags = f;
            Ok(())
        })
    }
    fn lookupSetStoreLigatureInAfm(&self, lookup: String, store: bool) -> PyResult<()> {
        self.lookups_edit(|ls| {
            ls.iter_mut().find(|l| l.name == lookup).ok_or_else(|| PyKeyError::new_err(format!("no lookup named {lookup}")))?.store_in_afm = store;
            Ok(())
        })
    }
    fn mergeLookups(&self, into: String, from: String) -> PyResult<()> {
        self.lookups_edit(|ls| {
            let j = ls.iter().position(|l| l.name == from).ok_or_else(|| PyKeyError::new_err(format!("no lookup named {from}")))?;
            let i = ls.iter().position(|l| l.name == into).ok_or_else(|| PyKeyError::new_err(format!("no lookup named {into}")))?;
            if ls[i].kind != ls[j].kind {
                return Err(PyTypeError::new_err("the lookups have different types"));
            }
            let moved = ls.remove(j);
            let i = ls.iter().position(|l| l.name == into).unwrap();
            ls[i].subtables.extend(moved.subtables);
            Ok(())
        })
    }
    fn mergeLookupSubtables(&self, into: String, from: String) -> PyResult<()> {
        self.lookups_edit(|ls| {
            let (fl, fs) = lookups::find_subtable(ls, &from).ok_or_else(|| PyKeyError::new_err(format!("no subtable named {from}")))?;
            let (il, _) = lookups::find_subtable(ls, &into).ok_or_else(|| PyKeyError::new_err(format!("no subtable named {into}")))?;
            if fl != il {
                return Err(PyTypeError::new_err("the subtables are in different lookups"));
            }
            let moved = ls[fl].subtables.remove(fs);
            let (_, is) = lookups::find_subtable(ls, &into).unwrap();
            let t = &mut ls[il].subtables[is];
            t.rules.extend(moved.rules);
            t.anchor_classes.extend(moved.anchor_classes);
            Ok(())
        })
    }
    #[pyo3(signature = (other, names, before = None))]
    fn importLookups(&self, other: &PyFont, names: &Bound<'_, PyAny>, before: Option<String>) -> PyResult<()> {
        let names = strings(names)?;
        let theirs: Vec<Lookup> = other.f.lock().unwrap().font.lookups.iter().filter(|l| names.contains(&l.name)).cloned().collect();
        if theirs.len() != names.len() {
            return Err(PyKeyError::new_err("a lookup named is not in the other font"));
        }
        let glyph_names: std::collections::HashSet<String> = self.f.lock().unwrap().font.glyphs.iter().map(|g| g.name.clone()).collect();
        self.lookups_edit(|ls| {
            let at = before.and_then(|b| ls.iter().position(|l| l.name == b)).unwrap_or(ls.len());
            theirs.into_iter().rev().for_each(|mut l| {
                // Rules for glyphs this font lacks are dropped, as FontForge does.
                l.subtables.iter_mut().for_each(|s| s.rules.retain(|r| glyph_names.contains(r.glyph())));
                ls.retain(|x| x.name != l.name);
                ls.insert(at.min(ls.len()), l);
            });
            Ok(())
        })
    }
    /// FontForge's AutoKern2 into a pair subtable, between two glyph lists
    /// or the selection against itself.
    #[pyo3(signature = (subTableName, separation, list1 = None, list2 = None, minKern = 10, touch = 0, onlyCloser = 0, height = 0))]
    #[allow(clippy::too_many_arguments)]
    fn autoKern(&self, py: Python<'_>, subTableName: String, separation: i32, list1: Option<Bound<'_, PyAny>>, list2: Option<Bound<'_, PyAny>>, minKern: i32, touch: i32, onlyCloser: i32, height: i32) -> PyResult<()> {
        let (l, st, r2l) = {
            let s = self.f.lock().unwrap();
            let (l, st) = lookups::find_subtable(&s.font.lookups, &subTableName).ok_or_else(|| PyEnvironmentError::new_err(format!("No subtable named {subTableName} exists")))?;
            let lk = &s.font.lookups[l];
            if lk.kind != "gpos_pair" || lk.subtables[st].kern_class.is_some() {
                return Err(PyEnvironmentError::new_err(format!("{subTableName} is not a kerning pair subtable")));
            }
            (l, st, lk.flags.iter().any(|f| f == "right_to_left"))
        };
        let (first, second) = match &list1 {
            Some(l1) => {
                let s = self.f.lock().unwrap();
                (glyphs_from_tuple(&self.f, &s.font, Some(l1))?, glyphs_from_tuple(&self.f, &s.font, list2.as_ref())?)
            }
            None => {
                let list = self.glyphs_from_selection()?;
                (list.clone(), list)
            }
        };
        let (left, right) = if r2l { (second, first) } else { (first, second) };
        self.with_font_for_hook(py, |font, _, hook| fontworks_core::autowidth::auto_kern2(font, &left, &right, l, st, separation, minKern, touch != 0, onlyCloser != 0, height, hook));
        Ok(())
    }

    // ---- clipboard ----

    fn copy(&self) {
        let sel = self.selected_only();
        let s = self.f.lock().unwrap();
        *CLIPBOARD.lock().unwrap() = sel.iter().map(|&i| s.font.glyphs[i].clone()).collect();
    }
    fn cut(&self) {
        self.copy();
        let sel = self.selected_only();
        let mut s = self.f.lock().unwrap();
        sel.into_iter().for_each(|i| {
            let g = &mut s.font.glyphs[i];
            g.contours.clear();
            g.components.clear();
            g.mark_changed();
        });
    }
    fn copyReference(&self) {
        let sel = self.selected_only();
        let s = self.f.lock().unwrap();
        *CLIPBOARD.lock().unwrap() = sel
            .iter()
            .map(|&i| {
                let g = &s.font.glyphs[i];
                Glyph { name: g.name.clone(), advance: g.advance, components: vec![fontworks_core::Component { base: g.name.clone(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }], ..Default::default() }
            })
            .collect();
    }
    fn paste(&self) {
        self.paste_with(false);
    }
    fn pasteInto(&self) {
        self.paste_with(true);
    }

    // ---- outline operations on the selection ----

    fn unlinkReferences(&self) {
        self.each_selected(|f, g, _| drop(fontworks_core::ops::unlink_refs(f, g, None)));
    }
    fn correctReferences(&self) {
        self.each_selected(|f, g, _| fontworks_core::ops::correct_references(f, g));
    }
    #[pyo3(signature = (fudge = 0.01))]
    fn replaceWithReference(&self, fudge: f64) {
        let targets = self.targets();
        let mut s = self.f.lock().unwrap();
        let snapshot = s.font.clone();
        targets.into_iter().for_each(|i| {
            let g = &snapshot.glyphs[i];
            if g.contours.is_empty() {
                return;
            }
            let same = snapshot.glyphs[..i].iter().find(|o| !o.contours.is_empty() && fontworks_core::geometry::similar(&o.contours, &g.contours, fudge.max(0.01)));
            if let Some(o) = same {
                let t = &mut s.font.glyphs[i];
                t.contours.clear();
                t.components = vec![fontworks_core::Component { base: o.name.clone(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }];
                t.mark_changed();
            }
        });
    }
    /// FVAddInflections: glyphs worth outputting only.
    fn addInflections(&self) {
        self.each_selected(|f, g, q| {
            if f.index_of(&g.name).is_some_and(|i| f.worth_outputting(i)) {
                fontworks_core::splineutil::add_inflections(g, q);
            }
        });
    }
    fn canonicalContours(&self) {
        self.each_selected(|_, g, _| crate::api_glyph::canonical_contours(g));
    }
    #[pyo3(signature = (within = 0.1, max = 0.5))]
    /// SCRoundToCluster over every foreground layer, hints included.
    fn cluster(&self, within: f64, max: f64) {
        self.each_selected(|_, g, q| fontworks_core::splineutil::cluster(g, true, within, max, q));
    }
    fn nltransform(&self, xexpr: String, yexpr: String) -> PyResult<()> {
        use fontworks_core::splineutil::nonlineartrans as nl;
        let (xe, ye) = nl::parse_pair(&xexpr, &yexpr).map_err(|_| pyo3::exceptions::PyTypeError::new_err("Unparseable expression."))?;
        self.each_try(|f, g, q| {
            nl::trans_glyph(g, q, &xe, &ye, nl::two_layers(f));
            Ok(())
        })
    }
    /// PyFFFont_changeWeight: FVEmbolden on the selection.
    #[pyo3(signature = (stroke_width, r#type = "auto", serif_height = -1.0, serif_fuzz = 0.9, counter_type = "auto", removeoverlap = 0, custom_zones = None))]
    #[allow(clippy::too_many_arguments)]
    fn changeWeight(&self, stroke_width: f64, r#type: &str, serif_height: f64, serif_fuzz: f64, counter_type: &str, removeoverlap: i32, custom_zones: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let (ty, mut zones) = crate::api_glyph::cw_parse_args(&s.font, stroke_width, r#type, serif_height, serif_fuzz, counter_type, removeoverlap, custom_zones)?;
        zones.init(&s.font, ty);
        let sel = s.selected.clone();
        for i in 0..s.font.glyphs.len() {
            if sel.get(i).copied().unwrap_or(false) {
                fontworks_core::splineutil::scstyles::embolden(&mut s.font, i, ty, &mut zones);
            }
        }
        Ok(())
    }
    /// PyFFFont_condenseExtend: FVCondenseExtend, with the info's layer
    /// left at 0 (the background) as FontForge's memset leaves it.
    #[pyo3(signature = (c_factor, c_add, sb_factor = None, sb_add = None, correct = 1))]
    fn condenseExtend(&self, c_factor: f64, c_add: f64, sb_factor: Option<f64>, sb_add: Option<f64>, correct: i32) {
        let mut ci = crate::api_glyph::counter_info(c_factor, c_add, sb_factor, sb_add, correct, true);
        let mut s = self.f.lock().unwrap();
        let sel = s.selected.clone();
        ci.init(&s.font);
        for i in 0..s.font.glyphs.len() {
            if sel.get(i).copied().unwrap_or(false) {
                fontworks_core::splineutil::scstyles::condense_extend(&mut s.font, i, &mut ci);
            }
        }
    }
    /// PyFFFont_genericGlyphChange: FVGenericChange on the selection.
    #[pyo3(signature = (*args, **kw))]
    fn genericGlyphChange(&self, args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        use fontworks_core::splineutil::scstyles::change::{generic_change, small_caps_find_constants};
        let mut gc = crate::api_glyph::parse_generic_change(args, kw)?;
        let mut s = self.f.lock().unwrap();
        let small = small_caps_find_constants(&mut s.font);
        let sel = s.selected.clone();
        generic_change(&mut s.font, &sel, &mut gc, &small);
        let n = s.font.glyphs.len();
        s.selected.resize(n, false);
        Ok(())
    }
    /// PyFFFont_addSmallCaps: FVAddSmallCaps on the selection.
    #[pyo3(signature = (*args, **kw))]
    fn addSmallCaps(&self, args: &Bound<'_, PyTuple>, kw: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let mut gc = crate::api_glyph::parse_small_caps(&mut s.font, args, kw)?;
        let sel = s.selected.clone();
        fontworks_core::splineutil::scstyles::change::add_small_caps(&mut s.font, &sel, &mut gc);
        let n = s.font.glyphs.len();
        s.selected.resize(n, false);
        Ok(())
    }
    /// FontForge's AutoWidth2 over the selected glyphs.
    #[pyo3(signature = (separation, minBearing = 10, maxBearing = -1, height = 0, loopCnt = 1))]
    fn autoWidth(&self, py: Python<'_>, separation: i32, minBearing: i32, maxBearing: i32, height: i32, loopCnt: i32) {
        self.with_font_for_hook(py, |font, selected, hook| fontworks_core::autowidth::auto_width2(font, selected, separation, minBearing, maxBearing, height, loopCnt, hook));
    }
    #[pyo3(signature = (pt_err = 0.5, spline_err = 1.0, *args))]
    fn compareGlyphs(&self, pt_err: f64, spline_err: f64, args: &Bound<'_, PyTuple>) -> bool {
        let _ = (args, pt_err);
        let clip = CLIPBOARD.lock().unwrap().clone();
        let sel = self.selected_only();
        let s = self.f.lock().unwrap();
        sel.iter().zip(clip.iter().cycle()).all(|(&i, c)| {
            let g = &s.font.glyphs[i];
            fontworks_core::geometry::similar(&g.contours, &c.contours, spline_err) && g.components.len() == c.components.len()
        })
    }
    #[pyo3(signature = (force = false))]
    fn validate(&self, force: bool) -> i64 {
        let _ = force;
        let s = self.f.lock().unwrap();
        (0..s.font.glyphs.len()).fold(0, |acc, i| acc | crate::api_glyph::validation(&s.font, i))
    }
    /// Glyphs holding a contour like `contour` anywhere (moved, not scaled).
    #[pyo3(signature = (pattern, error = 0.01, *args))]
    fn find(&self, py: Python<'_>, pattern: &Bound<'_, PyAny>, error: f64, args: &Bound<'_, PyTuple>) -> PyResult<Py<PyAny>> {
        let _ = args;
        let pat = crate::api_glyph::contours_of(pattern)?;
        let s = self.f.lock().unwrap();
        let hits: Vec<Py<PyGlyph>> = s
            .font
            .glyphs
            .iter()
            .filter(|g| crate::api_glyph::find_pattern(&g.contours, &pat, error).is_some())
            .map(|g| Py::new(py, PyGlyph { f: self.f.clone(), name: g.name.clone() }))
            .collect::<PyResult<_>>()?;
        Ok(PyList::new(py, hits)?.call_method0("__iter__")?.unbind())
    }
    #[pyo3(signature = (search, replace, error = 0.01))]
    fn replaceAll(&self, search: &Bound<'_, PyAny>, replace: &Bound<'_, PyAny>, error: f64) -> PyResult<usize> {
        let (pat, rep) = (crate::api_glyph::contours_of(search)?, crate::api_glyph::contours_of(replace)?);
        let mut s = self.f.lock().unwrap();
        let mut count = 0;
        s.font.glyphs.iter_mut().for_each(|g| {
            while let Some((hit, dx, dy)) = crate::api_glyph::find_pattern(&g.contours, &pat, error) {
                let mut keep: Vec<Contour> = g.contours.iter().enumerate().filter(|(i, _)| !hit.contains(i)).map(|(_, c)| c.clone()).collect();
                keep.extend(rep.iter().map(|c| Contour { points: c.points.iter().map(|p| Point { x: p.x + dx, y: p.y + dy, ..*p }).collect() }));
                g.contours = keep;
                g.mark_changed();
                count += 1;
                if rep.is_empty() && pat.is_empty() {
                    break;
                }
            }
        });
        Ok(count)
    }

    // ---- CID ----

    fn cidConvertTo(&self, registry: String, ordering: String, supplement: i32) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        if s.font.cid.is_some() {
            return Err(PyEnvironmentError::new_err("This font is already a CID keyed font."));
        }
        let ps = s.font.info.postscript_name.clone();
        s.font.cid = Some(fontworks_core::Cid { registry, ordering, supplement, fds: vec![ps] });
        let names: Vec<String> = s.font.glyphs.iter().map(|g| g.name.clone()).collect();
        names.iter().enumerate().for_each(|(k, n)| {
            let new = if k == 0 { ".notdef".to_string() } else { format!("cid{k:05}") };
            if *n != new {
                let _ = s.font.rename_glyph(n, &new);
            }
        });
        s.font.glyphs.iter_mut().for_each(|g| g.fd = Some(0));
        Ok(())
    }
    fn cidConvertByCmap(&self, cmapfile: PathBuf) -> PyResult<()> {
        let text = std::fs::read_to_string(&cmapfile).map_err(err)?;
        let field = |k: &str| text.split(&format!("/{k}")).nth(1).and_then(|r| r.split(['(', ')']).nth(1)).unwrap_or_default().to_string();
        let supplement = text.split("/Supplement").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse().ok()).unwrap_or(0);
        let (registry, ordering) = (field("Registry"), field("Ordering"));
        // Map each Unicode glyph to its CID through the CMap's cidchar/cidrange entries.
        let mut map: std::collections::HashMap<u32, u32> = Default::default();
        let hex = |t: &str| u32::from_str_radix(t.trim_matches(['<', '>']), 16).ok();
        let mut lines = text.lines();
        while let Some(l) = lines.next() {
            if l.contains("begincidrange") {
                for r in lines.by_ref().take_while(|l| !l.contains("endcidrange")) {
                    let t: Vec<&str> = r.split_whitespace().collect();
                    if let [a, b, c] = t.as_slice() {
                        if let (Some(a), Some(b), Ok(c)) = (hex(a), hex(b), c.parse::<u32>()) {
                            (a..=b).for_each(|u| drop(map.insert(u, c + u - a)));
                        }
                    }
                }
            } else if l.contains("begincidchar") {
                for r in lines.by_ref().take_while(|l| !l.contains("endcidchar")) {
                    let t: Vec<&str> = r.split_whitespace().collect();
                    if let [a, c] = t.as_slice() {
                        if let (Some(a), Ok(c)) = (hex(a), c.parse::<u32>()) {
                            map.insert(a, c);
                        }
                    }
                }
            }
        }
        let mut s = self.f.lock().unwrap();
        let ps = s.font.info.postscript_name.clone();
        s.font.cid = Some(fontworks_core::Cid { registry, ordering, supplement, fds: vec![ps] });
        let renames: Vec<(String, String)> = s.font.glyphs.iter().filter_map(|g| Some((g.name.clone(), format!("cid{:05}", map.get(&(g.unicode()? as u32))?)))).collect();
        renames.into_iter().for_each(|(a, b)| drop(s.font.rename_glyph(&a, &b)));
        s.font.glyphs.iter_mut().for_each(|g| g.fd = Some(0));
        Ok(())
    }
    fn cidFlatten(&self) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        if s.font.cid.take().is_none() {
            return Err(PyEnvironmentError::new_err("This font is not a CID keyed font."));
        }
        s.font.glyphs.iter_mut().for_each(|g| g.fd = None);
        Ok(())
    }
    fn cidFlattenByCMap(&self, cmapfile: PathBuf) -> PyResult<()> {
        let text = std::fs::read_to_string(&cmapfile).map_err(err)?;
        let hex = |t: &str| u32::from_str_radix(t.trim_matches(['<', '>']), 16).ok();
        let mut map: std::collections::HashMap<u32, u32> = Default::default();
        let mut lines = text.lines();
        while let Some(l) = lines.next() {
            if l.contains("begincidrange") {
                for r in lines.by_ref().take_while(|l| !l.contains("endcidrange")) {
                    if let [a, b, c] = r.split_whitespace().collect::<Vec<_>>().as_slice() {
                        if let (Some(a), Some(b), Ok(c)) = (hex(a), hex(b), c.parse::<u32>()) {
                            (a..=b).for_each(|u| drop(map.insert(c + u - a, u)));
                        }
                    }
                }
            } else if l.contains("begincidchar") {
                for r in lines.by_ref().take_while(|l| !l.contains("endcidchar")) {
                    if let [a, c] = r.split_whitespace().collect::<Vec<_>>().as_slice() {
                        if let (Some(a), Ok(c)) = (hex(a), c.parse::<u32>()) {
                            map.insert(c, a);
                        }
                    }
                }
            }
        }
        self.cidFlatten()?;
        let mut s = self.f.lock().unwrap();
        s.font.glyphs.iter_mut().for_each(|g| {
            if let Some(u) = g.name.strip_prefix("cid").and_then(|n| n.parse::<u32>().ok()).and_then(|c| map.get(&c)).and_then(|u| char::from_u32(*u)) {
                g.unicodes = vec![u];
            }
        });
        s.font.reindex();
        Ok(())
    }
    #[pyo3(signature = (fontname, family = None, *args))]
    fn cidInsertBlankSubFont(&self, fontname: String, family: Option<String>, args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let _ = (family, args);
        let mut s = self.f.lock().unwrap();
        let cid = s.font.cid.as_mut().ok_or_else(|| PyEnvironmentError::new_err("This font is not a CID keyed font."))?;
        cid.fds.push(fontname);
        s.cid_subfont = s.font.cid.as_ref().unwrap().fds.len() - 1;
        Ok(())
    }
    fn cidRemoveSubFont(&self) -> PyResult<()> {
        let mut s = self.f.lock().unwrap();
        let sub = s.cid_subfont;
        let cid = s.font.cid.as_mut().ok_or_else(|| PyEnvironmentError::new_err("This font is not a CID keyed font."))?;
        if cid.fds.len() < 2 {
            return Err(PyEnvironmentError::new_err("Cannot remove the last subfont"));
        }
        cid.fds.remove(sub);
        // Glyphs of the removed dict go with it; later dicts renumber.
        let gone: Vec<String> = s.font.glyphs.iter().filter(|g| g.fd == Some(sub as u16)).map(|g| g.name.clone()).collect();
        gone.iter().for_each(|n| drop(s.font.remove_glyph(n)));
        s.font.glyphs.iter_mut().for_each(|g| g.fd = g.fd.map(|fd| if fd as usize > sub { fd - 1 } else { fd }));
        s.cid_subfont = 0;
        let n = s.font.glyphs.len();
        s.selected.truncate(n);
        Ok(())
    }
}

impl PyFont {
    fn paste_with(&self, into: bool) {
        let clip = CLIPBOARD.lock().unwrap().clone();
        if clip.is_empty() {
            return;
        }
        let sel = self.selected_only();
        let mut s = self.f.lock().unwrap();
        sel.into_iter().zip(clip.iter().cycle()).for_each(|(i, c)| {
            let g = &mut s.font.glyphs[i];
            if into {
                g.contours.extend(c.contours.iter().cloned());
                g.components.extend(c.components.iter().cloned());
            } else {
                g.contours = c.contours.clone();
                g.components = c.components.clone();
                g.anchors = c.anchors.clone();
                g.advance = c.advance;
            }
            g.mark_changed();
        });
    }
    /// Runs an autowidth entry point on the font and selection. With a
    /// separation hook registered it runs on a copy, which is then kept, so
    /// the hook can read the font through its glyph objects.
    fn with_font_for_hook(&self, py: Python<'_>, run: impl FnOnce(&mut Font, &[bool], Option<fontworks_core::autowidth::SeparationHook>)) {
        if crate::api_module::separation_hook(py).is_none() {
            let mut s = self.f.lock().unwrap();
            let s = &mut *s;
            run(&mut s.font, &s.selected, None);
            return;
        }
        let (mut font, selected) = {
            let s = self.f.lock().unwrap();
            (s.font.clone(), s.selected.clone())
        };
        let names: Vec<String> = font.glyphs.iter().map(|g| g.name.clone()).collect();
        crate::api_module::with_separation_hook(py, &self.f, &names, |hook| run(&mut font, &selected, hook));
        self.f.lock().unwrap().font = font;
    }
    /// python.cpp's GlyphsFromSelection: the selected glyphs worth
    /// outputting, at least two of them.
    fn glyphs_from_selection(&self) -> PyResult<Vec<usize>> {
        let s = self.f.lock().unwrap();
        let list: Vec<usize> = (0..s.font.glyphs.len()).filter(|&i| s.selected.get(i).copied().unwrap_or(false) && fontworks_core::autowidth::worth_outputting(&s.font, i)).collect();
        if list.len() <= 1 {
            return Err(PyEnvironmentError::new_err("Please select some glyphs in the font view for FontForge to put into classes."));
        }
        Ok(list)
    }
}

/// python.cpp's GlyphsFromTuple: a string of glyph names, or a sequence of
/// glyphs and glyph names, all of this font.
fn glyphs_from_tuple(f: &Shared, font: &Font, o: Option<&Bound<'_, PyAny>>) -> PyResult<Vec<usize>> {
    let o = o.ok_or_else(|| PyTypeError::new_err("Unspecified argument."))?;
    let named = |n: &str| font.index_of(n).ok_or_else(|| PyTypeError::new_err(format!("String, {n}, is not the name of a glyph in the expected font.")));
    if let Ok(text) = o.cast::<PyString>() {
        return text.to_cow()?.split(' ').filter(|n| !n.is_empty()).map(named).collect();
    }
    let items = o.try_iter().map_err(|_| PyTypeError::new_err("Expected tuple of glyph names"))?;
    items
        .map(|g| {
            let g = g?;
            if let Ok(g) = g.extract::<PyRef<PyGlyph>>() {
                if !Arc::ptr_eq(&g.f, f) {
                    return Err(PyTypeError::new_err(format!("Glyph object, {}, must belong to the expected font.", g.name)));
                }
                return named(&g.name);
            }
            let n: String = g.extract().map_err(|_| PyTypeError::new_err("Expected a name of a glyph in the expected font."))?;
            named(&n)
        })
        .collect()
}

/// Validates FontForge's style set and character variant names:
/// (language, ssNN or cvNN, name or a cv's five-tuple), with its messages.
fn style_set_names(v: &Bound<'_, PyAny>) -> PyResult<Vec<Value>> {
    let terr = |m: &str| PyErr::new::<PyTypeError, _>(m.to_string());
    let verr = |m: &str| PyValueError::new_err(m.to_string());
    if !v.is_instance_of::<PyTuple>() {
        return Err(terr("Style set names must be set as a tuple."));
    }
    let mut out: Vec<(i64, String, Value, String)> = Vec::new();
    for spec in v.try_iter()? {
        let spec = spec?;
        if !spec.is_instance_of::<PyTuple>() {
            return Err(terr("Style set name specification must be a tuple."));
        }
        if spec.len()? != 3 {
            return Err(verr("Style set name specification must have 3 elements (language, style set and name)."));
        }
        let lang = spec.get_item(0)?;
        let lang_id: i64 = if let Ok(n) = lang.extract::<String>() {
            crate::langs::LANGUAGES.iter().find(|(l, _)| *l == n).map(|(_, id)| *id as i64).ok_or_else(|| verr("The first element of a style set name specification must be a valid language name if it is a string."))?
        } else {
            let id: i64 = lang.extract()?;
            if !crate::langs::LANGUAGES.iter().any(|(_, x)| *x as i64 == id) {
                return Err(verr("The first element of a style set name specification must be a valid language id if it is an integer."));
            }
            id
        };
        let tag: String = spec.get_item(1)?.extract().map_err(|_| terr("The second element of a style set name specification must be a string."))?;
        let num = tag.get(2..).filter(|n| n.len() == 2 && n.chars().all(|c| c.is_ascii_digit())).and_then(|n| n.parse::<u32>().ok());
        let valid = match (tag.get(..2), num) {
            (Some("ss"), Some(n)) => (1..=20).contains(&n),
            (Some("cv"), Some(n)) => (1..=99).contains(&n),
            _ => false,
        };
        if !valid {
            return Err(verr("The second element of a style set name specification must be a valid style set or character variation tag."));
        }
        let third = spec.get_item(2)?;
        let (value, label) = if tag.starts_with("ss") {
            let t: String = third.extract().map_err(|_| terr("The third element of a style set name specification must be a string."))?;
            (Value::String(t.clone()), t)
        } else {
            if !third.is_instance_of::<PyTuple>() {
                return Err(terr("The third element of a character variant name specification must be a tuple."));
            }
            if third.len()? != 5 {
                return Err(verr("The third element of a character variant name specification must have 5 elements (feature name, tooltip text, sample text, tuple of parameter labels and characters)."));
            }
            let opt = |k: usize, what: &str| -> PyResult<Value> {
                let x = third.get_item(k)?;
                if x.is_none() {
                    return Ok(Value::String(String::new()));
                }
                x.extract::<String>().map(Value::String).map_err(|_| terr(&format!("The {what} element of the third element of a character variant name specification must be a string or None.")))
            };
            let (name, tip, sample) = (opt(0, "first")?, opt(1, "second")?, opt(2, "third")?);
            let params = third.get_item(3)?;
            if !params.is_instance_of::<PyTuple>() {
                return Err(terr("The fourth element of the third element of a character variant name specification must be a tuple."));
            }
            let params: Vec<Value> = params.try_iter()?.map(|p| {
                let p = p?;
                if p.is_none() { Ok(Value::String(String::new())) } else { p.extract::<String>().map(Value::String).map_err(|_| terr("All elements of the fourth element of the third element of a character variant name specification must be a string or None.")) }
            }).collect::<PyResult<_>>()?;
            if !third.get_item(4)?.is_none() {
                return Err(terr("The fifth element of the third element of a character variant name specification is reserved and must be None."));
            }
            let label = name.as_string().unwrap_or_default().to_string();
            (Value::Array(vec![name, tip, sample, Value::Array(params), Value::String(String::new())]), label)
        };
        if let Some(prev) = out.iter().find(|e| e.0 == lang_id && e.1 == tag) {
            let lang_name = crate::langs::LANGUAGES.iter().find(|(_, x)| *x as i64 == lang_id).map_or(lang_id.to_string(), |(n, _)| n.to_string());
            return Err(verr(&format!("The feature {tag} is named twice in language {lang_name}:\n  {}\n  {label}", prev.3)));
        }
        out.push((lang_id, tag, value, label));
    }
    Ok(out.into_iter().map(|(l, t, v, _)| Value::Array(vec![Value::Integer(l.into()), Value::String(t), v])).collect())
}

/// FontForge's FPSTRule_From_Str checks on one contextual rule in its text
/// form: an error message, or a warning, or nothing.
fn check_context_rule(font: &fontworks_core::Font, kind: &str, ctx: &Context, line: &str) -> Result<Option<String>, String> {
    let chain = kind.ends_with("contextchain") || kind == "gsub_reversecchain";
    let gpos = kind.starts_with("gpos");
    let (format, reverse) = (ctx.format.as_str(), ctx.format == "reversecoverage");
    let at = |s: &str| s.chars().take(20).collect::<String>();
    // Entities: (text, has lookups, has replacements).
    let mut parsed: Vec<(String, bool, bool)> = Vec::new();
    let (mut first, mut last): (Option<usize>, Option<usize>) = (None, None);
    let (mut replacing, mut any_lookup) = (0, false);
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let rest = &line[i..];
        if b[i] == b'|' {
            if !chain {
                return Err(format!("Separation marks only meaningful in contextual chaining lookups, starting at: {}...", at(rest)));
            }
            if first.is_none() {
                first = Some(parsed.len());
            } else if last.is_none() {
                last = Some(parsed.len().wrapping_sub(1));
            } else {
                return Err(format!("Too many separation marks, starting at: {}...", at(rest)));
            }
            i += 1;
            continue;
        }
        let entity: String;
        if b[i] == b'[' {
            if format != "coverage" && !reverse {
                return Err(format!("A coverage table was found in a glyph or class based contextual lookup, starting at: {}...", at(rest)));
            }
            let Some(e) = rest.find(']') else { return Err(format!("Unterminated coverage table, starting at: {}...", at(rest))) };
            entity = rest[1..e].to_string();
            i += e + 1;
            if replacing == 1 {
                replacing = 2;
                let Some(prev) = parsed.last_mut() else { return Err(format!("Replacements must follow the coverage table to which they apply: {}", rest)) };
                let (rc, ec) = (entity.split_whitespace().count(), prev.0.split_whitespace().count());
                if !(rc == ec || rc == 1 && ec > 1) {
                    return Err(format!("There must be as many replacement glyphs as there are match glyphs: {} => {}", prev.0, entity));
                }
                prev.2 = true;
                continue;
            }
        } else if rest.starts_with("=>") {
            if !reverse {
                return Err(format!("No replacement lists may be specified in this contextual lookup, use a nested lookup instead, starting at: {}...", at(rest)));
            }
            if replacing != 0 {
                return Err(format!("Only one replacement list may be specified in a reverse contextual chaining lookup, starting at: {}...", at(rest)));
            }
            replacing = 1;
            i += 2;
            continue;
        } else if b[i] == b'@' || b[i] == b'<' {
            if reverse {
                return Err(format!("No lookups may be specified in a reverse contextual lookup (use a replacement list instead), starting at: {}...", at(rest)));
            }
            let open = if b[i] == b'@' {
                let t = rest[1..].trim_start();
                if !t.starts_with('<') {
                    return Err(format!("A lookup invocation must be started by the sequence '@<' and ended with '>', starting at: {}...", at(rest)));
                }
                rest.len() - t.len() + 1
            } else {
                1
            };
            let Some(close) = rest[open..].find('>') else { return Err(format!("Unterminated lookup invocation, starting at: {}...", at(&rest[open - 1..]))) };
            let name = &rest[open..open + close];
            match font.lookups.iter().find(|l| l.name == name) {
                None => return Err(format!("Unknown lookup: {name}")),
                Some(l) if l.kind.starts_with("gpos") != gpos => {
                    return Err(if gpos { format!("GSUB lookup referred to in this GPOS contextual lookup: {name}") } else { format!("GPOS lookup referred to in this GSUB contextual lookup: {name}") })
                }
                _ if parsed.is_empty() => return Err(format!("Lookups must follow the glyph, class or coverage table to which they apply: {name}")),
                _ => {}
            }
            parsed.last_mut().unwrap().1 = true;
            any_lookup = true;
            if first.is_none() {
                first = Some(parsed.len() - 1);
            }
            i += open + close + 1;
            continue;
        } else {
            let end = rest.find(|c: char| c.is_ascii_whitespace() || c == '@' || c == '<' || c == '[').unwrap_or(rest.len());
            entity = rest[..end].to_string();
            i += end;
        }
        if replacing == 2 {
            replacing = 3;
        } else {
            parsed.push((entity, false, false));
        }
    }
    if parsed.is_empty() {
        return Err("Empty rule".into());
    }
    let mut warning = None;
    if replacing == 0 && !any_lookup {
        if reverse {
            return Err("A reverse contextual chaining lookup must have a set of replacement glyphs somewhere".into());
        }
        warning = Some("This contextual rule applies no lookups.".to_string());
    }
    let cnt = parsed.len();
    let (mut first, mut last) = (first.map(|f| f as isize).unwrap_or(-1), last.map(|l| l as isize).unwrap_or(-1));
    for (k, (_, lookups, replacements)) in parsed.iter().enumerate() {
        let k = k as isize;
        if *lookups {
            last = last.max(k);
            if first == -1 {
                first = k;
            }
        }
        if *replacements {
            if (first != -1 && first != k) || (last != -1 && last != k) {
                return Err("A reverse contextual chaining lookup can only match one coverage table directly".into());
            }
            first = k;
            last = k;
        }
    }
    if !chain {
        first = 0;
        last = cnt as isize - 1;
    }
    if first == -1 {
        first = 0;
    }
    if last == -1 {
        last = cnt as isize - 1;
    }
    let has = |n: &str| font.glyphs.iter().any(|g| g.name == n);
    match format {
        "class" => {
            for (k, (e, _, _)) in parsed.iter().enumerate() {
                let k = k as isize;
                let (count, side) = if k < first { (ctx.back.len(), "backtracking") } else if k <= last { (ctx.classes.len(), "matching") } else { (ctx.ahead.len(), "forward") };
                if !e.parse::<usize>().is_ok_and(|v| v < count) {
                    return Err(format!("{e} is not a class name for the {side} classes."));
                }
            }
        }
        _ => {
            if let Some(missing) = parsed.iter().flat_map(|(e, _, _)| e.split_whitespace()).find(|n| !has(n)) {
                if warning.is_none() {
                    warning = Some(format!("There is no glyph named \"{missing}\" in the font."));
                }
            }
        }
    }
    Ok(warning)
}
