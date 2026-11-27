//! Window chrome around the sheet: title bar with tabs and masters, sidebar,
//! title block and status bar, laid out as in the v2 drafts.

use gpui::{
    AnyElement, Context, Entity, FontWeight, Render, SharedString, Window, div, prelude::*, px,
};

use crate::canvas::GlyphEditor;
use crate::theme;

pub struct Workbench {
    editor: Entity<GlyphEditor>,
}

impl Workbench {
    pub fn new(editor: Entity<GlyphEditor>, cx: &mut Context<Self>) -> Self {
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        Workbench { editor }
    }
}

fn cell(label: &str, value: impl Into<SharedString>, accent: bool) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .px_2()
        .pt_1()
        .pb(px(6.0))
        .border_r_1()
        .border_b_1()
        .border_color(theme::rule())
        .child(div().text_size(px(11.0)).text_color(theme::lead()).child(label.to_string()))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if accent { theme::blue_ink() } else { theme::ink() })
                .whitespace_nowrap()
                .child(value.into()),
        )
}

fn tab(content: AnyElement, on: bool) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .px(px(14.0))
        .border_r_1()
        .border_color(theme::rule())
        .text_color(if on { theme::ink() } else { theme::lead() })
        .when(on, |d| d.bg(theme::sheet()))
        .child(content)
}

fn nav(label: &str, count: Option<&str>, on: bool, bad: bool) -> impl IntoElement {
    div()
        .flex()
        .justify_between()
        .px(px(16.0))
        .py(px(4.0))
        .text_color(if on { theme::ink() } else { theme::graphite() })
        .when(on, |d| d.bg(theme::sheet()).border_l_2().border_color(theme::ink()))
        .child(label.to_string())
        .children(count.map(|c| div().text_color(if bad { theme::red() } else { theme::lead() }).child(c.to_string())))
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.editor.read(cx);
        let family = editor.font.family.clone();
        let glyph = &editor.glyph;
        let ch = glyph.character.to_string();
        let unicode = format!("U+{:04X}", glyph.character as u32);
        let points = glyph.point_count();
        let contours = glyph.contours.len();
        let advance = glyph.advance;
        let selection = editor.selected.map_or("None".to_string(), |(c, p)| format!("Point {p}, contour {}", c + 1));

        let title_bar = div()
            .h(px(36.0))
            .flex()
            .flex_none()
            .pl(px(78.0))
            .border_b_1()
            .border_color(theme::rule())
            .child(tab(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child(family.clone()).into_any_element(), false))
            .child(tab("Glyphs".into_any_element(), false))
            .child(tab(div().font_family(theme::SPEC_FONT).text_size(px(19.0)).child(ch.clone()).into_any_element(), true))
            .child(tab("Spacing".into_any_element(), false))
            .child(tab("Font info".into_any_element(), false))
            .child(div().flex_1())
            .child(
                div().flex().items_center().gap(px(2.0)).px(px(10.0)).border_l_1().border_color(theme::rule()).children(
                    ["Regular", "Bold", "Italic", "Bold Italic"].iter().enumerate().map(|(i, m)| {
                        div()
                            .px(px(9.0))
                            .py(px(3.0))
                            .text_color(if i == 0 { theme::ink() } else { theme::lead() })
                            .when(i == 0, |d| d.bg(theme::sheet()).border_1().border_color(theme::rule()))
                            .child(m.to_string())
                    }),
                ),
            );

        let sidebar = div()
            .w(px(200.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .py(px(10.0))
            .border_r_1()
            .border_color(theme::rule())
            .child(nav("Glyphs", Some("1"), false, false))
            .child(nav("Drawing", None, true, false))
            .child(nav("Spacing", None, false, false))
            .child(nav("Features", None, false, false))
            .child(nav("Masters", Some("1"), false, false))
            .child(nav("Font info", None, false, false))
            .child(nav("Preview", None, false, false))
            .child(nav("Problems", Some("0"), false, false));

        let title_block = div()
            .absolute()
            .right(px(-1.0))
            .bottom(px(-1.0))
            .flex()
            .bg(theme::sheet())
            .border_1()
            .border_color(theme::graphite())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(18.0))
                    .border_r_1()
                    .border_color(theme::rule())
                    .font_family(theme::SPEC_FONT)
                    .text_size(px(44.0))
                    .text_color(theme::ink())
                    .child(ch.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .child(cell("Glyph", ch.clone(), false))
                            .child(cell("Unicode", unicode, false))
                            .child(cell("Master", "Regular", false))
                            .child(cell("Width", advance.to_string(), false)),
                    )
                    .child(
                        div()
                            .flex()
                            .child(cell("Selection", selection, editor.selected.is_some()))
                            .child(cell("Points", points.to_string(), false))
                            .child(cell("Contours", contours.to_string(), false))
                            .child(cell("Problems", "None", false)),
                    ),
            );

        let sheet = div()
            .absolute()
            .top(px(12.0))
            .left(px(12.0))
            .right(px(12.0))
            .bottom(px(12.0))
            .bg(theme::sheet())
            .border_1()
            .border_color(theme::rule())
            .overflow_hidden()
            .child(div().absolute().size_full().child(self.editor.clone()))
            .child(title_block);

        let status = div()
            .h(px(24.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(18.0))
            .px(px(12.0))
            .border_t_1()
            .border_color(theme::rule())
            .text_size(px(12.0))
            .text_color(theme::lead())
            .child("Regular")
            .child(format!("{points} points"))
            .child(div().flex_1())
            .child(format!("{family}, read with read-fonts"));

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::film())
            .font_family(theme::UI_FONT)
            .text_size(px(13.0))
            .text_color(theme::graphite())
            .child(title_bar)
            .child(div().flex().flex_1().min_h_0().child(sidebar).child(div().relative().flex_1().child(sheet)))
            .child(status)
    }
}
