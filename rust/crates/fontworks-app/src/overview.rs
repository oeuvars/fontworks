//! The Glyphs screen: every glyph in category rows, drawn from the font's own
//! outlines, with an inspector for the selected glyph.
//!
//! Rows are packed to the window width and rendered through `uniform_list`, so
//! only visible rows are built; fonts with thousands of glyphs stay cheap.

use fontworks_core::{Category, Document, Font, Glyph, Metrics, PathEl};
use gpui::{
    App, BorderStyle, Bounds, Entity, Hsla, Pixels, Window, canvas, point, prelude::*, px, quad, size,
};

use crate::canvas::{fill, label, stroke};
use crate::theme;

/// Glyph body size in a cell, matching the draft's 52px specimen type.
pub const CELL_EM: f32 = 52.0;
pub const CELL_H: f32 = 72.0;
pub const ROW_H: f32 = 80.0;
/// Baseline offset from the top of a cell.
const BASELINE: f32 = 47.0;
pub const LABEL_W: f32 = 118.0;
const MIN_CELL_W: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Edited,
    Empty,
    Composite,
    Script(Script),
    /// A CID-keyed font's font dict (FontForge's subfont).
    FontDict(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Script {
    Latin,
    Greek,
    Cyrillic,
    Symbols,
}

impl Script {
    pub const ALL: [Script; 4] = [Script::Latin, Script::Cyrillic, Script::Greek, Script::Symbols];

    pub fn label(self) -> &'static str {
        match self {
            Script::Latin => "Latin",
            Script::Greek => "Greek",
            Script::Cyrillic => "Cyrillic",
            Script::Symbols => "Symbols",
        }
    }

    fn of(c: Category) -> Option<Script> {
        match c {
            Category::Uppercase | Category::Lowercase | Category::Accented => Some(Script::Latin),
            Category::Greek => Some(Script::Greek),
            Category::Cyrillic => Some(Script::Cyrillic),
            Category::Figures | Category::Punctuation | Category::Symbols => Some(Script::Symbols),
            Category::Unencoded => None,
        }
    }
}

pub fn is_empty(g: &Glyph) -> bool {
    g.contours.is_empty() && g.components.is_empty()
}

pub fn is_composite(g: &Glyph) -> bool {
    g.contours.is_empty() && !g.components.is_empty()
}

impl Filter {
    pub fn keeps(self, g: &Glyph) -> bool {
        match self {
            Filter::All => true,
            Filter::Edited => g.edited,
            Filter::Empty => is_empty(g),
            Filter::Composite => is_composite(g),
            Filter::Script(s) => Script::of(g.category()) == Some(s),
            Filter::FontDict(fd) => g.fd == Some(fd),
        }
    }

    pub fn count(self, font: &Font) -> usize {
        font.glyphs.iter().filter(|g| self.keeps(g)).count()
    }
}

/// One rendered line of cells; the first line of a category carries its label.
pub struct Line {
    pub label: Option<&'static str>,
    pub cells: Vec<(usize, f32)>,
}

pub fn cell_width(font: &Font, g: &Glyph) -> f32 {
    (g.advance as f32 * CELL_EM / font.metrics.units_per_em as f32).max(MIN_CELL_W) + 16.0
}

/// Groups glyphs by category, in glyph order, and wraps each group to `width`.
pub fn pack(font: &Font, filter: Filter, width: f32) -> Vec<Line> {
    let mut by_cat: Vec<(Category, Vec<usize>)> = Vec::new();
    font.glyphs.iter().enumerate().filter(|(_, g)| filter.keeps(g)).for_each(|(i, g)| {
        let c = g.category();
        match by_cat.iter_mut().find(|(k, _)| *k == c) {
            Some((_, v)) => v.push(i),
            None => by_cat.push((c, vec![i])),
        }
    });
    by_cat.sort_by_key(|(c, _)| *c);
    by_cat
        .into_iter()
        .flat_map(|(cat, glyphs)| {
            let mut lines: Vec<Line> = vec![Line { label: Some(cat.label()), cells: Vec::new() }];
            let mut used = 0.0;
            glyphs.into_iter().for_each(|i| {
                let w = cell_width(font, &font.glyphs[i]);
                if used + w > width && !lines.last().unwrap().cells.is_empty() {
                    lines.push(Line { label: None, cells: Vec::new() });
                    used = 0.0;
                }
                lines.last_mut().unwrap().cells.push((i, w));
                used += w;
            });
            lines
        })
        .collect()
}

/// Paints one overview cell: guide lines, the glyph, and its state marks.
pub fn cell(doc: Entity<Document>, index: usize, selected: bool) -> impl gpui::IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        let font = &doc.read(cx).font;
        let (metrics, glyph, outline) = (font.metrics, font.glyphs[index].clone(), font.outline(index));
        paint_cell(bounds, &metrics, &glyph, &outline, selected, window, cx)
    })
    .size_full()
}

fn paint_cell(bounds: Bounds<Pixels>, m: &Metrics, g: &Glyph, outline: &[PathEl], selected: bool, window: &mut Window, cx: &mut App) {
    let scale = CELL_EM / m.units_per_em as f32;
    let o = bounds.origin;
    let w = bounds.size.width;
    if let Some(m) = &g.mark {
        // UFO marks are "r,g,b,a" in 0..1; shown as a light tint.
        let v: Vec<f32> = m.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if v.len() >= 3 {
            let tint = gpui::Rgba { r: v[0], g: v[1], b: v[2], a: 0.18 };
            window.paint_quad(quad(bounds, px(0.0), tint, px(0.0), tint, BorderStyle::default()));
        }
    }
    if selected {
        window.paint_quad(quad(bounds, px(0.0), theme::faded(theme::blue(), 0.12), px(0.0), theme::sheet(), BorderStyle::default()));
    }
    let base_y = o.y + px(BASELINE);
    let xh_y = base_y - px(m.x_height as f32 * scale);
    stroke(&[(point(o.x, base_y), point(o.x + w, base_y))], 1.0, theme::blue(), window);
    stroke(&[(point(o.x, xh_y), point(o.x + w, xh_y))], 1.0, theme::faded(theme::blue(), 0.35), window);

    if is_empty(g) {
        let r = Bounds::new(point(o.x + px(6.0), o.y + px(10.0)), size(w - px(12.0), px(CELL_H - 35.0)));
        window.paint_quad(quad(r, px(0.0), theme::faded(theme::sheet(), 0.0), px(1.0), theme::rule(), BorderStyle::Dashed));
    } else {
        let left = o.x + (w - px(g.advance as f32 * scale)) / 2.0;
        let color: Hsla = if is_composite(g) { theme::lead().into() } else { theme::ink().into() };
        fill(outline, |x, y| point(left + px(x as f32 * scale), base_y - px(y as f32 * scale)), color, window);
    }

    if g.edited {
        let c = point(o.x + w / 2.0 - px(2.5), o.y);
        window.paint_quad(quad(Bounds::new(c, size(px(5.0), px(5.0))), px(2.5), theme::blue_ink(), px(0.0), theme::blue_ink(), BorderStyle::default()));
    }

    if selected {
        let (x0, y0, x1, y1) = (o.x, o.y, o.x + w, o.y + bounds.size.height);
        let k = px(9.0);
        let corners = [
            (point(x0, y0), point(x0 + k, y0)),
            (point(x0, y0), point(x0, y0 + k)),
            (point(x1, y0), point(x1 - k, y0)),
            (point(x1, y0), point(x1, y0 + k)),
            (point(x0, y1), point(x0 + k, y1)),
            (point(x0, y1), point(x0, y1 - k)),
            (point(x1, y1), point(x1 - k, y1)),
            (point(x1, y1), point(x1, y1 - k)),
        ];
        stroke(&corners, 1.5, theme::blue_ink(), window);
        let name_w = g.name.chars().count() as f32 * 5.4;
        label(&g.name, point(o.x + (w - px(name_w)) / 2.0, y1 - px(15.0)), 11.0, theme::blue_ink(), true, window, cx);
    }
}

/// The inspector's large specimen: metric lines across, glyph centred.
pub fn hero(doc: Entity<Document>, index: usize) -> impl gpui::IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        let font = &doc.read(cx).font;
        let m = font.metrics;
        let g = &font.glyphs[index];
        let (top, bottom, pad) = ((m.ascender + 140.0) as f32, (m.descender - 160.0) as f32, 28.0);
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let scale = ((h - pad * 2.0) / (top - bottom)).min((w - pad * 2.0) / (g.advance.max(m.units_per_em * 0.3) as f32 * 1.35));
        let left = bounds.origin.x + px((w - g.advance as f32 * scale) / 2.0);
        let base = bounds.origin.y + px((h - (top - bottom) * scale) / 2.0 + top * scale);
        [m.ascender, m.cap_height, m.x_height, 0.0, m.descender].iter().for_each(|v| {
            let y = base - px(*v as f32 * scale);
            let alpha = if *v == 0.0 { 0.9 } else { 0.38 };
            stroke(&[(point(bounds.origin.x, y), point(bounds.origin.x + bounds.size.width, y))], 1.0, theme::faded(theme::blue(), alpha), window);
        });
        fill(&font.outline(index), |x, y| point(left + px(x as f32 * scale), base - px(y as f32 * scale)), theme::ink(), window);
    })
    .size_full()
}

/// A run of small glyphs drawn from the font, for tabs and the "Used in" line.
pub fn strip(doc: Entity<Document>, glyphs: Vec<usize>, em: f32, color: Hsla) -> impl gpui::IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        let font = &doc.read(cx).font;
        let scale = em / font.metrics.units_per_em as f32;
        let base = bounds.origin.y + px(em * 0.8);
        glyphs.iter().fold(bounds.origin.x, |x, &i| {
            fill(&font.outline(i), |gx, gy| point(x + px(gx as f32 * scale), base - px(gy as f32 * scale)), color, window);
            x + px(font.glyphs[i].advance as f32 * scale + em * 0.18)
        });
    })
    .size_full()
}

/// The proofing line under the drawing sheet: glyphs drawn from the font,
/// with the current glyph in blue and underlined. `None` is a word space.
pub fn text_strip(doc: Entity<Document>, glyphs: Vec<Option<usize>>, current: usize) -> impl gpui::IntoElement {
    let trace = std::env::var_os("FONTWORKS_TRACE").is_some();
    canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        let started = std::time::Instant::now();
        let font = &doc.read(cx).font;
        let em = 30.0;
        let scale = em / font.metrics.units_per_em as f32;
        let base = bounds.origin.y + px(38.0);
        let space = font.index_of_char(' ').map_or(em * 0.25, |i| font.glyphs[i].advance as f32 * scale);
        let right = bounds.origin.x + bounds.size.width;
        glyphs.iter().fold(bounds.origin.x, |x, g| {
            let Some(i) = *g else { return x + px(space) };
            let w = px(font.glyphs[i].advance as f32 * scale);
            if x + w > right {
                return x + w;
            }
            let on = i == current;
            let color: Hsla = if on { theme::blue_ink().into() } else { theme::ink().into() };
            fill(&font.outline(i), |gx, gy| point(x + px(gx as f32 * scale), base - px(gy as f32 * scale)), color, window);
            if on {
                stroke(&[(point(x, base + px(7.0)), point(x + w, base + px(7.0)))], 1.0, theme::blue_ink(), window);
            }
            x + w
        });
        if trace {
            eprintln!("strip paint_ms={:.2}", started.elapsed().as_secs_f64() * 1000.0);
        }
    })
    .size_full()
}
