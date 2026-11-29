//! Writes a UFO whose `a` has more than 2,000 points, for measuring drawing
//! speed: `cargo run -p fontworks-core --example dense -- SOURCE OUT.ufo`.

use fontworks_core::{Document, edit};

fn main() {
    let mut args = std::env::args().skip(1);
    let (source, out) = (args.next().expect("source font"), args.next().expect("output UFO"));
    let mut doc = Document::new(fontworks_core::open(&source).expect("source opens"));
    let a = doc.font.index_of("a").expect("font has an a");
    doc.edit(a, |g| {
        (0..170).for_each(|i| {
            let (x, y) = ((i % 17) as f64 * 60.0, (i / 17) as f64 * 120.0);
            edit::add_ellipse(g, (x, y), (x + 50.0, y + 100.0), false);
        });
    });
    let points = doc.font.glyphs[a].point_count();
    fontworks_core::save_ufo(&doc.font, &out).expect("UFO writes");
    println!("{out}: a has {points} points");
}
