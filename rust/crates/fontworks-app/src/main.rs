//! Ductelle, the desktop app.
//!
//! Usage: `fontworks-app [FONT] [GLYPH]`. FONT is a `.ttf`, `.otf`, `.ufo`,
//! `.sfd` or `.designspace`;
//! GLYPH is a character or glyph name to open in Drawing. Without GLYPH the
//! app opens on the Glyphs screen; without FONT, on the Start screen.

mod canvas;
mod overview;
mod prefs;
mod spacing;
mod start;
mod textedit;
mod theme;
mod workbench;

use std::borrow::Cow;

use gpui::{
    App, AppContext, Application, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions,
    actions, point, px, size,
};

use crate::workbench::{CloseTab, CopyGlyph, CutGlyph, Export, NewFont, Open, OpenSelected, Palette, PasteGlyph, Redo, RunScript, Save, SaveAsUfo, Settings, Undo, Workbench};

actions!(fontworks, [Quit]);

/// Every Ductelle window: 1440 by 900, centred, with the title bar drawn
/// by the app.
pub fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1440.0), px(900.0)), cx))),
        titlebar: Some(TitlebarOptions {
            title: Some("Ductelle".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.0), px(12.0))),
        }),
        ..Default::default()
    }
}

fn main() {
    // Scripts run without a window, as `fontforge -script` does.
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = fontworks_core::ffscript::cli(&argv) {
        std::process::exit(code);
    }
    let mut args = std::env::args().skip(1);
    let path = args.next();
    let glyph_arg = args.next();
    // With a file, open it; without one, show the Start screen.
    let opened = path.as_ref().map(|p| {
        let (family, docs) = start::open_documents(std::path::Path::new(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
        prefs::opened(std::path::Path::new(p));
        let font = &docs[family.as_ref().and_then(|f| f.default_master()).unwrap_or(0)].font;
        let glyph = glyph_arg.map(|a| {
            font.index_of(&a)
                .or_else(|| a.chars().next().filter(|_| a.chars().count() == 1).and_then(|c| font.index_of_char(c)))
                .unwrap_or_else(|| panic!("{p} has no glyph {a:?}"))
        });
        (family, docs, glyph)
    });
    theme::set(prefs::get().theme);

    Application::new().run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        set_dock_icon();
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSansCondensed-Regular.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSansCondensed-Italic.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSansCondensed-Medium.ttf").as_slice()),
            ])
            .expect("bundled UI fonts load");

        cx.bind_keys([
            KeyBinding::new("cmd-o", Open, None),
            KeyBinding::new("cmd-n", NewFont, None),
            KeyBinding::new("cmd-,", Settings, None),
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
            KeyBinding::new("cmd-x", CutGlyph, Some("Glyphs")),
            KeyBinding::new("cmd-x", CutGlyph, Some("Drawing")),
            KeyBinding::new("cmd-q", Quit, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.set_menus(vec![
            Menu { name: "Ductelle".into(), items: vec![MenuItem::action("Settings…", Settings), MenuItem::separator(), MenuItem::action("Quit Ductelle", Quit)] },
            Menu {
                name: "File".into(),
                items: vec![MenuItem::action("New Font", NewFont), MenuItem::action("Open…", Open), MenuItem::action("Save", Save), MenuItem::action("Save as UFO", SaveAsUfo), MenuItem::action("Export…", Export), MenuItem::separator(), MenuItem::action("Close Glyph", CloseTab)],
            },
            Menu { name: "Edit".into(), items: vec![MenuItem::action("Undo", Undo), MenuItem::action("Redo", Redo), MenuItem::separator(), MenuItem::action("Cut Glyph", CutGlyph), MenuItem::action("Copy Glyph", CopyGlyph), MenuItem::action("Paste Glyph", PasteGlyph), MenuItem::separator(), MenuItem::action("Commands…", Palette)] },
            Menu { name: "Script".into(), items: vec![MenuItem::action("Run Script", RunScript)] },
        ]);

        let options = window_options(cx);
        match opened {
            Some((family, docs, glyph)) => {
                cx.open_window(options, |window, cx| cx.new(|cx| Workbench::new_family(family, docs, glyph, window, cx))).expect("window opens");
            }
            None => {
                cx.open_window(options, |window, cx| cx.new(|cx| start::Start::new(window, cx))).expect("window opens");
            }
        }
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.activate(true);
    });
}

/// Puts the printer's fist in the Dock. A bundled .app takes its icon from
/// AppIcon.icns; a bare binary from `cargo run` has none until it is set here.
#[cfg(target_os = "macos")]
fn set_dock_icon() {
    use cocoa::appkit::{NSApp, NSApplication, NSImage};
    use cocoa::base::nil;
    use cocoa::foundation::NSData;

    let png = include_bytes!("../assets/icon/glass/dock.png");
    // SAFETY: called on the main thread inside the running application, with a
    // byte buffer that NSData copies before returning.
    unsafe {
        let data = NSData::dataWithBytes_length_(nil, png.as_ptr().cast(), png.len() as u64);
        let image = NSImage::initWithData_(NSImage::alloc(nil), data);
        if image != nil {
            NSApp().setApplicationIconImage_(image);
        }
    }
}
