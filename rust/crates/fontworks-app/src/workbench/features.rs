//! The Features screen: the font's feature code with fea-rs problems on
//! their lines, the compiled features, and a shaped sample.

use fontworks_core::Source;
use fontworks_core::layout::{FeatureSummary, summarize};
use gpui::{AnyElement, Context, div, prelude::*, px};

use super::preview::{Row, paint_rows};
use super::{Editing, Workbench, cell, group};
use crate::textedit::TextEdit;
use crate::theme;

const SAMPLE: [&str; 2] = ["office fifty", "The fluff"];
pub(super) const CODE_FONT: &str = "Menlo";

/// Which code the shared code view edits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Code {
    Features,
    Script,
    Instructions,
}

impl Workbench {
    fn code_text(&self, kind: Code, cx: &Context<Self>) -> String {
        match (kind, &self.editing) {
            (Code::Features, Some(Editing::Features(t))) | (Code::Script, Some(Editing::Script(t))) | (Code::Instructions, Some(Editing::Instructions(t))) => t.text.clone(),
            (Code::Features, _) => self.doc.read(cx).font.features.clone(),
            (Code::Script, _) => self.scripts.current().to_string(),
            (Code::Instructions, _) => self.program_text(cx),
        }
    }

    /// Numbered code lines with a caret, problem marks (line, message,
    /// error) and click-to-edit, shared by Features and Scripts.
    pub(super) fn code_view(&self, kind: Code, text: String, marks: Vec<(usize, String, bool)>, cx: &Context<Self>) -> impl IntoElement {
        let editing = match (&self.editing, kind) {
            (Some(Editing::Features(t)), Code::Features) | (Some(Editing::Script(t)), Code::Script) | (Some(Editing::Instructions(t)), Code::Instructions) => Some(t.clone()),
            _ => None,
        };
        let (caret_line, caret_col) = editing.as_ref().map_or((usize::MAX, 0), |t| t.line_col());
        let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        div()
            .id(match kind {
                Code::Features => "fea-code",
                Code::Script => "script-code",
                Code::Instructions => "instruction-code",
            })
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(px(8.0))
            .font_family(CODE_FONT)
            .text_size(px(12.0))
            .children(lines.into_iter().enumerate().map(|(i, line)| {
                let n = i + 1;
                let mark = marks.iter().find(|m| m.0 == n).cloned();
                let line_len = line.len();
                let body = if i == caret_line {
                    let split = line.char_indices().nth(caret_col).map_or(line.len(), |(j, _)| j);
                    let (a, b) = line.split_at(split);
                    div().flex().child(a.to_string()).child(div().w(px(1.5)).h(px(14.0)).bg(theme::blue_ink())).child(b.to_string()).into_any_element()
                } else {
                    div().child(if line.is_empty() { " ".to_string() } else { line.clone() }).into_any_element()
                };
                div()
                    .id(("code-line", i))
                    .flex()
                    .h(px(18.0))
                    .items_center()
                    .when(mark.is_some(), |d| d.bg(theme::faded(theme::red(), 0.08)))
                    .child(div().w(px(44.0)).flex_none().pr(px(10.0)).flex().justify_end().text_color(theme::lead()).child(n.to_string()))
                    .child(div().flex_1().whitespace_nowrap().text_color(theme::ink()).child(body))
                    .children(mark.map(|(_, message, error)| {
                        div()
                            .px(px(12.0))
                            .italic()
                            .font_family(crate::theme::UI_FONT)
                            .text_size(px(13.0))
                            .text_color(if error { theme::red() } else { theme::lead() })
                            .whitespace_nowrap()
                            .child(message)
                    }))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        let text = this.code_text(kind, cx);
                        // Caret at the end of the clicked line.
                        let offset = (text.split('\n').take(i).map(|l| l.len() + 1).sum::<usize>() + line_len).min(text.len());
                        match (&mut this.editing, kind) {
                            (Some(Editing::Features(t)), Code::Features) | (Some(Editing::Script(t)), Code::Script) | (Some(Editing::Instructions(t)), Code::Instructions) => t.caret = offset,
                            _ => {
                                if this.commit_editing(cx) {
                                    let mut t = TextEdit::new(text, true);
                                    t.caret = offset;
                                    this.editing = Some(match kind {
                                        Code::Features => Editing::Features(t),
                                        Code::Script => Editing::Script(t),
                                        Code::Instructions => Editing::Instructions(t),
                                    });
                                }
                            }
                        }
                        cx.notify();
                    }))
            }))
    }

    /// Compiled features: from the feature code for UFO sources, from the
    /// binary's own GSUB and GPOS otherwise.
    fn feature_list(&mut self, cx: &Context<Self>) -> Vec<FeatureSummary> {
        match &self.doc.read(cx).font.source {
            Source::Binary { data } => read_fonts::FontRef::new(data).map(|f| summarize(&f)).unwrap_or_default(),
            Source::Ufo(_) | Source::Imported => self.compiled(cx).features.clone(),
        }
    }

    pub(super) fn features_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let tags: Vec<String> = match (&self.doc.read(cx).font.source, &self.compiled) {
            (Source::Binary { data }, _) => read_fonts::FontRef::new(data).map(|f| summarize(&f)).unwrap_or_default().into_iter().map(|f| f.tag).collect(),
            (_, Some((_, _, c))) => c.features.iter().map(|f| f.tag.clone()).collect(),
            _ => Vec::new(),
        };
        let mut seen = Vec::new();
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(group("In this font"))
            .children(tags.into_iter().filter(|t| !seen.contains(t) && {
                seen.push(t.clone());
                true
            }).map(|t| div().px(px(16.0)).py(px(4.0)).font_family(CODE_FONT).text_size(px(12.0)).text_color(theme::graphite()).child(t)))
            .into_any_element()
    }

    pub(super) fn features_screen(&mut self, cx: &Context<Self>) -> AnyElement {
        let binary = matches!(self.doc.read(cx).font.source, Source::Binary { .. });
        let list = self.feature_list(cx);
        let compiled = (!binary).then(|| self.compiled(cx));
        let problems = compiled.as_ref().map_or(Vec::new(), |c| c.problems.clone());
        let errors = problems.iter().filter(|p| p.error).count();
        let text = self.feature_text(cx);
        let header = |t: &str| div().flex_1().px(px(8.0)).py(px(5.0)).italic().text_color(theme::lead()).child(t.to_string());
        let table = div()
            .border_b_1()
            .border_color(theme::rule())
            .child(div().flex().border_b_1().border_color(theme::rule()).child(header("Feature")).child(header("Table")).child(header("Lookups")))
            .children(list.iter().map(|f| {
                div()
                    .flex()
                    .child(div().flex_1().px(px(8.0)).py(px(4.0)).font_family(CODE_FONT).text_size(px(12.0)).text_color(theme::ink()).child(f.tag.clone()))
                    .child(div().flex_1().px(px(8.0)).py(px(4.0)).child(f.table))
                    .child(div().flex_1().px(px(8.0)).py(px(4.0)).child(f.lookups.to_string()))
            }));

        let marks: Vec<(usize, String, bool)> = problems.iter().filter_map(|p| Some((p.line?, p.message.clone(), p.error))).collect();
        let code = self.code_view(Code::Features, text.clone(), marks, cx);
        let generated_problems: Vec<String> = problems.iter().filter(|p| p.line.is_none()).map(|p| format!("Kerning: {}", p.message)).collect();
        let status = match (binary, errors) {
            (true, _) => "Compiled tables".to_string(),
            (false, 0) => "Compiled".to_string(),
            (false, n) => format!("{n} error{}", if n == 1 { "" } else { "s" }),
        };
        let left = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(table)
            .when(!binary, |d| {
                d.child(
                    div()
                        .flex()
                        .px(px(12.0))
                        .py(px(6.0))
                        .border_b_1()
                        .border_color(theme::rule())
                        .child(div().font_family(CODE_FONT).text_size(px(12.0)).text_color(theme::ink()).child("features.fea"))
                        .child(div().flex_1())
                        .child(div().text_color(if errors > 0 { theme::red() } else { theme::lead() }).child(status.clone())),
                )
                .children(generated_problems.into_iter().map(|p| div().px(px(12.0)).py(px(4.0)).italic().text_color(theme::red()).child(p)))
                .child(code)
            });

        // Sample shaped with the preview font and the current switches.
        let ot = self.ot.clone();
        let feats: Vec<(&str, bool)> = ot.iter().map(|(t, on)| (t.as_str(), *on)).collect();
        let shaper = self.shaper(cx);
        let font = &self.doc.read(cx).font;
        let (rows, names): (Vec<Row>, Vec<String>) = match &shaper {
            Some(s) => SAMPLE
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let glyphs = s.shape(t, &feats).0;
                    let names = glyphs.iter().filter_map(|p| font.glyphs.get(p.glyph)).map(|g| if g.name == "space" { "space".to_string() } else { g.name.clone() }).collect::<Vec<_>>().join(" ");
                    (Row { glyphs, em: 40.0, x: 16.0, baseline: 52.0 + i as f32 * 52.0 }, names)
                })
                .unzip(),
            None => (Vec::new(), Vec::new()),
        };
        let mut tags: Vec<String> = list.iter().map(|f| f.tag.clone()).collect();
        tags.sort();
        tags.dedup();
        let lookups: usize = list.iter().map(|f| f.lookups).sum();
        let inspector = div()
            .w(px(330.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::rule())
            .child(div().h(px(130.0)).border_b_1().border_color(theme::rule()).child(paint_rows(self.doc.clone(), rows, Vec::new())))
            .child(
                div()
                    .px(px(14.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme::rule())
                    .font_family(CODE_FONT)
                    .text_size(px(11.0))
                    .text_color(theme::graphite())
                    .children(names.into_iter().map(|n| div().child(n))),
            )
            .child(div().px(px(14.0)).py(px(12.0)).child(div().pb(px(8.0)).italic().text_color(theme::lead()).child("Active in this proof")).child(self.ot_grid(tags.clone(), cx)))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(theme::graphite())
                    .child(div().flex().child(cell("Features", tags.len().to_string(), false)).child(cell("Lookups", lookups.to_string(), false)))
                    .child(
                        div()
                            .flex()
                            .child(cell("Problems", if binary { "None".to_string() } else { errors.to_string() }, false))
                            .child(cell("Source", if binary { "Compiled tables" } else { "features.fea" }, false)),
                    ),
            );
        div().size_full().flex().child(left).child(inspector).into_any_element()
    }
}
