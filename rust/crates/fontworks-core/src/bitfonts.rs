//! One bitmap strike in memory, the meeting point of the bitmap formats
//! (BDF, PCF, Windows FNT/FON, Mac NFNT, Palm, EBDT/EBLC). Readers build
//! strikes and turn them into a font through the BDF reader; writers take
//! a strike rendered from the font (edited bitmaps included).

use std::path::Path;

use crate::bitmaps::Bitmap;
use crate::font::Font;
use crate::LoadError;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Strike {
    pub ppem: u16,
    /// Pixels above and below the baseline.
    pub ascent: i32,
    pub descent: i32,
    pub family: String,
    /// FONT_VERSION, when the source gives one.
    pub version: String,
    /// Glyph name, its character, and the bitmap.
    pub glyphs: Vec<(String, Option<char>, Bitmap)>,
}

impl Strike {
    /// The font's encoded glyphs at `ppem`.
    pub fn from_font(font: &Font, ppem: u16) -> Strike {
        let scale = ppem as f64 / font.metrics.units_per_em;
        Strike {
            ppem,
            ascent: (font.metrics.ascender * scale).round() as i32,
            descent: (-font.metrics.descender * scale).round() as i32,
            family: font.info.family.clone(),
            version: font.info.version.clone(),
            glyphs: (0..font.glyphs.len()).filter(|&i| font.glyphs[i].unicode().is_some()).map(|i| (font.glyphs[i].name.clone(), font.glyphs[i].unicode(), crate::bitmaps::bitmap(font, i, ppem).0)).collect(),
        }
    }

    /// The glyph for a character, if the strike has one.
    pub fn glyph(&self, c: char) -> Option<&Bitmap> {
        self.glyphs.iter().find(|g| g.1 == Some(c)).map(|g| &g.2)
    }

    /// Ink rows of a bitmap packed as bytes, most significant bit first,
    /// each row padded to a multiple of `pad` bytes.
    pub fn pack(b: &Bitmap, pad: usize) -> Vec<u8> {
        let stride = b.width().div_ceil(8).div_ceil(pad) * pad;
        b.rows
            .iter()
            .flat_map(|row| (0..stride).map(move |k| (0..8).fold(0u8, |acc, bit| acc | (u8::from(row.get(k * 8 + bit).copied().unwrap_or(false)) << (7 - bit)))))
            .collect()
    }

    /// Rows of `width` pixels from packed bytes (MSB first, `stride` bytes a row).
    pub fn unpack(bytes: &[u8], width: usize, height: usize, stride: usize) -> Vec<Vec<bool>> {
        (0..height).map(|r| (0..width).map(|x| bytes.get(r * stride + x / 8).is_some_and(|b| b & (0x80 >> (x % 8)) != 0)).collect()).collect()
    }
}

/// A strike as BDF text.
pub fn to_bdf(s: &Strike) -> String {
    let mut out = format!(
        "STARTFONT 2.1\nFONT -fontworks-{}-medium-r-normal--{}-{}-75-75-p-0-iso10646-1\nSIZE {} 75 75\nFONTBOUNDINGBOX {} {} 0 {}\nSTARTPROPERTIES {}\nFAMILY_NAME \"{}\"\nFONT_ASCENT {}\nFONT_DESCENT {}\n{}ENDPROPERTIES\nCHARS {}\n",
        s.family.replace(' ', ""),
        s.ppem,
        s.ppem as u32 * 10,
        s.ppem,
        s.ppem,
        s.ascent + s.descent,
        -s.descent,
        3 + !s.version.is_empty() as usize,
        s.family,
        s.ascent,
        s.descent,
        if s.version.is_empty() { String::new() } else { format!("FONT_VERSION \"{}\"\n", s.version) },
        s.glyphs.len()
    );
    s.glyphs.iter().for_each(|(name, c, b)| {
        let (w, h) = (b.width(), b.height());
        out += &format!(
            "STARTCHAR {name}\nENCODING {}\nSWIDTH {} 0\nDWIDTH {} 0\nBBX {w} {h} {} {}\nBITMAP\n",
            c.map_or(-1, |c| c as i64),
            (b.advance as f64 * 1000.0 / s.ppem.max(1) as f64).round() as i32,
            b.advance,
            b.left,
            b.top - h as i32
        );
        Strike::pack(b, 1).chunks(w.div_ceil(8).max(1)).take(h).for_each(|row| {
            out += &row.iter().map(|b| format!("{b:02X}")).collect::<String>();
            out.push('\n');
        });
        out += "ENDCHAR\n";
    });
    out + "ENDFONT\n"
}

/// A font from strikes: the largest becomes outlines (as a BDF does), and
/// every strike is kept as bitmaps.
pub fn to_font(mut strikes: Vec<Strike>, path: &Path) -> Result<Font, LoadError> {
    strikes.sort_by_key(|s| s.ppem);
    let largest = strikes.last().ok_or_else(|| LoadError::Io(std::io::Error::other("no bitmap strikes")))?;
    let mut font = crate::legacy::parse_bdf(&to_bdf(largest), path)?;
    strikes.iter().for_each(|s| {
        font.strikes.insert(s.ppem, s.glyphs.iter().map(|(n, _, b)| (n.clone(), b.clone())).collect());
    });
    Ok(font)
}
