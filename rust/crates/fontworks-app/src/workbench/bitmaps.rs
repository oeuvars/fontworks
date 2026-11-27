//! The Bitmaps screen: one glyph's pixels at a strike size, editable by
//! clicking, with the edits drawn in blue and samples at actual size.

use std::cell::Cell;
use std::rc::Rc;

use fontworks_core::bitmaps::{Bitmap, STRIKES, bitmap, edited_pixels, rasterize};
use gpui::{AnyElement, BorderStyle, Bounds, Context, Hsla, KeyDownEvent, Pixels, Point, canvas, div, point, prelude::*, px, quad, size};

use super::{Workbench, cell, group, nav};
use crate::canvas::{label, stroke};
use crate::theme;

/// Where the grid sits on screen: top-left, cell size, and the bitmap's
/// left column and top row in pixels.
type Geometry = Rc<Cell<(Point<Pixels>, f32, i32, i32)>>;

impl Workbench {
    pub(super) fn bitmaps_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let glyphs = self.doc.read(cx).font.glyphs.len();
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(group("Strikes"))
            .children(STRIKES.iter().map(|&p| {
                nav(&format!("{p} px"), Some(glyphs), self.ppem == p).id(("strike", p as usize)).on_click(cx.listener(move |this, _, _, cx| {
                    this.ppem = p;
                    cx.notify();
                }))
            }))
            .into_any_element()
    }

    /// Left and right step through glyphs.
    pub(super) fn bitmaps_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let n = self.doc.read(cx).font.glyphs.len();
        match e.keystroke.key.as_str() {
            "left" => self.selected = (self.selected + n - 1) % n,
            "right" => self.selected = (self.selected + 1) % n,
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn bitmaps_screen(&self, cx: &Context<Self>) -> AnyElement {
        let font = &self.doc.read(cx).font;
        let index = self.selected.min(font.glyphs.len().saturating_sub(1));
        let ppem = self.ppem;
        let (bm, stored) = bitmap(font, index, ppem);
        let fresh = rasterize(font, index, ppem);
        let edits = edited_pixels(font, index, ppem);
        let name = font.glyphs[index].name.clone();
        let scale = ppem as f32 / font.metrics.units_per_em;
        let (asc, desc, xh) = ((font.metrics.ascender * scale).round() as i32, (font.metrics.descender * scale).round() as i32, (font.metrics.x_height * scale).round() as i32);

        let geo: Geometry = Rc::new(Cell::new((point(px(0.0), px(0.0)), 1.0, 0, 0)));
        let paint_geo = geo.clone();
        let grid_bm = bm.clone();
        let grid = canvas(|_, _, _| {}, move |b, _, window, cx| {
            // The grid spans the advance and the vertical metrics, so empty
            // rows and columns around the ink are clickable too.
            let left = grid_bm.left.min(0);
            let right = (grid_bm.left + grid_bm.width() as i32).max(grid_bm.advance as i32);
            let top = grid_bm.top.max(asc);
            let bottom = (grid_bm.top - grid_bm.height() as i32).min(desc);
            let (cols, rows) = ((right - left).max(1), (top - bottom).max(1));
            let cell_px = ((f32::from(b.size.width) - 160.0) / cols as f32).min((f32::from(b.size.height) - 120.0) / rows as f32).clamp(4.0, 28.0);
            let origin = b.origin + point((b.size.width - px(cols as f32 * cell_px)) / 2.0, px(50.0));
            paint_geo.set((origin, cell_px, left, top));
            let at = |col: i32, row: i32| origin + point(px((col - left) as f32 * cell_px), px((top - row) as f32 * cell_px));
            let ink = |bm: &Bitmap, col: i32, row: i32| {
                let (c, r) = (col - bm.left, bm.top - 1 - row);
                c >= 0 && r >= 0 && bm.rows.get(r as usize).and_then(|l| l.get(c as usize)).copied().unwrap_or(false)
            };
            (bottom..top).for_each(|row| {
                (left..right).for_each(|col| {
                    let on = ink(&grid_bm, col, row);
                    let changed = on != ink(&fresh, col, row);
                    if on || changed {
                        let color: Hsla = match (on, changed) {
                            (true, false) => theme::ink().into(),
                            (true, true) => theme::blue_ink().into(),
                            _ => theme::faded(theme::blue(), 0.25),
                        };
                        let p = at(col, row + 1);
                        window.paint_quad(quad(Bounds::new(p, size(px(cell_px), px(cell_px))), px(0.0), color, px(0.0), color, BorderStyle::default()));
                    }
                });
            });
            let lines: Vec<_> = (left..=right)
                .map(|c| (at(c, top), at(c, bottom)))
                .chain((bottom..=top).map(|r| (at(left, r), at(right, r))))
                .collect();
            stroke(&lines, 0.7, theme::rule(), window);
            [(0, "baseline"), (xh, "x-height"), (asc, "ascender"), (desc, "descender")].iter().for_each(|(r, n)| {
                let y = at(left, *r).y;
                stroke(&[(point(origin.x - px(30.0), y), point(origin.x - px(6.0), y))], 1.0, theme::blue(), window);
                if *r == 0 {
                    stroke(&[(at(left, 0), at(right, 0))], 1.4, theme::blue(), window);
                }
                label(&format!("{r}").replace('-', "−"), point(origin.x - px(58.0), y - px(9.0)), 13.0, theme::blue_ink(), true, window, cx);
                label(n, point(at(right, 0).x + px(14.0), y - px(9.0)), 12.0, theme::lead(), false, window, cx);
            });
            let adv_y = at(left, bottom).y + px(28.0);
            stroke(&[(point(at(0, 0).x, adv_y), point(at(grid_bm.advance as i32, 0).x, adv_y))], 1.0, theme::blue(), window);
            label(&format!("{} px", grid_bm.advance), point((at(0, 0).x + at(grid_bm.advance as i32, 0).x) / 2.0 - px(14.0), adv_y - px(8.0)), 13.0, theme::blue_ink(), true, window, cx);
        })
        .size_full();
        let click_geo = geo.clone();
        let click_bm = bm.clone();
        let grid = div().flex_1().min_w_0().h_full().child(grid).on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
            let (origin, cell_px, left, top) = click_geo.get();
            let col = left + (f32::from(e.position.x - origin.x) / cell_px).floor() as i32;
            let row = top - 1 - (f32::from(e.position.y - origin.y) / cell_px).floor() as i32;
            let (c, r) = (col - click_bm.left, click_bm.top - 1 - row);
            let on = c >= 0 && r >= 0 && click_bm.rows.get(r as usize).and_then(|l| l.get(c as usize)).copied().unwrap_or(false);
            this.doc.update(cx, |doc, cx| {
                doc.set_pixel(index, ppem, col, row, !on);
                cx.notify();
            });
        }));

        // Actual size: a run of glyphs drawn pixel for pixel.
        let sample: Vec<(Bitmap, i32)> = "abcdefghijklmnop"
            .chars()
            .filter_map(|c| font.index_of_char(c))
            .map(|i| (bitmap(font, i, ppem).0, 0))
            .collect();
        let actual = canvas(|_, _, _| {}, move |b, _, window, _| {
            let base_y = b.origin.y + px(ppem as f32 + 4.0);
            sample.iter().fold(b.origin.x, |x, (g, _)| {
                g.rows.iter().enumerate().for_each(|(r, line)| {
                    line.iter().enumerate().filter(|(_, on)| **on).for_each(|(c, _)| {
                        let p = point(x + px((g.left + c as i32) as f32), base_y - px((g.top - r as i32) as f32));
                        window.paint_quad(quad(Bounds::new(p, size(px(1.0), px(1.0))), px(0.0), theme::ink(), px(0.0), theme::ink(), BorderStyle::default()));
                    });
                });
                x + px(g.advance as f32)
            });
        })
        .size_full();
        let regenerate = stored.then(|| {
            div()
                .id("regenerate")
                .mx(px(14.0))
                .my(px(10.0))
                .px(px(12.0))
                .py(px(5.0))
                .border_1()
                .border_color(theme::graphite())
                .text_color(theme::ink())
                .child("Regenerate from outline")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.doc.update(cx, |doc, cx| {
                        doc.regenerate_bitmap(index, ppem);
                        cx.notify();
                    });
                }))
        });
        let inspector = div()
            .w(px(330.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::rule())
            .child(div().px(px(14.0)).pt(px(12.0)).italic().text_color(theme::lead()).child("Actual size"))
            .child(div().h(px(ppem as f32 * 2.0 + 20.0)).px(px(14.0)).border_b_1().border_color(theme::rule()).child(actual))
            .child(
                div()
                    .flex()
                    .border_b_1()
                    .border_color(theme::rule())
                    .child(cell("Strike", format!("{ppem} px"), false))
                    .child(cell("Source", if stored { "Edited" } else { "Outline" }, false))
                    .child(cell("Edited pixels", edits.to_string(), edits > 0)),
            )
            .children(regenerate)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .border_t_1()
                    .border_color(theme::graphite())
                    .child(cell("Glyph", name, false))
                    .child(cell("Advance", format!("{} px", bm.advance), false))
                    .child(cell("Rows", bm.height().to_string(), false)),
            );
        div().size_full().flex().child(grid).child(inspector).into_any_element()
    }
}
