//! Writes a proof sheet: `proof FONT OUT.pdf [display|glyph NAME|sizes NAME|sample TEXT]`.
use fontworks_core::print::{pdf, Sheet};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let font = fontworks_core::open(&a[1]).expect("open");
    let sheet = match a.get(3).map(String::as_str) {
        Some("glyph") => Sheet::Glyphs(vec![a[4].clone()]),
        Some("sizes") => Sheet::MultiSize(vec![a[4].clone()]),
        Some("sample") => Sheet::Sample { text: a[4].clone(), sizes: vec![36.0, 24.0, 12.0] },
        _ => Sheet::FontDisplay { size: 18.0 },
    };
    std::fs::write(&a[2], pdf(&font, &sheet)).expect("write");
}
