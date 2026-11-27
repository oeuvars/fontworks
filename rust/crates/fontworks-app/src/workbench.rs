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
use crate::theme;

actions!(fontworks, [Open, Save, SaveAsUfo, Undo, Redo, OpenSelected, CloseTab]);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Glyphs,
    Drawing,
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
    message: Option<(String, bool)>,
    focus: FocusHandle,
}

impl Workbench {
    pub fn new(doc: Document, glyph: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let start = glyph.or_else(|| doc.font.index_of_char('a')).unwrap_or(0);
        let doc = cx.new(|_| doc);
        let editor = cx.new(|cx| GlyphEditor::new(doc.clone(), start, cx));
        cx.observe(&doc, |_, _, cx| cx.notify()).detach();
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        Workbench {
            doc,
            editor,
            screen: if glyph.is_some() { Screen::Drawing } else { Screen::Glyphs },
            tabs: glyph.into_iter().collect(),
            selected: start,
            filter: Filter::All,
            lines: Rc::new(Vec::new()),
            message: None,
            focus,
        }
    }

    fn replace_document(&mut self, doc: Document, cx: &mut Context<Self>) {
        self.doc = cx.new(|_| doc);
        self.editor = cx.new(|cx| GlyphEditor::new(self.doc.clone(), 0, cx));
        cx.observe(&self.doc, |_, _, cx| cx.notify()).detach();
        cx.observe(&self.editor, |_, _, cx| cx.notify()).detach();
        (self.screen, self.tabs, self.selected, self.filter, self.message) = (Screen::Glyphs, Vec::new(), 0, Filter::All, None);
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
        let dirty = self.doc.read(cx).is_dirty();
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
        match fontworks_core::open(&path) {
            Ok(font) => self.replace_document(Document::new(font), cx),
            Err(e) => self.message = Some((format!("{}: {e}", path.display()), true)),
        }
        cx.notify();
    }

    fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        self.write(Document::save, cx);
    }

    fn save_as_ufo(&mut self, _: &SaveAsUfo, _: &mut Window, cx: &mut Context<Self>) {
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
        let touched = self.doc.update(cx, |doc, cx| {
            cx.notify();
            doc.undo()
        });
        self.follow(touched, cx);
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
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

fn thousands(n: usize) -> String {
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
            .child(hr())
            .child(group("Show"))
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
            .into_any_element()
    }

    fn title_bar(&self, cx: &Context<Self>) -> AnyElement {
        let font = &self.doc.read(cx).font;
        let current = self.editor.read(cx).index;
        let glyph_tabs: Vec<_> = self
            .tabs
            .iter()
            .map(|&i| {
                let on = self.screen == Screen::Drawing && i == current;
                let w = (font.glyphs[i].advance * 19.0 / font.metrics.units_per_em).max(10.0);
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
            .child(tab(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child(font.family.clone()).into_any_element(), false))
            .child(
                tab("Glyphs".into_any_element(), self.screen == Screen::Glyphs)
                    .id("tab-glyphs")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.screen = Screen::Glyphs;
                        cx.notify();
                    })),
            )
            .children(glyph_tabs)
            .child(div().flex_1())
            .child(
                div().flex().items_center().px(px(10.0)).border_l_1().border_color(theme::rule()).child(
                    div()
                        .px(px(9.0))
                        .py(px(3.0))
                        .text_color(theme::ink())
                        .bg(theme::sheet())
                        .border_1()
                        .border_color(theme::rule())
                        .child(if font.style.is_empty() { "Regular".to_string() } else { font.style.clone() }),
                ),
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
        .size_full();

        let tblock = div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme::graphite())
            .child(div().flex().child(cell("Glyph", g.name.clone(), false)).child(cell("Unicode", unicode_label(g.unicode()), false)).child(cell("Width", format!("{}", g.advance.round() as i32), false)))
            .child(div().flex().child(cell("Left", left, false)).child(cell("Right", right, false)).child(cell("Edited", if g.edited { "Yes" } else { "No" }, g.edited)));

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

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title_bar = self.title_bar(cx);
        let sidebar = self.sidebar(cx);
        let content = match self.screen {
            Screen::Glyphs => self.glyphs_screen(window, cx).into_any_element(),
            Screen::Drawing => self.drawing_screen(cx).into_any_element(),
        };
        let doc = self.doc.read(cx);
        let font = &doc.font;
        let kind = match font.format {
            Format::Ufo => "UFO 3",
            Format::TrueType => "TrueType",
            Format::Cff => "OpenType CFF",
        };
        let state = if doc.is_dirty() { "unsaved changes" } else { "saved" };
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
            .child(if font.style.is_empty() { "Regular".to_string() } else { font.style.clone() })
            .child(format!("{} glyphs", thousands(font.glyphs.len())))
            .when(edited > 0, |d| d.child(format!("{edited} edited")))
            .children(self.message.as_ref().map(|(m, bad)| div().when(*bad, |d| d.text_color(theme::red())).child(m.clone())))
            .child(div().flex_1())
            .child(format!("{kind}, {state}"));

        div()
            .key_context("Workbench")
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
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if this.screen == Screen::Drawing && this.editor.update(cx, |ed, cx| ed.key_down(e, cx)) {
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
            .child(div().flex().flex_1().min_h_0().child(sidebar).child(div().relative().flex_1().child(sheet)))
            .child(status)
    }
}
