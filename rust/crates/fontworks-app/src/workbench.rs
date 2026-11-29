//! Window chrome around the sheet: title bar with tabs, sidebar, title block
//! and status bar, laid out as in the v2 drafts. Owns the open document and
//! routes the app's actions.

use std::path::PathBuf;
use std::rc::Rc;

use fontworks_core::{Document, Font, Format};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, PathPromptOptions, PromptLevel, Render, SharedString,
    Window, actions, div, prelude::*, px, uniform_list,
};

use crate::canvas::GlyphEditor;
use crate::overview::{self, Filter, Line, Script};
use crate::spacing;
use crate::textedit::{Outcome, TextEdit};
use crate::theme;

mod bitmaps;
mod export;
mod features;
mod info;
mod instructions;
mod masters;
mod palette;
mod prefs;
mod preview;
mod problems;
mod scripts;

/// A form field or the feature code being typed into.
pub(crate) enum Editing {
    Field(fontworks_core::info::Field, TextEdit),
    Features(TextEdit),
    Script(TextEdit),
    Instructions(TextEdit),
    Palette(TextEdit),
}

actions!(fontworks, [Open, NewFont, Save, SaveAsUfo, Undo, Redo, OpenSelected, CloseTab, Export, RunScript, Palette, CopyGlyph, CutGlyph, PasteGlyph, Settings]);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Glyphs,
    Drawing,
    Spacing,
    Features,
    Info,
    Preview,
    Masters,
    Problems,
    Scripts,
    Bitmaps,
    Instructions,
}

pub struct Workbench {
    doc: Entity<Document>,
    editor: Entity<GlyphEditor>,
    screen: Screen,
    /// Glyphs open as title-bar tabs, in opening order.
    tabs: Vec<usize>,
    selected: usize,
    filter: Filter,
    lines: Rc<Vec<Line>>,
    overview_scroll: gpui::UniformListScrollHandle,
    message: Option<(String, bool)>,
    /// The kerning pair selected on the Spacing screen, as glyph names.
    pair: Option<(String, String)>,
    pair_hits: spacing::Hits,
    /// The Spacing screen edits vertical kerning.
    vertical: bool,
    editing: Option<Editing>,
    /// Compiled feature code, keyed by document revision and the text.
    compiled: Option<(u64, String, Rc<fontworks_core::layout::Compiled>)>,
    /// Preview font for shaping, keyed by document revision.
    shaper: Option<(u64, Rc<fontworks_core::layout::Shaper>)>,
    proof: usize,
    /// OpenType features switched on or off for proofs.
    ot: Vec<(String, bool)>,
    /// The designspace when one is open; each master is its own document,
    /// and `doc` is the active one.
    family: Option<Rc<fontworks_core::family::Family>>,
    masters: Vec<Entity<Document>>,
    active: usize,
    /// Masters screen: selected instance and incompatible glyph.
    instance: usize,
    incompatible: Option<String>,
    /// Problems: cached by revision, the selected row and the check filter.
    problems: Option<(u64, Rc<Vec<fontworks_core::problems::Problem>>)>,
    problem: usize,
    check: Option<fontworks_core::problems::Check>,
    export: Option<export::Sheet>,
    scripts: scripts::Library,
    program: instructions::Program,
    /// The line and reason the last instruction text failed to assemble.
    program_error: Option<(usize, String)>,
    /// Stem width histograms (vertical, horizontal) at a document revision.
    histograms: Option<(u64, Vec<(i32, usize)>, Vec<(i32, usize)>)>,
    ppem: u16,
    palette: Option<palette::Palette>,
    clipboard: Option<fontworks_core::Glyph>,
    clipboard_width: Option<f64>,
    /// Left and right sidebearings from Copy bearings.
    clipboard_bearings: Option<(f64, f64)>,
    prefs_open: bool,
    /// Set by the palette; the merge file prompt needs a window.
    /// A palette command waiting for the file it works with.
    pending_file: Option<palette::FileAction>,
    /// The font being compared, by file name; its differences join Problems.
    compared: Option<(String, Rc<fontworks_core::Font>)>,
    focus: FocusHandle,
}

impl Workbench {
    pub fn new_family(
        family: Option<fontworks_core::family::Family>,
        docs: Vec<Document>,
        glyph: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let active = family.as_ref().and_then(|f| f.default_master()).unwrap_or(0);
        let start = glyph.or_else(|| docs[active].font.index_of_char('a')).unwrap_or(0);
        let masters: Vec<Entity<Document>> = docs.into_iter().map(|d| cx.new(|_| d)).collect();
        masters.iter().for_each(|m| cx.observe(m, |_, _, cx| cx.notify()).detach());
        let doc = masters[active].clone();
        let editor = cx.new(|cx| GlyphEditor::new(doc.clone(), start, cx));
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        Workbench {
            family: family.map(Rc::new),
            masters,
            active,
            instance: 0,
            incompatible: None,
            problems: None,
            problem: 0,
            check: None,
            export: None,
            scripts: scripts::Library::default(),
            program: instructions::Program::Glyph,
            program_error: None,
            histograms: None,
            ppem: 24,
            palette: None,
            clipboard: None,
            clipboard_width: None,
            clipboard_bearings: None,
            prefs_open: false,
            pending_file: None,
            compared: None,
            doc,
            editor,
            screen: if glyph.is_some() { Screen::Drawing } else { Screen::Glyphs },
            tabs: glyph.into_iter().collect(),
            selected: start,
            filter: Filter::All,
            lines: Rc::new(Vec::new()),
            overview_scroll: gpui::UniformListScrollHandle::new(),
            pair: None,
            pair_hits: Default::default(),
            vertical: false,
            editing: None,
            compiled: None,
            shaper: None,
            proof: 4,
            ot: preview::DEFAULT_FEATURES.iter().map(|(t, on)| (t.to_string(), *on)).collect(),
            message: None,
            focus,
        }
    }

    fn replace_document(&mut self, family: Option<fontworks_core::family::Family>, docs: Vec<Document>, cx: &mut Context<Self>) {
        self.active = family.as_ref().and_then(|f| f.default_master()).unwrap_or(0);
        self.family = family.map(Rc::new);
        self.masters = docs.into_iter().map(|d| cx.new(|_| d)).collect();
        self.masters.iter().for_each(|m| cx.observe(m, |_, _, cx| cx.notify()).detach());
        self.doc = self.masters[self.active].clone();
        (self.instance, self.incompatible, self.problems, self.problem, self.export) = (0, None, None, 0, None);
        self.scripts = scripts::Library::default();
        self.editor = cx.new(|cx| GlyphEditor::new(self.doc.clone(), 0, cx));
        cx.observe(&self.editor, |_, _, cx| cx.notify()).detach();
        (self.screen, self.tabs, self.selected, self.filter, self.message, self.pair) = (Screen::Glyphs, Vec::new(), 0, Filter::All, None, None);
        (self.editing, self.compiled, self.shaper) = (None, None, None);
        cx.notify();
    }

    fn open_glyph(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.tabs.contains(&index) {
            self.tabs.push(index);
        }
        self.selected = index;
        self.screen = Screen::Drawing;
        self.editor.update(cx, |e, cx| {
            e.show(index);
            cx.notify();
        });
        cx.notify();
    }

    fn close_tab(&mut self, cx: &mut Context<Self>) {
        if self.screen != Screen::Drawing {
            return;
        }
        let current = self.editor.read(cx).index;
        self.tabs.retain(|&t| t != current);
        match self.tabs.last().copied() {
            Some(next) => self.open_glyph(next, cx),
            None => self.screen = Screen::Glyphs,
        }
        cx.notify();
    }

    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: true, multiple: false, prompt: Some("Open".into()) });
        let dirty = self.masters.iter().any(|m| m.read(cx).is_dirty());
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            if dirty {
                let answer = this.update_in(cx, |_, window, cx| {
                    window.prompt(PromptLevel::Warning, "Discard unsaved changes?", None, &["Discard", "Cancel"], cx)
                });
                let Ok(rx) = answer else { return };
                if rx.await != Ok(0) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| this.load(path, cx));
        })
        .detach();
    }

    fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let opened = if path.extension().is_some_and(|e| e == "designspace") {
            fontworks_core::family::open_family(&path).map(|(f, fonts)| (Some(f), fonts.into_iter().map(Document::new).collect()))
        } else {
            fontworks_core::open(&path).map(|f| (None, vec![Document::new(f)]))
        };
        match opened {
            Ok((family, docs)) => {
                crate::prefs::opened(&path);
                self.replace_document(family, docs, cx);
            }
            Err(e) => self.message = Some((format!("{}: {e}", path.display()), true)),
        }
        cx.notify();
    }

    fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        if !self.commit_editing(cx) {
            return;
        }
        // In a family, every master with changes is saved.
        // A family without its designspace on disk (a FontForge Multiple
        // Master) saves every master the first time, so the file it gets
        // points at sources that exist.
        let first = self.family.as_ref().is_some_and(|f| !f.path.exists());
        let others: Vec<Entity<Document>> = self.masters.iter().filter(|m| **m != self.doc && (first || m.read(cx).is_dirty())).cloned().collect();
        if let Some(err) = others.iter().find_map(|m| m.update(cx, |doc, _| doc.save().err())) {
            self.message = Some((format!("Not saved: {err}"), true));
            cx.notify();
            return;
        }
        self.write(Document::save, cx);
        // A family opened from a FontForge Multiple Master has no
        // designspace yet; write one beside the saved masters.
        if let Some(family) = &self.family
            && !family.path.exists()
            && let Err(e) = fontworks_core::family::save_designspace(family)
        {
            self.message = Some((format!("Masters saved; designspace not written: {e}"), true));
        }
    }

    fn save_as_ufo(&mut self, _: &SaveAsUfo, _: &mut Window, cx: &mut Context<Self>) {
        if !self.commit_editing(cx) {
            return;
        }
        self.write(Document::save_as_ufo, cx);
    }

    fn write(&mut self, how: fn(&mut Document) -> Result<PathBuf, fontworks_core::SaveError>, cx: &mut Context<Self>) {
        let result = self.doc.update(cx, |doc, cx| {
            cx.notify();
            how(doc)
        });
        self.message = Some(match result {
            Ok(path) => (format!("Saved {}", path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())), false),
            Err(e) => (format!("Not saved: {e}"), true),
        });
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        let touched = self.doc.update(cx, |doc, cx| {
            cx.notify();
            doc.undo()
        });
        self.follow(touched, cx);
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        let touched = self.doc.update(cx, |doc, cx| {
            cx.notify();
            doc.redo()
        });
        self.follow(touched, cx);
    }

    /// Undo in Drawing switches to the glyph the step belongs to, so the
    /// change is never invisible.
    fn follow(&mut self, touched: Option<usize>, cx: &mut Context<Self>) {
        // Point indices may no longer exist after the outline changed back.
        self.editor.update(cx, |e, _| e.reset());
        if let Some(i) = touched {
            self.selected = i;
            if self.screen == Screen::Drawing {
                self.open_glyph(i, cx);
            }
        }
        cx.notify();
    }
}

fn cell(label: &str, value: impl Into<SharedString>, accent: bool) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .px(px(9.0))
        .pt(px(5.0))
        .pb(px(6.0))
        .border_r_1()
        .border_b_1()
        .border_color(theme::rule())
        .child(div().text_size(px(11.0)).text_color(theme::lead()).child(label.to_string()))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if accent { theme::blue_ink() } else { theme::ink() })
                .whitespace_nowrap()
                .child(value.into()),
        )
}

fn tab(content: AnyElement, on: bool) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .px(px(14.0))
        .border_r_1()
        .border_color(theme::rule())
        .text_color(if on { theme::ink() } else { theme::lead() })
        .when(on, |d| d.bg(theme::sheet()))
        .child(content)
}

fn nav(label: &str, count: Option<usize>, on: bool) -> gpui::Div {
    div()
        .flex()
        .justify_between()
        .px(px(16.0))
        .py(px(4.0))
        .text_color(if on { theme::ink() } else { theme::graphite() })
        .when(on, |d| d.bg(theme::sheet()).border_l_2().border_color(theme::ink()))
        .child(label.to_string())
        .children(count.map(|c| div().text_color(theme::lead()).child(thousands(c))))
}

pub(crate) fn thousands(n: usize) -> String {
    let s = n.to_string();
    let len = s.len();
    s.chars().enumerate().fold(String::new(), |mut out, (i, c)| {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
        out
    })
}

fn group(title: &str) -> impl IntoElement {
    div().px(px(16.0)).pt(px(2.0)).pb(px(4.0)).italic().text_color(theme::lead()).child(title.to_string())
}

fn hr() -> impl IntoElement {
    div().my(px(10.0)).border_t_1().border_color(theme::rule())
}

/// Proofing text around the glyph being drawn, as glyph indices; `None` is a
/// word space. Lowercase gets the draft's words, other glyphs sit between
/// control letters of their own case.
fn context_text(font: &Font, index: usize) -> Vec<Option<usize>> {
    let g = &font.glyphs[index];
    let c = g.unicode();
    let text = match c {
        Some(c) if c.is_lowercase() => format!("hamburgefonstiv n{c}n o{c}o {c}n{c}o"),
        Some(c) if c.is_uppercase() => format!("HAMBURGEFONSTIV H{c}H O{c}O {c}H{c}O"),
        Some(c) if c.is_numeric() => format!("0123456789 1{c}1 0{c}0"),
        _ => "n\u{0}n o\u{0}o".to_string(),
    };
    // Letters the font lacks are dropped rather than shown as spaces.
    text.chars()
        .filter_map(|ch| match ch {
            ' ' => Some(None),
            '\u{0}' => Some(Some(index)),
            ch if Some(ch) == c => Some(Some(index)),
            ch => font.index_of_char(ch).map(Some),
        })
        .collect()
}

fn unicode_label(c: Option<char>) -> String {
    c.map_or("None".to_string(), |c| format!("U+{:04X}", c as u32))
}

impl Workbench {
    fn sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let font = &self.doc.read(cx).font;
        let glyphs_on = self.screen == Screen::Glyphs && self.filter == Filter::All;
        let filter_nav = |this: &Self, label: &str, f: Filter, cx: &Context<Self>| {
            let on = this.screen == Screen::Glyphs && this.filter == f;
            nav(label, Some(f.count(font)), on).id(SharedString::from(format!("nav-{label}"))).on_click(cx.listener(move |this, _, _, cx| {
                this.filter = if this.filter == f && f != Filter::All { Filter::All } else { f };
                this.screen = Screen::Glyphs;
                cx.notify();
            }))
        };
        let drawing_target = self.tabs.last().copied().unwrap_or(self.selected);
        div()
            .w(px(200.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .py(px(10.0))
            .border_r_1()
            .border_color(theme::rule())
            .child(nav("Glyphs", Some(font.glyphs.len()), glyphs_on).id("nav-glyphs").on_click(cx.listener(|this, _, _, cx| {
                (this.screen, this.filter) = (Screen::Glyphs, Filter::All);
                cx.notify();
            })))
            .child(
                nav("Drawing", None, self.screen == Screen::Drawing)
                    .id("nav-drawing")
                    .on_click(cx.listener(move |this, _, _, cx| this.open_glyph(drawing_target, cx))),
            )
            .child(nav("Spacing", Some(font.kerning.pairs().len()), self.screen == Screen::Spacing).id("nav-spacing").on_click(cx.listener(|this, _, _, cx| this.go(Screen::Spacing, cx))))
            .child(nav("Features", None, self.screen == Screen::Features).id("nav-features").on_click(cx.listener(|this, _, _, cx| this.go(Screen::Features, cx))))
            .when(self.family.is_some(), |d| {
                d.child(nav("Masters", Some(self.masters.len()), self.screen == Screen::Masters).id("nav-masters").on_click(cx.listener(|this, _, _, cx| this.go(Screen::Masters, cx))))
            })
            .child(nav("Tables", None, self.screen == Screen::Instructions).id("nav-tables").on_click(cx.listener(|this, _, _, cx| this.go(Screen::Instructions, cx))))
            .child(nav("Font info", None, self.screen == Screen::Info).id("nav-info").on_click(cx.listener(|this, _, _, cx| this.go(Screen::Info, cx))))
            .child(nav("Preview", None, self.screen == Screen::Preview).id("nav-preview").on_click(cx.listener(|this, _, _, cx| this.go(Screen::Preview, cx))))
            .child(self.problems_nav(cx))
            .child(hr())
            .child(nav("Scripts", Some(self.scripts.count()), self.screen == Screen::Scripts).id("nav-scripts").on_click(cx.listener(|this, _, _, cx| this.go(Screen::Scripts, cx))))
            .child(nav("Bitmaps", Some(fontworks_core::bitmaps::STRIKES.len()), self.screen == Screen::Bitmaps).id("nav-bitmaps").on_click(cx.listener(|this, _, _, cx| this.go(Screen::Bitmaps, cx))))
            .child(hr())
            .children(self.context_sidebar(cx))
            .when(matches!(self.screen, Screen::Glyphs | Screen::Drawing | Screen::Spacing | Screen::Info), |d| {
                d.child(group("Show"))
                    .child(filter_nav(self, "Edited", Filter::Edited, cx))
                    .child(filter_nav(self, "Empty", Filter::Empty, cx))
                    .child(filter_nav(self, "Built from components", Filter::Composite, cx))
                    .child(hr())
                    .child(group("Writing systems"))
                    .children(
                        Script::ALL
                            .iter()
                            .filter(|s| Filter::Script(**s).count(font) > 0)
                            .map(|s| filter_nav(self, s.label(), Filter::Script(*s), cx))
                            .collect::<Vec<_>>(),
                    )
                    // CID-keyed fonts: one view per font dict, named by the
                    // part after the font name (`…-Ideographs`).
                    .when_some(font.cid.as_ref().filter(|c| c.fds.len() > 1), |d, cid| {
                        d.child(hr()).child(group("Font dicts")).children(
                            cid.fds
                                .iter()
                                .enumerate()
                                .map(|(i, name)| filter_nav(self, name.rsplit('-').next().unwrap_or(name), Filter::FontDict(i as u16), cx))
                                .collect::<Vec<_>>(),
                        )
                    })
            })
            .into_any_element()
    }

    /// Screen-specific sidebar lists: feature tags on Features, proof texts
    /// on Preview.
    fn context_sidebar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        match self.screen {
            Screen::Features => Some(self.features_sidebar(cx)),
            Screen::Instructions => Some(self.instructions_sidebar(cx)),
            Screen::Preview => Some(self.preview_sidebar(cx)),
            Screen::Masters => Some(self.masters_sidebar(cx)),
            Screen::Problems => Some(self.problems_sidebar(cx)),
            Screen::Scripts => Some(self.scripts_sidebar(cx)),
            Screen::Bitmaps => Some(self.bitmaps_sidebar(cx)),
            _ => None,
        }
    }

    fn title_bar(&self, cx: &Context<Self>) -> AnyElement {
        let font = &self.doc.read(cx).font;
        let current = self.editor.read(cx).index;
        let glyph_tabs: Vec<_> = self
            .tabs
            .iter()
            .map(|&i| {
                let on = self.screen == Screen::Drawing && i == current;
                let w = (font.glyphs[i].advance * 19.0 / font.metrics.units_per_em).max(10.0) as f32;
                tab(
                    div().w(px(w)).h(px(24.0)).child(overview::strip(self.doc.clone(), vec![i], 19.0, if on { theme::ink().into() } else { theme::lead().into() })).into_any_element(),
                    on,
                )
                .id(("tab", i))
                .on_click(cx.listener(move |this, _, _, cx| this.open_glyph(i, cx)))
            })
            .collect();
        div()
            .h(px(36.0))
            .flex()
            .flex_none()
            .pl(px(78.0))
            .border_b_1()
            .border_color(theme::rule())
            .child(tab(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child(font.info.family.clone()).into_any_element(), false))
            .child(
                tab("Glyphs".into_any_element(), self.screen == Screen::Glyphs)
                    .id("tab-glyphs")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.screen = Screen::Glyphs;
                        cx.notify();
                    })),
            )
            .children(glyph_tabs)
            .child(tab("Spacing".into_any_element(), self.screen == Screen::Spacing).id("tab-spacing").on_click(cx.listener(|this, _, _, cx| {
                this.screen = Screen::Spacing;
                cx.notify();
            })))
            .children(match self.screen {
                Screen::Features => Some("Features"),
                Screen::Instructions => Some("Tables"),
                Screen::Info => Some("Font info"),
                Screen::Preview => Some("Preview"),
                Screen::Masters => Some("Masters"),
                Screen::Problems => Some("Problems"),
                Screen::Bitmaps => Some("Bitmaps"),
                Screen::Scripts => Some("Scripts"),
                _ => None,
            }.map(|t| tab(t.into_any_element(), true)))
            .child(div().flex_1())
            .child(
                div().flex().items_center().gap(px(2.0)).px(px(10.0)).border_l_1().border_color(theme::rule()).children(self.masters.iter().enumerate().map(|(i, m)| {
                    let style = m.read(cx).font.info.style.clone();
                    let name = self.family.as_ref().map_or(style.clone(), |f| f.masters[i].name.clone());
                    let on = i == self.active && self.screen != Screen::Masters;
                    div()
                        .id(("master", i))
                        .px(px(9.0))
                        .py(px(3.0))
                        .text_color(if on { theme::ink() } else { theme::lead() })
                        .when(on, |d| d.bg(theme::sheet()).border_1().border_color(theme::rule()))
                        .child(if name.is_empty() { "Regular".to_string() } else { name })
                        .on_click(cx.listener(move |this, _, _, cx| this.set_active(i, cx)))
                })),
            )
            .into_any_element()
    }

    fn glyphs_screen(&mut self, window: &mut Window, cx: &Context<Self>) -> AnyElement {
        let font = &self.doc.read(cx).font;
        // Sheet width minus inspector, padding and the label column.
        let width = f32::from(window.viewport_size().width) - 200.0 - 24.0 - 2.0 - 330.0 - 68.0 - overview::LABEL_W;
        self.lines = Rc::new(overview::pack(font, self.filter, width.max(120.0)));
        let sel = self.selected.min(font.glyphs.len().saturating_sub(1));
        let g = &font.glyphs[sel];
        let bounds = font.bounds(sel);
        let (left, right) = bounds.map_or(("None".to_string(), "None".to_string()), |b| {
            (format!("{}", b.0.round() as i32), format!("{}", (g.advance - b.2).round() as i32))
        });
        let users = font.used_by(&g.name);
        let doc = self.doc.clone();

        let list = uniform_list(
            "overview",
            self.lines.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let lines = this.lines.clone();
                range
                    .map(|li| {
                        let line = &lines[li];
                        div()
                            .h(px(overview::ROW_H))
                            .flex()
                            .child(
                                div()
                                    .w(px(overview::LABEL_W))
                                    .flex_none()
                                    .pt(px(20.0))
                                    .italic()
                                    .text_color(theme::lead())
                                    .children(line.label),
                            )
                            .children(line.cells.iter().map(|&(i, w)| {
                                div()
                                    .id(("cell", i))
                                    .w(px(w))
                                    .h(px(overview::CELL_H))
                                    .flex_none()
                                    .child(overview::cell(this.doc.clone(), i, i == this.selected))
                                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                                        if e.click_count() >= 2 {
                                            this.open_glyph(i, cx);
                                        } else {
                                            this.selected = i;
                                            cx.notify();
                                        }
                                    }))
                            }))
                    })
                    .collect()
            }),
        )
        .track_scroll(self.overview_scroll.clone())
        .size_full();

        let tblock = div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme::graphite())
            .child(div().flex().child(cell("Glyph", g.name.clone(), false)).child(cell("Unicode", unicode_label(g.unicode()), false)).child(cell("Width", format!("{}", g.advance.round() as i32), false)))
            .child(div().flex().child(cell("Left", left, false)).child(cell("Right", right, false)).child(cell("Edited", if g.edited { "Yes" } else { "No" }, g.edited)))
            .when_some(g.height, |d, h| {
                let origin = g.vertical_origin.map_or("None".to_string(), |o| format!("{}", o.round() as i32));
                d.child(div().flex().child(cell("Height", format!("{}", h.round() as i32), false)).child(cell("Origin", origin, false)).child(cell("", String::new(), false)))
            });

        let uses = (!users.is_empty()).then(|| {
            div()
                .px(px(14.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(theme::rule())
                .child(div().italic().text_color(theme::lead()).child("Used in"))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .pt(px(6.0))
                        .child(div().w(px(180.0)).h(px(22.0)).child(overview::strip(doc.clone(), users.iter().copied().take(7).collect(), 17.0, theme::lead().into())))
                        .child(div().text_color(theme::lead()).child(format!("{} composite{}", users.len(), if users.len() == 1 { "" } else { "s" }))),
                )
        });

        div()
            .size_full()
            .flex()
            .child(div().flex_1().min_w_0().h_full().px(px(34.0)).py(px(22.0)).child(list))
            .child(
                div()
                    .w(px(330.0))
                    .flex_none()
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_l_1()
                    .border_color(theme::rule())
                    .child(div().flex_1().relative().border_b_1().border_color(theme::rule()).child(overview::hero(doc, sel)))
                    .children(uses)
                    .child(tblock),
            )
            .into_any_element()
    }

    fn drawing_screen(&self, cx: &Context<Self>) -> AnyElement {
        let editor = self.editor.read(cx);
        let font = &self.doc.read(cx).font;
        let g = &font.glyphs[editor.index];
        let selection = match editor.selection.len() {
            0 => "None".to_string(),
            1 => editor.selection.first().map_or(String::new(), |(c, p)| format!("Point {p}, contour {}", c + 1)),
            n => format!("{n} points"),
        };
        let components = g.components.iter().map(|c| c.base.as_str()).collect::<Vec<_>>().join(", ");

        let title_block = div()
            .absolute()
            .right(px(-1.0))
            .bottom(px(-1.0))
            .flex()
            .bg(theme::sheet())
            .border_1()
            .border_color(theme::graphite())
            .child(
                div()
                    .w(px(84.0))
                    .h(px(96.0))
                    .p(px(8.0))
                    .border_r_1()
                    .border_color(theme::rule())
                    .child(overview::strip(self.doc.clone(), vec![editor.index], 44.0, theme::ink().into())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .child(cell("Glyph", g.name.clone(), false))
                            .child(cell("Unicode", unicode_label(g.unicode()), false))
                            .child(cell("Width", format!("{}", g.advance.round() as i32), false))
                            .child(cell("Edited", if g.edited { "Yes" } else { "No" }, g.edited)),
                    )
                    .child(
                        div()
                            .flex()
                            .child(cell("Selection", selection, !editor.selection.is_empty()))
                            .child(cell("Points", g.point_count().to_string(), false))
                            .child(cell("Contours", g.contours.len().to_string(), false))
                            .child(cell("Components", if components.is_empty() { "None".to_string() } else { components }, false)),
                    ),
            );
        let strip = div()
            .absolute()
            .left(px(0.0))
            .bottom(px(0.0))
            .right(px(600.0))
            .h(px(58.0))
            .px(px(22.0))
            .border_t_1()
            .border_color(theme::rule())
            .bg(theme::sheet())
            .child(overview::text_strip(self.doc.clone(), context_text(font, editor.index), editor.index));
        div()
            .size_full()
            .relative()
            .child(div().absolute().top(px(0.0)).left(px(0.0)).right(px(0.0)).bottom(px(58.0)).child(self.editor.clone()))
            .child(strip)
            .child(title_block)
            .into_any_element()
    }
}

impl Workbench {
    /// Makes master `i` the one being edited, keeping the open glyph.
    fn set_active(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.masters.len() || !self.commit_editing(cx) {
            return;
        }
        let name = self.doc.read(cx).font.glyphs.get(self.editor.read(cx).index).map(|g| g.name.clone());
        let tab_names: Vec<String> = self.tabs.iter().filter_map(|&t| self.doc.read(cx).font.glyphs.get(t).map(|g| g.name.clone())).collect();
        self.active = i;
        self.doc = self.masters[i].clone();
        let font = &self.doc.read(cx).font;
        let index = name.and_then(|n| font.index_of(&n)).unwrap_or(0);
        self.tabs = tab_names.iter().filter_map(|n| font.index_of(n)).collect();
        self.selected = self.selected.min(font.glyphs.len().saturating_sub(1));
        (self.compiled, self.shaper, self.problems) = (None, None, None);
        self.editor = cx.new(|cx| GlyphEditor::new(self.doc.clone(), index, cx));
        cx.observe(&self.editor, |_, _, cx| cx.notify()).detach();
        if self.screen == Screen::Masters {
            self.screen = Screen::Glyphs;
        }
        cx.notify();
    }

    fn go(&mut self, screen: Screen, cx: &mut Context<Self>) {
        if self.commit_editing(cx) {
            self.screen = screen;
        }
        cx.notify();
    }

    /// Writes the open edit into the document. A field that does not parse
    /// stays open with the reason in the status bar; returns false then.
    fn commit_editing(&mut self, cx: &mut Context<Self>) -> bool {
        match self.editing.take() {
            None => true,
            Some(Editing::Palette(_)) => {
                self.palette = None;
                true
            }
            Some(Editing::Script(t)) => {
                self.scripts.set_current(t.text);
                true
            }
            Some(Editing::Features(t)) => {
                self.doc.update(cx, |doc, cx| {
                    doc.set_features(t.text);
                    cx.notify();
                });
                true
            }
            Some(Editing::Instructions(t)) => self.commit_instructions(t, cx),
            Some(Editing::Field(field, t)) => {
                let mut info = self.doc.read(cx).font.info.clone();
                match info.set(field, &t.text) {
                    Ok(()) => {
                        self.doc.update(cx, |doc, cx| {
                            doc.set_info(info);
                            cx.notify();
                        });
                        self.message = None;
                        true
                    }
                    Err(reason) => {
                        self.message = Some((reason, true));
                        self.editing = Some(Editing::Field(field, t));
                        false
                    }
                }
            }
        }
    }

    fn edit_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.palette.is_some() && self.palette_key(e, cx) {
            return true;
        }
        let k = &e.keystroke;
        if k.modifiers.platform && k.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                match &mut self.editing {
                    Some(Editing::Field(_, t)) | Some(Editing::Features(t)) | Some(Editing::Script(t)) | Some(Editing::Instructions(t)) | Some(Editing::Palette(t)) => t.insert(&text),
                    None => {}
                }
                cx.notify();
            }
            return true;
        }
        let outcome = match &mut self.editing {
            Some(Editing::Field(_, t)) | Some(Editing::Features(t)) | Some(Editing::Script(t)) | Some(Editing::Instructions(t)) | Some(Editing::Palette(t)) => {
                let o = t.key(k);
                if matches!(self.editing, Some(Editing::Palette(_))) && o == Outcome::Changed
                    && let Some(p) = &mut self.palette
                {
                    p.selected = 0;
                }
                o
            }
            None => return false,
        };
        match outcome {
            Outcome::Commit => {
                self.commit_editing(cx);
            }
            Outcome::Cancel => {
                // Escape in the code view keeps the typing; in a field it drops it.
                if matches!(self.editing, Some(Editing::Features(_)) | Some(Editing::Script(_)) | Some(Editing::Instructions(_))) {
                    self.commit_editing(cx);
                } else {
                    self.editing = None;
                    self.message = None;
                }
            }
            Outcome::Changed | Outcome::Moved => {}
            Outcome::Ignored => return false,
        }
        cx.notify();
        true
    }

    /// Feature code for display: the text being typed, else the font's.
    fn feature_text(&self, cx: &Context<Self>) -> String {
        match &self.editing {
            Some(Editing::Features(t)) => t.text.clone(),
            _ => self.doc.read(cx).font.features.clone(),
        }
    }

    fn compiled(&mut self, cx: &Context<Self>) -> Rc<fontworks_core::layout::Compiled> {
        let text = self.feature_text(cx);
        let doc = self.doc.read(cx);
        let rev = doc.revision();
        if let Some((r, t, c)) = &self.compiled
            && *r == rev
            && *t == text
        {
            return c.clone();
        }
        let c = Rc::new(fontworks_core::layout::compile_text(&doc.font, &text));
        self.compiled = Some((rev, text, c.clone()));
        c
    }

    fn shaper(&mut self, cx: &Context<Self>) -> Option<Rc<fontworks_core::layout::Shaper>> {
        let doc = self.doc.read(cx);
        let rev = doc.revision();
        if let Some((r, s)) = &self.shaper
            && *r == rev
        {
            return Some(s.clone());
        }
        let s = Rc::new(fontworks_core::layout::Shaper::new(fontworks_core::layout::preview_font(&doc.font).ok()?)?);
        self.shaper = Some((rev, s.clone()));
        Some(s)
    }

    /// Left and right step through the overview in display order; up and
    /// down move to the nearest cell on the neighbouring row. Return opens
    /// the selected glyph.
    fn glyphs_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        if k.modifiers.platform || k.modifiers.control {
            return false;
        }
        let rows: Vec<(usize, &Line)> = self.lines.iter().enumerate().filter(|(_, l)| !l.cells.is_empty()).collect();
        let Some(row) = rows.iter().position(|(_, l)| l.cells.iter().any(|&(i, _)| i == self.selected)) else { return false };
        let line = rows[row].1;
        let col = line.cells.iter().position(|&(i, _)| i == self.selected).unwrap_or(0);
        let centre = |l: &Line, c: usize| l.cells[..c].iter().map(|&(_, w)| w).sum::<f32>() + l.cells[c].1 / 2.0;
        let nearest = |l: &Line, x: f32| (0..l.cells.len()).min_by(|&a, &b| (centre(l, a) - x).abs().total_cmp(&(centre(l, b) - x).abs())).unwrap_or(0);
        let target = match k.key.as_str() {
            "left" if col > 0 => Some((row, col - 1)),
            "left" if row > 0 => Some((row - 1, rows[row - 1].1.cells.len() - 1)),
            "right" if col + 1 < line.cells.len() => Some((row, col + 1)),
            "right" if row + 1 < rows.len() => Some((row + 1, 0)),
            "up" if row > 0 => Some((row - 1, nearest(rows[row - 1].1, centre(line, col)))),
            "down" if row + 1 < rows.len() => Some((row + 1, nearest(rows[row + 1].1, centre(line, col)))),
            "left" | "right" | "up" | "down" => None,
            "enter" => {
                self.open_glyph(self.selected, cx);
                return true;
            }
            _ => return false,
        };
        if let Some((r, c)) = target {
            self.selected = rows[r].1.cells[c].0;
            // Scrolls only when the row is out of view, keeping it at the edge it left by.
            self.overview_scroll.scroll_to_item(rows[r].0, if r > row { gpui::ScrollStrategy::Bottom } else { gpui::ScrollStrategy::Top });
            cx.notify();
        }
        true
    }

    /// Arrows change the selected pair's kerning by 10 (Shift: 1); with
    /// Option they change the left glyph's right sidebearing. Delete removes
    /// the pair.
    fn spacing_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some((l, r)) = self.pair.clone() else { return false };
        let k = &e.keystroke;
        let step = if k.modifiers.shift { 1.0 } else { 10.0 };
        let vertical = self.vertical;
        let delta = match k.key.as_str() {
            "left" | "up" => -step,
            "right" | "down" => step,
            "backspace" | "delete" => {
                self.doc.update(cx, |doc, cx| {
                    let (kl, kr) = spacing::kerning(&doc.font, vertical).edit_keys(&l, &r);
                    doc.set_kerning_on(vertical, &kl, &kr, None);
                    cx.notify();
                });
                return true;
            }
            _ => return false,
        };
        self.doc.update(cx, |doc, cx| {
            if k.modifiers.alt && !vertical {
                if let Some(i) = doc.font.index_of(&l) {
                    doc.adjust_sidebearings(i, 0.0, delta);
                }
            } else {
                let kerning = spacing::kerning(&doc.font, vertical);
                let (kl, kr) = kerning.edit_keys(&l, &r);
                let value = kerning.get(&kl, &kr).unwrap_or(0.0) + delta;
                doc.set_kerning_on(vertical, &kl, &kr, (value != 0.0).then_some(value));
            }
            cx.notify();
        });
        true
    }

    fn spacing_screen(&self, cx: &Context<Self>) -> AnyElement {
        let font = &self.doc.read(cx).font;
        let vertical = self.vertical;
        let kerning = spacing::kerning(font, vertical);
        let (rows, cols, classes) = spacing::table_keys(font, vertical);
        let selected_keys = self.pair.as_ref().map(|(l, r)| kerning.edit_keys(l, r));
        // Fixed widths keep the table's columns aligned whatever the labels.
        let header = |text: String| div().w(px(52.0)).flex_none().overflow_hidden().whitespace_nowrap().px(px(6.0)).py(px(4.0)).border_1().border_color(theme::rule()).italic().text_color(theme::lead()).text_size(px(12.0)).child(text);
        let table = div()
            .flex()
            .flex_col()
            .child(div().flex().child(header(String::new())).children(cols.iter().map(|c| header(spacing::heading(c)).w(px(41.0)).flex().justify_end())))
            .children(rows.iter().map(|r| {
                div().flex().child(header(spacing::heading(r))).children(cols.iter().map(|c| {
                    let (text, nonzero) = spacing::cell_text(font, r, c, vertical);
                    let on = selected_keys.as_ref().is_some_and(|(kl, kr)| kl == r && kr == c);
                    let (rl, rr) = (spacing::representative(font, r, vertical), spacing::representative(font, c, vertical));
                    div()
                        .id(SharedString::from(format!("kern-{r}-{c}")))
                        .w(px(41.0))
                        .flex_none()
                        .px(px(6.0))
                        .py(px(4.0))
                        .border_1()
                        .border_color(if on { theme::blue_ink() } else { theme::rule() })
                        .when(on, |d| d.bg(theme::faded(theme::blue(), 0.12)))
                        .flex()
                        .justify_end()
                        .text_size(px(12.0))
                        .text_color(if nonzero { theme::blue_ink() } else { theme::rule() })
                        .child(text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pair = Some((rl.clone(), rr.clone()));
                            cx.notify();
                        }))
                }))
            }));
        let caption = match (vertical, classes) {
            (true, _) => "Vertical pairs",
            (false, true) => "Class pairs, uppercase",
            (false, false) => "Pairs, uppercase",
        };
        let pair = self.pair.as_ref().map(|(l, r)| (l.clone(), r.clone(), kerning.lookup(l, r)));
        let (left, right, value, lclass, rclass, kind) = match &pair {
            Some((l, r, found)) => (
                l.clone(),
                r.clone(),
                found.as_ref().map_or("0".to_string(), |p| format!("{}", p.value.round() as i32).replace('-', "−")),
                kerning.left_group(l).map_or("None".to_string(), spacing::heading),
                kerning.right_group(r).map_or("None".to_string(), spacing::heading),
                match found.as_ref().map(|p| p.kind) {
                    Some(fontworks_core::kerning::PairKind::Class) => "Class pair",
                    Some(fontworks_core::kerning::PairKind::Mixed) => "Exception",
                    Some(fontworks_core::kerning::PairKind::Glyph) => "Glyph pair",
                    None => "None",
                }
                .to_string(),
            ),
            None => ("None".into(), "None".into(), "None".into(), "None".into(), "None".into(), "None".into()),
        };
        // Only fonts with vertical metrics get the switch to vertical kerning.
        let has_vertical = font.info.vhea.is_some() || !font.vkerning.is_empty();
        let direction = |name: &'static str, on: bool| {
            div()
                .id(name)
                .flex_1()
                .flex()
                .justify_center()
                .py(px(4.0))
                .border_1()
                .border_color(if on { theme::blue_ink() } else { theme::rule() })
                .when(on, |d| d.bg(theme::faded(theme::blue(), 0.12)))
                .text_size(px(12.0))
                .text_color(if on { theme::blue_ink() } else { theme::lead() })
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.vertical = name == "Vertical";
                    this.pair = None;
                    cx.notify();
                }))
        };
        let switch = has_vertical.then(|| div().flex().px(px(14.0)).pt(px(12.0)).child(direction("Horizontal", !vertical)).child(direction("Vertical", vertical)));
        let hits = self.pair_hits.clone();
        let proof = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .child(spacing::proof(self.doc.clone(), self.pair.clone(), self.pair_hits.clone(), vertical))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                let hit = hits.borrow().iter().find(|(b, _, _)| b.contains(&e.position)).map(|(_, l, r)| (l.clone(), r.clone()));
                if hit.is_some() {
                    this.pair = hit;
                    cx.notify();
                }
            }));
        div()
            .size_full()
            .flex()
            .child(proof)
            .child(
                div()
                    .w(px(330.0))
                    .flex_none()
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_l_1()
                    .border_color(theme::rule())
                    .children(switch)
                    .child(
                        div()
                            .px(px(14.0))
                            .py(px(12.0))
                            .child(div().flex().justify_between().pb(px(8.0)).italic().text_color(theme::lead()).child(caption).child("Left down, right across"))
                            .child(table),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .border_t_1()
                            .border_color(theme::graphite())
                            .child(div().flex().child(cell("Left", left, false)).child(cell("Right", right, false)).child(cell("Value", value, true)))
                            .child(div().flex().child(cell("Left class", lclass, false)).child(cell("Right class", rclass, false)).child(cell("Kind", kind, false))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(action) = self.pending_file.take() {
            self.with_file(action, window, cx);
        }
        // Counts in the nav and sidebar read the problem list, so build it first.
        self.all_problems(cx);
        let title_bar = self.title_bar(cx);
        let sidebar = self.sidebar(cx);
        let export_overlay = self.export_sheet(cx).or_else(|| self.palette_view(cx)).or_else(|| self.prefs_view(cx));
        let content = match self.screen {
            Screen::Glyphs => self.glyphs_screen(window, cx).into_any_element(),
            Screen::Drawing => self.drawing_screen(cx).into_any_element(),
            Screen::Spacing => self.spacing_screen(cx),
            Screen::Features => self.features_screen(cx),
            Screen::Instructions => self.instructions_screen(cx),
            Screen::Info => self.info_screen(cx),
            Screen::Preview => self.preview_screen(window, cx),
            Screen::Masters => self.masters_screen(cx),
            Screen::Problems => self.problems_screen(cx),
            Screen::Scripts => self.scripts_screen(cx),
            Screen::Bitmaps => self.bitmaps_screen(cx),
        };
        let doc = self.doc.read(cx);
        let font = &doc.font;
        let kind = match font.format {
            Format::Ufo => "UFO 3",
            Format::TrueType => "TrueType",
            Format::Cff if font.cid.is_some() => "OpenType CFF, CID-keyed",
            Format::Cff => "OpenType CFF",
            // Every imported source is Format::Sfd; the extension names it.
            Format::Sfd => match font.path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
                Some("pfb" | "pfa" | "t1") => "Type 1, saves as UFO",
                Some("bdf") => "BDF, saves as UFO",
                Some("svg") => "SVG font, saves as UFO",
                Some("glyphs" | "glyphspackage") => "Glyphs, saves as UFO",
                _ => "FontForge SFD, saves as UFO",
            },
        };
        let state = if self.masters.iter().any(|m| m.read(cx).is_dirty()) { "unsaved changes" } else { "saved" };
        let edited = font.edited_count();

        let sheet = div()
            .absolute()
            .top(px(12.0))
            .left(px(12.0))
            .right(px(12.0))
            .bottom(px(12.0))
            .bg(theme::sheet())
            .border_1()
            .border_color(theme::rule())
            .overflow_hidden()
            .child(content);

        let status = div()
            .h(px(24.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(18.0))
            .px(px(12.0))
            .border_t_1()
            .border_color(theme::rule())
            .text_size(px(12.0))
            .text_color(theme::lead())
            .child(if font.info.style.is_empty() { "Regular".to_string() } else { font.info.style.clone() })
            .child(format!("{} glyphs", thousands(font.glyphs.len())))
            .when(edited > 0, |d| d.child(format!("{edited} edited")))
            .children(self.message.as_ref().map(|(m, bad)| div().when(*bad, |d| d.text_color(theme::red())).child(m.clone())))
            .child(div().flex_1())
            .child(format!("{kind}, {state}"));

        div()
            // Enter opens a glyph only on Glyphs; elsewhere it reaches the editors.
            .key_context(match (self.screen, self.editing.is_some()) {
                (Screen::Glyphs, false) => "Glyphs",
                (Screen::Drawing, false) => "Drawing",
                _ => "Workbench",
            })
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as_ufo))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| {
                if this.screen == Screen::Glyphs {
                    this.open_glyph(this.selected, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.close_tab(cx)))
            .on_action(cx.listener(|this, _: &Export, _, cx| this.open_export(cx)))
            .on_action(cx.listener(|this, _: &RunScript, _, cx| this.run_script(cx)))
            .on_action(cx.listener(|this, _: &Palette, _, cx| this.open_palette(cx)))
            .on_action(cx.listener(|this, _: &Settings, _, cx| {
                this.prefs_open = true;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NewFont, _, cx| {
                let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Documents");
                let path = (1..).map(|n| home.join(if n == 1 { "Untitled.ufo".to_string() } else { format!("Untitled {n}.ufo") })).find(|p| !p.exists()).unwrap_or_default();
                this.replace_document(None, vec![Document::new(fontworks_core::Font::blank(path))], cx);
            }))
            .on_action(cx.listener(|this, _: &CopyGlyph, _, cx| this.copy_glyph(cx)))
            .on_action(cx.listener(|this, _: &PasteGlyph, _, cx| this.paste_glyph(false, cx)))
            .on_action(cx.listener(|this, _: &CutGlyph, _, cx| this.cut_glyph(cx)))
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if this.editing.is_some() {
                    if this.edit_key(e, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                let handled = match this.screen {
                    Screen::Drawing => this.editor.update(cx, |ed, cx| ed.key_down(e, cx)),
                    Screen::Spacing => this.spacing_key(e, cx),
                    Screen::Bitmaps => this.bitmaps_key(e, cx),
                    Screen::Glyphs => this.glyphs_key(e, cx),
                    _ => false,
                };
                if handled {
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::film())
            .font_family(theme::UI_FONT)
            .text_size(px(13.0))
            .text_color(theme::graphite())
            .child(title_bar)
            .child(div().flex().flex_1().min_h_0().child(sidebar).child(div().relative().flex_1().child(sheet).children(export_overlay)))
            .child(status)
    }
}
