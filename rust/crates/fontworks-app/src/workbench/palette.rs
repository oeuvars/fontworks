//! The command palette: every glyph command by name, filtered as you type.
//! Enter runs it on the current glyph, Option-Enter on every glyph; each run
//! is one undo step.

use fontworks_core::ops;
use fontworks_core::{Font, Glyph};
use gpui::{AnyElement, Context, div, prelude::*, px};

use super::{Editing, Screen, Workbench};
use crate::textedit::TextEdit;
use crate::theme;

type GlyphOp = fn(&Font, &mut Glyph, bool);

#[derive(Clone, Copy)]
enum Run {
    /// Changes glyphs; gets the font as it was, the glyph, and whether the
    /// font draws quadratic curves.
    Glyph(GlyphOp),
    CopyGlyph,
    PasteGlyph,
    CopyWidth,
    PasteWidth,
    Go(Screen),
    Export,
}

struct Command {
    group: &'static str,
    name: &'static str,
    keys: &'static str,
    run: Run,
}

const COMMANDS: [Command; 25] = [
    Command { group: "Outline", name: "Remove overlap", keys: "", run: Run::Glyph(|_, g, q| drop(ops::remove_overlap(g, q))) },
    Command { group: "Outline", name: "Correct direction", keys: "", run: Run::Glyph(|_, g, q| ops::correct_direction(g, q)) },
    Command { group: "Outline", name: "Add extrema", keys: "", run: Run::Glyph(|_, g, _| { ops::add_extrema(g); }) },
    Command { group: "Outline", name: "Simplify", keys: "", run: Run::Glyph(|_, g, _| { ops::simplify(g); }) },
    Command { group: "Outline", name: "Round to integers", keys: "", run: Run::Glyph(|_, g, _| ops::round(g)) },
    Command { group: "Outline", name: "Canonical start points", keys: "", run: Run::Glyph(|_, g, _| ops::canonical_start(g)) },
    Command { group: "Outline", name: "Expand stroke, 40 units", keys: "", run: Run::Glyph(|_, g, q| drop(ops::expand_stroke(g, 40.0, q))) },
    Command { group: "Transform", name: "Flip horizontally", keys: "", run: Run::Glyph(|_, g, _| ops::flip_horizontal(g)) },
    Command { group: "Transform", name: "Flip vertically", keys: "", run: Run::Glyph(|f, g, _| ops::flip_vertical(g, f.metrics.x_height / 2.0)) },
    Command { group: "Transform", name: "Rotate 90°", keys: "", run: Run::Glyph(|_, g, _| ops::transform(g, [0.0, 1.0, -1.0, 0.0, 0.0, 0.0])) },
    Command { group: "Transform", name: "Scale 110%", keys: "", run: Run::Glyph(|_, g, _| ops::transform(g, [1.1, 0.0, 0.0, 1.1, 0.0, 0.0])) },
    Command { group: "Transform", name: "Scale 90%", keys: "", run: Run::Glyph(|_, g, _| ops::transform(g, [0.9, 0.0, 0.0, 0.9, 0.0, 0.0])) },
    Command { group: "Style", name: "Oblique, 12°", keys: "", run: Run::Glyph(|_, g, _| ops::slant(g, 12.0)) },
    Command { group: "Style", name: "Condense to 90%", keys: "", run: Run::Glyph(|_, g, _| {
        ops::transform(g, [0.9, 0.0, 0.0, 1.0, 0.0, 0.0]);
        g.advance = (g.advance * 0.9).round();
    }) },
    Command { group: "Build", name: "Build accented glyph", keys: "", run: Run::Glyph(|f, g, _| {
        if let Some(b) = ops::build_accented(f, &g.name) {
            *g = Glyph { unicodes: g.unicodes.clone(), ..b };
        }
    }) },
    Command { group: "Build", name: "Unlink references", keys: "", run: Run::Glyph(|f, g, _| ops::decompose(f, g)) },
    Command { group: "Spacing", name: "Center in width", keys: "", run: Run::Glyph(|f, g, _| center(f, g)) },
    Command { group: "Edit", name: "Copy glyph", keys: "⌘C", run: Run::CopyGlyph },
    Command { group: "Edit", name: "Paste glyph", keys: "⌘V", run: Run::PasteGlyph },
    Command { group: "Edit", name: "Copy width", keys: "", run: Run::CopyWidth },
    Command { group: "Edit", name: "Paste width", keys: "", run: Run::PasteWidth },
    Command { group: "Go to", name: "Problems", keys: "", run: Run::Go(Screen::Problems) },
    Command { group: "Go to", name: "Spacing", keys: "", run: Run::Go(Screen::Spacing) },
    Command { group: "Go to", name: "Features", keys: "", run: Run::Go(Screen::Features) },
    Command { group: "File", name: "Export…", keys: "⌘E", run: Run::Export },
];

/// Moves the outline so both sidebearings are equal.
fn center(_: &Font, g: &mut Glyph) {
    let xs: Vec<f32> = g.contours.iter().flat_map(|c| c.points.iter().map(|p| p.x)).collect();
    let (Some(lo), Some(hi)) = (xs.iter().copied().reduce(f32::min), xs.iter().copied().reduce(f32::max)) else { return };
    let dx = ((g.advance - (hi - lo)) / 2.0 - lo).round();
    ops::transform(g, [1.0, 0.0, 0.0, 1.0, dx, 0.0]);
}

/// Case-insensitive match of every word of the query, in order of words.
fn matches(c: &Command, query: &str) -> bool {
    let hay = format!("{} {}", c.group, c.name).to_lowercase();
    query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

pub(crate) struct Palette {
    pub selected: usize,
}

impl Workbench {
    pub(super) fn open_palette(&mut self, cx: &mut Context<Self>) {
        if !self.commit_editing(cx) {
            return;
        }
        self.palette = Some(Palette { selected: 0 });
        self.editing = Some(Editing::Palette(TextEdit::new(String::new(), false)));
        cx.notify();
    }

    fn visible_commands(&self) -> Vec<usize> {
        let q = match &self.editing {
            Some(Editing::Palette(t)) => t.text.clone(),
            _ => String::new(),
        };
        (0..COMMANDS.len()).filter(|&i| matches(&COMMANDS[i], &q)).collect()
    }

    /// Up, down, Enter and Option-Enter while the palette is open.
    pub(super) fn palette_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(p) = &mut self.palette else { return false };
        let count = (0..COMMANDS.len()).filter(|&i| matches(&COMMANDS[i], match &self.editing {
            Some(Editing::Palette(t)) => &t.text,
            _ => "",
        })).count();
        match e.keystroke.key.as_str() {
            "down" => p.selected = (p.selected + 1).min(count.saturating_sub(1)),
            "up" => p.selected = p.selected.saturating_sub(1),
            "enter" => {
                let all = e.keystroke.modifiers.alt;
                let chosen = self.visible_commands().get(self.palette.as_ref().map_or(0, |p| p.selected)).copied();
                self.close_palette();
                if let Some(i) = chosen {
                    self.run_command(i, all, cx);
                }
            }
            "escape" => self.close_palette(),
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn close_palette(&mut self) {
        self.palette = None;
        if matches!(self.editing, Some(Editing::Palette(_))) {
            self.editing = None;
        }
    }

    /// The glyph commands act on: the one in Drawing, else the selection.
    fn current_glyph(&self, cx: &Context<Self>) -> usize {
        if self.screen == Screen::Drawing { self.editor.read(cx).index } else { self.selected }
    }

    fn run_command(&mut self, i: usize, all: bool, cx: &mut Context<Self>) {
        let command = &COMMANDS[i];
        let current = self.current_glyph(cx);
        match command.run {
            Run::Glyph(op) => {
                let name = command.name;
                let changed = self.doc.update(cx, |doc, cx| {
                    let before = doc.font.clone();
                    let quadratic = before.format == fontworks_core::Format::TrueType || before.glyphs.iter().any(fontworks_core::edit::is_quadratic);
                    let (_, n) = doc.edit_many(|font| {
                        font.glyphs.iter_mut().enumerate().filter(|(j, _)| all || *j == current).for_each(|(_, g)| op(&before, g, quadratic));
                    });
                    cx.notify();
                    n
                });
                self.editor.update(cx, |e, _| e.reset());
                self.message = Some((format!("{name}: {changed} glyph{}", if changed == 1 { "" } else { "s" }), false));
            }
            Run::CopyGlyph => self.copy_glyph(cx),
            Run::PasteGlyph => self.paste_glyph(cx),
            Run::CopyWidth => {
                self.clipboard_width = Some(self.doc.read(cx).font.glyphs[current].advance);
            }
            Run::PasteWidth => {
                if let Some(w) = self.clipboard_width {
                    self.doc.update(cx, |doc, cx| {
                        doc.edit(current, |g| g.advance = w);
                        cx.notify();
                    });
                }
            }
            Run::Go(screen) => self.go(screen, cx),
            Run::Export => self.open_export(cx),
        }
        cx.notify();
    }

    pub(super) fn copy_glyph(&mut self, cx: &mut Context<Self>) {
        let i = self.current_glyph(cx);
        let g = self.doc.read(cx).font.glyphs[i].clone();
        self.message = Some((format!("Copied {}", g.name), false));
        self.clipboard = Some(g);
        cx.notify();
    }

    /// Pastes outlines, components and width onto the current glyph,
    /// keeping its name and Unicode values.
    pub(super) fn paste_glyph(&mut self, cx: &mut Context<Self>) {
        let Some(src) = self.clipboard.clone() else { return };
        let i = self.current_glyph(cx);
        self.doc.update(cx, |doc, cx| {
            doc.edit(i, |g| {
                g.contours = src.contours.clone();
                g.components = src.components.clone();
                g.advance = src.advance;
            });
            cx.notify();
        });
        self.editor.update(cx, |e, _| e.reset());
        self.message = Some((format!("Pasted {}", src.name), false));
        cx.notify();
    }

    pub(super) fn palette_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let query = match &self.editing {
            Some(Editing::Palette(t)) => t.clone(),
            _ => return None,
        };
        let visible = self.visible_commands();
        let mut last_group = "";
        let rows = visible.iter().enumerate().flat_map(|(k, &i)| {
            let c = &COMMANDS[i];
            let header = (c.group != last_group).then(|| div().px(px(16.0)).pt(px(8.0)).pb(px(2.0)).italic().text_color(theme::lead()).child(c.group).into_any_element());
            last_group = c.group;
            let on = k == p.selected;
            let row = div()
                .id(("command", i))
                .flex()
                .justify_between()
                .px(px(16.0))
                .py(px(5.0))
                .when(on, |d| d.bg(theme::faded(theme::blue(), 0.12)))
                .text_color(theme::ink())
                .child(c.name)
                .child(div().text_color(theme::lead()).child(c.keys))
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                    let all = e.modifiers().alt;
                    this.close_palette();
                    this.run_command(i, all, cx);
                }))
                .into_any_element();
            header.into_iter().chain([row]).collect::<Vec<_>>()
        });
        let scope = if self.screen == Screen::Drawing || self.screen == Screen::Glyphs {
            let font = &self.doc.read(cx).font;
            font.glyphs.get(self.current_glyph(cx)).map_or(String::new(), |g| g.name.clone())
        } else {
            String::new()
        };
        let panel = div()
            .absolute()
            .top(px(60.0))
            .left(px(220.0))
            .w(px(600.0))
            .bg(theme::sheet())
            .border_1()
            .border_color(theme::graphite())
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme::rule())
                    .text_size(px(18.0))
                    .text_color(theme::ink())
                    .child(div().flex_1().child(super::info::caret_text(&query)))
                    .child(div().text_size(px(13.0)).text_color(theme::lead()).child(scope)),
            )
            .child(div().id("commands").max_h(px(460.0)).overflow_y_scroll().pb(px(6.0)).children(rows))
            .child(
                div()
                    .flex()
                    .gap(px(18.0))
                    .px(px(16.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(theme::rule())
                    .text_size(px(12.0))
                    .text_color(theme::lead())
                    .child("↵ run")
                    .child("⌥↵ run on every glyph"),
            );
        Some(div().id("palette-scrim").absolute().size_full().occlude().bg(theme::faded(theme::film(), 0.7)).child(panel).into_any_element())
    }
}
