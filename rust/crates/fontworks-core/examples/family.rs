//! Writes a four-master test family derived from one font, for the Masters
//! screen: `cargo run -p fontworks-core --example family -- SOURCE OUT_DIR`.
//!
//! Bold widens every glyph, Italic slants it, Bold Italic does both, so the
//! masters stay compatible. Three glyphs are broken on purpose: `g` loses a
//! point in Bold, `germandbls` swaps contours in Italic, `at` starts on a
//! different point in Bold Italic. Set `FAMILY_CLEAN=1` to skip the breakage.

use std::path::Path;

use fontworks_core::edit::{self, Selection};
use fontworks_core::{Document, Font};
use norad::designspace::{Axis, DesignSpaceDocument, Dimension, Instance, Source};

fn derive(src: &Font, widen: f32, slant: f32) -> Font {
    let mut f = src.clone();
    f.glyphs.iter_mut().for_each(|g| {
        g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| p.x = p.x * widen + p.y * slant);
        g.components.iter_mut().for_each(|c| c.transform[4] = c.transform[4] * widen + c.transform[5] * slant);
        g.advance *= widen;
        g.edited = true;
    });
    f
}

fn dims(w: f64, i: f64) -> Vec<Dimension> {
    vec![
        Dimension { name: "Weight".into(), xvalue: Some(w), ..Default::default() },
        Dimension { name: "Italic".into(), xvalue: Some(i), ..Default::default() },
    ]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (source, out) = (args.next().expect("source font"), args.next().expect("output directory"));
    let out = Path::new(&out);
    std::fs::create_dir_all(out).unwrap();
    let base = fontworks_core::open(&source).expect("source opens");
    let mut masters = vec![
        ("Regular", base.clone(), 400.0, 0.0),
        ("Bold", derive(&base, 1.08, 0.0), 700.0, 0.0),
        ("Italic", derive(&base, 1.0, 0.2), 400.0, 1.0),
        ("Bold Italic", derive(&base, 1.08, 0.2), 700.0, 1.0),
    ];
    let clean = std::env::var_os("FAMILY_CLEAN").is_some();
    let mut doc = Document::new(masters[1].1.clone());
    if let Some(g) = doc.font.index_of("g").filter(|_| !clean) {
        doc.edit(g, |g| edit::delete_points(g, &Selection::from([(0, 0)])));
    }
    masters[1].1 = doc.font;
    if let Some(g) = masters[2].1.glyphs.iter_mut().find(|g| !clean && g.name == "germandbls" && g.contours.len() > 1) {
        g.contours.reverse();
    }
    if let Some(g) = masters[3].1.glyphs.iter_mut().find(|g| !clean && g.name == "at") {
        g.contours.iter_mut().for_each(|c| c.points.rotate_left(1));
    }
    let mut ds = DesignSpaceDocument { format: 5.0, ..Default::default() };
    ds.axes = vec![
        Axis { name: "Weight".into(), tag: "wght".into(), default: 400.0, minimum: Some(400.0), maximum: Some(700.0), ..Default::default() },
        Axis { name: "Italic".into(), tag: "ital".into(), default: 0.0, minimum: Some(0.0), maximum: Some(1.0), ..Default::default() },
    ];
    masters.iter().for_each(|(name, font, w, i)| {
        let file = format!("Test-{}.ufo", name.replace(' ', ""));
        let mut font = font.clone();
        font.info.style = name.to_string();
        fontworks_core::save_ufo(&font, out.join(&file)).expect("master writes");
        ds.sources.push(Source { filename: file, stylename: Some(name.to_string()), location: dims(*w, *i), ..Default::default() });
    });
    [("Regular", 400.0, 0.0), ("Medium", 500.0, 0.0), ("SemiBold", 568.0, 0.0), ("Bold", 700.0, 0.0), ("Italic", 400.0, 1.0), ("Bold Italic", 700.0, 1.0)]
        .iter()
        .for_each(|(name, w, i)| ds.instances.push(Instance { stylename: Some(name.to_string()), location: dims(*w, *i), ..Default::default() }));
    let path = out.join("Test.designspace");
    ds.save(&path).expect("designspace writes");
    println!("{}", path.display());
}
