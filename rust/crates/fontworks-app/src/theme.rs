//! Drafting-sheet tokens from the v2 design (`design/v2/drafts.html`), in
//! the three sheets Prefs offers: Film, Vellum and Night film.

use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{Hsla, Rgba, rgb};

pub const UI_FONT: &str = "IBM Plex Sans Condensed";

pub const NAMES: [&str; 3] = ["Film", "Vellum", "Night film"];

/// film, rule, sheet, ink, graphite, lead for each sheet.
const SHEETS: [[u32; 6]; 3] = [
    [0xE2E6E4, 0xC3CAC7, 0xF8F9F7, 0x000000, 0x3A4043, 0x7A8286],
    [0xE9E4D8, 0xCFC8B8, 0xFBF8F1, 0x1E1A14, 0x3B352C, 0x857C6C],
    [0x1B1F21, 0x3A4245, 0x262B2E, 0xF1F4F3, 0xC9D1D3, 0x8B9497],
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub fn set(index: usize) {
    CURRENT.store(index.min(SHEETS.len() - 1), Ordering::Relaxed);
}

pub fn current() -> usize {
    CURRENT.load(Ordering::Relaxed)
}

fn token(i: usize) -> Rgba {
    rgb(SHEETS[current()][i])
}

/// A sheet's colours for the swatch in Prefs: film, sheet, graphite.
pub fn swatch(index: usize) -> [Rgba; 3] {
    let s = SHEETS[index];
    [rgb(s[0]), rgb(s[2]), rgb(s[4])]
}

pub fn film() -> Rgba {
    token(0)
}
pub fn rule() -> Rgba {
    token(1)
}
pub fn sheet() -> Rgba {
    token(2)
}
pub fn ink() -> Rgba {
    token(3)
}
pub fn graphite() -> Rgba {
    token(4)
}
pub fn lead() -> Rgba {
    token(5)
}
pub fn blue() -> Rgba {
    rgb(0x45B0DA)
}
pub fn blue_ink() -> Rgba {
    if current() == 2 { rgb(0x6CC3E6) } else { rgb(0x1C7EA8) }
}
pub fn red() -> Rgba {
    rgb(0xCF2A2F)
}

/// Same hue at a lower alpha, for guide lines drawn over the sheet.
pub fn faded(color: Rgba, alpha: f32) -> Hsla {
    let mut c: Hsla = color.into();
    c.a = alpha;
    c
}
