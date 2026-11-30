//! The Start screen: new font, open, drop a file, and recent fonts with a
//! specimen set in each. Opening anything hands the window to a Workbench.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fontworks_core::{Document, Font, PathEl};
use gpui::{
    Context, ExternalPaths, FocusHandle, FontWeight, Image, ImageFormat, PathPromptOptions, Render, SharedString, Window, canvas, div,
    img, point, prelude::*, px,
};

use crate::canvas::fill;
use crate::theme;
use crate::workbench::{NewFont, Open, Workbench};

/// What a recent row shows once its font has been read.
struct Recent {
    path: PathBuf,
    format: String,
    masters: usize,
    glyphs: usize,
    edited: String,
    specimen: Vec<(Vec<PathEl>, f32)>,
    upm: f32,
}

pub struct Start {
    recent: Vec<Result<Recent, (PathBuf, String)>>,
    focus: FocusHandle,
    /// The printer's fist, decoded once so every frame reuses the same image.
    mark: Arc<Image>,
}

/// Opens a font, UFO, SFD or designspace into documents.
pub fn open_documents(path: &Path) -> Result<(Option<fontworks_core::family::Family>, Vec<Document>), String> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("sfd"))
        && let Some((family, fonts, ..)) = fontworks_core::sfd::load_mm(path).map_err(|e| e.to_string())?
    {
        return Ok((Some(family), fonts.into_iter().map(Document::new).collect()));
    }
    if path.extension().is_some_and(|e| e == "designspace") {
        let (family, fonts) = fontworks_core::family::open_family(path).map_err(|e| e.to_string())?;
        Ok((Some(family), fonts.into_iter().map(Document::new).collect()))
    } else {
        fontworks_core::open(path).map(|f| (None, vec![Document::new(f)])).map_err(|e| e.to_string())
    }
}

fn describe(path: &Path) -> Result<Recent, (PathBuf, String)> {
    let (family, docs) = open_documents(path).map_err(|e| (path.to_path_buf(), e))?;
    let font: &Font = &docs[family.as_ref().and_then(|f| f.default_master()).unwrap_or(0)].font;
    let specimen = "Hamburgefonstiv".chars().filter_map(|c| font.index_of_char(c)).map(|i| (font.outline(i), font.glyphs[i].advance as f32)).collect();
    let ext = path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    let format = match ext.as_str() {
        "designspace" => "Designspace",
        "ufo" => "UFO 3",
        "sfd" => "FontForge",
        "otf" => "OpenType",
        "pfb" | "pfa" | "t1" => "Type 1",
        "bdf" => "BDF",
        "glyphs" | "glyphspackage" => "Glyphs",
        _ => "TrueType",
    }
    .to_string();
    let edited = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
        .map_or(String::new(), |d| match d.as_secs() {
            s if s < 3600 => format!("{} min ago", s / 60),
            s if s < 86_400 => format!("{} h ago", s / 3600),
            s => format!("{} days ago", s / 86_400),
        });
    Ok(Recent { path: path.to_path_buf(), format, masters: docs.len(), glyphs: font.glyphs.len(), edited, specimen, upm: font.info.units_per_em as f32 })
}

impl Start {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let paths = crate::prefs::get().recent;
        // Reading fonts can take a moment; rows fill in as each one loads.
        cx.spawn(async move |this, cx| {
            for path in paths {
                let row = cx.background_executor().spawn(async move { describe(&path) }).await;
                if this.update(cx, |this, cx| {
                    this.recent.push(row);
                    cx.notify();
                }).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mark = Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../assets/icon/mark.png").to_vec()));
        Start { recent: Vec::new(), focus, mark }
    }

    fn open_path(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match open_documents(&path) {
            Ok((family, docs)) => {
                crate::prefs::opened(&path);
                window.replace_root(cx, |window, cx| Workbench::new_family(family, docs, None, window, cx));
            }
            Err(e) => eprintln!("{}: {e}", path.display()),
        }
    }

    fn new_font(&mut self, _: &NewFont, window: &mut Window, cx: &mut Context<Self>) {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Documents");
        let path = (1..).map(|n| home.join(if n == 1 { "Untitled.ufo".to_string() } else { format!("Untitled {n}.ufo") })).find(|p| !p.exists()).unwrap_or_default();
        let doc = Document::new(Font::blank(path));
        window.replace_root(cx, |window, cx| Workbench::new_family(None, vec![doc], None, window, cx));
    }

    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: true, multiple: false, prompt: Some("Open".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |_, window, cx| Self::open_path(path, window, cx));
        })
        .detach();
    }
}

fn action(label: &str, keys: &str) -> gpui::Div {
    div()
        .flex()
        .justify_between()
        .px(px(14.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(theme::rule())
        .child(div().text_color(theme::ink()).font_weight(FontWeight::MEDIUM).child(label.to_string()))
        .child(div().text_color(theme::lead()).child(keys.to_string()))
}

impl Render for Start {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left = div()
            .w(px(380.0))
            .flex_none()
            .h_full()
            .p(px(40.0))
            .border_r_1()
            .border_color(theme::rule())
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .pb(px(30.0))
                    .child(img(self.mark.clone()).size(px(48.0)).flex_none())
                    .child(div().text_size(px(34.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child("Ductelle")),
            )
            .child(
                div()
                    .border_t_1()
                    .border_l_1()
                    .border_r_1()
                    .border_color(theme::rule())
                    .bg(theme::sheet())
                    .child(action("New font", "⌘N").id("new-font").on_click(cx.listener(|this, _, w, cx| this.new_font(&NewFont, w, cx))))
                    .child(action("Open…", "⌘O").id("open-font").on_click(cx.listener(|this, _, w, cx| this.open(&Open, w, cx)))),
            )
            .child(
                div()
                    .id("drop")
                    .mt(px(24.0))
                    .h(px(160.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_dashed()
                    .border_color(theme::lead())
                    .text_color(theme::lead())
                    .child("Drop a font file")
                    .drag_over::<ExternalPaths>(|d, _, _, _| d.bg(theme::faded(theme::blue(), 0.12)))
                    .on_drop(cx.listener(|_, paths: &ExternalPaths, window, cx| {
                        if let Some(p) = paths.paths().first() {
                            Self::open_path(p.clone(), window, cx);
                        }
                    })),
            );
        let header = |t: &str, w: Option<f32>| {
            let d = div().py(px(6.0)).italic().text_color(theme::lead()).child(t.to_string());
            match w {
                Some(w) => d.w(px(w)).flex_none(),
                None => d.flex_1(),
            }
        };
        let rows = self.recent.iter().enumerate().map(|(i, r)| match r {
            Ok(r) => {
                let (specimen, upm, path) = (r.specimen.clone(), r.upm, r.path.clone());
                let name = r.path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                div()
                    .id(("recent", i))
                    .flex()
                    .items_center()
                    .px(px(24.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme::rule())
                    .when(i == 0, |d| d.bg(theme::faded(theme::blue(), 0.08)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().h(px(46.0)).child(canvas(|_, _, _| {}, move |b, _, window, _| {
                                let scale = 40.0 / upm;
                                let base = b.origin.y + px(36.0);
                                specimen.iter().fold(b.origin.x, |x, (els, adv)| {
                                    fill(els, |gx, gy| point(x + px(gx as f32 * scale), base - px(gy as f32 * scale)), theme::ink(), window);
                                    x + px(adv * scale)
                                });
                            }).size_full()))
                            .child(div().flex().gap(px(8.0)).child(div().text_color(theme::ink()).font_weight(FontWeight::MEDIUM).child(name)).child(div().text_color(theme::lead()).child(format!("{} glyphs", crate::workbench::thousands(r.glyphs))))),
                    )
                    .child(div().w(px(130.0)).text_color(theme::ink()).child(r.format.clone()))
                    .child(div().w(px(90.0)).text_color(theme::ink()).child(r.masters.to_string()))
                    .child(div().w(px(110.0)).text_color(theme::ink()).child(r.edited.clone()))
                    .on_click(cx.listener(move |_, _, window, cx| Self::open_path(path.clone(), window, cx)))
                    .into_any_element()
            }
            Err((path, e)) => div()
                .px(px(24.0))
                .py(px(10.0))
                .border_b_1()
                .border_color(theme::rule())
                .text_color(theme::lead())
                .child(format!("{}  {e}", path.display()))
                .into_any_element(),
        });
        let right = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(theme::sheet())
            .child(
                div()
                    .flex()
                    .px(px(24.0))
                    .border_b_1()
                    .border_color(theme::rule())
                    .child(header("Recent", None))
                    .child(header("Format", Some(130.0)))
                    .child(header("Masters", Some(90.0)))
                    .child(header("Edited", Some(110.0))),
            )
            .children(rows);
        let count = crate::prefs::get().recent.len();
        div()
            .key_context("Start")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::new_font))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::film())
            .font_family(theme::UI_FONT)
            .text_size(px(13.0))
            .text_color(theme::graphite())
            .child(div().h(px(36.0)).flex_none().flex().items_center().pl(px(92.0)).border_b_1().border_color(theme::rule()).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child("Ductelle"))
            .child(div().flex().flex_1().min_h_0().child(left).child(right))
            .child(
                div()
                    .h(px(24.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(12.0))
                    .border_t_1()
                    .border_color(theme::rule())
                    .text_size(px(12.0))
                    .text_color(theme::lead())
                    .child(SharedString::from(format!("{count} recent font{}", if count == 1 { "" } else { "s" })))
                    .child(div().flex_1())
                    .child(SharedString::from(format!("Version {}", env!("CARGO_PKG_VERSION")))),
            )
    }
}
