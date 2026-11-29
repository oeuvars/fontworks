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
        let code = model.and_then(|i| font.glyphs[i].instructions.clone().map(|c| (c, crate::order2::tt_point_count(font, &font.glyphs[i]))));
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


/// FontForge's instruction names, by opcode (ttfinstrs.c).
pub const FF_NAMES: [&str; 256] = [
    "SVTCA[y-axis]",
    "SVTCA[x-axis]",
    "SPVTCA[y-axis]",
    "SPVTCA[x-axis]",
    "SFVTCA[y-axis]",
    "SFVTCA[x-axis]",
    "SPVTL[parallel]",
    "SPVTL[orthog]",
    "SFVTL[parallel]",
    "SFVTL[orthog]",
    "SPVFS",
    "SFVFS",
    "GPV",
    "GFV",
    "SFVTPV",
    "ISECT",
    "SRP0",
    "SRP1",
    "SRP2",
    "SZP0",
    "SZP1",
    "SZP2",
    "SZPS",
    "SLOOP",
    "RTG",
    "RTHG",
    "SMD",
    "ELSE",
    "JMPR",
    "SCVTCI",
    "SSWCI",
    "SSW",
    "DUP",
    "POP",
    "CLEAR",
    "SWAP",
    "DEPTH",
    "CINDEX",
    "MINDEX",
    "ALIGNPTS",
    "Unknown28",
    "UTP",
    "LOOPCALL",
    "CALL",
    "FDEF",
    "ENDF",
    "MDAP[no-rnd]",
    "MDAP[rnd]",
    "IUP[y]",
    "IUP[x]",
    "SHP[rp2]",
    "SHP[rp1]",
    "SHC[rp2]",
    "SHC[rp1]",
    "SHZ[rp2]",
    "SHZ[rp1]",
    "SHPIX",
    "IP",
    "MSIRP[no-rp0]",
    "MSIRP[rp0]",
    "ALIGNRP",
    "RTDG",
    "MIAP[no-rnd]",
    "MIAP[rnd]",
    "NPUSHB",
    "NPUSHW",
    "WS",
    "RS",
    "WCVTP",
    "RCVT",
    "GC[cur]",
    "GC[orig]",
    "SCFS",
    "MD[grid]",
    "MD[orig]",
    "MPPEM",
    "MPS",
    "FLIPON",
    "FLIPOFF",
    "DEBUG",
    "LT",
    "LTEQ",
    "GT",
    "GTEQ",
    "EQ",
    "NEQ",
    "ODD",
    "EVEN",
    "IF",
    "EIF",
    "AND",
    "OR",
    "NOT",
    "DELTAP1",
    "SDB",
    "SDS",
    "ADD",
    "SUB",
    "DIV",
    "MUL",
    "ABS",
    "NEG",
    "FLOOR",
    "CEILING",
    "ROUND[Grey]",
    "ROUND[Black]",
    "ROUND[White]",
    "ROUND[Undef4]",
    "NROUND[Grey]",
    "NROUND[Black]",
    "NROUND[White]",
    "NROUND[Undef4]",
    "WCVTF",
    "DELTAP2",
    "DELTAP3",
    "DELTAC1",
    "DELTAC2",
    "DELTAC3",
    "SROUND",
    "S45ROUND",
    "JROT",
    "JROF",
    "ROFF",
    "Unknown7B",
    "RUTG",
    "RDTG",
    "SANGW",
    "AA",
    "FLIPPT",
    "FLIPRGON",
    "FLIPRGOFF",
    "Unknown83",
    "Unknown84",
    "SCANCTRL",
    "SDPVTL[parallel]",
    "SDPVTL[orthog]",
    "GETINFO",
    "IDEF",
    "ROLL",
    "MAX",
    "MIN",
    "SCANTYPE",
    "INSTCTRL",
    "Unknown8F",
    "Unknown90",
    "Unknown91",
    "Unknown92",
    "Unknown93",
    "Unknown94",
    "Unknown95",
    "Unknown96",
    "Unknown97",
    "Unknown98",
    "Unknown99",
    "Unknown9A",
    "Unknown9B",
    "Unknown9C",
    "Unknown9D",
    "Unknown9E",
    "Unknown9F",
    "UnknownA0",
    "UnknownA1",
    "UnknownA2",
    "UnknownA3",
    "UnknownA4",
    "UnknownA5",
    "UnknownA6",
    "UnknownA7",
    "UnknownA8",
    "UnknownA9",
    "UnknownAA",
    "UnknownAB",
    "UnknownAC",
    "UnknownAD",
    "UnknownAE",
    "UnknownAF",
    "PUSHB_1",
    "PUSHB_2",
    "PUSHB_3",
    "PUSHB_4",
    "PUSHB_5",
    "PUSHB_6",
    "PUSHB_7",
    "PUSHB_8",
    "PUSHW_1",
    "PUSHW_2",
    "PUSHW_3",
    "PUSHW_4",
    "PUSHW_5",
    "PUSHW_6",
    "PUSHW_7",
    "PUSHW_8",
    "MDRP[grey]",
    "MDRP[black]",
    "MDRP[white]",
    "MDRP03",
    "MDRP[rnd,grey]",
    "MDRP[rnd,black]",
    "MDRP[rnd,white]",
    "MDRP07",
    "MDRP[min,grey]",
    "MDRP[min,black]",
    "MDRP[min,white]",
    "MDRP0b",
    "MDRP[min,rnd,grey]",
    "MDRP[min,rnd,black]",
    "MDRP[min,rnd,white]",
    "MDRP0f",
    "MDRP[rp0,grey]",
    "MDRP[rp0,black]",
    "MDRP[rp0,white]",
    "MDRP13",
    "MDRP[rp0,rnd,grey]",
    "MDRP[rp0,rnd,black]",
    "MDRP[rp0,rnd,white]",
    "MDRP17",
    "MDRP[rp0,min,grey]",
    "MDRP[rp0,min,black]",
    "MDRP[rp0,min,white]",
    "MDRP1b",
    "MDRP[rp0,min,rnd,grey]",
    "MDRP[rp0,min,rnd,black]",
    "MDRP[rp0,min,rnd,white]",
    "MDRP1f",
    "MIRP[grey]",
    "MIRP[black]",
    "MIRP[white]",
    "MIRP03",
    "MIRP[rnd,grey]",
    "MIRP[rnd,black]",
    "MIRP[rnd,white]",
    "MIRP07",
    "MIRP[min,grey]",
    "MIRP[min,black]",
    "MIRP[min,white]",
    "MIRP0b",
    "MIRP[min,rnd,grey]",
    "MIRP[min,rnd,black]",
    "MIRP[min,rnd,white]",
    "MIRP0f",
    "MIRP[rp0,grey]",
    "MIRP[rp0,black]",
    "MIRP[rp0,white]",
    "MIRP13",
    "MIRP[rp0,rnd,grey]",
    "MIRP[rp0,rnd,black]",
    "MIRP[rp0,rnd,white]",
    "MIRP17",
    "MIRP[rp0,min,grey]",
    "MIRP[rp0,min,black]",
    "MIRP[rp0,min,white]",
    "MIRP1b",
    "MIRP[rp0,min,rnd,grey]",
    "MIRP[rp0,min,rnd,black]",
    "MIRP[rp0,min,rnd,white]",
    "MIRP1f",
];

/// Instructions in FontForge's text form (fontforge.unParseTTInstrs): one
/// instruction per line, each pushed value and push count on its own
/// line with a leading space.
pub fn ff_unparse(code: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < code.len() {
        let op = code[i];
        out.push_str(FF_NAMES[op as usize]);
        out.push('\n');
        i += 1;
        let (count, wide) = match op {
            0x40 => {
                let n = code.get(i).copied().unwrap_or(0) as usize;
                out.push_str(&format!(" {n}\n"));
                i += 1;
                (n, false)
            }
            0x41 => {
                let n = code.get(i).copied().unwrap_or(0) as usize;
                out.push_str(&format!(" {n}\n"));
                i += 1;
                (n, true)
            }
            0xB0..=0xB7 => ((op - 0xB0 + 1) as usize, false),
            0xB8..=0xBF => ((op - 0xB8 + 1) as usize, true),
            _ => (0, false),
        };
        for _ in 0..count {
            if wide {
                let v = i16::from_be_bytes([code.get(i).copied().unwrap_or(0), code.get(i + 1).copied().unwrap_or(0)]);
                out.push_str(&format!(" {v}\n"));
                i += 2;
            } else {
                out.push_str(&format!(" {}\n", code.get(i).copied().unwrap_or(0)));
                i += 1;
            }
        }
    }
    out
}

/// FontForge's instruction text read back (fontforge.parseTTInstrs, the
/// SFD's TtInstrs): names as in [`FF_NAMES`] in any case, a bracketed
/// binary flag value after a name's base, numbers pushed (the shortest
/// push for a run of numbers before an instruction, or the values of an
/// explicit push), `cvt(n)` for the cvt index holding n, and `a@b`
/// delta bytes.
pub fn ff_parse(text: &str, cvt: &[i16]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut push_left: i64 = 0;
    let mut push_size = 1;
    for (ln, line) in text.lines().enumerate() {
        let err = |m: &str| format!("Line {}: {m}", ln + 1);
        let mut rest = line.trim_start();
        let mut nums: Vec<i64> = Vec::new();
        loop {
            rest = rest.trim_start();
            let numeric = rest.starts_with(|c: char| c.is_ascii_digit() || c == '-');
            if numeric {
                let end = rest.char_indices().skip(1).find(|(_, c)| !(c.is_ascii_alphanumeric())).map_or(rest.len(), |(i, _)| i);
                let tok = &rest[..end];
                let parse = |t: &str| -> Option<i64> {
                    let (neg, t) = t.strip_prefix('-').map_or((false, t), |r| (true, r));
                    let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) { i64::from_str_radix(h, 16).ok()? } else if t.len() > 1 && t.starts_with('0') { i64::from_str_radix(&t[1..], 8).ok()? } else { t.parse().ok()? };
                    Some(if neg { -v } else { v })
                };
                let mut v = parse(tok).ok_or_else(|| err("bad number"))?;
                if !(-32768..=32767).contains(&v) {
                    return Err(err("A value must be between [-32768,32767]"));
                }
                rest = &rest[end..];
                if let Some(r) = rest.strip_prefix('@') {
                    if !(-8..=8).contains(&v) || v == 0 {
                        return Err(err("A value must be between [-8,-1] or [1,8]"));
                    }
                    let end = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
                    let b: i64 = r[..end].parse().map_err(|_| err("Number expected"))?;
                    if !(0..=15).contains(&b) {
                        return Err(err("A value must be between [0,15]"));
                    }
                    v = b * 16 + if v < 0 { v + 8 } else { v + 7 };
                    rest = &r[end..];
                }
                nums.push(v);
            } else if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case("cvt") {
                let r = rest[3..].trim_start();
                let r = r.strip_prefix('(').ok_or_else(|| err("Missing left parenthesis in command to get a cvt index"))?;
                let close = r.find(')').ok_or_else(|| err("Missing right paren in command to get a cvt index"))?;
                let want: i64 = r[..close].trim().parse().map_err(|_| err("bad cvt value"))?;
                let at = cvt.iter().position(|c| *c as i64 == want).unwrap_or(cvt.len());
                nums.push(at as i64);
                rest = &r[close + 1..];
            } else {
                break;
            }
        }
        let rest = rest.trim();
        if nums.is_empty() && rest.is_empty() {
            continue;
        }
        let mut read = 0;
        if push_left == -1 {
            let n = *nums.first().ok_or_else(|| err("Expected a number for a push count"))?;
            if !(1..=255).contains(&n) {
                return Err(err("The push count must be a number between 0 and 255"));
            }
            out.push(n as u8);
            push_left = n;
            read = 1;
        }
        if push_left != 0 && (push_left as usize) < nums.len() - read && rest.is_empty() {
            return Err(err("More pushes specified than needed"));
        }
        while push_left > 0 && read < nums.len() {
            let v = nums[read];
            if push_size == 2 {
                out.extend((v as i16).to_be_bytes());
            } else if !(0..=255).contains(&v) {
                return Err(err("A value to be pushed by a byte push must be between 0 and 255"));
            } else {
                out.push(v as u8);
            }
            read += 1;
            push_left -= 1;
        }
        if read < nums.len() && push_left == 0 && rest.is_empty() {
            return Err(err("Unexpected number"));
        }
        if rest.is_empty() {
            continue;
        }
        if push_left > 0 {
            return Err(err("Missing pushes"));
        }
        // Numbers before an instruction: the shortest pushes for each run.
        while read < nums.len() {
            let small = (0..=255).contains(&nums[read]);
            let run = nums[read..].iter().take_while(|v| (0..=255).contains(*v) == small).count();
            match (small, run) {
                (true, 1..=8) => out.push(0xB0 + run as u8 - 1),
                (false, 1..=8) => out.push(0xB8 + run as u8 - 1),
                (true, _) => out.extend([0x40, run as u8]),
                (false, _) => out.extend([0x41, run as u8]),
            }
            nums[read..read + run].iter().for_each(|v| if small { out.push(*v as u8) } else { out.extend((*v as i16).to_be_bytes()) });
            read += run;
        }
        let word = rest.split_whitespace().next().unwrap_or("");
        let exact = FF_NAMES.iter().position(|n| n.eq_ignore_ascii_case(word));
        let op = match exact {
            Some(i) => i,
            None => {
                // NAME[binary] or NAME_..., the flags added to the base opcode.
                let brack = word.rfind(['[', '_']).ok_or_else(|| err(&format!("{word} is not an instruction")))?;
                let base = &word[..=brack];
                let i = FF_NAMES.iter().position(|n| n.len() > brack && n[..=brack].eq_ignore_ascii_case(base)).ok_or_else(|| err(&format!("{word} is not an instruction")))?;
                let bits = word[brack + 1..].trim_end_matches(']');
                let v = u32::from_str_radix(bits, 2).map_err(|_| err("Missing right bracket in command (or bad binary value in bracket)"))?;
                if v >= 32 {
                    return Err(err("Bracketted value is too large"));
                }
                i + v as usize
            }
        };
        let op = u8::try_from(op).map_err(|_| err("instruction out of range"))?;
        out.push(op);
        match op {
            0x40 | 0x41 => {
                push_size = if op == 0x40 { 1 } else { 2 };
                push_left = -1;
            }
            0xB0..=0xB7 => {
                push_size = 1;
                push_left = (op - 0xB0 + 1) as i64;
            }
            0xB8..=0xBF => {
                push_size = 2;
                push_left = (op - 0xB8 + 1) as i64;
            }
            _ => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod ff_text_tests {
    #[test]
    fn fontforge_instruction_text_round_trips() {
        let code = super::ff_parse("SRP0\nMIRP[min,rnd,black]", &[]).unwrap();
        assert_eq!(code, vec![0x10, 0xED]);
        assert_eq!(super::ff_unparse(&code), "SRP0\nMIRP[min,rnd,black]\n");
        let pushes = super::ff_parse("1 2 300 SVTCA[x-axis]\nNPUSHB\n 2\n 7\n 8\nMDAP[1]", &[]).unwrap();
        assert_eq!(super::ff_parse(&super::ff_unparse(&pushes), &[]).unwrap(), pushes);
        assert_eq!(pushes[..2], [0xB1, 1]);
    }
}
