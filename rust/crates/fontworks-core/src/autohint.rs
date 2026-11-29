//! TrueType autohinting in the vertical direction, the part that matters
//! most on screen: points on blue zones are rounded to the pixel grid
//! through the control values, the far edge of each horizontal stem
//! follows at the stem's control value with at least one pixel, and every
//! other point is interpolated between them.
//!
//! Programs are written as instruction text and assembled, so what the
//! Tables screen shows is what was generated.

use crate::font::Font;
use crate::hinting::{Programs, assemble};
use crate::outline::Point;
use crate::pshints;

/// One zone's two edges in the control values: flat, then overshoot.
struct Zone {
    flat: f64,
    over: f64,
    top: bool,
}

/// Programs and per-glyph instructions for the font. Every glyph gets a
/// program, empty where nothing is hinted, so instructions written for
/// the old `fpgm` cannot call into the new one. Returns the programs and
/// how many glyphs got instructions.
pub fn autohint(font: &mut Font) -> Result<(Programs, usize), String> {
    let measured = (font.info.ps.blue_values.is_empty() || font.info.ps.stem_snap_h.is_empty()).then(|| pshints::measure(font));
    let ps = measured.as_ref().unwrap_or(&font.info.ps);
    let pairs = |v: &[f64]| v.chunks_exact(2).map(|p| (p[0], p[1])).collect::<Vec<_>>();
    let zones: Vec<Zone> = pairs(&ps.blue_values)
        .into_iter()
        .map(|(lo, hi)| if hi <= 0.0 { Zone { flat: hi, over: lo, top: false } } else { Zone { flat: lo, over: hi, top: true } })
        .chain(pairs(&ps.other_blues).into_iter().map(|(lo, hi)| Zone { flat: hi, over: lo, top: false }))
        .collect();
    if zones.is_empty() {
        return Err("No blue zones: the font lacks the letters to measure them from".into());
    }
    let stems = ps.stem_snap_h.clone();
    // Control values: each zone's flat and overshoot edge, then the stems.
    let cvt: Vec<i16> = zones.iter().flat_map(|z| [z.flat, z.over]).chain(stems.iter().copied()).map(|v| v.round() as i16).collect();
    let stem_cvt = zones.len() * 2;
    let reach = font.info.units_per_em * 0.3;

    let programs: Vec<Vec<u8>> = font
        .glyphs
        .iter()
        .map(|g| {
            if g.contours.is_empty() || !g.components.is_empty() {
                return Ok(Vec::new());
            }
            // On-curve points that are vertical extremes of their contour,
            // flat runs included.
            let mut start = 0;
            let extremes: Vec<(usize, Point)> = g
                .contours
                .iter()
                .flat_map(|c| {
                    let n = c.points.len();
                    let first = start;
                    start += n;
                    (0..n).filter_map(move |i| {
                        let (p, prev, next) = (c.points[i], c.points[(i + n - 1) % n], c.points[(i + 1) % n]);
                        let peak = (prev.y <= p.y && next.y <= p.y) || (prev.y >= p.y && next.y >= p.y);
                        (p.on_curve() && peak).then_some((first + i, p))
                    })
                })
                .collect();
            let mut text = String::from("SVTCA[y]\n");
            let mut anchored: Vec<(usize, Point, bool)> = Vec::new();
            extremes.iter().for_each(|&(i, p)| {
                let zone = zones.iter().enumerate().find(|(_, z)| p.y >= z.flat.min(z.over) - 1.0 && p.y <= z.flat.max(z.over) + 1.0);
                if let Some((k, z)) = zone {
                    let slot = if (p.y - z.flat).abs() <= (p.y - z.over).abs() { k * 2 } else { k * 2 + 1 };
                    text += &format!("PUSH {i} {slot}\nMIAP[rnd]\n");
                    anchored.push((i, p, z.top));
                }
            });
            // The other edge of a stem that starts on a zone: below a top
            // zone, above a bottom one, near in x, at a stem's width.
            let mut linked: Vec<usize> = Vec::new();
            anchored.iter().for_each(|&(a, pa, top)| {
                let best = extremes
                    .iter()
                    .filter(|(i, q)| !anchored.iter().any(|(j, _, _)| j == i) && !linked.contains(i) && (q.x - pa.x).abs() < reach && (q.y < pa.y) == top && q.y != pa.y)
                    .filter_map(|&(i, q)| {
                        let d = (q.y - pa.y).abs();
                        stems.iter().enumerate().map(|(s, w)| (s, (d - w).abs() / w)).filter(|(_, off)| *off < 0.35).min_by(|x, y| x.1.total_cmp(&y.1)).map(|(s, off)| (i, s, off))
                    })
                    .min_by(|x, y| x.2.total_cmp(&y.2));
                if let Some((q, s, _)) = best {
                    linked.push(q);
                    text += &format!("PUSH {a}\nSRP0\nPUSH {q} {}\nMIRP[mrG]\n", stem_cvt + s);
                }
            });
            if anchored.is_empty() {
                return Ok(Vec::new());
            }
            text += "IUP[y]\n";
            assemble(&text)
        })
        .collect::<Result<_, String>>()?;
    let count = programs.iter().filter(|p| !p.is_empty()).count();
    font.glyphs.iter_mut().zip(programs).for_each(|(g, p)| g.instructions = Some(p));
    // Dropout control on at every size, so thin joins do not vanish.
    let prep = assemble("PUSH 511\nSCANCTRL\nPUSH 4\nSCANTYPE\n")?;
    Ok((Programs { fpgm: Vec::new(), prep, cvt, limits: [1, 0, 0, 0, 0, 8] }, count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use read_fonts::FontRef;
    use skrifa::MetadataProvider;
    use skrifa::outline::{DrawSettings, Engine, HintingInstance, HintingOptions, OutlinePen};
    use skrifa::prelude::{LocationRef, Size};

    /// The highest y the pen reaches, in pixels.
    #[derive(Default)]
    struct Top(f64);
    impl OutlinePen for Top {
        fn move_to(&mut self, _: f32, y: f32) {
            let y = y as f64;
            self.0 = self.0.max(y);
        }
        fn line_to(&mut self, _: f32, y: f32) {
            let y = y as f64;
            self.0 = self.0.max(y);
        }
        fn quad_to(&mut self, _: f32, _: f32, _: f32, y: f32) {
            let y = y as f64;
            self.0 = self.0.max(y);
        }
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, y: f32) {
            let y = y as f64;
            self.0 = self.0.max(y);
        }
        fn close(&mut self) {}
    }

    #[test]
    fn hinted_georgia_puts_the_x_height_on_a_whole_pixel() {
        let mut font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let (programs, count) = autohint(&mut font).unwrap();
        assert!(count > 500, "{count} glyphs hinted");
        font.programs = Some(programs);
        font.glyphs.iter_mut().for_each(|g| g.edited = true);
        let bytes = crate::encode_ttf(&font).unwrap();
        let f = FontRef::new(&bytes).unwrap();
        let outlines = f.outline_glyphs();
        let x = outlines.get(f.charmap().map('x').unwrap()).unwrap();
        // Sizes where the x-height falls between pixels.
        let tops: Vec<(f64, f64)> = [11.0f32, 13.0, 17.0]
            .iter()
            .map(|&ppem| {
                let size = Size::new(ppem);
                let hinting = HintingInstance::new(&outlines, size, LocationRef::default(), HintingOptions { engine: Engine::Interpreter, target: Default::default() }).unwrap();
                let (mut hinted, mut plain) = (Top::default(), Top::default());
                x.draw(DrawSettings::hinted(&hinting, true), &mut hinted).unwrap();
                x.draw(DrawSettings::unhinted(size, LocationRef::default()), &mut plain).unwrap();
                (hinted.0, plain.0)
            })
            .collect();
        assert!(tops.iter().all(|(h, _)| h.fract() == 0.0), "{tops:?}");
        assert!(tops.iter().any(|(_, p)| p.fract() != 0.0), "{tops:?}");
        // The listing is readable text that assembles back.
        let a = crate::hinting::glyph_program(&font, font.index_of("a").unwrap());
        let text = crate::hinting::disassemble(&a);
        assert!(text.starts_with("SVTCA[y]") && text.contains("MIAP[rnd]") && text.contains("MIRP[mrG]") && text.trim_end().ends_with("IUP[y]"), "{text}");
    }
}
