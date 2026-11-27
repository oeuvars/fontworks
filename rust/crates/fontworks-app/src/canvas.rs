//! The drawing sheet: one glyph with its metric lines, dimensions and points.
//! Points can be selected and dragged; the outline redraws from the model on
//! every frame.

use std::cell::Cell;
use std::rc::Rc;

use fontworks_core::{FontFile, Glyph, PathEl};
use gpui::{
    App, Bounds, BorderStyle, Context, FillOptions, Font, FontStyle, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, PathBuilder, PathStyle, Pixels, Point, Render, SharedString,
    TextRun, Window, canvas, div, font, point, prelude::*, px, quad, size,
};

use crate::theme;

/// Pointer distance, in pixels, within which a click grabs a point.
const HIT_RADIUS: f32 = 9.0;

pub struct GlyphEditor {
    pub font: FontFile,
    pub glyph: Glyph,
    pub selected: Option<(usize, usize)>,
    dragging: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

/// Maps font units to window pixels for the current canvas bounds.
#[derive(Clone, Copy)]
struct View {
    scale: f32,
    origin: Point<Pixels>,
}

impl View {
    fn fit(bounds: Bounds<Pixels>, font: &FontFile, glyph: &Glyph) -> Self {
        let m = font.metrics;
        let top = m.ascender as f32 + 40.0;
        let bottom = m.descender as f32 - 330.0;
        let pad = 22.0;
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let scale = ((h - pad * 2.0) / (top - bottom)).min((w - pad * 2.0) / (glyph.advance as f32 * 1.35));
        let left = f32::from(bounds.origin.x) + (w - glyph.advance as f32 * scale) / 2.0 - 60.0;
        let baseline = f32::from(bounds.origin.y) + (h - (top - bottom) * scale) / 2.0 + top * scale;
        View { scale, origin: point(px(left), px(baseline)) }
    }

    fn to_screen(&self, x: f32, y: f32) -> Point<Pixels> {
        point(self.origin.x + px(x * self.scale), self.origin.y - px(y * self.scale))
    }

    fn to_font(&self, p: Point<Pixels>) -> (f32, f32) {
        (f32::from(p.x - self.origin.x) / self.scale, f32::from(self.origin.y - p.y) / self.scale)
    }
}

impl GlyphEditor {
    pub fn new(font: FontFile, glyph: Glyph) -> Self {
        GlyphEditor { font, glyph, selected: None, dragging: false, bounds: Rc::new(Cell::new(Bounds::default())) }
    }

    fn hit(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let view = View::fit(self.bounds.get(), &self.font, &self.glyph);
        self.glyph
            .contours
            .iter()
            .enumerate()
            .flat_map(|(ci, c)| c.points.iter().enumerate().map(move |(pi, p)| (ci, pi, *p)))
            .map(|(ci, pi, p)| {
                let s = view.to_screen(p.x, p.y);
                let d = f32::from(s.x - position.x).hypot(f32::from(s.y - position.y));
                (ci, pi, d)
            })
            .filter(|(_, _, d)| *d <= HIT_RADIUS)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(ci, pi, _)| (ci, pi))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = self.hit(event.position);
        self.dragging = self.selected.is_some();
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((ci, pi)) = self.selected.filter(|_| self.dragging && event.pressed_button == Some(MouseButton::Left)) else {
            return;
        };
        let view = View::fit(self.bounds.get(), &self.font, &self.glyph);
        let (x, y) = view.to_font(event.position);
        let p = &mut self.glyph.contours[ci].points[pi];
        p.x = x.round();
        p.y = y.round();
        cx.notify();
    }
}

impl Render for GlyphEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font_file = self.font.clone();
        let glyph = self.glyph.clone();
        let selected = self.selected;
        let bounds_cell = self.bounds.clone();
        div()
            .size_full()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = false))
            .child(
                canvas(
                    move |bounds, _, _| bounds_cell.set(bounds),
                    move |bounds, _, window, cx| paint(bounds, &font_file, &glyph, selected, window, cx),
                )
                .size_full(),
            )
    }
}

fn stroke(points: &[(Point<Pixels>, Point<Pixels>)], width: f32, color: impl Into<Hsla>, window: &mut Window) {
    if points.is_empty() {
        return;
    }
    let mut b = PathBuilder::stroke(px(width));
    points.iter().for_each(|(a, z)| {
        b.move_to(*a);
        b.line_to(*z);
    });
    if let Ok(path) = b.build() {
        window.paint_path(path, color.into());
    }
}

fn label(text: &str, at: Point<Pixels>, size_px: f32, color: impl Into<Hsla>, italic: bool, window: &mut Window, cx: &mut App) -> Pixels {
    let run = TextRun {
        len: text.len(),
        font: Font { style: if italic { FontStyle::Italic } else { FontStyle::Normal }, ..font(theme::UI_FONT) },
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(SharedString::from(text.to_string()), px(size_px), &[run], None);
    let width = line.width;
    let _ = line.paint(at, px(size_px * 1.3), window, cx);
    width
}

/// Horizontal dimension line with arrowheads and a centred value.
fn hdim(x1: Pixels, x2: Pixels, y: Pixels, value: &str, value_color: impl Into<Hsla>, window: &mut Window, cx: &mut App) {
    stroke(&[(point(x1, y), point(x2, y))], 1.0, theme::blue(), window);
    [(x1, 1.0f32), (x2, -1.0)].iter().for_each(|(x, dir)| {
        let mut b = PathBuilder::fill();
        b.add_polygon(&[point(*x, y), point(*x + px(6.0 * dir), y - px(2.6)), point(*x + px(6.0 * dir), y + px(2.6))], true);
        if let Ok(path) = b.build() {
            window.paint_path(path, theme::blue());
        }
    });
    let text_w = value.len() as f32 * 7.0 + 8.0;
    let mid = (x1 + x2) / 2.0;
    window.paint_quad(quad(
        Bounds::new(point(mid - px(text_w / 2.0), y - px(8.0)), size(px(text_w), px(16.0))),
        px(0.0),
        theme::sheet(),
        px(0.0),
        theme::sheet(),
        BorderStyle::default(),
    ));
    label(value, point(mid - px(text_w / 2.0 - 4.0), y - px(9.0)), 13.0, value_color, true, window, cx);
}

fn paint(bounds: Bounds<Pixels>, font_file: &FontFile, glyph: &Glyph, selected: Option<(usize, usize)>, window: &mut Window, cx: &mut App) {
    let view = View::fit(bounds, font_file, glyph);
    let m = font_file.metrics;
    let left_edge = bounds.origin.x + px(60.0);
    let right_edge = bounds.origin.x + bounds.size.width;
    let lines = [
        (m.ascender, "ascender"),
        (m.cap_height, "cap height"),
        (m.x_height, "x-height"),
        (0, "baseline"),
        (m.descender, "descender"),
    ];

    // Metric lines and the ordinate chain measured from the baseline.
    lines.iter().for_each(|(v, _)| {
        let y = view.to_screen(0.0, *v as f32).y;
        let alpha = if *v == 0 { 0.9 } else { 0.38 };
        stroke(&[(point(left_edge, y), point(right_edge, y))], 1.0, theme::faded(theme::blue(), alpha), window);
    });
    let (x_min, x_max) = glyph.x_bounds().unwrap_or((0.0, glyph.advance as f32));
    let chain_x = view.to_screen(x_min, 0.0).x - px(150.0);
    stroke(
        &[(point(chain_x, view.to_screen(0.0, m.ascender as f32).y), point(chain_x, view.to_screen(0.0, m.descender as f32).y))],
        1.0,
        theme::blue(),
        window,
    );
    lines.iter().for_each(|(v, name)| {
        let y = view.to_screen(0.0, *v as f32).y;
        stroke(&[(point(chain_x - px(5.0), y), point(chain_x + px(5.0), y))], 1.0, theme::blue(), window);
        let value = v.to_string().replace('-', "−");
        let w = value.len() as f32 * 7.0;
        label(&value, point(chain_x - px(14.0 + w), y - px(9.0)), 13.0, theme::blue_ink(), true, window, cx);
        label(name, point(chain_x + px(12.0), y - px(22.0)), 12.0, theme::lead(), false, window, cx);
    });

    // Advance box extension lines and sidebearing dimensions.
    let desc_y = view.to_screen(0.0, m.descender as f32).y;
    let ext: Vec<_> = [0.0, glyph.advance as f32]
        .iter()
        .map(|x| {
            let p = view.to_screen(*x, m.ascender as f32);
            (p, point(p.x, desc_y + px(92.0)))
        })
        .collect();
    stroke(&ext, 1.0, theme::faded(theme::blue(), 0.7), window);
    let sx = |x: f32| view.to_screen(x, 0.0).x;
    let adv = glyph.advance as f32;
    let fmt = |v: f32| format!("{}", v.round() as i32).replace('-', "−");
    hdim(sx(0.0), sx(x_min), desc_y + px(48.0), &fmt(x_min), theme::blue_ink(), window, cx);
    hdim(sx(x_min), sx(x_max), desc_y + px(48.0), &fmt(x_max - x_min), theme::lead(), window, cx);
    hdim(sx(x_max), sx(adv), desc_y + px(48.0), &fmt(adv - x_max), theme::blue_ink(), window, cx);
    hdim(sx(0.0), sx(adv), desc_y + px(84.0), &fmt(adv), theme::blue_ink(), window, cx);

    // Outline: a light tint fill under a black stroke. Non-zero winding keeps
    // counters open the way the rasterizer will.
    let build = |mut b: PathBuilder| {
        glyph.contours.iter().flat_map(|c| c.path()).for_each(|el| match el {
            PathEl::MoveTo(x, y) => b.move_to(view.to_screen(x, y)),
            PathEl::LineTo(x, y) => b.line_to(view.to_screen(x, y)),
            PathEl::QuadTo(cx_, cy, x, y) => b.curve_to(view.to_screen(x, y), view.to_screen(cx_, cy)),
            PathEl::Close => b.close(),
        });
        b.build()
    };
    if let Ok(path) = build(PathBuilder::fill().with_style(PathStyle::Fill(FillOptions::non_zero()))) {
        window.paint_path(path, theme::faded(theme::ink(), 0.06));
    }
    if let Ok(path) = build(PathBuilder::stroke(px(1.4))) {
        window.paint_path(path, theme::ink());
    }

    // Handles from each off-curve point to its on-curve neighbours.
    let handles: Vec<_> = glyph
        .contours
        .iter()
        .flat_map(|c| {
            let n = c.points.len();
            (0..n).filter(|&i| !c.points[i].on_curve).flat_map(move |i| {
                [c.points[(i + n - 1) % n], c.points[(i + 1) % n]]
                    .into_iter()
                    .filter(|q| q.on_curve)
                    .map(move |q| (view.to_screen(c.points[i].x, c.points[i].y), view.to_screen(q.x, q.y)))
            })
        })
        .collect();
    stroke(&handles, 1.0, theme::blue(), window);

    // Points: squares for corners, circles for smooth points, dots for controls.
    glyph.contours.iter().enumerate().for_each(|(ci, c)| {
        c.points.iter().enumerate().for_each(|(pi, p)| {
            let s = view.to_screen(p.x, p.y);
            let is_sel = selected == Some((ci, pi));
            let (r, radius, fill, border, border_w) = if !p.on_curve {
                (2.4, 2.4, if is_sel { theme::blue_ink() } else { theme::blue() }, theme::blue(), 0.0)
            } else if c.is_smooth(pi) {
                (4.0, 4.0, if is_sel { theme::blue_ink() } else { theme::sheet() }, if is_sel { theme::blue_ink() } else { theme::ink() }, 1.4)
            } else {
                (3.8, 0.0, if is_sel { theme::blue_ink() } else { theme::sheet() }, if is_sel { theme::blue_ink() } else { theme::ink() }, 1.4)
            };
            window.paint_quad(quad(
                Bounds::new(point(s.x - px(r), s.y - px(r)), size(px(r * 2.0), px(r * 2.0))),
                px(radius),
                fill,
                px(border_w),
                border,
                BorderStyle::default(),
            ));
        });
    });

    // Leader callout for the selected point.
    if let Some((ci, pi)) = selected {
        let c = &glyph.contours[ci];
        let p = c.points[pi];
        let s = view.to_screen(p.x, p.y);
        let corner = point(s.x + px(110.0), s.y - px(110.0));
        stroke(
            &[(point(s.x + px(5.0), s.y - px(5.0)), corner), (corner, corner + point(px(170.0), px(0.0)))],
            1.0,
            theme::blue_ink(),
            window,
        );
        let kind = if !p.on_curve { "control" } else if c.is_smooth(pi) { "smooth" } else { "corner" };
        let text = format!("x {}  y {}  {}", p.x as i32, p.y as i32, kind).replace('-', "−");
        label(&text, corner + point(px(6.0), px(-22.0)), 13.0, theme::blue_ink(), true, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_round_trips_and_hit_finds_the_nearest_point() {
        let data = std::fs::read("/System/Library/Fonts/Supplemental/Georgia.ttf").expect("Georgia ships with macOS");
        let (font, glyph) = fontworks_core::load_glyph(&data, 'a').unwrap();
        let mut editor = GlyphEditor::new(font, glyph);
        editor.bounds.set(Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0))));

        let view = View::fit(editor.bounds.get(), &editor.font, &editor.glyph);
        let (x, y) = view.to_font(view.to_screen(512.0, -100.0));
        assert!((x - 512.0).abs() < 0.01 && (y + 100.0).abs() < 0.01);

        let target = editor.glyph.contours[1].points[3];
        let on_screen = view.to_screen(target.x, target.y);
        assert_eq!(editor.hit(on_screen + point(px(2.0), px(-2.0))), Some((1, 3)));
        assert_eq!(editor.hit(point(px(1.0), px(1.0))), None);
    }
}
