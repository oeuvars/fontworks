//! The Tables screen: a TrueType font's glyph programs, `fpgm`, `prep` and
//! `cvt`, the MATH constants and the BASE baselines as editable text,
//! parsed back on commit, and the JSTF scripts listed.

use fontworks_core::hinting::{self, Programs};
use gpui::{AnyElement, Context, div, prelude::*, px};

use super::features::{CODE_FONT, Code};
use super::{Editing, Workbench, cell, group};
use crate::textedit::TextEdit;
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Program {
    Glyph,
    Fpgm,
    Prep,
    Cvt,
    Math,
    Base,
    Jstf,
}

impl Program {
    const TRUETYPE: [Program; 4] = [Program::Glyph, Program::Fpgm, Program::Prep, Program::Cvt];

    fn label(self) -> &'static str {
        match self {
            Program::Glyph => "Glyph",
            Program::Fpgm => "fpgm",
            Program::Prep => "prep",
            Program::Cvt => "cvt",
            Program::Math => "MATH",
            Program::Base => "BASE",
            Program::Jstf => "JSTF",
        }
    }
}

impl Workbench {
    fn programs(&self, cx: &Context<Self>) -> Programs {
        self.doc.read(cx).font.programs.clone().unwrap_or_default()
    }

    /// The program on show: TrueType programs fall back to MATH, else BASE,
    /// in fonts without them.
    fn shown_program(&self, cx: &Context<Self>) -> Program {
        let font = &self.doc.read(cx).font;
        match self.program {
            p if Program::TRUETYPE.contains(&p) && font.programs.is_none() => if font.math.is_some() { Program::Math } else { Program::Base },
            p => p,
        }
    }

    /// The selected program as text.
    pub(super) fn program_text(&self, cx: &Context<Self>) -> String {
        let p = self.programs(cx);
        let font = &self.doc.read(cx).font;
        match self.shown_program(cx) {
            // A font without MATH shows blank constants; editing them adds the table.
            Program::Math => fontworks_core::tables::math_text(&font.math.clone().unwrap_or_else(fontworks_core::tables::blank_math)),
            Program::Base => font.base.as_ref().map_or(String::new(), fontworks_core::tables::base_text),
            Program::Jstf => fontworks_core::jstf::text(&font.jstf),
            Program::Glyph => hinting::disassemble(&hinting::glyph_program(&self.doc.read(cx).font, self.editor.read(cx).index)),
            Program::Fpgm => hinting::disassemble(&p.fpgm),
            Program::Prep => hinting::disassemble(&p.prep),
            Program::Cvt => hinting::cvt_text(&p.cvt),
        }
    }

    /// Assembles typed text into the font; on failure the text stays open
    /// with the failing line marked.
    pub(super) fn commit_instructions(&mut self, t: TextEdit, cx: &mut Context<Self>) -> bool {
        if t.text == self.program_text(cx) {
            self.program_error = None;
            return true;
        }
        let index = self.editor.read(cx).index;
        let mut programs = self.programs(cx);
        let (math, base) = {
            let f = &self.doc.read(cx).font;
            (f.math.clone(), f.base.clone())
        };
        let result = match self.shown_program(cx) {
            Program::Jstf => {
                let parsed = {
                    let f = &self.doc.read(cx).font;
                    fontworks_core::jstf::parse(&t.text, &f.jstf, &|n| f.index_of(n).is_some())
                };
                parsed.map(|j| {
                    self.doc.update(cx, |doc, _| doc.set_jstf(j));
                })
            }
            Program::Math => {
                let parsed = {
                    let f = &self.doc.read(cx).font;
                    fontworks_core::tables::parse_math(&t.text, &math.clone().unwrap_or_else(fontworks_core::tables::blank_math), &|n| f.index_of(n).is_some())
                };
                parsed.map(|m| {
                    self.doc.update(cx, |doc, _| doc.set_tables(Some(m), base));
                })
            }
            Program::Base => {
                let parsed = if t.text.trim().is_empty() { Ok(None) } else { fontworks_core::tables::parse_base(&t.text).map(Some) };
                parsed.map(|b| {
                    self.doc.update(cx, |doc, _| doc.set_tables(math, b));
                })
            }
            Program::Glyph => hinting::assemble(&t.text).map(|code| {
                self.doc.update(cx, |doc, _| doc.edit(index, |g| g.instructions = Some(code)));
            }),
            Program::Cvt => hinting::parse_cvt(&t.text).map(|cvt| {
                programs.cvt = cvt;
                self.doc.update(cx, |doc, _| doc.set_programs(programs));
            }),
            p @ (Program::Fpgm | Program::Prep) => hinting::assemble(&t.text).map(|code| {
                *(if p == Program::Fpgm { &mut programs.fpgm } else { &mut programs.prep }) = code;
                self.doc.update(cx, |doc, _| doc.set_programs(programs));
            }),
        };
        match result {
            Ok(()) => {
                self.program_error = None;
                self.message = None;
                cx.notify();
                true
            }
            Err(e) => {
                // "Line N: reason" marks line N.
                let line = e.strip_prefix("Line ").and_then(|r| r.split(':').next()).and_then(|n| n.parse().ok()).unwrap_or(1);
                self.program_error = Some((line, e.split_once(": ").map_or(e.clone(), |(_, r)| r.to_string())));
                self.editing = Some(Editing::Instructions(t));
                false
            }
        }
    }

    pub(super) fn instructions_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let p = self.programs(cx);
        let font = &self.doc.read(cx).font;
        let index = self.editor.read(cx).index;
        let size = |program: Program| match program {
            Program::Glyph => format!("{} bytes", hinting::glyph_program(font, index).len()),
            Program::Fpgm => format!("{} bytes", p.fpgm.len()),
            Program::Prep => format!("{} bytes", p.prep.len()),
            _ => format!("{} values", p.cvt.len()),
        };
        let shown = self.shown_program(cx);
        let row = |program: Program, label: String, detail: String| {
            let on = shown == program;
            div()
                .id(program.label())
                .flex()
                .justify_between()
                .px(px(16.0))
                .py(px(5.0))
                .when(on, |d| d.bg(theme::sheet()).border_l_2().border_color(theme::ink()))
                .child(div().font_family(CODE_FONT).text_size(px(12.0)).text_color(if on { theme::ink() } else { theme::graphite() }).child(label))
                .child(div().text_color(theme::lead()).child(detail))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.commit_editing(cx) {
                        this.program = program;
                        this.program_error = None;
                    }
                    cx.notify();
                }))
        };
        let truetype = font.programs.is_some().then(|| {
            Program::TRUETYPE.map(|program| row(program, if program == Program::Glyph { font.glyphs[index].name.clone() } else { program.label().to_string() }, size(program)))
        });
        let layout = [
            Some(row(Program::Math, "MATH".into(), font.math.as_ref().map_or("None".into(), |m| format!("{} glyphs", m.italics.len() + m.accents.len() + m.kerns.len() + m.vertical.len() + m.horizontal.len())))),
            Some(row(Program::Base, "BASE".into(), font.base.as_ref().map_or("None".into(), |b| format!("{} axes", b.horizontal.is_some() as usize + b.vertical.is_some() as usize)))),
            Some(row(Program::Jstf, "JSTF".into(), if font.jstf.is_empty() { "None".into() } else { format!("{} script{}", font.jstf.len(), if font.jstf.len() == 1 { "" } else { "s" }) })),
        ];
        div()
            .flex()
            .flex_col()
            .when_some(truetype, |d, rows| d.child(group("TrueType")).children(rows))
            .child(group("Layout"))
            .children(layout.into_iter().flatten())
            .into_any_element()
    }

    pub(super) fn instructions_screen(&mut self, cx: &Context<Self>) -> AnyElement {
        let text = match &self.editing {
            Some(Editing::Instructions(t)) => t.text.clone(),
            _ => self.program_text(cx),
        };
        let font = &self.doc.read(cx).font;
        let index = self.editor.read(cx).index;
        let glyph = &font.glyphs[index];
        let shown = self.shown_program(cx);
        let title = match shown {
            Program::Glyph => format!("{} glyph program", glyph.name),
            p => p.label().to_string(),
        };
        let status = match (&self.program_error, shown, glyph.instructions.is_some() && glyph.edited) {
            (Some((line, _)), _, _) => (format!("Error on line {line}"), true),
            (None, Program::Glyph, true) => ("Edited".to_string(), false),
            _ => (String::new(), false),
        };
        let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
        let marks = self.program_error.iter().map(|(l, m)| (*l, m.clone(), true)).collect();
        let code = self.code_view(Code::Instructions, text, marks, cx);
        let left = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .px(px(12.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(theme::rule())
                    .child(div().font_family(CODE_FONT).text_size(px(12.0)).text_color(theme::ink()).child(title))
                    .child(div().flex_1())
                    .child(div().text_color(if status.1 { theme::red() } else { theme::lead() }).child(status.0)),
            )
            .child(code);
        let points: Vec<(usize, f32, f32)> = glyph.contours.iter().flat_map(|c| &c.points).enumerate().map(|(i, p)| (i, p.x, p.y)).collect();
        let inspector = div()
            .w(px(260.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::rule())
            .when(shown == Program::Glyph, |d| {
                d.child(div().px(px(14.0)).pt(px(12.0)).pb(px(6.0)).italic().text_color(theme::lead()).child("Points"))
                    .child(
                        div()
                            .id("instruction-points")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(14.0))
                            .font_family(CODE_FONT)
                            .text_size(px(11.0))
                            .text_color(theme::graphite())
                            .children(points.iter().map(|(i, x, y)| div().flex().child(div().w(px(36.0)).text_color(theme::lead()).child(i.to_string())).child(format!("{} {}", x.round(), y.round())))),
                    )
            })
            .when(shown != Program::Glyph, |d| d.child(div().flex_1()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(theme::graphite())
                    .child(match (shown, font.math.as_ref()) {
                        (Program::Math, Some(m)) => div()
                            .flex()
                            .flex_col()
                            .child(div().flex().child(cell("Italic corrections", m.italics.len().to_string(), false)).child(cell("Accent attachments", m.accents.len().to_string(), false)))
                            .child(div().flex().child(cell("Math kerns", m.kerns.len().to_string(), false)).child(cell("Stretchy glyphs", (m.vertical.len() + m.horizontal.len()).to_string(), false))),
                        (Program::Glyph, _) => div().flex().child(cell("Lines", lines.to_string(), false)).child(cell("Points", points.len().to_string(), false)),
                        _ => div().flex().child(cell("Lines", lines.to_string(), false)),
                    }),
            );
        div().size_full().flex().child(left).child(inspector).into_any_element()
    }
}
