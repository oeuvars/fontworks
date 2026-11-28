//! The rest of python.cpp's per-class tables: contour and layer drawing
//! and clean-ups, `font` back-references on helper objects, and the
//! font-wide outline operations on the selection.

use super::*;
use crate::api_glyph::{PyCvt, PyLayerArray, PyLayerInfo, PyLayerInfoArray, PyRefArray};
use crate::api_module::PyAWContext;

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
        let _ = args;
        on_contour(self, |g| {
            fontworks_core::ops::add_extrema(g);
        })
    }
    #[pyo3(signature = (factor = 1.0))]
    fn round(&mut self, factor: f64) -> PyResult<()> {
        Python::attach(|py| {
            self.points.iter().for_each(|p| {
                let mut p = p.borrow_mut(py);
                p.x = (p.x * factor).round() / factor;
                p.y = (p.y * factor).round() / factor;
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
        self.with(|g, q| drop(fontworks_core::ops::intersect(g, q)));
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
    fn font(&self) -> PyFont {
        PyFont { f: self.f.clone() }
    }
    #[getter]
    fn glyph(&self) -> PyGlyph {
        PyGlyph { f: self.f.clone(), name: self.name.clone() }
    }
}

#[pymethods]
impl PyRefArray {
    #[getter]
    fn font(&self) -> PyFont {
        PyFont { f: self.f() }
    }
}

#[pymethods]
impl PyCvt {
    #[getter]
    fn font(&self) -> PyFont {
        PyFont { f: self.f.clone() }
    }
}

#[pymethods]
impl PyLayerInfo {
    #[getter]
    fn font(&self) -> PyFont {
        PyFont { f: self.shared() }
    }
}

#[pymethods]
impl PyLayerInfoArray {
    #[getter]
    fn font(&self) -> PyFont {
        PyFont { f: self.f.clone() }
    }
}

#[pymethods]
impl PySelection {
    #[getter]
    fn font(&self) -> PyFont {
        PyFont { f: self.f.clone() }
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
                (g.contours, g.components, g.advance, g.edited) = (b.contours, b.components, b.advance, true);
            }
        });
    }
    fn canonicalStart(&self) {
        self.each_selected(|_, g, _| fontworks_core::ops::canonical_start(g));
    }
    fn intersect(&self) {
        self.each_selected(|_, g, q| drop(fontworks_core::ops::intersect(g, q)));
    }
    #[pyo3(signature = (kind, width, *args))]
    fn stroke(&self, kind: &str, width: f64, args: &Bound<'_, PyTuple>) {
        let _ = (kind, args);
        self.each_selected(|_, g, q| drop(fontworks_core::ops::expand_stroke(g, width as f32, q)));
    }
}
