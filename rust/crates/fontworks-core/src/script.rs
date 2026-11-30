//! Scripts in Rhai, run against the open font as one undo step.
//!
//! Rhai was chosen over embedded Python (see gameplan.md, M6): no runtime
//! to install, and the engine is sandboxed (no file or network access, and
//! an operation limit stops runaway loops).
//!
//! The API, as listed on the Scripts screen:
//! - `font.glyph(name)`, `font.glyph_names()`, `font.group_of(name)`,
//!   `font.kern(left, right)`, `font.set_kern(left, right, value)`,
//!   `font.edited_count`
//! - `glyph.name`, `glyph.unicode`, `glyph.width`, `glyph.left_bearing`,
//!   `glyph.right_bearing` (all readable; width and bearings settable),
//!   `glyph.points`, `glyph.contours`, `glyph.move(dx, dy)`
//! - `print(...)` writes to the console.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use rhai::{Array, Dynamic, Engine, EvalAltResult};

use crate::Document;
use crate::font::Font;

/// API entries for the Scripts screen: signature and one-line description.
pub const API: [(&str, &str); 10] = [
    ("font.glyph(name)", "A glyph by name"),
    ("font.glyph_names()", "Every glyph name, in order"),
    ("font.group_of(name)", "Glyphs that share a kerning class"),
    ("font.kern(left, right)", "The kerning value for a pair"),
    ("font.set_kern(left, right, v)", "Sets a glyph or class pair"),
    ("font.edited_count", "Glyphs changed since opening"),
    ("glyph.width", "Advance; read or set, in font units"),
    ("glyph.left_bearing", "Read or set, in font units"),
    ("glyph.right_bearing", "Read or set, in font units"),
    ("glyph.move(dx, dy)", "Shifts every point"),
];

/// Operations a run may take before it is stopped.
const MAX_OPERATIONS: u64 = 50_000_000;

#[derive(Clone)]
struct FontRef(Rc<RefCell<Font>>);

#[derive(Clone)]
struct GlyphRef {
    font: Rc<RefCell<Font>>,
    index: usize,
}

impl GlyphRef {
    fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        self.font.borrow().bounds(self.index)
    }

    fn width(&mut self) -> f64 {
        self.font.borrow().glyphs[self.index].advance as f64
    }

    fn set_width(&mut self, v: f64) {
        let mut f = self.font.borrow_mut();
        let g = &mut f.glyphs[self.index];
        g.advance = v.max(0.0) as f64;
        g.mark_changed();
    }

    fn left_bearing(&mut self) -> f64 {
        self.bounds().map_or(0.0, |b| b.0 as f64)
    }

    fn right_bearing(&mut self) -> f64 {
        let adv = self.width();
        self.bounds().map_or(adv, |b| adv - b.2 as f64)
    }

    fn shift(&mut self, dx: f64) {
        let mut f = self.font.borrow_mut();
        let g = &mut f.glyphs[self.index];
        g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| p.x += dx);
        g.components.iter_mut().for_each(|c| c.transform[4] += dx);
        g.advance += dx;
        g.mark_changed();
    }

    fn set_left_bearing(&mut self, v: f64) {
        let current = self.left_bearing();
        if self.bounds().is_some() {
            self.shift((v - current) as f64);
        }
    }

    fn set_right_bearing(&mut self, v: f64) {
        let current = self.right_bearing();
        let w = self.width();
        self.set_width(w + v - current);
    }
}

fn engine(output: Rc<RefCell<Vec<String>>>) -> Engine {
    let mut e = Engine::new();
    e.set_max_operations(MAX_OPERATIONS);
    e.set_max_expr_depths(64, 64);
    let out = output.clone();
    e.on_print(move |s| out.borrow_mut().push(s.to_string()));
    let out = output;
    e.on_debug(move |s, _, _| out.borrow_mut().push(s.to_string()));

    e.register_type_with_name::<FontRef>("Font")
        .register_fn("glyph", |f: &mut FontRef, name: &str| -> Result<GlyphRef, Box<EvalAltResult>> {
            let index = f.0.borrow().index_of(name).ok_or_else(|| format!("no glyph named {name:?}"))?;
            Ok(GlyphRef { font: f.0.clone(), index })
        })
        .register_fn("glyph_names", |f: &mut FontRef| -> Array { f.0.borrow().glyphs.iter().map(|g| Dynamic::from(g.name.clone())).collect() })
        .register_fn("group_of", |f: &mut FontRef, name: &str| -> Array {
            let font = f.0.borrow();
            let k = &font.kerning;
            let groups = [k.left_group(name), k.right_group(name)];
            let mut names: Vec<String> = groups
                .iter()
                .flatten()
                .filter_map(|g| k.groups().get(*g))
                .flatten()
                .cloned()
                .collect();
            if names.is_empty() {
                names.push(name.to_string());
            }
            names.sort();
            names.dedup();
            names.into_iter().filter(|n| font.index_of(n).is_some()).map(|n| Dynamic::from(GlyphRef { font: f.0.clone(), index: font.index_of(&n).unwrap() })).collect()
        })
        .register_fn("kern", |f: &mut FontRef, l: &str, r: &str| f.0.borrow().kerning.value(l, r) as f64)
        .register_fn("set_kern", |f: &mut FontRef, l: &str, r: &str, v: f64| {
            let mut font = f.0.borrow_mut();
            let (kl, kr) = font.kerning.edit_keys(l, r);
            font.kerning.set(&kl, &kr, (v != 0.0).then_some(v as f64));
        })
        .register_fn("set_kern", |f: &mut FontRef, l: &str, r: &str, v: i64| {
            let mut font = f.0.borrow_mut();
            let (kl, kr) = font.kerning.edit_keys(l, r);
            font.kerning.set(&kl, &kr, (v != 0).then_some(v as f64));
        })
        .register_get("edited_count", |f: &mut FontRef| f.0.borrow().edited_count() as i64);

    e.register_type_with_name::<GlyphRef>("Glyph")
        .register_get("name", |g: &mut GlyphRef| g.font.borrow().glyphs[g.index].name.clone())
        .register_get("unicode", |g: &mut GlyphRef| g.font.borrow().glyphs[g.index].unicode().map_or(String::new(), |c| format!("U+{:04X}", c as u32)))
        .register_get_set("width", GlyphRef::width, GlyphRef::set_width)
        .register_get_set("left_bearing", GlyphRef::left_bearing, GlyphRef::set_left_bearing)
        .register_get_set("right_bearing", GlyphRef::right_bearing, GlyphRef::set_right_bearing)
        .register_set("width", |g: &mut GlyphRef, v: i64| g.set_width(v as f64))
        .register_set("left_bearing", |g: &mut GlyphRef, v: i64| g.set_left_bearing(v as f64))
        .register_set("right_bearing", |g: &mut GlyphRef, v: i64| g.set_right_bearing(v as f64))
        .register_get("points", |g: &mut GlyphRef| g.font.borrow().glyphs[g.index].point_count() as i64)
        .register_get("contours", |g: &mut GlyphRef| g.font.borrow().glyphs[g.index].contours.len() as i64)
        .register_fn("move", |g: &mut GlyphRef, dx: f64, dy: f64| {
            let mut f = g.font.borrow_mut();
            f.glyphs[g.index].mark_changed();
            f.glyphs[g.index].contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| {
                p.x += dx as f64;
                p.y += dy as f64;
            });
        })
        .register_fn("move", |g: &mut GlyphRef, dx: i64, dy: i64| {
            let mut f = g.font.borrow_mut();
            f.glyphs[g.index].mark_changed();
            f.glyphs[g.index].contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| {
                p.x += dx as f64;
                p.y += dy as f64;
            });
        })
        .register_fn("to_string", |g: &mut GlyphRef| g.font.borrow().glyphs[g.index].name.clone());
    e
}

#[derive(Clone, Debug)]
pub struct RunResult {
    pub output: Vec<String>,
    /// The error message and its line, when the script failed.
    pub error: Option<(String, Option<usize>)>,
    pub changed: usize,
    pub millis: f64,
}

/// Runs a script on the document's font. A failed script changes nothing;
/// a successful one is a single undo step.
pub fn run(doc: &mut Document, source: &str) -> RunResult {
    let started = Instant::now();
    let output = Rc::new(RefCell::new(Vec::new()));
    let shared = Rc::new(RefCell::new(doc.font.clone()));
    let mut scope = rhai::Scope::new();
    scope.push("font", FontRef(shared.clone()));
    let result = engine(output.clone()).run_with_scope(&mut scope, source);
    drop(scope);
    let error = result.err().map(|e| (e.to_string(), e.position().line()));
    let changed = match error {
        Some(_) => 0,
        None => {
            let edited = Rc::try_unwrap(shared).map(RefCell::into_inner).unwrap_or_else(|rc| rc.borrow().clone());
            doc.edit_many(|font| {
                font.glyphs = edited.glyphs;
                font.kerning = edited.kerning;
            })
            .1
        }
    };
    let output = output.borrow().clone();
    RunResult { output, error, changed, millis: started.elapsed().as_secs_f64() * 1000.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_set_sidebearings_as_one_undo_step_and_report_errors() {
        let mut doc = Document::new(crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap());
        let n = doc.font.index_of("n").unwrap();
        let r = run(
            &mut doc,
            r#"
            let spacing = #{ n: [82, 82], o: [60, 60], H: [96, 96] };
            for name in spacing.keys() {
                let g = font.glyph(name);
                g.left_bearing = spacing[name][0];
                g.right_bearing = spacing[name][1];
            }
            print(`Updated ${font.edited_count} glyphs`);
            print(font.glyph("n").width);
            "#,
        );
        assert!(r.error.is_none(), "{:?}", r.error);
        assert_eq!(r.changed, 3);
        let b = doc.font.bounds(n).unwrap();
        assert_eq!((b.0.round(), (doc.font.glyphs[n].advance - b.2).round()), (82.0, 82.0));
        assert_eq!(r.output[0], "Updated 3 glyphs");
        doc.undo();
        assert!(!doc.font.glyphs[n].edited, "one undo reverts the whole run");

        let bad = run(&mut doc, "let x = 1;\nfont.glyph(\"nosuch\").width = 3;");
        assert_eq!(bad.changed, 0);
        assert_eq!(bad.error.as_ref().and_then(|e| e.1), Some(2));
        let runaway = run(&mut doc, "loop { }");
        assert!(runaway.error.is_some(), "the operation limit stops endless loops");
    }
}
