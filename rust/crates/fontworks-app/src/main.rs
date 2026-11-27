//! Fontworks desktop app.
//!
//! Usage: `fontworks-app [FONT] [GLYPH]`. FONT is a `.ttf`, `.otf`, `.ufo`,
//! `.sfd` or `.designspace`;
//! GLYPH is a character or glyph name to open in Drawing. Without GLYPH the
//! app opens on the Glyphs screen. Defaults to Georgia on macOS.

mod canvas;
mod overview;
mod spacing;
mod textedit;
mod theme;
mod workbench;

use std::borrow::Cow;

use fontworks_core::Document;
use gpui::{
    App, AppContext, Application, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions,
    actions, point, px, size,
};

use crate::workbench::{CloseTab, CopyGlyph, Export, Open, OpenSelected, Palette, PasteGlyph, Redo, RunScript, Save, SaveAsUfo, Undo, Workbench};

const DEFAULT_FONT: &str = "/System/Library/Fonts/Supplemental/Georgia.ttf";

actions!(fontworks, [Quit]);

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| DEFAULT_FONT.to_string());
    let glyph_arg = args.next();
    let (family, fonts) = if path.ends_with(".designspace") {
        let (f, fonts) = fontworks_core::family::open_family(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        (Some(f), fonts)
    } else {
        (None, vec![fontworks_core::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"))])
    };
    let font = &fonts[family.as_ref().and_then(|f| f.default_master()).unwrap_or(0)];
    let glyph = glyph_arg.map(|a| {
        font.index_of(&a)
            .or_else(|| a.chars().next().filter(|_| a.chars().count() == 1).and_then(|c| font.index_of_char(c)))
            .unwrap_or_else(|| panic!("{path} has no glyph {a:?}"))
    });
    let docs: Vec<Document> = fonts.into_iter().map(Document::new).collect();

    Application::new().run(move |cx: &mut App| {
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSansCondensed-Regular.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSansCondensed-Italic.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSansCondensed-Medium.ttf").as_slice()),
            ])
            .expect("bundled UI fonts load");

        cx.bind_keys([
            KeyBinding::new("cmd-o", Open, None),
            KeyBinding::new("cmd-s", Save, None),
            KeyBinding::new("cmd-shift-s", SaveAsUfo, None),
            KeyBinding::new("cmd-z", Undo, None),
            KeyBinding::new("cmd-shift-z", Redo, None),
            KeyBinding::new("enter", OpenSelected, Some("Glyphs")),
            KeyBinding::new("cmd-w", CloseTab, None),
            KeyBinding::new("cmd-e", Export, None),
            KeyBinding::new("cmd-r", RunScript, None),
            KeyBinding::new("cmd-k", Palette, None),
            KeyBinding::new("cmd-c", CopyGlyph, Some("Glyphs")),
            KeyBinding::new("cmd-v", PasteGlyph, Some("Glyphs")),
            KeyBinding::new("cmd-c", CopyGlyph, Some("Drawing")),
            KeyBinding::new("cmd-v", PasteGlyph, Some("Drawing")),
            KeyBinding::new("cmd-q", Quit, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.set_menus(vec![
            Menu { name: "Fontworks".into(), items: vec![MenuItem::action("Quit Fontworks", Quit)] },
            Menu {
                name: "File".into(),
                items: vec![MenuItem::action("Open…", Open), MenuItem::action("Save", Save), MenuItem::action("Save as UFO", SaveAsUfo), MenuItem::action("Export…", Export), MenuItem::separator(), MenuItem::action("Close Glyph", CloseTab)],
            },
            Menu { name: "Edit".into(), items: vec![MenuItem::action("Undo", Undo), MenuItem::action("Redo", Redo), MenuItem::separator(), MenuItem::action("Copy Glyph", CopyGlyph), MenuItem::action("Paste Glyph", PasteGlyph), MenuItem::separator(), MenuItem::action("Commands…", Palette)] },
            Menu { name: "Script".into(), items: vec![MenuItem::action("Run Script", RunScript)] },
        ]);

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1440.0), px(900.0)), cx))),
            titlebar: Some(TitlebarOptions {
                title: Some("Fontworks".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(12.0))),
            }),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| cx.new(|cx| Workbench::new_family(family, docs, glyph, window, cx))).expect("window opens");
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.activate(true);
    });
}
