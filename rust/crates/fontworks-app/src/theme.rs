//! Drafting-sheet tokens from the v2 design (`fontworks-ui-drafts/v2/drafts.html`).

use gpui::{Hsla, Rgba, rgb};

pub const UI_FONT: &str = "IBM Plex Sans Condensed";
pub const SPEC_FONT: &str = "Georgia";

pub fn film() -> Rgba {
    rgb(0xE2E6E4)
}
pub fn rule() -> Rgba {
    rgb(0xC3CAC7)
}
pub fn sheet() -> Rgba {
    rgb(0xF8F9F7)
}
pub fn ink() -> Rgba {
    rgb(0x000000)
}
pub fn graphite() -> Rgba {
    rgb(0x3A4043)
}
pub fn lead() -> Rgba {
    rgb(0x7A8286)
}
pub fn blue() -> Rgba {
    rgb(0x45B0DA)
}
pub fn blue_ink() -> Rgba {
    rgb(0x1C7EA8)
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
