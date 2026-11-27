//! Writes an italic UFO of a font: `italic FONT OUT.ufo [ANGLE]`.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut font = fontworks_core::open(&args[1]).expect("open");
    let (glyphs, info) = fontworks_core::italic::italicize(&font, args.get(3).map_or(12.0, |a| a.parse().unwrap()));
    font.glyphs = glyphs;
    font.set_info(info);
    fontworks_core::save_ufo(&font, &args[2]).expect("save");
}
