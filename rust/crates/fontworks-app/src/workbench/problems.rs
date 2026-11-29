//! The Problems screen: every check's findings with severity, a fix where
//! one exists, and the glyph with the problem ringed.

use std::rc::Rc;

use fontworks_core::problems::{Check, Problem, Severity};
use gpui::{AnyElement, BorderStyle, Bounds, Context, Hsla, SharedString, canvas, div, point, prelude::*, px, quad, size};

use super::{Screen, Workbench, cell, group, nav};
use crate::canvas::{fill, stroke};
use crate::theme;

fn severity_color(s: Severity) -> Hsla {
    match s {
        Severity::Error => theme::red().into(),
        Severity::Warning => gpui::rgb(0xC98A1B).into(),
        Severity::Note => theme::blue().into(),
    }
}

fn dot(s: Severity) -> impl IntoElement {
    div().w(px(8.0)).h(px(8.0)).rounded(px(4.0)).bg(severity_color(s))
}

impl Workbench {
    /// Every problem in the active font: outline, encoding and metric checks,
    /// feature errors, and glyphs that cannot interpolate across masters.
    pub(super) fn all_problems(&mut self, cx: &Context<Self>) -> Rc<Vec<Problem>> {
        let rev = self.doc.read(cx).revision();
        if let Some((r, p)) = &self.problems
            && *r == rev
        {
            return p.clone();
        }
        let mut list = fontworks_core::problems::check(&self.doc.read(cx).font);
        if matches!(self.doc.read(cx).font.source, fontworks_core::Source::Ufo(_)) {
            let compiled = self.compiled(cx);
            list.extend(compiled.problems.iter().filter(|p| p.error).map(|p| Problem {
                severity: Severity::Error,
                check: Check::Features,
                glyph: None,
                message: match p.line {
                    Some(l) => format!("line {l}: {}", p.message),
                    None => format!("kerning: {}", p.message),
                },
                detail: "Feature code that does not compile stops export.".into(),
                fix: None,
                at: None,
            }));
        }
        if let Some((_, other)) = &self.compared {
            list.extend(fontworks_core::compare::compare(&self.doc.read(cx).font, other));
        }
        if let Some(family) = &self.family {
            let fonts: Vec<&fontworks_core::Font> = self.masters.iter().map(|m| &m.read(cx).font).collect();
            list.extend(fontworks_core::family::check_compatibility(family, &fonts).into_iter().map(|b| Problem {
                severity: Severity::Error,
                check: Check::Masters,
                glyph: Some(b.glyph),
                message: format!("cannot interpolate: {}", b.reason),
                detail: "Masters must share contours, points and point types for the variable font to build.".into(),
                fix: None,
                at: None,
            }));
        }
        list.sort_by(|a, b| a.severity.cmp(&b.severity).then(a.check.cmp(&b.check)).then(a.glyph.cmp(&b.glyph)));
        let list = Rc::new(list);
        self.problems = Some((rev, list.clone()));
        list
    }

    fn visible_problems(&mut self, cx: &Context<Self>) -> Vec<Problem> {
        let check = self.check;
        self.all_problems(cx).iter().filter(|p| check.is_none_or(|c| p.check == c)).cloned().collect()
    }

    pub(super) fn problems_nav(&self, cx: &Context<Self>) -> impl IntoElement {
        let errors = self.problems.as_ref().map(|(_, p)| p.iter().filter(|p| p.severity == Severity::Error).count());
        nav("Problems", None, self.screen == Screen::Problems)
            .id("nav-problems")
            .children(errors.filter(|n| *n > 0).map(|n| div().text_color(theme::red()).child(n.to_string())))
            .on_click(cx.listener(|this, _, _, cx| this.go(Screen::Problems, cx)))
    }

    pub(super) fn problems_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let all = self.problems.as_ref().map(|(_, p)| p.clone()).unwrap_or_default();
        let count = |c: Option<Check>| all.iter().filter(|p| c.is_none_or(|c| p.check == c)).count();
        let entry = |label: &str, c: Option<Check>| {
            nav(label, Some(count(c)), self.check == c).id(SharedString::from(format!("check-{label}"))).on_click(cx.listener(move |this, _, _, cx| {
                this.check = c;
                this.problem = 0;
                cx.notify();
            }))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(group("Checks"))
            .child(entry("All", None))
            .children(Check::ALL.iter().map(|c| entry(c.label(), Some(*c))))
            .child(div().my(px(10.0)).border_t_1().border_color(theme::rule()))
            .child(group("Severity"))
            .children([Severity::Error, Severity::Warning, Severity::Note].map(|s| {
                div()
                    .flex()
                    .justify_between()
                    .px(px(16.0))
                    .py(px(4.0))
                    .child(div().flex().items_center().gap(px(8.0)).child(dot(s)).child(format!("{}s", s.label())))
                    .child(div().text_color(theme::lead()).child(all.iter().filter(|p| p.severity == s).count().to_string()))
            }))
            .into_any_element()
    }

    fn apply_fix(&mut self, p: &Problem, cx: &mut Context<Self>) {
        let (Some(fix), Some(name)) = (p.fix, p.glyph.clone()) else { return };
        self.doc.update(cx, |doc, cx| {
            if let Some(i) = doc.font.index_of(&name) {
                doc.edit(i, |g| fix.apply(g));
            }
            cx.notify();
        });
        self.message = Some((format!("{} in {name}", fix.label()), false));
    }

    pub(super) fn problems_screen(&mut self, cx: &Context<Self>) -> AnyElement {
        let list = self.visible_problems(cx);
        let sel = self.problem.min(list.len().saturating_sub(1));
        let header = |t: &str, w: Option<f32>| {
            let d = div().px(px(8.0)).py(px(5.0)).italic().text_color(theme::lead()).child(t.to_string());
            match w {
                Some(w) => d.w(px(w)).flex_none(),
                None => d.flex_1(),
            }
        };
        let rows = list.iter().take(400).enumerate().map(|(i, p)| {
            let fix = p.fix;
            let row = p.clone();
            div()
                .id(("problem", i))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(theme::rule())
                .when(i == sel, |d| d.bg(theme::faded(theme::blue(), 0.12)))
                .child(div().w(px(34.0)).flex_none().flex().justify_center().child(dot(p.severity)))
                .child(div().w(px(120.0)).flex_none().px(px(8.0)).py(px(4.0)).overflow_hidden().whitespace_nowrap().text_color(theme::ink()).child(p.glyph.clone().unwrap_or_else(|| "Font".into())))
                .child(div().flex_1().min_w_0().px(px(8.0)).overflow_hidden().whitespace_nowrap().text_color(theme::ink()).child(p.message.clone()))
                .child(div().w(px(90.0)).flex_none().px(px(8.0)).text_color(theme::lead()).child(p.check.label()))
                .child(
                    div()
                        .w(px(170.0))
                        .flex_none()
                        .px(px(8.0))
                        .text_color(theme::blue_ink())
                        .children(fix.map(|f| div().id(("fix", i)).underline().child(f.label()).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.apply_fix(&row, cx);
                            cx.notify();
                        })))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.problem = i;
                    cx.notify();
                }))
        });
        let table = div()
            .id("problems-table")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .border_b_1()
                    .border_color(theme::rule())
                    .child(header("", Some(34.0)))
                    .child(header("Glyph", Some(120.0)))
                    .child(header("Problem", None))
                    .child(header("Check", Some(90.0)))
                    .child(header("Fix", Some(170.0))),
            )
            .children(rows);

        let current = list.get(sel).cloned();
        let font = &self.doc.read(cx).font;
        let hero_glyph = current.as_ref().and_then(|p| p.glyph.as_ref()).and_then(|n| font.index_of(n));
        let outline = hero_glyph.map(|i| (font.outline(i), font.glyphs[i].advance as f32, font.metrics));
        let ring = current.as_ref().and_then(|p| p.at);
        let hero = canvas(|_, _, _| {}, move |b, _, window, _| {
            let Some((els, adv, m)) = &outline else { return };
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            let (top, bottom) = ((m.ascender + 80.0) as f32, (m.descender - 80.0) as f32);
            let scale = ((h - 40.0) / (top - bottom)).min((w - 40.0) / adv.max(m.units_per_em as f32 * 0.3));
            let left = b.origin.x + px((w - adv * scale) / 2.0);
            let base = b.origin.y + px(20.0 + top * scale);
            let map = |x: f64, y: f64| point(left + px(x as f32 * scale), base - px(y as f32 * scale));
            stroke(&[(point(b.origin.x, base), point(b.origin.x + b.size.width, base))], 1.0, theme::faded(theme::blue(), 0.9), window);
            fill(els, map, theme::ink(), window);
            if let Some((x, y)) = ring {
                let c = map(x, y);
                let r = Bounds::new(c - point(px(16.0), px(16.0)), size(px(32.0), px(32.0)));
                window.paint_quad(quad(r, px(16.0), theme::faded(theme::red(), 0.0), px(1.6), theme::red(), BorderStyle::default()));
            }
        })
        .size_full();
        let fix_button = current.as_ref().and_then(|p| p.fix.map(|f| (f, p.clone()))).map(|(f, p)| {
            div()
                .id("fix-current")
                .px(px(12.0))
                .py(px(5.0))
                .bg(theme::ink())
                .text_color(theme::sheet())
                .child(f.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.apply_fix(&p, cx);
                    cx.notify();
                }))
        });
        let open_button = hero_glyph.map(|i| {
            div()
                .id("open-problem")
                .px(px(12.0))
                .py(px(5.0))
                .border_1()
                .border_color(theme::graphite())
                .text_color(theme::ink())
                .child("Open in Drawing")
                .on_click(cx.listener(move |this, _, _, cx| this.open_glyph(i, cx)))
        });
        let inspector = div()
            .w(px(330.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::rule())
            .child(div().h(px(300.0)).border_b_1().border_color(theme::rule()).child(hero))
            .children(current.as_ref().map(|p| div().px(px(14.0)).py(px(12.0)).border_b_1().border_color(theme::rule()).text_color(theme::ink()).child(p.detail.clone())))
            .child(div().flex().gap(px(8.0)).px(px(14.0)).py(px(12.0)).children(fix_button).children(open_button))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .border_t_1()
                    .border_color(theme::graphite())
                    .child(cell("Glyph", current.as_ref().and_then(|p| p.glyph.clone()).unwrap_or_else(|| "Font".into()), false))
                    .child(cell("Check", current.as_ref().map_or("None", |p| p.check.label()), false))
                    .child(cell("Severity", current.as_ref().map_or("None", |p| p.severity.label()), false)),
            );
        div().size_full().flex().child(table).child(inspector).into_any_element()
    }
}
