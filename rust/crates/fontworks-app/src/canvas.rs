//! The drawing sheet: one glyph with its metric lines, dimensions and points,
//! and the drawing tools that edit it. Every gesture is one undo step.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use fontworks_core::edit::{self, Selection};
use fontworks_core::{Document, Font, Format, Glyph, Metrics, PathEl};
use gpui::{
    App, Bounds, BorderStyle, Context, Entity, FillOptions, Font as UiFont, FontStyle, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, PathStyle, Pixels, Point, Render, SharedString, TextRun,
    Window, canvas, div, font, point, prelude::*, px, quad, size,
};

use crate::theme;

/// Pointer distance, in pixels, within which a click grabs a point.
const HIT_RADIUS: f32 = 9.0;
/// Drag distance, in pixels, before a pen click becomes a curve handle.
const HANDLE_THRESHOLD: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Pen,
    AddPoint,
    Rectangle,
    Ellipse,
    Measure,
}

impl Tool {
    pub const ALL: [Tool; 6] = [Tool::Select, Tool::Pen, Tool::AddPoint, Tool::Rectangle, Tool::Ellipse, Tool::Measure];

    fn key(self) -> &'static str {
        match self {
            Tool::Select => "v",
            Tool::Pen => "p",
            Tool::AddPoint => "a",
            Tool::Rectangle => "r",
            Tool::Ellipse => "e",
            Tool::Measure => "m",
        }
    }
}

/// What the pointer is doing between mouse down and mouse up.
#[derive(Clone, Copy, Debug)]
enum Gesture {
    Idle,
    /// Dragging the selection: `applied` is the whole-unit offset already moved.
    Move { origin: (f64, f64), applied: (f64, f64) },
    Marquee { from: Point<Pixels>, to: Point<Pixels>, additive: bool },
    Shape { from: (f64, f64), to: (f64, f64) },
    Measure { from: (f64, f64), to: (f64, f64) },
    Pen { at: (f64, f64), handle: Option<(f64, f64)> },
}

pub struct GlyphEditor {
    pub doc: Entity<Document>,
    pub index: usize,
    pub tool: Tool,
    pub selection: Selection,
    gesture: Gesture,
    /// The open contour the pen is adding to.
    pen_contour: Option<usize>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The background image decoded for drawing, by its PNG bytes.
    image_cache: Rc<std::cell::RefCell<Option<(Vec<u8>, std::sync::Arc<gpui::RenderImage>)>>>,
    /// The layer being edited (`public.background` or a named layer); every
    /// tool works on it, and the foreground is drawn grey behind. None edits
    /// the foreground.
    pub layer: Option<String>,
    /// Set from `FONTWORKS_TRACE`: log paint time and frame interval.
    trace: Option<Rc<Cell<Option<Instant>>>>,
}

/// Maps font units to window pixels for the current canvas bounds.
#[derive(Clone, Copy)]
struct View {
    scale: f64,
    origin: Point<Pixels>,
}

impl View {
    fn fit(bounds: Bounds<Pixels>, m: &Metrics, advance: f64) -> Self {
        let top = m.ascender + 40.0;
        let bottom = m.descender - 330.0;
        let pad = 22.0;
        let advance = advance.max(m.units_per_em * 0.3);
        let (w, h) = (f64::from(f32::from(bounds.size.width)), f64::from(f32::from(bounds.size.height)));
        let scale = ((h - pad * 2.0) / (top - bottom)).min((w - pad * 2.0) / (advance * 1.35));
        let left = f64::from(f32::from(bounds.origin.x)) + (w - advance * scale) / 2.0 - 60.0;
        let baseline = f64::from(f32::from(bounds.origin.y)) + (h - (top - bottom) * scale) / 2.0 + top * scale;
        View { scale, origin: point(px(left as f32), px(baseline as f32)) }
    }

    fn to_screen(&self, x: f64, y: f64) -> Point<Pixels> {
        point(self.origin.x + px((x * self.scale) as f32), self.origin.y - px((y * self.scale) as f32))
    }

    fn to_font(&self, p: Point<Pixels>) -> (f64, f64) {
        (f64::from(f32::from(p.x - self.origin.x)) / self.scale, f64::from(f32::from(self.origin.y - p.y)) / self.scale)
    }
}

/// Transient drawing laid over the glyph while a gesture runs.
#[derive(Clone, Copy)]
enum Overlay {
    None,
    Marquee(Point<Pixels>, Point<Pixels>),
    Rectangle((f64, f64), (f64, f64)),
    Ellipse((f64, f64), (f64, f64)),
    Measure((f64, f64), (f64, f64)),
    Pen((f64, f64), Option<(f64, f64)>),
}

impl GlyphEditor {
    pub fn new(doc: Entity<Document>, index: usize, cx: &mut Context<Self>) -> Self {
        cx.observe(&doc, |_, _, cx| cx.notify()).detach();
        let trace = std::env::var_os("FONTWORKS_TRACE").map(|_| Rc::new(Cell::new(None)));
        GlyphEditor {
            doc,
            index,
            tool: Tool::Select,
            selection: Selection::new(),
            gesture: Gesture::Idle,
            pen_contour: None,
            bounds: Rc::new(Cell::new(Bounds::default())),
            image_cache: Default::default(),
            layer: None,
            trace,
        }
    }

    pub fn show(&mut self, index: usize) {
        if self.index != index {
            self.index = index;
            self.reset();
        }
    }

    /// Drops selection and any half-finished pen contour, for undo and glyph switches.
    pub fn reset(&mut self) {
        self.selection.clear();
        self.pen_contour = None;
        self.gesture = Gesture::Idle;
    }

    pub fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.tool = tool;
        self.pen_contour = None;
        cx.notify();
    }

    fn view(&self, cx: &App) -> View {
        let font = &self.doc.read(cx).font;
        View::fit(self.bounds.get(), &font.metrics, font.glyphs[self.index].advance)
    }

    fn quadratic(&self, cx: &App) -> bool {
        let font = &self.doc.read(cx).font;
        font.format == Format::TrueType || edit::is_quadratic(&font.glyphs[self.index])
    }

    fn hit(&self, position: Point<Pixels>, cx: &App) -> Option<(usize, usize)> {
        let view = self.view(cx);
        self.shown(cx)
            .contours
            .iter()
            .enumerate()
            .flat_map(|(ci, c)| c.points.iter().enumerate().map(move |(pi, p)| (ci, pi, *p)))
            .map(|(ci, pi, p)| {
                let s = view.to_screen(p.x, p.y);
                (ci, pi, f32::from(s.x - position.x).hypot(f32::from(s.y - position.y)))
            })
            .filter(|(_, _, d)| *d <= HIT_RADIUS)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(ci, pi, _)| (ci, pi))
    }

    /// The glyph as the tools see it: with the edited layer swapped in.
    fn shown(&self, cx: &App) -> Glyph {
        swap_layers(self.doc.read(cx).font.glyphs[self.index].clone(), self.layer.as_deref())
    }

    /// Runs one undoable edit of the current glyph.
    fn edit<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Glyph) -> R) -> R {
        let (index, layer) = (self.index, self.layer.clone());
        self.doc.update(cx, |doc, cx| {
            doc.begin(index);
            let r = on_layer(doc.glyph_mut(index), layer.as_deref(), f);
            doc.end();
            cx.notify();
            r
        })
    }

    /// The pen's contour, if it still exists and is still open.
    fn live_pen_contour(&self, cx: &App) -> Option<usize> {
        let g = &self.shown(cx);
        self.pen_contour.filter(|&c| g.contours.get(c).is_some_and(|k| !k.is_closed()))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let view = self.view(cx);
        let at = view.to_font(event.position);
        let shift = event.modifiers.shift;
        match self.tool {
            Tool::Select => match self.hit(event.position, cx) {
                Some(hit) if event.click_count >= 2 => {
                    let sel = Selection::from([hit]);
                    self.edit(cx, |g| edit::toggle_smooth(g, &sel));
                }
                Some(hit) => {
                    if shift {
                        if !self.selection.remove(&hit) {
                            self.selection.insert(hit);
                        }
                    } else if !self.selection.contains(&hit) {
                        self.selection = Selection::from([hit]);
                    }
                    let index = self.index;
                    self.doc.update(cx, |doc, _| doc.begin(index));
                    self.gesture = Gesture::Move { origin: at, applied: (0.0, 0.0) };
                }
                None => {
                    if !shift {
                        self.selection.clear();
                    }
                    self.gesture = Gesture::Marquee { from: event.position, to: event.position, additive: shift };
                }
            },
            Tool::Pen => {
                let open = self.live_pen_contour(cx);
                let first = open.and_then(|c| {
                    let shown = self.shown(cx);
                    let k = &shown.contours[c];
                    (k.points.iter().filter(|p| p.on_curve()).count() >= 2).then(|| (c, k.points[0]))
                });
                // Clicking the first point closes the contour.
                if let Some((c, p0)) = first.filter(|(_, p0)| {
                    let s = view.to_screen(p0.x, p0.y);
                    f32::from(s.x - event.position.x).hypot(f32::from(s.y - event.position.y)) <= HIT_RADIUS
                }) {
                    let quad = self.quadratic(cx);
                    self.edit(cx, |g| {
                        edit::pen_add(g, Some(c), (p0.x, p0.y), None, quad);
                        edit::pen_close(g, c);
                    });
                    self.selection = Selection::from([(c, 0)]);
                    self.pen_contour = None;
                } else {
                    self.gesture = Gesture::Pen { at, handle: None };
                }
            }
            Tool::AddPoint => {
                let tolerance = f64::from(HIT_RADIUS) / view.scale;
                let g = &self.shown(cx);
                if let Some((ci, seg, t)) = edit::nearest_segment(g, at.0, at.1, tolerance) {
                    let added = self.edit(cx, |g| edit::insert_point(g, ci, seg, t));
                    self.selection = added.map(|p| Selection::from([(ci, p)])).unwrap_or_default();
                }
            }
            Tool::Rectangle | Tool::Ellipse => self.gesture = Gesture::Shape { from: at, to: at },
            Tool::Measure => self.gesture = Gesture::Measure { from: at, to: at },
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let view = self.view(cx);
        let at = view.to_font(event.position);
        self.gesture = match self.gesture {
            Gesture::Move { origin, applied } => {
                let total = ((at.0 - origin.0).round(), (at.1 - origin.1).round());
                let (dx, dy) = (total.0 - applied.0, total.1 - applied.1);
                if dx != 0.0 || dy != 0.0 {
                    let (index, sel, layer) = (self.index, self.selection.clone(), self.layer.clone());
                    self.doc.update(cx, |doc, cx| {
                        on_layer(doc.glyph_mut(index), layer.as_deref(), |g| edit::move_points(g, &sel, dx, dy));
                        cx.notify();
                    });
                }
                Gesture::Move { origin, applied: total }
            }
            Gesture::Marquee { from, additive, .. } => Gesture::Marquee { from, to: event.position, additive },
            Gesture::Shape { from, .. } => Gesture::Shape { from, to: at },
            Gesture::Measure { from, .. } => Gesture::Measure { from, to: at },
            Gesture::Pen { at: p, .. } => {
                let (hx, hy) = (at.0 - p.0, at.1 - p.1);
                let far = hx.hypot(hy) * view.scale > f64::from(HANDLE_THRESHOLD);
                Gesture::Pen { at: p, handle: far.then_some((hx, hy)) }
            }
            Gesture::Idle => Gesture::Idle,
        };
        cx.notify();
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let gesture = std::mem::replace(&mut self.gesture, Gesture::Idle);
        let view = self.view(cx);
        match gesture {
            Gesture::Move { .. } => self.doc.update(cx, |doc, _| doc.end()),
            Gesture::Marquee { from, to, additive } => {
                let (a, b) = (view.to_font(from), view.to_font(to));
                let (x0, x1, y0, y1) = (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
                let g = &self.shown(cx);
                let inside: Selection = g
                    .contours
                    .iter()
                    .enumerate()
                    .flat_map(|(ci, c)| c.points.iter().enumerate().map(move |(pi, p)| (ci, pi, *p)))
                    .filter(|(_, _, p)| (x0..=x1).contains(&p.x) && (y0..=y1).contains(&p.y))
                    .map(|(ci, pi, _)| (ci, pi))
                    .collect();
                if !additive {
                    self.selection.clear();
                }
                self.selection.extend(inside);
            }
            Gesture::Shape { from, to } if (to.0 - from.0).abs() * view.scale > 2.0 && (to.1 - from.1).abs() * view.scale > 2.0 => {
                let (quad, tool) = (self.quadratic(cx), self.tool);
                self.edit(cx, |g| match tool {
                    Tool::Ellipse => edit::add_ellipse(g, from, to, quad),
                    _ => edit::add_rectangle(g, from, to, quad),
                });
            }
            Gesture::Pen { at, handle } => {
                let (open, quad) = (self.live_pen_contour(cx), self.quadratic(cx));
                let (ci, pi) = self.edit(cx, |g| edit::pen_add(g, open, at, handle, quad));
                self.pen_contour = Some(ci);
                self.selection = Selection::from([(ci, pi)]);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Tool letters, arrows to nudge (shift ×10, cmd ×100), delete, escape,
    /// and `c` to turn points between smooth and corner.
    pub fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let k = &event.keystroke;
        let m = k.modifiers;
        let prefs = crate::prefs::get();
        let step = if m.platform { 100.0 } else if m.shift { prefs.shift_step } else { prefs.step };
        let nudge = match k.key.as_str() {
            "left" => Some((-step, 0.0)),
            "right" => Some((step, 0.0)),
            "up" => Some((0.0, step)),
            "down" => Some((0.0, -step)),
            _ => None,
        };
        if let Some((dx, dy)) = nudge {
            if !self.selection.is_empty() {
                let sel = self.selection.clone();
                self.edit(cx, |g| edit::move_points(g, &sel, dx, dy));
            }
            return true;
        }
        if m.platform || m.control || m.alt {
            return false;
        }
        match k.key.as_str() {
            "backspace" | "delete" => {
                let sel = std::mem::take(&mut self.selection);
                if !sel.is_empty() {
                    self.edit(cx, |g| edit::delete_points(g, &sel));
                }
                self.pen_contour = None;
            }
            "escape" => {
                self.pen_contour = None;
                self.selection.clear();
            }
            "c" => {
                let sel = self.selection.clone();
                self.edit(cx, |g| edit::toggle_smooth(g, &sel));
            }
            key => match Tool::ALL.iter().find(|t| t.key() == key) {
                Some(&t) => self.set_tool(t, cx),
                None => return false,
            },
        }
        cx.notify();
        true
    }

    fn overlay(&self) -> Overlay {
        match self.gesture {
            Gesture::Marquee { from, to, .. } => Overlay::Marquee(from, to),
            Gesture::Shape { from, to } if self.tool == Tool::Ellipse => Overlay::Ellipse(from, to),
            Gesture::Shape { from, to } => Overlay::Rectangle(from, to),
            Gesture::Measure { from, to } => Overlay::Measure(from, to),
            Gesture::Pen { at, handle } => Overlay::Pen(at, handle),
            _ => Overlay::None,
        }
    }
}

impl Render for GlyphEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let doc = self.doc.clone();
        let index = self.index;
        let layer = self.layer.clone();
        let selection = self.selection.clone();
        let overlay = self.overlay();
        let bounds_cell = self.bounds.clone();
        let trace = self.trace.clone();
        let image_cache = self.image_cache.clone();
        let tools = div()
            .absolute()
            .left(px(14.0))
            .top(px(14.0))
            .flex()
            .flex_col()
            .border_1()
            .border_color(theme::graphite())
            .bg(theme::sheet())
            .children(Tool::ALL.iter().enumerate().map(|(i, &t)| {
                let on = self.tool == t;
                div()
                    .id(("tool", i))
                    .w(px(34.0))
                    .h(px(32.0))
                    .when(i > 0, |d| d.border_t_1().border_color(if i == 3 || i == 5 { theme::graphite() } else { theme::rule() }))
                    .when(on, |d| d.bg(theme::ink()))
                    .child(canvas(|_, _, _| {}, move |b, _, window, _| tool_icon(t, b, on, window)).size_full())
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_tool(t, cx);
                    }))
            }));
        div()
            .size_full()
            .relative()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .child(
                canvas(
                    move |bounds, _, _| bounds_cell.set(bounds),
                    move |bounds, _, window, cx| {
                        let started = Instant::now();
                        let sheet = sheet_glyph(&doc.read(cx).font, index, layer.as_deref());
                        paint(bounds, &sheet, &selection, overlay, &image_cache, window, cx);
                        if let Some(last) = &trace {
                            let interval = last.get().map_or(0.0, |l| started.duration_since(l).as_secs_f64() * 1000.0);
                            last.set(Some(started));
                            eprintln!("frame paint_ms={:.2} interval_ms={interval:.2} points={}", started.elapsed().as_secs_f64() * 1000.0, sheet.glyph.point_count());
                        }
                    },
                )
                .size_full(),
            )
            .child(tools)
    }
}

/// Draws a tool's icon in its strip cell, 18 px, after the draft's SVGs.
fn tool_icon(tool: Tool, b: Bounds<Pixels>, on: bool, window: &mut Window) {
    let color: Hsla = if on { theme::sheet().into() } else { theme::graphite().into() };
    let o = b.origin + point((b.size.width - px(18.0)) / 2.0, (b.size.height - px(18.0)) / 2.0);
    let p = |x: f32, y: f32| o + point(px(x), px(y));
    let mut s = PathBuilder::stroke(px(1.4));
    match tool {
        Tool::Select => s.add_polygon(&[p(4., 2.), p(14., 9.), p(9., 10.), p(12., 15.), p(10., 16.), p(7., 11.), p(4., 14.)], true),
        Tool::Pen => {
            s.move_to(p(3., 15.));
            s.cubic_bezier_to(p(15., 3.), p(6., 6.), p(12., 6.));
        }
        Tool::AddPoint => {
            s.move_to(p(3., 14.));
            s.cubic_bezier_to(p(15., 14.), p(5., 7.), p(13., 7.));
            s.move_to(p(9., 4.));
            s.line_to(p(9., 8.));
        }
        Tool::Rectangle => s.add_polygon(&[p(3., 3.), p(15., 3.), p(15., 15.), p(3., 15.)], true),
        Tool::Ellipse => {
            s.move_to(p(15., 9.));
            s.arc_to(point(px(6.), px(6.)), px(0.), false, true, p(3., 9.));
            s.arc_to(point(px(6.), px(6.)), px(0.), false, true, p(15., 9.));
        }
        Tool::Measure => {
            s.move_to(p(2., 9.));
            s.line_to(p(16., 9.));
            s.move_to(p(9., 2.));
            s.line_to(p(9., 16.));
            s.move_to(p(5., 6.));
            s.line_to(p(2., 9.));
            s.line_to(p(5., 12.));
            s.move_to(p(13., 6.));
            s.line_to(p(16., 9.));
            s.line_to(p(13., 12.));
        }
    }
    if let Ok(path) = s.build() {
        window.paint_path(path, color);
    }
    if tool == Tool::Pen {
        [p(3., 15.), p(15., 3.)].iter().for_each(|c| {
            window.paint_quad(quad(Bounds::new(*c - point(px(1.6), px(1.6)), size(px(3.2), px(3.2))), px(1.6), color, px(0.), color, BorderStyle::default()));
        });
    }
}

/// Strokes a set of independent line segments.
pub fn stroke(points: &[(Point<Pixels>, Point<Pixels>)], width: f32, color: impl Into<Hsla>, window: &mut Window) {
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

/// Adds font-unit path elements to a builder through `map`.
pub fn trace(b: &mut PathBuilder, els: &[PathEl], map: impl Fn(f64, f64) -> Point<Pixels>) {
    els.iter().for_each(|el| match *el {
        PathEl::MoveTo(x, y) => b.move_to(map(x, y)),
        PathEl::LineTo(x, y) => b.line_to(map(x, y)),
        PathEl::QuadTo(cx_, cy, x, y) => b.curve_to(map(x, y), map(cx_, cy)),
        PathEl::CubicTo(ax, ay, bx, by, x, y) => b.cubic_bezier_to(map(x, y), map(ax, ay), map(bx, by)),
        PathEl::Close => b.close(),
    });
}

/// Fills an outline with non-zero winding, so counters stay open the way
/// the rasterizer will draw them.
pub fn fill(els: &[PathEl], map: impl Fn(f64, f64) -> Point<Pixels>, color: impl Into<Hsla>, window: &mut Window) {
    if els.is_empty() {
        return;
    }
    let mut b = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions::non_zero()));
    trace(&mut b, els, map);
    if let Ok(path) = b.build() {
        window.paint_path(path, color.into());
    }
}

pub fn label(text: &str, at: Point<Pixels>, size_px: f32, color: impl Into<Hsla>, italic: bool, window: &mut Window, cx: &mut App) -> Pixels {
    let run = TextRun {
        len: text.len(),
        font: UiFont { style: if italic { FontStyle::Italic } else { FontStyle::Normal }, ..font(theme::UI_FONT) },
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

/// What the sheet needs from the font for one glyph, copied out so painting
/// does not hold a borrow of the document.
struct SheetGlyph {
    metrics: Metrics,
    glyph: Glyph,
    components: Vec<PathEl>,
    bounds: Option<(f64, f64, f64, f64)>,
}

/// The glyph with `layer` as its outlines and the foreground as the grey
/// background.
fn swap_layers(mut g: Glyph, layer: Option<&str>) -> Glyph {
    if let Some(name) = layer {
        let shown = std::mem::take(g.layer_mut(name));
        g.background = std::mem::replace(&mut g.contours, shown);
    }
    g
}

/// Exchanges the foreground outlines with `layer`'s. A named layer left
/// empty is dropped from the glyph.
fn exchange(g: &mut Glyph, layer: &str) {
    let other = std::mem::take(g.layer_mut(layer));
    *g.layer_mut(layer) = std::mem::replace(&mut g.contours, other);
    if g.layers.get(layer).is_some_and(Vec::is_empty) {
        g.layers.remove(layer);
    }
}

/// Applies `f` to the layer being edited.
fn on_layer<R>(g: &mut Glyph, layer: Option<&str>, f: impl FnOnce(&mut Glyph) -> R) -> R {
    let Some(name) = layer else { return f(g) };
    exchange(g, name);
    let r = f(g);
    exchange(g, name);
    r
}

fn sheet_glyph(font: &Font, index: usize, layer: Option<&str>) -> SheetGlyph {
    SheetGlyph {
        metrics: font.metrics,
        glyph: swap_layers(font.glyphs[index].clone(), layer),
        components: font.component_outline(index),
        bounds: font.bounds(index),
    }
}

fn paint(bounds: Bounds<Pixels>, sg: &SheetGlyph, selection: &Selection, overlay: Overlay, image_cache: &std::cell::RefCell<Option<(Vec<u8>, std::sync::Arc<gpui::RenderImage>)>>, window: &mut Window, cx: &mut App) {
    let glyph = &sg.glyph;
    let m = sg.metrics;
    let view = View::fit(bounds, &m, glyph.advance);
    let left_edge = bounds.origin.x + px(60.0);
    let right_edge = bounds.origin.x + bounds.size.width;
    let lines = [(m.ascender, "ascender"), (m.cap_height, "cap height"), (m.x_height, "x-height"), (0.0, "baseline"), (m.descender, "descender")];

    // Metric lines and the ordinate chain measured from the baseline.
    lines.iter().for_each(|(v, _)| {
        let y = view.to_screen(0.0, *v).y;
        let alpha = if *v == 0.0 { 0.9 } else { 0.38 };
        stroke(&[(point(left_edge, y), point(right_edge, y))], 1.0, theme::faded(theme::blue(), alpha), window);
    });
    let (x_min, x_max) = sg.bounds.map_or((0.0, glyph.advance), |b| (b.0, b.2));
    let chain_x = view.to_screen(x_min.min(0.0), 0.0).x - px(150.0);
    stroke(
        &[(point(chain_x, view.to_screen(0.0, m.ascender).y), point(chain_x, view.to_screen(0.0, m.descender).y))],
        1.0,
        theme::blue(),
        window,
    );
    let fmt = |v: f64| format!("{}", v.round() as i32).replace('-', "−");
    lines.iter().for_each(|(v, name)| {
        let y = view.to_screen(0.0, *v).y;
        stroke(&[(point(chain_x - px(5.0), y), point(chain_x + px(5.0), y))], 1.0, theme::blue(), window);
        let value = fmt(*v);
        let w = value.chars().count() as f32 * 7.0;
        label(&value, point(chain_x - px(14.0 + w), y - px(9.0)), 13.0, theme::blue_ink(), true, window, cx);
        label(name, point(chain_x + px(12.0), y - px(22.0)), 12.0, theme::lead(), false, window, cx);
    });

    // Advance box extension lines and sidebearing dimensions.
    let desc_y = view.to_screen(0.0, m.descender).y;
    let ext: Vec<_> = [0.0, glyph.advance]
        .iter()
        .map(|x| {
            let p = view.to_screen(*x, m.ascender);
            (p, point(p.x, desc_y + px(92.0)))
        })
        .collect();
    stroke(&ext, 1.0, theme::faded(theme::blue(), 0.7), window);
    let sx = |x: f64| view.to_screen(x, 0.0).x;
    let adv = glyph.advance;
    let dims = crate::prefs::get().dimensions;
    if dims && sg.bounds.is_some() {
        hdim(sx(0.0), sx(x_min), desc_y + px(48.0), &fmt(x_min), theme::blue_ink(), window, cx);
        hdim(sx(x_min), sx(x_max), desc_y + px(48.0), &fmt(x_max - x_min), theme::lead(), window, cx);
        hdim(sx(x_max), sx(adv), desc_y + px(48.0), &fmt(adv - x_max), theme::blue_ink(), window, cx);
    }
    if dims {
        hdim(sx(0.0), sx(adv), desc_y + px(84.0), &fmt(adv), theme::blue_ink(), window, cx);
    }

    // The background image, faded, under everything else.
    if let Some(im) = &glyph.image {
        let mut cache = image_cache.borrow_mut();
        if cache.as_ref().is_none_or(|c| c.0 != im.png) {
            *cache = image::load_from_memory(&im.png).ok().map(|i| {
                let mut rgba = i.to_rgba8();
                // Only the ink shows: paper is transparent and dark pixels
                // are a faint grey (gpui wants premultiplied BGRA).
                rgba.pixels_mut().for_each(|p| {
                    let luma = (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000;
                    let a = (255 - luma) * p[3] as u32 / 255 * 90 / 255;
                    *p = image::Rgba([0, 0, 0, a as u8]);
                });
                (im.png.clone(), std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(rgba)])))
            });
        }
        if let Some((_, render)) = cache.as_ref() {
            let size = render.size(0);
            let (w, h) = (size.width.0 as f64, size.height.0 as f64);
            let t = im.transform;
            let (a, b) = (view.to_screen(t[4], t[5] + t[3] * h), view.to_screen(t[4] + t[0] * w, t[5]));
            let _ = window.paint_image(Bounds::from_corners(point(a.x.min(b.x), a.y.min(b.y)), point(a.x.max(b.x), a.y.max(b.y))), gpui::Corners::default(), render.clone(), 0, false);
        }
    }

    // PostScript stem hints: tinted bands edged in red, horizontal stems
    // across the sheet and vertical ones from ascender to descender. A
    // ghost hint (negative width) is its one edge.
    let band = |x0: Pixels, y0: Pixels, x1: Pixels, y1: Pixels, window: &mut Window| {
        window.paint_quad(gpui::fill(Bounds::from_corners(point(x0.min(x1), y0.min(y1)), point(x0.max(x1), y0.max(y1))), theme::faded(theme::red(), 0.07)));
    };
    let (asc_y, dsc_y) = (view.to_screen(0.0, m.ascender).y, view.to_screen(0.0, m.descender).y);
    glyph.stems.h.iter().for_each(|&(at, w)| {
        let (y0, y1) = (view.to_screen(0.0, at).y, view.to_screen(0.0, at + w.max(0.0)).y);
        if w > 0.0 {
            band(left_edge, y0, right_edge, y1, window);
        }
        let edges: Vec<_> = [y0, y1].iter().take(if w > 0.0 { 2 } else { 1 }).map(|&y| (point(left_edge, y), point(right_edge, y))).collect();
        stroke(&edges, 1.0, theme::faded(theme::red(), 0.4), window);
    });
    glyph.stems.v.iter().for_each(|&(at, w)| {
        let (x0, x1) = (view.to_screen(at, 0.0).x, view.to_screen(at + w.max(0.0), 0.0).x);
        if w > 0.0 {
            band(x0, asc_y, x1, dsc_y, window);
        }
        let edges: Vec<_> = [x0, x1].iter().take(if w > 0.0 { 2 } else { 1 }).map(|&x| (point(x, asc_y), point(x, dsc_y))).collect();
        stroke(&edges, 1.0, theme::faded(theme::red(), 0.4), window);
    });

    // The background layer: a grey outline to trace over.
    let back: Vec<PathEl> = glyph.background.iter().flat_map(|c| c.path()).collect();
    if !back.is_empty() {
        let mut b = PathBuilder::stroke(px(1.0));
        trace(&mut b, &back, |x, y| view.to_screen(x, y));
        if let Ok(path) = b.build() {
            window.paint_path(path, theme::faded(theme::lead(), 0.6));
        }
        fill(&back, |x, y| view.to_screen(x, y), theme::faded(theme::lead(), 0.08), window);
    }

    // Components are references: drawn solid in lead, not editable here.
    fill(&sg.components, |x, y| view.to_screen(x, y), theme::faded(theme::lead(), 0.55), window);

    // Outline: a light tint fill under a black stroke.
    let els: Vec<PathEl> = glyph.contours.iter().flat_map(|c| c.path()).collect();
    fill(&els, |x, y| view.to_screen(x, y), theme::faded(theme::ink(), 0.06), window);
    if !els.is_empty() {
        let mut b = PathBuilder::stroke(px(1.4));
        trace(&mut b, &els, |x, y| view.to_screen(x, y));
        if let Ok(path) = b.build() {
            window.paint_path(path, theme::ink());
        }
    }

    // Anchors: a red cross with its name; marks' `_name` anchors too.
    glyph.anchors.iter().for_each(|a| {
        let s = view.to_screen(a.x, a.y);
        let arm = px(6.0);
        stroke(&[(point(s.x - arm, s.y), point(s.x + arm, s.y)), (point(s.x, s.y - arm), point(s.x, s.y + arm))], 1.4, theme::red(), window);
        label(&a.name, point(s.x + px(8.0), s.y - px(18.0)), 11.0, theme::red(), false, window, cx);
    });

    // Handles from each control point to its on-curve neighbours.
    let handles: Vec<_> = glyph
        .contours
        .iter()
        .flat_map(|c| {
            let n = c.points.len();
            (0..n).filter(|&i| !c.points[i].on_curve()).flat_map(move |i| {
                [c.points[(i + n - 1) % n], c.points[(i + 1) % n]]
                    .into_iter()
                    .filter(|q| q.on_curve())
                    .map(move |q| (view.to_screen(c.points[i].x, c.points[i].y), view.to_screen(q.x, q.y)))
            })
        })
        .collect();
    stroke(&handles, 1.0, theme::blue(), window);

    // Points: squares for corners, circles for smooth points, dots for controls.
    glyph.contours.iter().enumerate().for_each(|(ci, c)| {
        c.points.iter().enumerate().for_each(|(pi, p)| {
            let s = view.to_screen(p.x, p.y);
            let is_sel = selection.contains(&(ci, pi));
            let (r, radius, fill, border, border_w) = if !p.on_curve() {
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

    // Start-point arrows: a small triangle beside each contour's first
    // on-curve point, pointing the way the contour runs.
    glyph.contours.iter().for_each(|c| {
        let Some(i) = c.points.iter().position(|p| p.on_curve()) else { return };
        let n = c.points.len();
        let (p, q) = (c.points[i], c.points[(i + 1) % n]);
        let (dx, dy) = (q.x - p.x, -(q.y - p.y));
        let len = dx.hypot(dy);
        if n < 2 || len == 0.0 {
            return;
        }
        let (ux, uy) = ((dx / len) as f32, (dy / len) as f32);
        let s = view.to_screen(p.x, p.y);
        let base = s + point(px(ux * 9.0), px(uy * 9.0));
        let tip = base + point(px(ux * 7.0), px(uy * 7.0));
        let mut b = PathBuilder::fill();
        b.add_polygon(&[tip, base + point(px(-uy * 3.0), px(ux * 3.0)), base + point(px(uy * 3.0), px(-ux * 3.0))], true);
        if let Ok(path) = b.build() {
            window.paint_path(path, theme::ink());
        }
    });

    // Leader callout: coordinates for one point, a count for several.
    let valid: Vec<(usize, usize)> = selection.iter().copied().filter(|(ci, pi)| glyph.contours.get(*ci).is_some_and(|c| *pi < c.points.len())).collect();
    if let Some(&(ci, pi)) = valid.first() {
        let c = &glyph.contours[ci];
        let p = c.points[pi];
        let s = view.to_screen(p.x, p.y);
        let corner = point(s.x + px(110.0), s.y - px(110.0));
        stroke(&[(point(s.x + px(5.0), s.y - px(5.0)), corner), (corner, corner + point(px(170.0), px(0.0)))], 1.0, theme::blue_ink(), window);
        let kind = if !p.on_curve() { "control" } else if c.is_smooth(pi) { "smooth" } else { "corner" };
        let text = format!("x {}  y {}  {}", p.x.round() as i32, p.y.round() as i32, kind).replace('-', "−");
        label(&text, corner + point(px(6.0), px(-22.0)), 13.0, theme::blue_ink(), true, window, cx);
        if valid.len() > 1 {
            label(&format!("{} points", valid.len()), corner + point(px(6.0), px(4.0)), 12.0, theme::lead(), false, window, cx);
        }
    }

    paint_overlay(&view, overlay, window, cx);
}

fn paint_overlay(view: &View, overlay: Overlay, window: &mut Window, cx: &mut App) {
    let box_edges = |a: Point<Pixels>, b: Point<Pixels>| {
        let (x0, x1, y0, y1) = (a.x.min(b.x), a.x.max(b.x), a.y.min(b.y), a.y.max(b.y));
        [(point(x0, y0), point(x1, y0)), (point(x1, y0), point(x1, y1)), (point(x1, y1), point(x0, y1)), (point(x0, y1), point(x0, y0))]
    };
    match overlay {
        Overlay::None => {}
        Overlay::Marquee(a, b) => {
            let r = Bounds::from_corners(point(a.x.min(b.x), a.y.min(b.y)), point(a.x.max(b.x), a.y.max(b.y)));
            window.paint_quad(quad(r, px(0.0), theme::faded(theme::blue(), 0.12), px(1.0), theme::blue_ink(), BorderStyle::Dashed));
        }
        Overlay::Rectangle(a, b) => stroke(&box_edges(view.to_screen(a.0, a.1), view.to_screen(b.0, b.1)), 1.0, theme::blue_ink(), window),
        Overlay::Ellipse(a, b) => {
            let mut g = Glyph::default();
            edit::add_ellipse(&mut g, a, b, false);
            let els: Vec<PathEl> = g.contours.iter().flat_map(|c| c.path()).collect();
            let mut pb = PathBuilder::stroke(px(1.0));
            trace(&mut pb, &els, |x, y| view.to_screen(x, y));
            if let Ok(path) = pb.build() {
                window.paint_path(path, theme::blue_ink());
            }
        }
        Overlay::Measure(a, b) => {
            let (sa, sb) = (view.to_screen(a.0, a.1), view.to_screen(b.0, b.1));
            stroke(&[(sa, sb)], 1.0, theme::blue_ink(), window);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let text = format!("{}  ({}, {})  {:.1}°", dx.hypot(dy).round() as i32, dx.round() as i32, dy.round() as i32, dy.atan2(dx).to_degrees()).replace('-', "−");
            label(&text, sb + point(px(10.0), px(-22.0)), 13.0, theme::blue_ink(), true, window, cx);
        }
        Overlay::Pen(at, handle) => {
            let s = view.to_screen(at.0, at.1);
            if let Some((hx, hy)) = handle {
                let (o, i) = (view.to_screen(at.0 + hx, at.1 + hy), view.to_screen(at.0 - hx, at.1 - hy));
                stroke(&[(i, o)], 1.0, theme::blue(), window);
            }
            window.paint_quad(quad(Bounds::new(s - point(px(4.0), px(4.0)), size(px(8.0), px(8.0))), px(4.0), theme::blue_ink(), px(0.0), theme::blue_ink(), BorderStyle::default()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_round_trips_and_fits_the_advance() {
        let font = fontworks_core::open("/System/Library/Fonts/Supplemental/Georgia.ttf").expect("Georgia ships with macOS");
        let a = font.glyph("a").unwrap();
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0)));
        let view = View::fit(bounds, &font.metrics, a.advance);
        let (x, y) = view.to_font(view.to_screen(512.0, -100.0));
        assert!((x - 512.0).abs() < 0.01 && (y + 100.0).abs() < 0.01);
        let right = view.to_screen(a.advance, 0.0);
        assert!(right.x < bounds.size.width && view.to_screen(0.0, 0.0).x > px(0.0));
    }
}
