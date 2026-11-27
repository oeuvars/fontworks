//! The Scripts screen: Rhai scripts kept in a `scripts` folder beside the
//! font, an editor, a console, and the API reference.

use std::path::PathBuf;

use fontworks_core::script::{API, RunResult};
use gpui::{AnyElement, Context, div, prelude::*, px};

use super::features::Code;
use super::{Workbench, cell, group};
use crate::theme;

const SEEDS: [(&str, &str); 3] = [
    (
        "set_sidebearings.rhai",
        "// Copy sidebearings from each control glyph to its kerning group\nlet spacing = #{ n: [82, 82], o: [60, 60], H: [96, 96] };\n\nfor control in spacing.keys() {\n    for glyph in font.group_of(control) {\n        glyph.left_bearing = spacing[control][0];\n        glyph.right_bearing = spacing[control][1];\n    }\n}\n\nprint(`Updated ${font.edited_count} glyphs`);\n",
    ),
    (
        "report_widths.rhai",
        "// Print the advance of every lowercase letter\nfor name in font.glyph_names() {\n    if name.len() == 1 && name >= \"a\" && name <= \"z\" {\n        print(`${name} ${font.glyph(name).width}`);\n    }\n}\n",
    ),
    ("tighten_caps.rhai", "// Tighten AV-style pairs by 10 units\nfor pair in [[\"A\", \"V\"], [\"A\", \"W\"], [\"L\", \"T\"], [\"T\", \"o\"]] {\n    font.set_kern(pair[0], pair[1], font.kern(pair[0], pair[1]) - 10);\n}\n"),
];

#[derive(Default)]
pub(crate) struct Library {
    scripts: Vec<(String, String)>,
    current: usize,
    dir: Option<PathBuf>,
    pub console: Vec<String>,
    pub last: Option<RunResult>,
}

impl Library {
    /// Reads `.rhai` files from `dir`, or starts with the seed scripts.
    fn load(&mut self, dir: PathBuf) {
        let mut found: Vec<(String, String)> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == "rhai"))
                    .filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path()).ok()?)))
                    .collect()
            })
            .unwrap_or_default();
        found.sort();
        if found.is_empty() {
            found = SEEDS.iter().map(|(n, s)| (n.to_string(), s.to_string())).collect();
        }
        self.scripts = found;
        self.dir = Some(dir);
    }

    pub fn count(&self) -> usize {
        if self.scripts.is_empty() { SEEDS.len() } else { self.scripts.len() }
    }

    pub fn current(&self) -> &str {
        self.scripts.get(self.current).map_or(SEEDS[0].1, |s| s.1.as_str())
    }

    fn name(&self) -> &str {
        self.scripts.get(self.current).map_or(SEEDS[0].0, |s| s.0.as_str())
    }

    pub fn set_current(&mut self, text: String) {
        if let Some(s) = self.scripts.get_mut(self.current) {
            s.1 = text;
        }
    }

    /// Writes the current script to the folder, creating it if needed.
    fn save_current(&self) -> std::io::Result<PathBuf> {
        let dir = self.dir.clone().unwrap_or_else(|| PathBuf::from("scripts"));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(self.name());
        std::fs::write(&path, self.current())?;
        Ok(path)
    }
}

impl Workbench {
    fn ensure_scripts(&mut self, cx: &Context<Self>) {
        if self.scripts.dir.is_none() {
            let path = &self.doc.read(cx).font.path;
            let dir = path.parent().map_or_else(|| PathBuf::from("scripts"), |p| p.join("scripts"));
            self.scripts.load(dir);
        }
    }

    /// Runs the current script on the active font: saved to disk first, then
    /// one undo step for everything it changed.
    pub(super) fn run_script(&mut self, cx: &mut Context<Self>) {
        if self.screen != super::Screen::Scripts || !self.commit_editing(cx) {
            return;
        }
        self.ensure_scripts(cx);
        let saved = self.scripts.save_current();
        let source = self.scripts.current().to_string();
        let result = self.doc.update(cx, |doc, cx| {
            cx.notify();
            fontworks_core::script::run(doc, &source)
        });
        let name = self.scripts.name().to_string();
        self.scripts.console.push(format!(">>> run {name}"));
        if let Err(e) = saved {
            self.scripts.console.push(format!("not saved: {e}"));
        }
        self.scripts.console.extend(result.output.iter().cloned());
        if let Some((e, _)) = &result.error {
            self.scripts.console.push(e.clone());
        }
        self.scripts.last = Some(result);
        cx.notify();
    }

    pub(super) fn scripts_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let names: Vec<String> = if self.scripts.scripts.is_empty() {
            SEEDS.iter().map(|s| s.0.to_string()).collect()
        } else {
            self.scripts.scripts.iter().map(|s| s.0.clone()).collect()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(group("In this font"))
            .children(names.into_iter().enumerate().map(|(i, n)| {
                let on = i == self.scripts.current;
                div()
                    .id(("script", i))
                    .px(px(16.0))
                    .py(px(4.0))
                    .font_family("Menlo")
                    .text_size(px(12.0))
                    .text_color(if on { theme::ink() } else { theme::graphite() })
                    .when(on, |d| d.bg(theme::sheet()).border_l_2().border_color(theme::ink()))
                    .child(n)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.commit_editing(cx) {
                            this.scripts.current = i;
                        }
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    pub(super) fn scripts_screen(&mut self, cx: &Context<Self>) -> AnyElement {
        self.ensure_scripts(cx);
        let text = match &self.editing {
            Some(super::Editing::Script(t)) => t.text.clone(),
            _ => self.scripts.current().to_string(),
        };
        let marks: Vec<(usize, String, bool)> = self
            .scripts
            .last
            .as_ref()
            .and_then(|r| r.error.as_ref())
            .and_then(|(m, line)| line.map(|l| (l, m.clone(), true)))
            .into_iter()
            .collect();
        let code = self.code_view(Code::Script, text, marks, cx);
        let strip = div()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(theme::rule())
            .child(div().font_family("Menlo").text_size(px(12.0)).text_color(theme::ink()).child(self.scripts.name().to_string()))
            .child(div().text_color(theme::lead()).child("Rhai"))
            .child(div().flex_1())
            .child(
                div()
                    .id("run-script")
                    .px(px(12.0))
                    .py(px(3.0))
                    .bg(theme::ink())
                    .text_color(theme::sheet())
                    .child("Run ⌘R")
                    .on_click(cx.listener(|this, _, _, cx| this.run_script(cx))),
            );
        let console = div()
            .h(px(170.0))
            .flex_none()
            .border_t_1()
            .border_color(theme::rule())
            .child(div().px(px(12.0)).py(px(5.0)).border_b_1().border_color(theme::rule()).text_color(theme::ink()).child("Console"))
            .child(
                div()
                    .id("console")
                    .h(px(130.0))
                    .overflow_y_scroll()
                    .px(px(12.0))
                    .py(px(6.0))
                    .font_family("Menlo")
                    .text_size(px(12.0))
                    .children(self.scripts.console.iter().rev().take(200).rev().map(|l| {
                        div().text_color(if l.starts_with(">>>") { theme::lead() } else { theme::ink() }).child(l.clone())
                    })),
            );
        let last = self.scripts.last.as_ref();
        let api = div().flex().flex_col().children(API.iter().map(|(sig, what)| {
            div()
                .px(px(14.0))
                .py(px(5.0))
                .border_b_1()
                .border_color(theme::rule())
                .child(div().font_family("Menlo").text_size(px(12.0)).text_color(theme::ink()).child(sig.to_string()))
                .child(div().text_color(theme::lead()).child(what.to_string()))
        }));
        let inspector = div()
            .w(px(330.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::rule())
            .child(div().px(px(14.0)).py(px(10.0)).italic().text_color(theme::lead()).border_b_1().border_color(theme::rule()).child("API"))
            .child(api)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .border_t_1()
                    .border_color(theme::graphite())
                    .child(cell("Last run", last.map_or("None".to_string(), |r| if r.error.is_some() { "Failed".to_string() } else { format!("{} glyphs", r.changed) }), last.is_some()))
                    .child(cell("Time", last.map_or("None".to_string(), |r| format!("{:.2} s", r.millis / 1000.0)), false))
                    .child(cell("Undo", "One step", false)),
            );
        div()
            .size_full()
            .flex()
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(strip).child(code).child(console))
            .child(inspector)
            .into_any_element()
    }
}
