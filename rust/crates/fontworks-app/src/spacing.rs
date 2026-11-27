//! The Spacing screen: proof lines with kerning values under each kerned
//! pair, running text at reading sizes, and a class-pair table.

use std::cell::RefCell;
use std::rc::Rc;

use fontworks_core::Font;
use fontworks_core::kerning::short_name;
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
fn layout(font: &Font, glyphs: &[usize]) -> Vec<f32> {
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

fn draw_run(font: &Font, glyphs: &[usize], xs: &[f32], origin: gpui::Point<Pixels>, em: f32, color: Hsla, window: &mut Window) {
    let scale = em / font.metrics.units_per_em;
    glyphs.iter().zip(xs).for_each(|(&g, &x)| {
        let left = origin.x + px(x * scale);
        fill(&font.outline(g), |gx, gy| point(left + px(gx * scale), origin.y - px(gy * scale)), color, window);
    });
}

/// Paints the proof column and records where each pair sits for clicks.
pub fn proof(doc: Entity<Document>, selected: Option<(String, String)>, hits: Hits) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        let labels = paint_proof(bounds, &doc.read(cx).font, selected.as_ref(), &hits, window);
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
        let scale = em / font.metrics.units_per_em;
        let base = top + px(em * 0.84);
        stroke(&[(point(left, base), point(right, base))], 1.0, theme::faded(theme::blue(), 0.5), window);
        glyphs.windows(2).enumerate().for_each(|(i, w)| {
            let (l, r) = (&font.glyphs[w[0]].name, &font.glyphs[w[1]].name);
            let x0 = left + px(xs[i] * scale);
            let x1 = left + px((xs[i + 1] + font.glyphs[w[1]].advance) * scale);
            let pair_box = Bounds::from_corners(point(x0, top - px(6.0)), point(x1, base + px(em * 0.14)));
            if !selection_drawn && selected.is_some_and(|(sl, sr)| sl == l && sr == r) {
                selection_drawn = true;
                window.paint_quad(quad(pair_box, px(0.0), theme::faded(theme::blue(), 0.12), px(1.5), theme::blue_ink(), BorderStyle::default()));
            }
            // The click target is the join: right half of the left glyph and
            // left half of the right glyph.
            let join = Bounds::from_corners(
                point(left + px((xs[i] + font.glyphs[w[0]].advance / 2.0) * scale), top),
                point(left + px((xs[i + 1] + font.glyphs[w[1]].advance / 2.0) * scale), base),
            );
            found.push((join, l.clone(), r.clone()));
            let v = font.kerning.value(l, r);
            if v != 0.0 {
                let x = left + px(xs[i + 1] * scale);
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
        let scale = em / font.metrics.units_per_em;
        let column = f32::from(right - left - px(60.0)) / scale;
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

/// Breaks text into lines no wider than `width` font units, at spaces.
fn wrap(font: &Font, text: &str, width: f32) -> Vec<String> {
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
pub fn table_keys(font: &Font) -> (Vec<String>, Vec<String>, bool) {
    let is_cap = |name: &str| font.glyph(name).is_some_and(|g| g.category() == fontworks_core::Category::Uppercase);
    let upper = |members: &[String]| members.iter().any(|m| is_cap(m));
    let side = |left: bool| -> Vec<String> {
        font.kerning
            .busiest_groups(left)
            .into_iter()
            .filter(|(g, _)| font.kerning.groups().get(g).is_some_and(|m| upper(m)))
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
        font.kerning.pairs().keys().for_each(|(l, r)| *counts.entry(if left { l } else { r }).or_default() += 1);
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
pub fn representative(font: &Font, key: &str) -> String {
    font.kerning.groups().get(key).and_then(|m| m.first().cloned()).unwrap_or_else(|| key.to_string())
}

pub fn cell_text(font: &Font, row: &str, col: &str) -> (String, bool) {
    let v = font.kerning.get(row, col).unwrap_or(0.0);
    (format!("{}", v.round() as i32).replace('-', "−"), v != 0.0)
}

pub fn heading(key: &str) -> String {
    short_name(key)
}
