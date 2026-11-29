//! The Font info screen: names, vertical metrics and legal text as an
//! editable form, beside an elevation of the vertical metrics.

use fontworks_core::info::Field;
use fontworks_core::{Document, PathEl};
use gpui::{AnyElement, Context, Entity, FontWeight, Hsla, SharedString, canvas, div, point, prelude::*, px};

use super::{Editing, Workbench};
use crate::canvas::{fill, label, stroke};
use crate::textedit::TextEdit;
use crate::theme;

/// Text with a caret, for a field being typed into.
pub(super) fn caret_text(t: &TextEdit) -> AnyElement {
    let (before, after) = t.text.split_at(t.caret);
    div()
        .flex()
        .items_center()
        .child(before.to_string())
        .child(div().w(px(1.5)).h(px(16.0)).bg(theme::blue_ink()))
        .child(after.to_string())
        .into_any_element()
}

impl Workbench {
    fn field_cell(&self, field: Field, cx: &Context<Self>) -> impl IntoElement {
        let info = &self.doc.read(cx).font.info;
        let problem = info.problems().into_iter().any(|(f, _)| f == field);
        let editing = match &self.editing {
            Some(Editing::Field(f, t)) if *f == field => Some(t.clone()),
            _ => None,
        };
        let value = info.get(field);
        let numeric = !value.is_empty() && value.split_whitespace().all(|t| t.parse::<f32>().is_ok());
        let shown = if numeric { value.replace('-', "−") } else { value.clone() };
        div()
            .id(SharedString::from(format!("field-{field:?}")))
            .flex_1()
            .min_w_0()
            .px(px(9.0))
            .pt(px(5.0))
            .pb(px(6.0))
            .border_r_1()
            .border_b_1()
            .border_color(theme::rule())
            .when(editing.is_some(), |d| d.bg(theme::faded(theme::blue(), 0.12)))
            .child(div().text_size(px(11.0)).text_color(theme::lead()).child(field.label()))
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if problem { theme::red() } else { theme::ink() })
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(match &editing {
                        Some(t) => caret_text(t),
                        None => shown.into_any_element(),
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.commit_editing(cx) {
                    let text = this.doc.read(cx).font.info.get(field);
                    this.editing = Some(Editing::Field(field, TextEdit::new(text, false)));
                }
                cx.notify();
            }))
    }

    fn section(&self, title: &str, fields: &[Field], columns: usize, cx: &Context<Self>) -> impl IntoElement {
        div()
            .mt(px(26.0))
            .child(div().pb(px(8.0)).italic().text_color(theme::lead()).child(title.to_string()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_l_1()
                    .border_color(theme::rule())
                    .children(fields.chunks(columns).map(|row| div().flex().children(row.iter().map(|f| self.field_cell(*f, cx))))),
            )
    }

    /// Bars of how often each stem width occurs, with the stem values the
    /// font keeps drawn in ink.
    fn histogram_row(title: &str, counts: &[(i32, usize)], kept: &[f64]) -> impl IntoElement {
        let peak = counts.iter().map(|c| c.1).max().unwrap_or(1).max(1);
        // Widths that occur at least a fiftieth as often as the commonest.
        let shown: Vec<(i32, usize)> = counts.iter().copied().filter(|c| c.1 * 50 >= peak).collect();
        let (lo, hi) = (shown.first().map_or(0, |c| c.0), shown.last().map_or(0, |c| c.0));
        let count = |w: i32| shown.iter().find(|c| c.0 == w).map_or(0, |c| c.1);
        div()
            .flex()
            .items_end()
            .gap(px(16.0))
            .py(px(8.0))
            .child(div().w(px(120.0)).flex_none().text_color(theme::lead()).child(title.to_string()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().h(px(56.0)).flex().items_end().gap(px(1.0)).children((lo..=hi).map(|w| {
                        let on = kept.iter().any(|k| k.round() as i32 == w);
                        div().flex_1().max_w(px(4.0)).h(px(56.0 * count(w) as f32 / peak as f32)).bg(if on { theme::ink().into() } else { theme::faded(theme::blue(), 0.5) })
                    })))
                    .child(div().flex().justify_between().text_size(px(11.0)).text_color(theme::lead()).child(lo.to_string()).child(hi.to_string())),
            )
    }

    pub(super) fn info_screen(&mut self, cx: &Context<Self>) -> AnyElement {
        let revision = self.doc.read(cx).revision();
        if self.histograms.as_ref().is_none_or(|h| h.0 != revision) {
            let font = &self.doc.read(cx).font;
            let collect = |h: std::collections::BTreeMap<i32, usize>| h.into_iter().collect::<Vec<_>>();
            self.histograms = Some((revision, collect(fontworks_core::pshints::histogram(font, false)), collect(fontworks_core::pshints::histogram(font, true))));
        }
        let (_, vertical, horizontal) = self.histograms.clone().unwrap_or_default();
        let info = &self.doc.read(cx).font.info;
        let notes: Vec<String> = info.problems().into_iter().map(|(_, n)| n).collect();
        let form = div()
            .id("info-form")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(40.0))
            .py(px(30.0))
            .child(div().text_size(px(30.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child(info.family.clone()))
            .child(self.section("Names", &Field::NAMES, 3, cx))
            .child(self.section("Vertical metrics", &Field::METRICS, 4, cx))
            .children(notes.into_iter().map(|n| div().pt(px(6.0)).italic().text_color(theme::red()).child(n)))
            .child(self.section("PostScript hints", &Field::POSTSCRIPT, 2, cx))
            .child(Self::histogram_row("Vertical stems", &vertical, &info.ps.stem_snap_v))
            .child(Self::histogram_row("Horizontal stems", &horizontal, &info.ps.stem_snap_h))
            .child(self.section("Legal", &Field::LEGAL, 2, cx));
        div()
            .size_full()
            .flex()
            .child(form)
            .child(div().w(px(420.0)).flex_none().h_full().border_l_1().border_color(theme::rule()).child(elevation(self.doc.clone())))
            .into_any_element()
    }
}

/// Side view of the vertical metrics: specimen glyphs between their lines,
/// win metrics outermost, with values on the left and names on the right.
fn elevation(doc: Entity<Document>) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        let (lines, runs, upm) = {
            let font = &doc.read(cx).font;
            let i = &font.info;
            let clipped = i.problems();
            let red = |f: Field| clipped.iter().any(|(p, _)| *p == f);
            let lines: Vec<(f64, &'static str, bool)> = vec![
                (i.win_ascent, "win ascent", red(Field::WinAscent)),
                (i.typo_ascender, "typo ascender", false),
                (i.cap_height, "cap height", false),
                (i.x_height, "x-height", false),
                (0.0, "baseline", false),
                (i.typo_descender, "typo descender", false),
                (-i.win_descent, "win descent", red(Field::WinDescent)),
            ];
            let runs: Vec<(Vec<PathEl>, f32)> = "ÁHxg"
                .chars()
                .filter_map(|c| font.index_of_char(c))
                .map(|g| (font.outline(g), font.glyphs[g].advance as f32))
                .collect();
            (lines.into_iter().map(|(v, n, r)| (v as f32, n, r)).collect::<Vec<_>>(), runs, i.units_per_em as f32)
        };
        let top = lines.iter().map(|l| l.0).fold(upm * 0.8, f32::max) + upm * 0.1;
        let bottom = lines.iter().map(|l| l.0).fold(-upm * 0.2, f32::min) - upm * 0.1;
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let scale = (h - 120.0) / (top - bottom);
        let base = bounds.origin.y + px(60.0 + top * scale);
        let chain = bounds.origin.x + px(70.0);
        let y = |v: f32| base - px(v * scale);
        let right = bounds.origin.x + bounds.size.width - px(20.0);
        stroke(&[(point(chain, y(top - upm * 0.1)), point(chain, y(bottom + upm * 0.1)))], 1.0, theme::blue(), window);
        lines.iter().for_each(|(v, _, bad)| {
            let color: Hsla = if *bad { theme::red().into() } else { theme::faded(theme::blue(), if *v == 0.0 { 0.9 } else { 0.45 }) };
            stroke(&[(point(chain - px(5.0), y(*v)), point(right, y(*v)))], 1.0, color, window);
        });
        let total: f32 = runs.iter().map(|r| r.1).sum();
        let run_scale = scale.min((w - 200.0) / total.max(1.0));
        let mut x = chain + px(30.0);
        runs.iter().for_each(|(els, adv)| {
            let left = x;
            fill(els, |gx, gy| point(left + px(gx as f32 * run_scale), base - px(gy as f32 * run_scale)), theme::ink(), window);
            x += px(adv * run_scale);
        });
        // Lines closer than a label's height push the next label down.
        let mut last = f32::MIN;
        lines.iter().for_each(|(v, name, bad)| {
            let ly = f32::from(y(*v)).max(last + 15.0);
            last = ly;
            let value = format!("{}", v.round() as i32).replace('-', "−");
            let color = if *bad { theme::red() } else { theme::blue_ink() };
            let tw = value.chars().count() as f32 * 7.0;
            label(&value, point(chain - px(12.0 + tw), px(ly - 9.0)), 13.0, color, true, window, cx);
            label(name, point(right - px(name.len() as f32 * 6.0), px(ly - 17.0)), 12.0, if *bad { theme::red() } else { theme::lead() }, false, window, cx);
        });
    })
    .size_full()
}
