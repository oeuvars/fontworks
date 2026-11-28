//! Puts an image behind a glyph, optionally traced: `bgimage FONT OUT.ufo GLYPH IMAGE [trace]`.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut font = fontworks_core::open(&a[1]).expect("open");
    let img = fontworks_core::autotrace::import(&font, std::path::Path::new(&a[4])).expect("image");
    let i = font.index_of(&a[3]).expect("glyph");
    if a.get(5).is_some() {
        font.glyphs[i].contours = fontworks_core::autotrace::trace(&img, false).expect("trace");
    }
    font.glyphs[i].image = Some(img);
    font.glyphs[i].edited = true;
    fontworks_core::save_ufo(&font, &a[2]).expect("save");
}
