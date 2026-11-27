//! TrueType instructions as text: glyph programs, `fpgm`, `prep` and `cvt`.
//!
//! Disassembly writes one instruction per line with FreeType's names
//! (`MDRP[rG]`, `PUSHB[2] 4 5 6`); assembly reads the same text back to the
//! same bytes, and also takes a bare `PUSH` with any values, choosing the
//! shortest encoding.

use read_fonts::tables::glyf::bytecode::{Decoder, Opcode};
use read_fonts::types::GlyphId;
use read_fonts::{FontRef, TableProvider};
use write_fonts::from_obj::{FromTableRef, ToOwnedTable};

use crate::font::{Font, Source};

/// UFO glyph lib key: `{assembly, points}`, the program as text and the
/// point count it was written for. No UFO standard holds FreeType-named
/// assembly, so the key is ours.
pub const GLYPH_KEY: &str = "com.fontworks.truetype.instructions";
/// UFO font lib key: `{fpgm, prep, cvt, maxp}`.
pub const FONT_KEY: &str = "com.fontworks.truetype.programs";

/// The font-wide TrueType programs and control values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Programs {
    pub fpgm: Vec<u8>,
    pub prep: Vec<u8>,
    pub cvt: Vec<i16>,
    /// `maxp` limits the programs need: zones, twilight points, storage,
    /// function defs, instruction defs, stack elements.
    pub limits: [u16; 6],
}

impl Programs {
    pub(crate) fn read(font: &FontRef) -> Option<Programs> {
        font.glyf().ok()?;
        let limits = font.maxp().ok().map_or([0; 6], |m| {
            [m.max_zones(), m.max_twilight_points(), m.max_storage(), m.max_function_defs(), m.max_instruction_defs(), m.max_stack_elements()].map(|v| v.unwrap_or(0))
        });
        Some(Programs {
            fpgm: font.fpgm().map_or(Vec::new(), <[u8]>::to_vec),
            prep: font.prep().map_or(Vec::new(), <[u8]>::to_vec),
            cvt: font.cvt().map_or(Vec::new(), |c| c.iter().map(|v| v.get()).collect()),
            limits,
        })
    }

    pub(crate) fn cvt_bytes(&self) -> Vec<u8> {
        self.cvt.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    pub(crate) fn to_plist(&self) -> plist::Value {
        let ints = |v: &mut dyn Iterator<Item = i64>| plist::Value::Array(v.map(|i| plist::Value::Integer(i.into())).collect());
        plist::Value::Dictionary(plist::Dictionary::from_iter([
            ("fpgm", plist::Value::String(disassemble(&self.fpgm))),
            ("prep", plist::Value::String(disassemble(&self.prep))),
            ("cvt", ints(&mut self.cvt.iter().map(|v| *v as i64))),
            ("maxp", ints(&mut self.limits.iter().map(|v| *v as i64))),
        ]))
    }

    pub(crate) fn from_plist(value: &plist::Value) -> Option<Programs> {
        let d = value.as_dictionary()?;
        let code = |k: &str| d.get(k).and_then(plist::Value::as_string).map_or(Ok(Vec::new()), assemble).ok();
        let ints = |k: &str| d.get(k).and_then(plist::Value::as_array).map_or(Vec::new(), |a| a.iter().filter_map(plist::Value::as_signed_integer).collect::<Vec<_>>());
        let mut limits = [0u16; 6];
        limits.iter_mut().zip(ints("maxp")).for_each(|(l, v)| *l = v as u16);
        Some(Programs { fpgm: code("fpgm")?, prep: code("prep")?, cvt: ints("cvt").into_iter().map(|v| v as i16).collect(), limits })
    }
}

/// A glyph's program for its UFO lib, or `None` when it has none or its
/// outline no longer has the points the binary's program was written for.
pub(crate) fn glyph_lib(font: &Font, index: usize) -> Option<plist::Value> {
    let g = &font.glyphs[index];
    let code = match &g.instructions {
        Some(code) => code.clone(),
        None => {
            let (code, points) = source_glyph(font, index)?;
            if g.edited && points != g.point_count() {
                return None;
            }
            code
        }
    };
    (!code.is_empty()).then(|| {
        plist::Value::Dictionary(plist::Dictionary::from_iter([
            ("assembly", plist::Value::String(disassemble(&code))),
            ("points", plist::Value::Integer((g.point_count() as i64).into())),
        ]))
    })
}

/// A glyph's program from its UFO lib; dropped when the outline was
/// changed elsewhere and no longer has the points it was written for.
pub(crate) fn from_glyph_lib(value: &plist::Value, points: usize) -> Option<Vec<u8>> {
    let d = value.as_dictionary()?;
    let wrote_for = d.get("points").and_then(plist::Value::as_signed_integer)?;
    (wrote_for as usize == points).then(|| assemble(d.get("assembly")?.as_string()?).ok()).flatten()
}

/// The source binary's program and point count for a glyph.
fn source_glyph(font: &Font, index: usize) -> Option<(Vec<u8>, usize)> {
    let Source::Binary { data } = &font.source else { return None };
    let f = FontRef::new(data).ok()?;
    let (glyf, loca) = (f.glyf().ok()?, f.loca(None).ok()?);
    match loca.get_glyf(GlyphId::new(index as u32), &glyf).ok()?? {
        read_fonts::tables::glyf::Glyph::Simple(s) => Some((s.instructions().to_vec(), s.num_points())),
        read_fonts::tables::glyf::Glyph::Composite(c) => Some((c.instructions().map_or(Vec::new(), <[u8]>::to_vec), 0)),
    }
}

/// Puts the font's programs and glyph instructions into a TrueType file
/// compiled from it (fontc writes none). Glyphs are matched by `post`
/// name, and a glyph's program goes in only where the compiled outline has
/// the points it was written for. Returns the file and how many glyph
/// programs went in.
pub fn apply(bytes: &[u8], font: &Font) -> Result<(Vec<u8>, usize), String> {
    let has_glyph_code = font.glyphs.iter().any(|g| g.instructions.as_ref().is_some_and(|c| !c.is_empty()));
    if font.programs.is_none() && !has_glyph_code {
        return Ok((bytes.to_vec(), 0));
    }
    let src = FontRef::new(bytes).map_err(|e| e.to_string())?;
    let (glyf, loca) = (src.glyf().map_err(|e| e.to_string())?, src.loca(None).map_err(|e| e.to_string())?);
    let post = src.post().ok();
    let count = src.maxp().map_err(|e| e.to_string())?.num_glyphs() as u32;
    let mut placed = 0;
    let mut longest = 0usize;
    let mut builder = write_fonts::tables::glyf::GlyfLocaBuilder::new();
    (0..count).try_for_each(|gid| {
        let id = GlyphId::new(gid);
        let name = post.as_ref().and_then(|p| p.glyph_name(read_fonts::types::GlyphId16::new(gid as u16))).map(str::to_string);
        let model = match &name {
            Some(n) => font.index_of(n),
            None => ((gid as usize) < font.glyphs.len()).then_some(gid as usize),
        };
        let code = model.and_then(|i| font.glyphs[i].instructions.clone().map(|c| (c, font.glyphs[i].point_count())));
        let glyph = match loca.get_glyf(id, &glyf).map_err(|e| e.to_string())? {
            None => write_fonts::tables::glyf::Glyph::Empty,
            Some(read_fonts::tables::glyf::Glyph::Simple(s)) => {
                let mut w = write_fonts::tables::glyf::SimpleGlyph::from_table_ref(&s);
                if let Some((c, _)) = code.filter(|(c, p)| !c.is_empty() && *p == s.num_points()) {
                    longest = longest.max(c.len());
                    w.instructions = c;
                    placed += 1;
                }
                write_fonts::tables::glyf::Glyph::Simple(w)
            }
            Some(other) => write_fonts::tables::glyf::Glyph::from_table_ref(&other),
        };
        builder.add_glyph(&glyph).map(|_| ()).map_err(|e| e.to_string())
    })?;
    let (new_glyf, new_loca, format) = builder.build();
    let mut head: write_fonts::tables::head::Head = src.head().map_err(|e| e.to_string())?.to_owned_table();
    head.index_to_loc_format = format as i16;
    let mut maxp: write_fonts::tables::maxp::Maxp = src.maxp().map_err(|e| e.to_string())?.to_owned_table();
    let mut out = write_fonts::FontBuilder::new();
    if let Some(p) = &font.programs {
        let [zones, twilight, storage, fdefs, idefs, stack] = p.limits;
        maxp.max_zones = Some(zones.max(1));
        maxp.max_twilight_points = Some(twilight);
        maxp.max_storage = Some(storage);
        maxp.max_function_defs = Some(fdefs);
        maxp.max_instruction_defs = Some(idefs);
        maxp.max_stack_elements = Some(stack);
        [(b"fpgm", p.fpgm.clone()), (b"prep", p.prep.clone()), (b"cvt ", p.cvt_bytes())].into_iter().filter(|(_, b)| !b.is_empty()).for_each(|(tag, b)| {
            out.add_raw(read_fonts::types::Tag::new(tag), b);
        });
    }
    maxp.max_size_of_instructions = Some((longest as u16).max(maxp.max_size_of_instructions.unwrap_or(0)));
    let bytes = out
        .add_table(&new_glyf)
        .and_then(|b| b.add_table(&new_loca))
        .and_then(|b| b.add_table(&head))
        .and_then(|b| b.add_table(&maxp))
        .map_err(|e| e.to_string())?
        .copy_missing_tables(src)
        .build();
    Ok((bytes, placed))
}

/// The instructions a glyph runs: its edited program, else the source's.
pub fn glyph_program(font: &Font, index: usize) -> Vec<u8> {
    if let Some(i) = &font.glyphs[index].instructions {
        return i.clone();
    }
    let Source::Binary { data } = &font.source else { return Vec::new() };
    let Ok(f) = FontRef::new(data) else { return Vec::new() };
    let (Ok(glyf), Ok(loca)) = (f.glyf(), f.loca(None)) else { return Vec::new() };
    match loca.get_glyf(GlyphId::new(index as u32), &glyf) {
        Ok(Some(read_fonts::tables::glyf::Glyph::Simple(s))) => s.instructions().to_vec(),
        Ok(Some(read_fonts::tables::glyf::Glyph::Composite(c))) => c.instructions().map_or(Vec::new(), <[u8]>::to_vec),
        _ => Vec::new(),
    }
}

/// One instruction per line; bytes that do not decode end the listing with
/// a note, since the rest cannot be told apart from data.
pub fn disassemble(code: &[u8]) -> String {
    let mut out = String::new();
    let mut decoder = Decoder::new(code, 0);
    while let Some(next) = decoder.decode() {
        match next {
            Ok(i) => {
                out += &i.to_string();
                out.push('\n');
            }
            Err(_) => {
                out += "; the rest does not decode\n";
                break;
            }
        }
    }
    out
}

fn opcode(name: &str) -> Option<u8> {
    (0..=255u8).find(|b| Opcode::from_byte(*b).name() == name)
}

/// Reads instruction text back into bytecode. Lines are `NAME values…`;
/// `;` starts a comment.
pub fn assemble(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    text.lines().enumerate().try_for_each(|(n, line)| {
        let line = line.split(';').next().unwrap_or("").trim();
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { return Ok(()) };
        let at = |msg: String| format!("Line {}: {msg}", n + 1);
        let values = tokens.map(|t| t.parse::<i32>().map_err(|_| at(format!("{t} is not a number")))).collect::<Result<Vec<_>, _>>()?;
        let bytes = |v: &[i32]| v.iter().map(|x| u8::try_from(*x).map_err(|_| at(format!("{x} does not fit a byte")))).collect::<Result<Vec<u8>, _>>();
        let words = |v: &[i32]| {
            v.iter().map(|x| i16::try_from(*x).map(|w| w.to_be_bytes()).map_err(|_| at(format!("{x} does not fit a word")))).collect::<Result<Vec<_>, _>>().map(|w| w.concat())
        };
        if name == "PUSH" {
            // Shortest encoding, in runs of up to 255.
            return values.chunks(255).try_for_each(|run| {
                let wide = run.iter().any(|v| !(0..=255).contains(v));
                match (wide, run.len()) {
                    (false, 1..=8) => out.push(0xB0 + run.len() as u8 - 1),
                    (true, 1..=8) => out.push(0xB8 + run.len() as u8 - 1),
                    (false, _) => out.extend([0x40, run.len() as u8]),
                    (true, _) => out.extend([0x41, run.len() as u8]),
                }
                out.extend(if wide { words(run)? } else { bytes(run)? });
                Ok(())
            });
        }
        let op = opcode(name).ok_or_else(|| at(format!("{name} is not an instruction")))?;
        let expected = match op {
            0x40 | 0x41 => values.len(),
            0xB0..=0xB7 => (op - 0xB0 + 1) as usize,
            0xB8..=0xBF => (op - 0xB8 + 1) as usize,
            _ => 0,
        };
        if values.len() != expected || (matches!(op, 0x40 | 0x41) && (values.is_empty() || values.len() > 255)) {
            return Err(at(format!("{name} takes {} values, not {}", if matches!(op, 0x40 | 0x41) { "1 to 255".to_string() } else { expected.to_string() }, values.len())));
        }
        out.push(op);
        match op {
            0x40 => out.extend(std::iter::once(values.len() as u8).chain(bytes(&values)?)),
            0x41 => out.extend(std::iter::once(values.len() as u8).chain(words(&values)?)),
            0xB0..=0xB7 => out.extend(bytes(&values)?),
            0xB8..=0xBF => out.extend(words(&values)?),
            _ => {}
        }
        Ok(())
    })?;
    Ok(out)
}

/// Control values as text, one per line.
pub fn cvt_text(cvt: &[i16]) -> String {
    cvt.iter().map(|v| format!("{v}\n")).collect()
}

pub fn parse_cvt(text: &str) -> Result<Vec<i16>, String> {
    text.lines()
        .map(|l| l.split(';').next().unwrap_or("").trim())
        .enumerate()
        .filter(|(_, l)| !l.is_empty())
        .map(|(n, l)| l.parse::<i16>().map_err(|_| format!("Line {}: {l} is not a control value", n + 1)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_georgia_program_round_trips_through_text() {
        let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let programs = font.programs.clone().expect("Georgia is TrueType");
        assert!(!programs.fpgm.is_empty() && !programs.prep.is_empty() && !programs.cvt.is_empty());
        let glyphs = (0..font.glyphs.len()).map(|i| glyph_program(&font, i));
        std::iter::once(programs.fpgm.clone()).chain([programs.prep.clone()]).chain(glyphs).for_each(|code| {
            let text = disassemble(&code);
            assert!(!text.contains("does not decode"));
            assert_eq!(assemble(&text).unwrap(), code);
        });
        assert_eq!(parse_cvt(&cvt_text(&programs.cvt)).unwrap(), programs.cvt);
        // A bare PUSH picks the shortest form.
        assert_eq!(assemble("PUSH 1 2\nPUSH -1\nSVTCA[x]").unwrap(), vec![0xB1, 1, 2, 0xB8, 0xFF, 0xFF, 0x01]);
        assert!(assemble("PUSHB[1] 1").unwrap_err().contains("Line 1"));
        assert!(assemble("FROB").is_err());
    }

    #[test]
    fn programs_survive_a_ufo_and_go_back_into_its_compiled_ttf() {
        let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-hints", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ufo = dir.join("G.ufo");
        crate::save_ufo(&font, &ufo).unwrap();
        let back = crate::open(&ufo).unwrap();
        assert_eq!(back.programs, font.programs);
        assert!(font.programs.as_ref().unwrap().limits[3] > 0, "function defs");
        let a = font.index_of("a").unwrap();
        assert!(!glyph_program(&font, a).is_empty());
        assert_eq!(glyph_program(&back, back.index_of("a").unwrap()), glyph_program(&font, a));

        let compiled = crate::export::compile(&ufo).unwrap();
        let (bytes, placed) = apply(&compiled, &back).unwrap();
        assert!(placed > 500, "{placed} glyph programs placed");
        let f = FontRef::new(&bytes).unwrap();
        assert_eq!(f.fpgm().unwrap(), font.programs.as_ref().unwrap().fpgm.as_slice());
        // The interpreter runs the placed programs: hinted `a` at 12 ppem
        // differs from the unhinted outline.
        use skrifa::MetadataProvider;
        use skrifa::outline::{DrawSettings, HintingInstance, HintingOptions};
        let outlines = f.outline_glyphs();
        let hinting = HintingInstance::new(&outlines, skrifa::prelude::Size::new(12.0), skrifa::prelude::LocationRef::default(), HintingOptions { engine: skrifa::outline::Engine::Interpreter, target: Default::default() }).unwrap();
        let gid = f.charmap().map('a').unwrap();
        let glyph = outlines.get(gid).unwrap();
        let mut hinted = skrifa::outline::pen::SvgPen::default();
        glyph.draw(DrawSettings::hinted(&hinting, true), &mut hinted).unwrap();
        let mut plain = skrifa::outline::pen::SvgPen::default();
        glyph.draw(DrawSettings::unhinted(skrifa::prelude::Size::new(12.0), skrifa::prelude::LocationRef::default()), &mut plain).unwrap();
        assert_ne!(hinted.to_string(), plain.to_string());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
