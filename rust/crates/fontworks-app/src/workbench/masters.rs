//! The Masters screen: an interpolated specimen at the selected instance,
//! the designspace with masters and instances, the instance list, and the
//! glyphs that cannot interpolate.

use fontworks_core::family::{Family, Location};
use fontworks_core::{Font, PathEl};
use gpui::{AnyElement, BorderStyle, Bounds, Context, Hsla, SharedString, canvas, div, point, prelude::*, px, quad, size};

use super::{Workbench, cell, group};
use crate::canvas::{fill, label, stroke};
use crate::theme;

/// Glyph outlines with advances, laid out left to right; `true` marks a
/// glyph that could not interpolate and is drawn from the default master.
type Run = Vec<(Vec<PathEl>, f32, bool)>;

fn interpolated_run(family: &Family, fonts: &[&Font], text: &str, loc: &Location) -> Run {
    let model = family.model();
    let base = fonts[family.default_master().unwrap_or(0)];
    text.chars()
        .filter_map(|c| base.index_of_char(c))
        .map(|i| {
            let name = &base.glyphs[i].name;
            match family.interpolate_outline(&model, fonts, name, loc) {
                Some((els, adv)) => (els, adv as f32, false),
                None => (base.outline(i), base.glyphs[i].advance as f32, true),
            }
        })
        .collect()
}

/// Paints a run at `em` pixels with its baseline `baseline` px from the top.
fn run_view(run: Run, em: f32, upm: f32, baseline: f32, color: Hsla) -> impl IntoElement {
    canvas(|_, _, _| {}, move |b, _, window, _| {
        let scale = em / upm;
        let base = b.origin.y + px(baseline);
        run.iter().fold(b.origin.x, |x, (els, adv, failed)| {
            let c: Hsla = if *failed { theme::red().into() } else { color };
            fill(els, |gx, gy| point(x + px(gx as f32 * scale), base - px(gy as f32 * scale)), c, window);
            x + px(adv * scale)
        });
    })
    .size_full()
}

impl Workbench {
    pub(super) fn masters_sidebar(&self, _: &Context<Self>) -> AnyElement {
        let axes = self.family.as_ref().map_or(Vec::new(), |f| f.axes.clone());
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(group("Axes"))
            .children(axes.into_iter().map(|a| {
                let (lo, hi) = (a.design_to_user(a.minimum).round() as i32, a.design_to_user(a.maximum).round() as i32);
                div()
                    .flex()
                    .gap(px(8.0))
                    .px(px(16.0))
                    .py(px(4.0))
                    .child(div().font_family("Menlo").text_size(px(12.0)).text_color(theme::ink()).child(a.tag))
                    .child(div().text_color(theme::graphite()).child(format!("{} {lo} to {hi}", a.name)))
            }))
            .into_any_element()
    }

    pub(super) fn masters_screen(&self, cx: &Context<Self>) -> AnyElement {
        let Some(family) = self.family.clone() else { return div().into_any_element() };
        let fonts: Vec<&Font> = self.masters.iter().map(|m| &m.read(cx).font).collect();
        let upm = fonts[0].info.units_per_em as f32;
        let instance = family.instances.get(self.instance).cloned();
        let loc = instance.as_ref().map_or_else(|| family.masters[family.default_master().unwrap_or(0)].location.clone(), |i| i.location.clone());
        let bad = fontworks_core::family::check_compatibility(&family, &fonts);
        let chosen = self.incompatible.clone().filter(|n| bad.iter().any(|b| &b.glyph == n)).or_else(|| bad.first().map(|b| b.glyph.clone()));
        let base = family.default_master().unwrap_or(0);

        // Specimen at the selected location.
        let specimen = interpolated_run(&family, &fonts, "Hamburgefonstiv", &loc);
        let top = div()
            .px(px(40.0))
            .pt(px(22.0))
            .border_b_1()
            .border_color(theme::rule())
            .child(div().italic().text_color(theme::lead()).child(format!("Interpolated at {}", family.describe(&loc))))
            .child(div().h(px(110.0)).child(run_view(specimen, 78.0, upm, 84.0, theme::ink().into())));

        // Designspace plot: first axis across, second up.
        let (ax, ay) = (family.axes.first().cloned(), family.axes.get(1).cloned());
        let points: Vec<(f32, f32, String, bool, bool)> = family
            .masters
            .iter()
            .map(|m| (m.location.clone(), m.name.clone(), true, false))
            .chain(family.instances.iter().enumerate().map(|(i, it)| (it.location.clone(), it.name.clone(), false, i == self.instance)))
            .map(|(l, n, master, on)| {
                let fx = ax.as_ref().map_or(0.5, |a| (l.get(&a.name).copied().unwrap_or(a.default) - a.minimum) / (a.maximum - a.minimum).max(1e-6));
                let fy = ay.as_ref().map_or(0.5, |a| (l.get(&a.name).copied().unwrap_or(a.default) - a.minimum) / (a.maximum - a.minimum).max(1e-6));
                (fx as f32, fy as f32, n, master, on)
            })
            .collect();
        let x_label = ax.as_ref().map(|a| a.tag.clone()).unwrap_or_default();
        let y_label = ay.as_ref().map(|a| a.tag.clone()).unwrap_or_default();
        let plot = canvas(|_, _, _| {}, move |b, _, window, cx| {
            let pad = 46.0;
            let (w, h) = (f32::from(b.size.width) - pad * 2.0, f32::from(b.size.height) - pad * 2.0);
            let at = |fx: f32, fy: f32| b.origin + point(px(pad + fx * w), px(pad + (1.0 - fy) * h));
            let corners = [at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)];
            stroke(&[(corners[0], corners[1]), (corners[1], corners[2]), (corners[2], corners[3]), (corners[3], corners[0])], 1.0, theme::faded(theme::blue(), 0.5), window);
            label(&x_label, at(1.0, 0.0) + point(px(8.0), px(-8.0)), 12.0, theme::lead(), true, window, cx);
            label(&y_label, at(0.0, 1.0) + point(px(-10.0), px(-24.0)), 12.0, theme::lead(), true, window, cx);
            points.iter().for_each(|(fx, fy, name, master, on)| {
                let p = at(*fx, *fy);
                if *master {
                    let r = Bounds::new(p - point(px(5.0), px(5.0)), size(px(10.0), px(10.0)));
                    window.paint_quad(quad(r, px(0.0), theme::sheet(), px(1.4), theme::ink(), BorderStyle::default()));
                    // Labels sit inside the plot so the right edge never clips them.
                    let dx = if *fx > 0.5 { -9.0 - name.chars().count() as f32 * 6.2 } else { 9.0 };
                    label(name, p + point(px(dx), px(4.0)), 12.0, theme::graphite(), false, window, cx);
                } else {
                    let color = if *on { theme::blue_ink() } else { theme::blue() };
                    let r = Bounds::new(p - point(px(3.5), px(3.5)), size(px(7.0), px(7.0)));
                    window.paint_quad(quad(r, px(3.5), color, px(0.0), color, BorderStyle::default()));
                    if *on {
                        label(name, p + point(px(9.0), px(-20.0)), 12.0, theme::blue_ink(), true, window, cx);
                    }
                }
            });
        })
        .size_full();

        // Instances with specimens.
        let header = |t: &str| div().px(px(8.0)).py(px(5.0)).italic().text_color(theme::lead()).child(t.to_string());
        let axes = family.axes.clone();
        let rows = family.instances.iter().enumerate().map(|(i, it)| {
            let run = interpolated_run(&family, &fonts, "Hamburg", &it.location);
            let on = i == self.instance;
            div()
                .id(("instance", i))
                .flex()
                .items_center()
                .h(px(40.0))
                .border_b_1()
                .border_color(theme::rule())
                .when(on, |d| d.bg(theme::faded(theme::blue(), 0.12)))
                .child(div().w(px(130.0)).px(px(8.0)).text_color(theme::ink()).child(it.name.clone()))
                .children(axes.iter().map(|a| div().w(px(60.0)).px(px(8.0)).child(format!("{}", a.design_to_user(it.location.get(&a.name).copied().unwrap_or(a.default)).round() as i32))))
                .child(div().flex_1().h_full().child(run_view(run, 26.0, upm, 29.0, theme::ink().into())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.instance = i;
                    cx.notify();
                }))
        });
        let table = div()
            .border_t_1()
            .border_color(theme::rule())
            .child(
                div()
                    .flex()
                    .border_b_1()
                    .border_color(theme::rule())
                    .child(div().w(px(130.0)).child(header("Instance")))
                    .children(family.axes.iter().map(|a| div().w(px(60.0)).child(header(&a.tag))))
                    .child(header("Specimen")),
            )
            .children(rows);

        // The chosen incompatible glyph in the default master and the master it fails in.
        let culprit = chosen.as_ref().and_then(|n| bad.iter().find(|b| &b.glyph == n)).map(|b| b.reason.clone()).unwrap_or_default();
        let other = family.masters.iter().position(|m| culprit.ends_with(&format!("in {}", m.name))).unwrap_or(base);
        let compare: Run = chosen
            .iter()
            .flat_map(|n| [base, other].map(|m| fonts[m].index_of(n).map(|i| (fonts[m].outline(i), fonts[m].glyphs[i].advance as f32, false))))
            .flatten()
            .collect();
        let caption = format!("Cannot interpolate, {} to {}", family.masters[base].name, family.masters[other].name);
        let list = div().flex().flex_col().children(bad.iter().take(12).map(|b| {
            let on = chosen.as_ref() == Some(&b.glyph);
            let name = b.glyph.clone();
            div()
                .id(SharedString::from(format!("bad-{}", b.glyph)))
                .flex()
                .gap(px(10.0))
                .px(px(8.0))
                .py(px(4.0))
                .border_b_1()
                .border_color(theme::rule())
                .when(on, |d| d.bg(theme::faded(theme::blue(), 0.12)))
                .child(div().w(px(90.0)).text_color(theme::ink()).overflow_hidden().child(b.glyph.clone()))
                .child(div().flex_1().text_color(theme::graphite()).child(b.reason.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.incompatible = Some(name.clone());
                    cx.notify();
                }))
        }));
        let open_name = chosen.clone();
        let action = chosen.as_ref().map(|n| {
            div()
                .id("open-incompatible")
                .mx(px(14.0))
                .my(px(10.0))
                .px(px(12.0))
                .py(px(5.0))
                .border_1()
                .border_color(theme::graphite())
                .text_color(theme::ink())
                .child(format!("Open {n} in {}", family.masters[other].name))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(n) = open_name.clone() else { return };
                    this.set_active(other, cx);
                    if let Some(i) = this.doc.read(cx).font.index_of(&n) {
                        this.open_glyph(i, cx);
                    }
                }))
        });
        let instance_name = instance.as_ref().map_or("None".to_string(), |i| i.name.clone());
        let inspector = div()
            .w(px(330.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::rule())
            .child(div().h(px(220.0)).border_b_1().border_color(theme::rule()).px(px(20.0)).child(run_view(compare, 120.0, upm, 160.0, theme::ink().into())))
            .child(div().px(px(14.0)).py(px(10.0)).italic().text_color(theme::lead()).child(if bad.is_empty() { "Every glyph interpolates".to_string() } else { caption }))
            .child(list)
            .children(action)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(theme::graphite())
                    .child(
                        div()
                            .flex()
                            .child(cell("Location", family.axes.iter().map(|a| format!("{}", a.design_to_user(loc.get(&a.name).copied().unwrap_or(a.default)).round() as i32)).collect::<Vec<_>>().join(", "), true))
                            .child(cell("Instance", instance_name, false))
                            .child(cell("Masters", family.masters.len().to_string(), false)),
                    )
                    .child(
                        div()
                            .flex()
                            .child(cell("Axes", family.axes.iter().map(|a| a.tag.clone()).collect::<Vec<_>>().join(", "), false))
                            .child(cell("Instances", family.instances.len().to_string(), false))
                            .child(cell("Incompatible", bad.len().to_string(), !bad.is_empty())),
                    ),
            );
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(top)
                    .child(div().h(px(250.0)).border_b_1().border_color(theme::rule()).child(plot))
                    .child(div().flex_1().min_h_0().px(px(24.0)).py(px(12.0)).child(table)),
            )
            .child(inspector)
            .into_any_element()
    }
}
