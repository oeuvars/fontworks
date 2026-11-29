//! The Preview screen: proof texts shaped with harfrust against the font
//! being edited, as a waterfall from display to caption sizes.

use fontworks_core::Document;
use fontworks_core::layout::{Placed, Shaper};
use gpui::{AnyElement, Context, Entity, SharedString, canvas, div, point, prelude::*, px};

use super::{Workbench, cell, group};
use crate::canvas::{fill, label};
use crate::theme;

pub const DEFAULT_FEATURES: [(&str, bool); 6] = [("kern", true), ("liga", true), ("calt", true), ("onum", false), ("smcp", false), ("ss01", false)];

const SIZES: [f32; 5] = [72.0, 36.0, 18.0, 12.0, 9.0];

/// Proof texts: a name, then one text per waterfall size.
const PROOFS: [(&str, [&str; 5]); 8] = [
    ("Pangrams", ["Sphinx of black quartz", "Pack my box with five dozen liquor jugs.", "The quick brown fox jumps over the lazy dog. Jackdaws love my big sphinx of quartz. How vexingly quick daft zebras jump!", "Waltz, bad nymph, for quick jigs vex. Glib jocks quiz nymph to vex dwarf. Sphinx of black quartz, judge my vow. The five boxing wizards jump quickly.", "Bright vixens jump; dozy fowl quack. Quick wafting zephyrs vex bold Jim. Fix problem quickly with galvanized jets."]),
    ("Spacing strings", ["nnannonnnaoo", "HHAHOOAOOVHH nnbnnobnn", "nnannonnnaoo nnbnnobnn nncnnocnn nndnnodnn nnennoenn nnfnnofnn nngnnognn nnhnnohnn", "HHAHHOAOO HHBHHOBOO HHCHHOCOO HHDHHODOO HHEHHOEOO HHFHHOFOO HHGHHOGOO", "00100200300400500600700800900 11011211311411511611711811911"]),
    ("Kerning stress", ["AVATAR LYTOWN", "To Ta Tr Ty Vo Wa Yo P. F, L’", "AWAY TOYOTA VAWT LTV “AVA” Tower Yacht Wolf Vowel Pyrex Fjord", "Tavern keepers in Lyon took every “AVATAR” order. YAWNING TYPOGRAPHY; ‘We’re Very Tired,’ Yvonne wrote.", "P.F. L.A.T. V.A.T. f) j] y, r. T: V; W! Y? “A” ‘A’ «A» A* f’"]),
    ("Headlines", ["Quiet harbours", "Ferry service resumes after the storm", "Committee of eleven adjourns without a vote on the clock repairs", "Harbour office confirms the bell at Saint Jude still runs a quarter hour late", "North quay landings rise for a third year; fisheries board revises estimates"]),
    ("Body copy", ["Quiet harbours", "Tavern keepers in Lyon took every order.", "The ferry left at dawn, and by the time the fog lifted the town had already gone back to its business: nets mended on the quay, bread in the windows, and the bell at Saint Jude striking a quarter hour late, as it had for forty years.", "Nobody in the harbour office could say exactly when the clock had started losing time. Some blamed the salt, which got into everything; others said the keeper had simply stopped winding it on Sundays. Either way, the town adjusted. In 1987 a committee of eleven met to discuss repairs and adjourned after 3 hours without a vote.", "Fig. 4. Monthly landings at the north quay, 1981 to 1990, in tonnes. Figures for 1984 are estimates; the ledger for that year was lost in the flood of 12 March. Sources: harbour office, fisheries board, and the private records of J. Okafor."]),
    ("Figures and tables", ["1234567890", "$1,284.50 £398 €76 ¥4,310 90%", "Q1 4,310  Q2 3,982  Q3 5,106  Q4 4,877  Total 18,275 (+6.4%)", "1981 1,204 · 1982 1,317 · 1983 1,288 · 1984 ~1,150 · 1985 1,402 · 1986 1,467 · 1987 1,390", "0123456789 ½ ¼ ¾ ⅛ +−×÷= <> ≤ ≥ ± ° % ‰ # № § ¶ † ‡"]),
    ("Accented Latin", ["Ærøskøbing", "Žluťoučký kůň úpěl ďábelské ódy.", "Façade, naïve, rôle, café, jalapeño, smörgåsbord, Ångström, Łódź, Kraków, Señor Muñoz.", "Pchnąć w tę łódź jeża lub ośm skrzyń fig. Árvíztűrő tükörfúrógép. Høj bly gom vandt fræk sexquiz på wc.", "Ça me fait peur de fêter noël là, sur cette île bizarre où un poète déçu ne mange que des kiwis."]),
    ("Cyrillic sample", ["Съешь же ещё", "Широкая электрификация южных губерний", "Съешь же ещё этих мягких французских булок, да выпей чаю. В чащах юга жил бы цитрус?", "Эх, чужак, общий съём цен шляп (юфть) — вдрызг! Любя, съешь щипцы, — вздохнёт мэр, — кайф жгуч.", "Жълтата дюля беше щастлива, че пухът, който цъфна, замръзна като гьон."]),
];

/// One shaped line placed on the sheet: glyphs, size and baseline.
pub(super) struct Row {
    pub glyphs: Vec<Placed>,
    pub em: f32,
    pub x: f32,
    pub baseline: f32,
}

/// Paints shaped rows from the font's outlines, plus small labels.
pub(super) fn paint_rows(doc: Entity<Document>, rows: Vec<Row>, labels: Vec<(String, f32, f32)>) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        {
            let font = &doc.read(cx).font;
            rows.iter().for_each(|row| {
                let scale = row.em / font.metrics.units_per_em as f32;
                let base = bounds.origin.y + px(row.baseline);
                row.glyphs.iter().filter(|p| p.glyph < font.glyphs.len()).for_each(|p| {
                    let left = bounds.origin.x + px(row.x + p.x as f32 * scale);
                    let y = base - px(p.y as f32 * scale);
                    fill(&font.outline(p.glyph), |gx, gy| point(left + px(gx as f32 * scale), y - px(gy as f32 * scale)), theme::ink(), window);
                });
            });
        }
        labels.iter().for_each(|(t, x, y)| {
            label(t, bounds.origin + point(px(*x), px(*y)), 12.0, theme::lead(), true, window, cx);
        });
    })
    .size_full()
}

/// Breaks text into shaped lines no wider than `width` pixels.
pub(super) fn wrap(shaper: &Shaper, text: &str, em: f32, upm: f32, width: f32, feats: &[(&str, bool)]) -> Vec<Vec<Placed>> {
    let scale = em / upm;
    let space = shaper.shape(" ", feats).1 as f32 * scale;
    let mut lines: Vec<String> = Vec::new();
    let mut used = 0.0;
    text.split(' ').for_each(|word| {
        let w = shaper.shape(word, feats).1 as f32 * scale;
        match lines.last_mut() {
            Some(line) if used + space + w <= width => {
                line.push(' ');
                line.push_str(word);
                used += space + w;
            }
            _ => {
                lines.push(word.to_string());
                used = w;
            }
        }
    });
    lines.iter().map(|l| shaper.shape(l, feats).0).collect()
}

impl Workbench {
    pub(super) fn preview_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(group("Proof texts"))
            .children(PROOFS.iter().enumerate().map(|(i, (name, _))| {
                super::nav(name, None, self.proof == i).id(("proof", i)).on_click(cx.listener(move |this, _, _, cx| {
                    this.proof = i;
                    cx.notify();
                }))
            }))
            .into_any_element()
    }

    pub(super) fn ot_grid(&self, tags: Vec<String>, cx: &Context<Self>) -> impl IntoElement {
        div().flex().flex_wrap().border_t_1().border_l_1().border_color(theme::rule()).children(tags.into_iter().map(|tag| {
            let on = self.ot.iter().find(|(t, _)| *t == tag).is_none_or(|(_, on)| *on);
            let id = tag.clone();
            div()
                .id(SharedString::from(format!("ot-{id}")))
                .w(px(100.0))
                .px(px(9.0))
                .pt(px(5.0))
                .pb(px(6.0))
                .border_r_1()
                .border_b_1()
                .border_color(theme::rule())
                .child(div().text_size(px(11.0)).text_color(theme::lead()).child(tag.clone()))
                .child(div().text_size(px(14.0)).text_color(if on { theme::blue_ink() } else { theme::ink() }).child(if on { "On" } else { "Off" }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    match this.ot.iter_mut().find(|(t, _)| *t == id) {
                        Some(entry) => entry.1 = !entry.1,
                        None => this.ot.push((id.clone(), false)),
                    }
                    cx.notify();
                }))
        }))
    }

    pub(super) fn preview_screen(&mut self, window: &gpui::Window, cx: &Context<Self>) -> AnyElement {
        let shaper = self.shaper(cx);
        let upm = self.doc.read(cx).font.info.units_per_em as f32;
        let (name, texts) = PROOFS[self.proof];
        let width = f32::from(window.viewport_size().width) - 200.0 - 24.0 - 330.0 - 80.0 - 44.0;
        let ot = self.ot.clone();
        let feats: Vec<(&str, bool)> = ot.iter().map(|(t, on)| (t.as_str(), *on)).collect();
        let mut rows = Vec::new();
        let mut labels = Vec::new();
        let mut y = 26.0;
        if let Some(shaper) = &shaper {
            SIZES.iter().zip(texts).for_each(|(&em, text)| {
                let leading = em * if em >= 36.0 { 1.12 } else { 1.5 };
                labels.push((format!("{}", em as i32), 40.0, y + 2.0));
                wrap(shaper, text, em, upm, width, &feats).into_iter().for_each(|glyphs| {
                    rows.push(Row { glyphs, em, x: 84.0, baseline: y + em * 0.85 });
                    y += leading;
                });
                y += 18.0;
            });
        }
        let words: usize = texts.iter().map(|t| t.split_whitespace().count()).sum();
        let tags: Vec<String> = DEFAULT_FEATURES.iter().map(|(t, _)| t.to_string()).collect();
        let sheet = match shaper {
            Some(_) => paint_rows(self.doc.clone(), rows, labels).into_any_element(),
            None => div().p(px(40.0)).text_color(theme::red()).child("This font could not be built for shaping").into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .child(div().flex_1().min_w_0().h_full().child(sheet))
            .child(
                div()
                    .w(px(330.0))
                    .flex_none()
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_l_1()
                    .border_color(theme::rule())
                    .child(div().px(px(14.0)).py(px(12.0)).child(div().pb(px(8.0)).italic().text_color(theme::lead()).child("OpenType")).child(self.ot_grid(tags, cx)))
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .border_t_1()
                            .border_color(theme::graphite())
                            .child(cell("Text", name, false))
                            .child(cell("Sizes", "72 to 9", false))
                            .child(cell("Words", words.to_string(), false)),
                    ),
            )
            .into_any_element()
    }
}
