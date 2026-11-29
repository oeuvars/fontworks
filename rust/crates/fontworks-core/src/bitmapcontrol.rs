//! Creating and regenerating bitmap strikes from outlines, ported from
//! bitmapcontrol.c: `SFFigureBitmaps` (Python's `bitmapSizes`, the
//! scripting `BitmapsAvail`), `FVRegenBitmaps` and `ReplaceBDFC`
//! (`regenBitmaps`, `BitmapsRegen`), with FreeType's hinted rendering
//! (`SplineFontFreeTypeRasterize`) and the fallbacks FontForge takes
//! without it (`SplineFontFreeTypeRasterizeNoHints`, then its own
//! rasterizer).
//!
//! Sizes are FontForge's: pixel size in the low 16 bits, bit depth above
//! (0 meaning 1). The font model keeps 1-bit strikes only, so greymap
//! sizes are rasterized but not stored.

use crate::font::Font;
use crate::freetype;
use crate::splinefill::{self, BdfChar};

/// Pixel size and depth of a FontForge size word.
pub fn split(size: i32) -> (u16, u8) {
    let depth = (size >> 16) as u8;
    ((size & 0xffff) as u16, if depth == 0 { 1 } else { depth })
}

/// One glyph as a strike at `pixelsize` and `depth`, as
/// `SplineFontFreeTypeRasterize` renders it with a FreeType context, else
/// `SplineCharFreeTypeRasterizeNoHints`, else FontForge's rasterizer.
fn render(font: &Font, ctx: Option<&freetype::Context>, glyphs: &splinefill::Glyphs, index: usize, pixelsize: u16, depth: u8) -> BdfChar {
    let px = pixelsize as i32;
    match ctx {
        Some(c) => c.rasterize(font, glyphs, index, px, 72, depth),
        None => freetype::rasterize_no_hints(font, index, px, 72, depth).unwrap_or_else(|| if depth == 1 { glyphs.rasterize(font, index, px as f64) } else { glyphs.anti_alias(font, index, px, 1 << (depth / 2)) }),
    }
}

fn store(font: &mut Font, pixelsize: u16, depth: u8, index: usize, c: &BdfChar) {
    if depth != 1 {
        return;
    }
    let name = font.glyphs[index].name.clone();
    font.strikes.entry(pixelsize).or_default().insert(name, c.to_bitmap());
}

/// `SFFigureBitmaps`: keeps the strikes `sizes` names, drops the rest and
/// adds the missing ones, rasterized from every glyph worth outputting
/// when `rasterize`, else empty (`BDFNew`).
pub fn figure_bitmaps(font: &mut Font, sizes: &[i32], rasterize: bool) {
    let wanted: Vec<(u16, u8)> = sizes.iter().map(|&s| split(s)).collect();
    font.strikes.retain(|p, _| wanted.iter().any(|w| *w == (*p, 1)));
    let missing: Vec<(u16, u8)> = wanted.iter().copied().filter(|(p, d)| *d != 1 || !font.strikes.contains_key(p)).collect();
    if missing.is_empty() {
        return;
    }
    if !rasterize {
        missing.iter().filter(|(_, d)| *d == 1).for_each(|(p, _)| drop(font.strikes.entry(*p).or_default()));
        return;
    }
    let ctx = freetype::context(font, None);
    let glyphs = splinefill::Glyphs::new(font);
    let snapshot = font.clone();
    missing.iter().for_each(|&(p, d)| {
        if d == 1 {
            font.strikes.entry(p).or_default();
        }
        (0..snapshot.glyphs.len()).filter(|&i| snapshot.worth_outputting(i)).for_each(|i| {
            let c = render(&snapshot, ctx.as_ref(), &glyphs, i, p, d);
            store(font, p, d, i, &c);
        });
    });
}

/// `FVRegenBitmaps` for the glyphs `selected` (font order): each strike in
/// `sizes` gets them rendered again from the outlines. Fails, as FontForge
/// does, when a size has no strike yet.
pub fn regen_bitmaps(font: &mut Font, sizes: &[i32], selected: &[usize]) -> Result<(), String> {
    let wanted: Vec<(u16, u8)> = sizes.iter().map(|&s| split(s)).collect();
    if let Some((p, d)) = wanted.iter().find(|(p, d)| *d != 1 || !font.strikes.contains_key(p)) {
        return Err(format!("Attempt to regenerate a pixel size that has not been created ({p}@{d})"));
    }
    // FreeTypeFontContext of the selection (the glyphs and what they need).
    let snapshot = font.clone();
    let keep: Vec<bool> = (0..font.glyphs.len()).map(|i| selected.contains(&i) && snapshot.worth_outputting(i)).collect();
    let ctx = freetype::context_of(&snapshot, &keep);
    let glyphs = splinefill::Glyphs::new(&snapshot);
    selected.iter().for_each(|&i| {
        // ReplaceBDFC walks the font's strikes in order.
        let strikes: Vec<u16> = font.strikes.keys().copied().filter(|p| wanted.contains(&(*p, 1))).collect();
        strikes.into_iter().for_each(|p| {
            let c = match &ctx {
                Some(c) => c.rasterize(&snapshot, &glyphs, i, p as i32, 72, 1),
                None => freetype::rasterize_no_hints(&snapshot, i, p as i32, 72, 1).unwrap_or_else(|| glyphs.anti_alias(&snapshot, i, p as i32, 1)),
            };
            store(font, p, 1, i, &c);
        });
    });
    Ok(())
}
