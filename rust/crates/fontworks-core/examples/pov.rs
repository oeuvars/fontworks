//! FontForge's point-of-view projection (SPLPoV) on every glyph's
//! foreground, origin given: `pov FONT OUT.sfd X Y Z DIRECTION TILT D`.
use fontworks_core::splineutil::nonlineartrans::{pov_contours, Origin, Pov};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n = |i: usize| a[i].parse::<f64>().expect("number");
    let mut font = fontworks_core::open(&a[1]).expect("open");
    let pov = Pov { xorigin: Origin::Value, yorigin: Origin::Value, x: n(3), y: n(4), z: n(5), direction: n(6), tilt: n(7), d: n(8) };
    let order2 = fontworks_core::order2::is_quadratic_font(&font);
    for g in font.glyphs.iter_mut() {
        if !g.contours.is_empty() {
            pov_contours(g, order2, &pov);
            g.mark_changed();
        }
    }
    fontworks_core::generate::generate(&font, std::path::Path::new(&a[2]), &[]).expect("save");
}
