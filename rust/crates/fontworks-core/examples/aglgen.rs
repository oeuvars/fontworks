//! Prints a glyph-name → Unicode table from fonts with production names,
//! for `agl.rs`: `cargo run -p fontworks-core --example aglgen -- FONT...`.
fn main() {
    let mut map = std::collections::BTreeMap::new();
    std::env::args().skip(1).for_each(|p| {
        let f = fontworks_core::open(&p).unwrap();
        f.glyphs.iter().filter(|g| g.unicodes.len() == 1 && !g.name.starts_with("uni") && !g.name.starts_with("glyph") && !g.name.contains('.')).for_each(|g| {
            map.entry(g.name.clone()).or_insert(g.unicodes[0] as u32);
        });
    });
    println!("//! Glyph names to Unicode values for names without a `uniXXXX` form,\n//! generated from Georgia, Times New Roman and STIX by `examples/aglgen.rs`.\n\npub const NAMES: &[(&str, u32)] = &[");
    map.iter().for_each(|(n, u)| println!("    ({n:?}, 0x{u:04X}),"));
    println!("];");
}
