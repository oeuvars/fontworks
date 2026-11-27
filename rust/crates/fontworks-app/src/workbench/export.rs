//! The Export sheet: formats, masters and destination, run with fontc on a
//! background thread after saving the sources.

use std::path::PathBuf;

use fontworks_core::export::{Format, Job, Outcome, Source as JobSource, planned_files, run};
use fontworks_core::problems::Severity;
use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};

use super::{Screen, Workbench};
use crate::theme;

pub(crate) struct Sheet {
    formats: Vec<Format>,
    masters: Vec<bool>,
    check_first: bool,
    running: bool,
    results: Option<Vec<Outcome>>,
}

fn check_box(label: String, on: bool) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .py(px(3.0))
        .child(div().w(px(12.0)).h(px(12.0)).border_1().border_color(theme::graphite()).when(on, |d| d.bg(theme::ink())))
        .child(label)
}

impl Workbench {
    pub(super) fn open_export(&mut self, cx: &mut Context<Self>) {
        if !self.commit_editing(cx) {
            return;
        }
        let mut formats = vec![Format::Ttf, Format::Woff2];
        if self.family.is_some() {
            formats.push(Format::VariableTtf);
        }
        self.export = Some(Sheet { formats, masters: vec![true; self.masters.len()], check_first: true, running: false, results: None });
        cx.notify();
    }

    fn export_folder(&self, cx: &Context<Self>) -> PathBuf {
        let source = self.family.as_ref().map_or_else(|| self.doc.read(cx).font.path.clone(), |f| f.path.clone());
        source.parent().map_or_else(|| PathBuf::from("export"), |p| p.join("export"))
    }

    fn export_job(&self, cx: &Context<Self>) -> Option<Job> {
        let sheet = self.export.as_ref()?;
        let font = &self.doc.read(cx).font;
        let masters = self
            .masters
            .iter()
            .enumerate()
            .filter(|(i, _)| sheet.masters.get(*i).copied().unwrap_or(false))
            .map(|(i, m)| {
                let f = &m.read(cx).font;
                let style = self.family.as_ref().map_or_else(|| f.info.style.clone(), |fam| fam.masters[i].name.clone());
                JobSource { style: if style.is_empty() { "Regular".into() } else { style }, ufo: f.path.clone() }
            })
            .collect();
        Some(Job {
            family: font.info.family.clone(),
            masters,
            designspace: self.family.as_ref().map(|f| f.path.clone()),
            axes: self.family.as_ref().map_or_else(Vec::new, |f| f.axes.iter().map(|a| a.tag.clone()).collect()),
            formats: sheet.formats.clone(),
            folder: self.export_folder(cx),
        })
    }

    fn start_export(&mut self, cx: &mut Context<Self>) {
        // Exports read saved sources, so save every changed master first.
        let failed = self.masters.iter().filter(|m| m.read(cx).is_dirty()).cloned().collect::<Vec<_>>().into_iter().find_map(|m| m.update(cx, |doc, _| doc.save().err()));
        if let Some(e) = failed {
            self.message = Some((format!("Not exported: {e}"), true));
            cx.notify();
            return;
        }
        let Some(job) = self.export_job(cx) else { return };
        if let Some(s) = &mut self.export {
            (s.running, s.results) = (true, None);
        }
        cx.spawn(async move |this, cx| {
            let outcomes = cx.background_executor().spawn(async move { run(&job) }).await;
            let _ = this.update(cx, |this, cx| {
                let ok = outcomes.iter().filter(|o| o.result.is_ok()).count();
                this.message = Some((format!("Exported {ok} of {} files", outcomes.len()), ok < outcomes.len()));
                if let Some(s) = &mut this.export {
                    (s.running, s.results) = (false, Some(outcomes));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn export_sheet(&mut self, cx: &Context<Self>) -> Option<AnyElement> {
        self.export.as_ref()?;
        let errors = self.all_problems(cx).iter().filter(|p| p.severity == Severity::Error).count();
        let binary = self.masters.iter().any(|m| !matches!(m.read(cx).font.source, fontworks_core::Source::Ufo(_)));
        let job = self.export_job(cx)?;
        let files = planned_files(&job);
        let sheet = self.export.as_ref()?;
        let blocked = binary || (sheet.check_first && errors > 0) || files.is_empty() || sheet.running;
        let family = self.doc.read(cx).font.info.family.clone();
        let has_family = self.family.is_some();
        let format_rows = Format::ALL.iter().filter(|f| has_family || **f != Format::VariableTtf).map(|&f| {
            let on = sheet.formats.contains(&f);
            check_box(f.label().to_string(), on).id(SharedString::from(format!("fmt-{f:?}"))).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(s) = &mut this.export {
                    if let Some(i) = s.formats.iter().position(|x| *x == f) {
                        s.formats.remove(i);
                    } else {
                        s.formats.push(f);
                    }
                }
                cx.notify();
            }))
        });
        let master_rows = self.masters.iter().enumerate().map(|(i, m)| {
            let name = self.family.as_ref().map_or_else(|| m.read(cx).font.info.style.clone(), |f| f.masters[i].name.clone());
            check_box(name, sheet.masters.get(i).copied().unwrap_or(false)).id(("exp-master", i)).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(s) = &mut this.export
                    && let Some(m) = s.masters.get_mut(i)
                {
                    *m = !*m;
                }
                cx.notify();
            }))
        });
        let footer_note = if binary {
            "Export compiles UFO sources. Save as UFO first.".to_string()
        } else if sheet.check_first && errors > 0 {
            format!("{errors} error{} stop the export.", if errors == 1 { "" } else { "s" })
        } else if sheet.running {
            "Compiling with fontc…".to_string()
        } else {
            String::new()
        };
        let results = sheet.results.as_ref().map(|rs| {
            div().flex().flex_col().px(px(16.0)).py(px(8.0)).border_t_1().border_color(theme::rule()).children(rs.iter().map(|o| {
                let name = o.file.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                let (text, bad) = match &o.result {
                    Ok(0) => (name, false),
                    Ok(n) => (format!("{name}  {} KB", n / 1024), false),
                    Err(e) => (format!("{name}  {e}"), true),
                };
                div().text_color(if bad { theme::red() } else { theme::ink() }).whitespace_nowrap().overflow_hidden().child(text)
            }))
        });
        let folder = job.folder.display().to_string();
        let check_first = sheet.check_first;
        let panel = div()
            .absolute()
            .top(px(70.0))
            .left(px(120.0))
            .w(px(720.0))
            .bg(theme::sheet())
            .border_1()
            .border_color(theme::graphite())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme::rule())
                    .child(div().text_color(theme::ink()).child(format!("Export {family}")))
                    .child(div().text_color(theme::lead()).child(format!("{} files", files.len()))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(30.0))
                    .px(px(16.0))
                    .py(px(12.0))
                    .child(
                        div()
                            .w(px(260.0))
                            .flex()
                            .flex_col()
                            .child(div().italic().text_color(theme::lead()).pb(px(4.0)).child("Formats"))
                            .children(format_rows)
                            .child(div().italic().text_color(theme::lead()).pt(px(10.0)).pb(px(4.0)).child("Masters"))
                            .children(master_rows),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().italic().text_color(theme::lead()).pb(px(4.0)).child("Processing"))
                            .child(check_box("Check problems first".into(), check_first).id("check-first").on_click(cx.listener(|this, _, _, cx| {
                                if let Some(s) = &mut this.export {
                                    s.check_first = !s.check_first;
                                }
                                cx.notify();
                            })))
                            .child(div().italic().text_color(theme::lead()).pt(px(10.0)).pb(px(4.0)).child("Destination"))
                            .child(div().text_color(theme::ink()).child(folder))
                            .child(div().font_family("Menlo").text_size(px(12.0)).text_color(theme::graphite()).pt(px(4.0)).child("{family}-{style}.{ext}")),
                    ),
            )
            .children(results)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(theme::rule())
                    .child(div().flex_1().text_color(if blocked && !sheet.running { theme::red() } else { theme::lead() }).child(footer_note))
                    .when(errors > 0 && check_first, |d| {
                        d.child(div().id("show-problems").underline().text_color(theme::blue_ink()).child("Show problems").on_click(cx.listener(|this, _, _, cx| {
                            this.export = None;
                            this.go(Screen::Problems, cx);
                        })))
                    })
                    .child(div().id("export-cancel").px(px(12.0)).py(px(4.0)).border_1().border_color(theme::graphite()).child("Close").on_click(cx.listener(|this, _, _, cx| {
                        this.export = None;
                        cx.notify();
                    })))
                    .child(
                        div()
                            .id("export-run")
                            .px(px(12.0))
                            .py(px(4.0))
                            .bg(if blocked { theme::lead() } else { theme::ink() })
                            .text_color(theme::sheet())
                            .child(format!("Export {} files", files.len()))
                            .when(!blocked, |d| d.on_click(cx.listener(|this, _, _, cx| this.start_export(cx)))),
                    ),
            );
        // The scrim takes every click so nothing under the sheet reacts.
        Some(div().id("export-scrim").absolute().size_full().occlude().bg(theme::faded(theme::film(), 0.7)).child(panel).into_any_element())
    }
}
