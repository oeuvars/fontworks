//! The Preferences sheet: the sheet colours, arrow-key steps and the
//! dimension lines on the drawing sheet. Changes apply and save at once.

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};

use super::Workbench;
use crate::prefs::{self, Prefs};
use crate::theme;

fn choice(id: String, label: String, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(id))
        .px(px(12.0))
        .py(px(5.0))
        .border_1()
        .border_color(if on { theme::ink() } else { theme::rule() })
        .when(on, |d| d.bg(theme::ink()).text_color(theme::sheet()))
        .when(!on, |d| d.text_color(theme::ink()))
        .child(label)
}

fn row(label: &str) -> gpui::Div {
    div().pt(px(16.0)).pb(px(6.0)).italic().text_color(theme::lead()).child(label.to_string())
}

impl Workbench {
    pub(super) fn prefs_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.prefs_open {
            return None;
        }
        let p = prefs::get();
        let set = |f: fn(&mut Prefs, usize), v: usize| cx.listener(move |_, _, _, cx| {
            prefs::update(|p| f(p, v));
            cx.notify();
        });
        let sheets = div().flex().gap(px(12.0)).children(theme::NAMES.iter().enumerate().map(|(i, name)| {
            let [film, sheet, ink] = theme::swatch(i);
            div()
                .id(("sheet", i))
                .w(px(170.0))
                .border_1()
                .border_color(if p.theme == i { theme::ink() } else { theme::rule() })
                .child(div().h(px(70.0)).bg(film).p(px(10.0)).child(div().size_full().bg(sheet).p(px(8.0)).child(div().w(px(40.0)).h(px(3.0)).bg(ink))))
                .child(div().px(px(10.0)).py(px(6.0)).text_color(theme::ink()).child(name.to_string()))
                .on_click(set(|p, v| p.theme = v, i))
        }));
        let steps = [1.0f32, 2.0, 5.0];
        let shift_steps = [10.0f32, 20.0, 50.0];
        let panel = div()
            .absolute()
            .top(px(50.0))
            .left(px(150.0))
            .w(px(760.0))
            .bg(theme::sheet())
            .border_1()
            .border_color(theme::graphite())
            .child(div().px(px(16.0)).py(px(10.0)).border_b_1().border_color(theme::rule()).text_color(theme::ink()).child("Preferences"))
            .child(
                div()
                    .px(px(20.0))
                    .pb(px(20.0))
                    .child(row("Sheet"))
                    .child(sheets)
                    .child(row("Arrow key step"))
                    .child(div().flex().gap(px(6.0)).children(steps.iter().enumerate().map(|(k, s)| {
                        choice(format!("step-{k}"), format!("{s} unit{}", if *s == 1.0 { "" } else { "s" }), p.step == *s).on_click(set(|p, k| p.step = [1.0, 2.0, 5.0][k], k))
                    })))
                    .child(row("Shift step"))
                    .child(div().flex().gap(px(6.0)).children(shift_steps.iter().enumerate().map(|(k, s)| {
                        choice(format!("shift-{k}"), format!("{s} units"), p.shift_step == *s).on_click(set(|p, k| p.shift_step = [10.0, 20.0, 50.0][k], k))
                    })))
                    .child(row("Dimension lines"))
                    .child(div().flex().gap(px(6.0)).child(choice("dims-on".into(), "On".into(), p.dimensions).on_click(set(|p, _| p.dimensions = true, 0))).child(choice("dims-off".into(), "Off".into(), !p.dimensions).on_click(set(|p, _| p.dimensions = false, 0)))),
            )
            .child(
                div().flex().justify_end().px(px(16.0)).py(px(10.0)).border_t_1().border_color(theme::rule()).child(
                    div().id("prefs-done").px(px(12.0)).py(px(4.0)).bg(theme::ink()).text_color(theme::sheet()).child("Done").on_click(cx.listener(|this, _, _, cx| {
                        this.prefs_open = false;
                        cx.notify();
                    })),
                ),
            );
        Some(div().id("prefs-scrim").absolute().size_full().occlude().bg(theme::faded(theme::film(), 0.7)).child(panel).into_any_element())
    }
}
