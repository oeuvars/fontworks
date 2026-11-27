//! Fontworks desktop app.
//!
//! Usage: `fontworks-app [FONT.ttf] [CHARACTER]`. Defaults to Georgia's `a`
//! on macOS.

mod canvas;
mod theme;
mod workbench;

use std::borrow::Cow;

use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px,
    size,
};

use crate::canvas::GlyphEditor;
use crate::workbench::Workbench;

const DEFAULT_FONT: &str = "/System/Library/Fonts/Supplemental/Georgia.ttf";

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| DEFAULT_FONT.to_string());
    let character = args.next().and_then(|s| s.chars().next()).unwrap_or('a');
    let data = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    let (font_file, glyph) =
        fontworks_core::load_glyph(&data, character).unwrap_or_else(|e| panic!("{path}: {e}"));

    Application::new().run(move |cx: &mut App| {
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSansCondensed-Regular.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSansCondensed-Italic.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSansCondensed-Medium.ttf").as_slice()),
            ])
            .expect("bundled UI fonts load");

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1440.0), px(900.0)), cx))),
            titlebar: Some(TitlebarOptions {
                title: Some("Fontworks".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(12.0))),
            }),
            ..Default::default()
        };
        cx.open_window(options, |_, cx| {
            let editor = cx.new(|_| GlyphEditor::new(font_file, glyph));
            cx.new(|cx| Workbench::new(editor, cx))
        })
        .expect("window opens");
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.activate(true);
    });
}
