//! The Spacing screen: proof lines with kerning values under each kerned
//! pair, running text at reading sizes, and a class-pair table.

use std::cell::RefCell;
use std::rc::Rc;

use fontworks_core::Font;
use fontworks_core::kerning::{Kerning, short_name};
use gpui::{Bounds, BorderStyle, Entity, Hsla, Pixels, Window, canvas, point, prelude::*, px, quad};

use crate::canvas::{fill, label, stroke};
use crate::theme;
use fontworks_core::Document;

/// Proof lines from the draft, with their type size in pixels.
const LINES: [(&str, f32); 5] =
    [("AVATAR", 64.0), ("LYTOWN Tower", 64.0), ("nnannonnnaoo", 36.0), ("HHAHOOAOOVHH", 36.0), ("“Yes,” he wrote.", 36.0)];

const PARAGRAPHS: [(&str, f32); 3] = [
    ("Waltz, bad nymph, for quick jigs vex. Tavern keepers in Lyon took every “AVATAR” order.", 24.0),
    ("The kerning of a typeface is checked in running text, at the sizes it will be read. Pairs that look right at display sizes can open holes in a paragraph: Ty, Vo, LT, “A and r. at the end of a sentence.", 16.0),
    ("Every value on this sheet is live. Select a pair in the lines above or in the class table, then use the arrow keys, and the paragraphs reflow at once.", 11.0),
];

/// A clickable pair on the sheet: its box and the glyph names.
pub type Hits = Rc<RefCell<Vec<(Bounds<Pixels>, String, String)>>>;

/// Glyph indices for a string, skipping characters the font lacks.
fn glyphs_for(font: &Font, text: &str) -> Vec<usize> {
    text.chars().filter_map(|c| font.index_of_char(c)).collect()
}

/// Pen positions for a run of glyphs, in font units, kerning applied.
fn layout(font: &Font, glyphs: &[usize]) -> Vec<f64> {
    let mut x = 0.0;
    glyphs
        .iter()
        .enumerate()
        .map(|(i, &g)| {
            let at = x;
            x += font.glyphs[g].advance;
            if let Some(&next) = glyphs.get(i + 1) {
                x += font.kerning.value(&font.glyphs[g].name, &font.glyphs[next].name);
            }
            at
        })
        .collect()
}

fn draw_run(font: &Font, glyphs: &[usize], xs: &[f64], origin: gpui::Point<Pixels>, em: f32, color: Hsla, window: &mut Window) {
    let scale = em / font.metrics.units_per_em as f32;
    glyphs.iter().zip(xs).for_each(|(&g, &x)| {
        let left = origin.x + px(x as f32 * scale);
        fill(&font.outline(g), |gx, gy| point(left + px(gx as f32 * scale), origin.y - px(gy as f32 * scale)), color, window);
    });
}

/// The kerning the screen edits: horizontal, or vertical (`vkrn`).
pub fn kerning(font: &Font, vertical: bool) -> &Kerning {
    if vertical { &font.vkerning } else { &font.kerning }
}

/// Paints the proof column and records where each pair sits for clicks.
pub fn proof(doc: Entity<Document>, selected: Option<(String, String)>, hits: Hits, vertical: bool) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        let font = &doc.read(cx).font;
        let labels = if vertical { paint_vertical(bounds, font, selected.as_ref(), &hits, window) } else { paint_proof(bounds, font, selected.as_ref(), &hits, window) };
        labels.into_iter().for_each(|(text, at, size, color, italic)| {
            label(&text, at, size, color, italic, window, cx);
        });
    })
    .size_full()
}

/// Text to draw once the font is no longer borrowed: text, position, size,
/// colour, italic.
type Labels = Vec<(String, gpui::Point<Pixels>, f32, Hsla, bool)>;

fn paint_proof(bounds: Bounds<Pixels>, font: &Font, selected: Option<&(String, String)>, hits: &Hits, window: &mut Window) -> Labels {
    let mut labels: Labels = Vec::new();
    let mut found = Vec::new();
    let left = bounds.origin.x + px(40.0);
    let right = bounds.origin.x + bounds.size.width - px(40.0);
    let mut top = bounds.origin.y + px(26.0);
    let mut selection_drawn = false;
    LINES.iter().for_each(|(text, em)| {
        let glyphs = glyphs_for(font, text);
        let xs = layout(font, &glyphs);
        let scale = em / font.metrics.units_per_em as f32;
        let base = top + px(em * 0.84);
        stroke(&[(point(left, base), point(right, base))], 1.0, theme::faded(theme::blue(), 0.5), window);
        glyphs.windows(2).enumerate().for_each(|(i, w)| {
            let (l, r) = (&font.glyphs[w[0]].name, &font.glyphs[w[1]].name);
            let x0 = left + px(xs[i] as f32 * scale);
            let x1 = left + px((xs[i + 1] + font.glyphs[w[1]].advance) as f32 * scale);
            let pair_box = Bounds::from_corners(point(x0, top - px(6.0)), point(x1, base + px(em * 0.14)));
            if !selection_drawn && selected.is_some_and(|(sl, sr)| sl == l && sr == r) {
                selection_drawn = true;
                window.paint_quad(quad(pair_box, px(0.0), theme::faded(theme::blue(), 0.12), px(1.5), theme::blue_ink(), BorderStyle::default()));
            }
            // The click target is the join: right half of the left glyph and
            // left half of the right glyph.
            let join = Bounds::from_corners(
                point(left + px((xs[i] + font.glyphs[w[0]].advance / 2.0) as f32 * scale), top),
                point(left + px((xs[i + 1] + font.glyphs[w[1]].advance / 2.0) as f32 * scale), base),
            );
            found.push((join, l.clone(), r.clone()));
            let v = font.kerning.value(l, r);
            if v != 0.0 {
                let x = left + px(xs[i + 1] as f32 * scale);
                let y = base + px(if *em > 40.0 { 22.0 } else { 12.0 });
                stroke(&[(point(x, y - px(8.0)), point(x, y - px(2.0)))], 1.0, theme::blue(), window);
                let text = format!("{}", v.round() as i32).replace('-', "−");
                let w = text.chars().count() as f32 * 6.2;
                labels.push((text, point(x - px(w / 2.0), y), 12.0, theme::blue_ink().into(), true));
            }
        });
        draw_run(font, &glyphs, &xs, point(left, base), *em, theme::ink().into(), window);
        top += px(if *em > 40.0 { 118.0 } else { 66.0 });
    });

    // Running text at reading sizes, wrapped to the column.
    top += px(30.0);
    stroke(&[(point(left, top), point(right, top))], 1.0, theme::rule(), window);
    top += px(16.0);
    PARAGRAPHS.iter().for_each(|(text, em)| {
        labels.push((format!("{}", *em as i32), point(left, top + px(2.0)), 12.0, theme::lead().into(), true));
        let scale = em / font.metrics.units_per_em as f32;
        let column = f64::from(f32::from(right - left - px(60.0)) / scale);
        let lines = wrap(font, text, column);
        let leading = em * if *em > 20.0 { 1.3 } else { 1.45 };
        lines.iter().for_each(|line| {
            let glyphs = glyphs_for(font, line);
            let xs = layout(font, &glyphs);
            draw_run(font, &glyphs, &xs, point(left + px(60.0), top + px(em * 0.9)), *em, theme::ink().into(), window);
            top += px(leading);
        });
        top += px(14.0);
    });
    *hits.borrow_mut() = found;
    labels
}

/// Columns set top to bottom with vertical advances and vertical kerning:
/// the proof words first, then each kerned pair of the font.
fn paint_vertical(bounds: Bounds<Pixels>, font: &Font, selected: Option<&(String, String)>, hits: &Hits, window: &mut Window) -> Labels {
    const EM: f32 = 48.0;
    let mut labels: Labels = Vec::new();
    let mut found = Vec::new();
    let upm = font.metrics.units_per_em;
    let scale = EM / upm as f32;
    let words = ["AVATAR", "LYTOWN", "Tower"].map(|w| glyphs_for(font, w));
    let pairs = font.vkerning.pairs().keys().filter_map(|(l, r)| Some(vec![font.index_of(&representative_in(&font.vkerning, l))?, font.index_of(&representative_in(&font.vkerning, r))?]));
    let columns: Vec<Vec<usize>> = words.into_iter().filter(|w| !w.is_empty()).chain(pairs).collect();
    let height = |g: usize| font.glyphs[g].height.unwrap_or(upm);
    let origin = |g: usize| font.glyphs[g].vertical_origin.unwrap_or(font.info.typo_ascender);
    let pitch = EM * 2.2;
    let per_row = (f32::from(bounds.size.width - px(80.0)) / pitch).floor().max(1.0) as usize;
    let mut row_top = bounds.origin.y + px(26.0);
    let mut selection_drawn = false;
    columns.chunks(per_row).for_each(|row| {
        let mut deepest = 0.0f64;
        row.iter().enumerate().for_each(|(c, glyphs)| {
            let mid = bounds.origin.x + px(40.0 + pitch * (c as f32 + 0.5));
            stroke(&[(point(mid, row_top), point(mid, row_top + px(6.0)))], 1.0, theme::faded(theme::blue(), 0.5), window);
            // Pen positions down the column, in font units.
            let mut y = 0.0;
            let ys: Vec<f64> = glyphs
                .iter()
                .enumerate()
                .map(|(i, &g)| {
                    let at = y;
                    y += height(g);
                    if let Some(&next) = glyphs.get(i + 1) {
                        y += font.vkerning.value(&font.glyphs[g].name, &font.glyphs[next].name);
                    }
                    at
                })
                .collect();
            deepest = deepest.max(y);
            let to_screen = |units: f64| row_top + px(units as f32 * scale);
            glyphs.windows(2).enumerate().for_each(|(i, w)| {
                let (l, r) = (&font.glyphs[w[0]].name, &font.glyphs[w[1]].name);
                let half = px(pitch / 2.0 - 4.0);
                let pair_box = Bounds::from_corners(point(mid - half, to_screen(ys[i])), point(mid + half, to_screen(ys[i + 1] + height(w[1]))));
                if !selection_drawn && selected.is_some_and(|(sl, sr)| sl == l && sr == r) {
                    selection_drawn = true;
                    window.paint_quad(quad(pair_box, px(0.0), theme::faded(theme::blue(), 0.12), px(1.5), theme::blue_ink(), BorderStyle::default()));
                }
                let join = Bounds::from_corners(point(mid - half, to_screen(ys[i] + height(w[0]) / 2.0)), point(mid + half, to_screen(ys[i + 1] + height(w[1]) / 2.0)));
                found.push((join, l.clone(), r.clone()));
                let v = font.vkerning.value(l, r);
                if v != 0.0 {
                    let at = to_screen(ys[i + 1]);
                    // Beside the column, at the join.
                    let x = mid + px(EM * 0.6);
                    stroke(&[(point(x, at), point(x + px(6.0), at))], 1.0, theme::blue(), window);
                    let text = format!("{}", v.round() as i32).replace('-', "−");
                    labels.push((text, point(x + px(2.0), at + px(2.0)), 11.0, theme::blue_ink().into(), true));
                }
            });
            glyphs.iter().zip(&ys).for_each(|(&g, &y)| {
                let left = mid - px(font.glyphs[g].advance as f32 * scale / 2.0);
                let top = to_screen(y);
                let o = origin(g);
                fill(&font.outline(g), |gx, gy| point(left + px(gx as f32 * scale), top + px((o - gy) as f32 * scale)), theme::ink(), window);
            });
        });
        row_top += px(deepest as f32 * scale + 40.0);
    });
    *hits.borrow_mut() = found;
    labels
}

fn representative_in(kerning: &Kerning, key: &str) -> String {
    kerning.groups().get(key).and_then(|m| m.first().cloned()).unwrap_or_else(|| key.to_string())
}

/// Breaks text into lines no wider than `width` font units, at spaces.
fn wrap(font: &Font, text: &str, width: f64) -> Vec<String> {
    let measure = |s: &str| {
        let g = glyphs_for(font, s);
        let xs = layout(font, &g);
        xs.last().zip(g.last()).map_or(0.0, |(x, &i)| x + font.glyphs[i].advance)
    };
    text.split(' ').fold(Vec::<String>::new(), |mut lines, word| {
        match lines.last_mut() {
            Some(line) if measure(&format!("{line} {word}")) <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
        lines
    })
}

/// Row and column keys for the pair table: the busiest kerning groups that
/// hold an uppercase letter, or, in fonts without groups, the uppercase
/// letters with the most pairs.
pub fn table_keys(font: &Font, vertical: bool) -> (Vec<String>, Vec<String>, bool) {
    let kerning = kerning(font, vertical);
    // Vertical pairs are mostly unencoded `.vert` forms, so take any glyph.
    let is_cap = |name: &str| vertical || font.glyph(name).is_some_and(|g| g.category() == fontworks_core::Category::Uppercase);
    let upper = |members: &[String]| members.iter().any(|m| is_cap(m));
    let side = |left: bool| -> Vec<String> {
        kerning
            .busiest_groups(left)
            .into_iter()
            .filter(|(g, _)| kerning.groups().get(g).is_some_and(|m| upper(m)))
            .take(6)
            .map(|(g, _)| g)
            .collect()
    };
    let (rows, cols) = (side(true), side(false));
    if !rows.is_empty() && !cols.is_empty() {
        return (rows, cols, true);
    }
    let rank = |left: bool| -> Vec<String> {
        let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
        kerning.pairs().keys().for_each(|(l, r)| *counts.entry(if left { l } else { r }).or_default() += 1);
        let mut v: Vec<(&str, usize)> = counts
            .into_iter()
            .filter(|(n, _)| is_cap(n))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        v.into_iter().take(6).map(|(n, _)| n.to_string()).collect()
    };
    (rank(true), rank(false), false)
}

/// First member of a group, or the glyph itself.
pub fn representative(font: &Font, key: &str, vertical: bool) -> String {
    representative_in(kerning(font, vertical), key)
}

pub fn cell_text(font: &Font, row: &str, col: &str, vertical: bool) -> (String, bool) {
    let v = kerning(font, vertical).get(row, col).unwrap_or(0.0);
    (format!("{}", v.round() as i32).replace('-', "−"), v != 0.0)
}

pub fn heading(key: &str) -> String {
    short_name(key)
}
