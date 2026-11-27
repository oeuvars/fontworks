//! TrueType instructions as text: glyph programs, `fpgm`, `prep` and `cvt`.
//!
//! Disassembly writes one instruction per line with FreeType's names
//! (`MDRP[rG]`, `PUSHB[2] 4 5 6`); assembly reads the same text back to the
//! same bytes, and also takes a bare `PUSH` with any values, choosing the
//! shortest encoding.

use read_fonts::tables::glyf::bytecode::{Decoder, Opcode};
use read_fonts::types::GlyphId;
use read_fonts::{FontRef, TableProvider};

use crate::font::{Font, Source};

/// The font-wide TrueType programs and control values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Programs {
    pub fpgm: Vec<u8>,
    pub prep: Vec<u8>,
    pub cvt: Vec<i16>,
}

impl Programs {
    pub(crate) fn read(font: &FontRef) -> Option<Programs> {
        font.glyf().ok()?;
        Some(Programs {
            fpgm: font.fpgm().map_or(Vec::new(), <[u8]>::to_vec),
            prep: font.prep().map_or(Vec::new(), <[u8]>::to_vec),
            cvt: font.cvt().map_or(Vec::new(), |c| c.iter().map(|v| v.get()).collect()),
        })
    }

    pub(crate) fn cvt_bytes(&self) -> Vec<u8> {
        self.cvt.iter().flat_map(|v| v.to_be_bytes()).collect()
    }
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
}
