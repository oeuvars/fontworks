//! The in-memory font: every glyph by name, plus where it came from so saving
//! can preserve what the model does not hold.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::info::Info;
use crate::kerning::Kerning;
use crate::outline::{Contour, PathEl};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Metrics {
    pub units_per_em: f32,
    pub ascender: f32,
    pub descender: f32,
    pub x_height: f32,
    pub cap_height: f32,
}

/// A reference to another glyph, drawn through an affine transform
/// `[xx, xy, yx, yy, dx, dy]` (UFO component order).
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    pub base: String,
    pub transform: [f32; 6],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Glyph {
    pub name: String,
    pub unicodes: Vec<char>,
    pub advance: f32,
    pub contours: Vec<Contour>,
    pub components: Vec<Component>,
    /// Changed since the font was opened. Saving rewrites only these glyphs
    /// so untouched glyphs keep their hinting and source formatting.
    pub edited: bool,
}

impl Glyph {
    pub fn point_count(&self) -> usize {
        self.contours.iter().map(|c| c.points.len()).sum()
    }

    pub fn unicode(&self) -> Option<char> {
        self.unicodes.first().copied()
    }

    pub fn category(&self) -> Category {
        Category::of(self.unicode())
    }
}

/// Overview rows, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    Uppercase,
    Lowercase,
    Figures,
    Accented,
    Punctuation,
    Greek,
    Cyrillic,
    Symbols,
    Unencoded,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Uppercase => "Uppercase",
            Category::Lowercase => "Lowercase",
            Category::Figures => "Figures",
            Category::Accented => "Accented",
            Category::Punctuation => "Punctuation",
            Category::Greek => "Greek",
            Category::Cyrillic => "Cyrillic",
            Category::Symbols => "Symbols",
            Category::Unencoded => "Unencoded",
        }
    }

    pub fn of(c: Option<char>) -> Category {
        let Some(c) = c else { return Category::Unencoded };
        let u = c as u32;
        match u {
            0x41..=0x5A => Category::Uppercase,
            0x61..=0x7A => Category::Lowercase,
            0x30..=0x39 => Category::Figures,
            0xC0..=0x24F | 0x1E00..=0x1EFF => Category::Accented,
            0x370..=0x3FF | 0x1F00..=0x1FFF => Category::Greek,
            0x400..=0x52F => Category::Cyrillic,
            _ if c.is_ascii_punctuation() || (0x2010..=0x205E).contains(&u) || (0xA1..=0xBF).contains(&u) => Category::Punctuation,
            _ if c.is_numeric() => Category::Figures,
            _ => Category::Symbols,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Format {
    /// TrueType outlines (`glyf`), which can be saved back in place.
    TrueType,
    /// CFF outlines, read as cubic curves. Saved as UFO only.
    Cff,
    Ufo,
    /// FontForge source, imported. Saved as UFO.
    Sfd,
}

#[derive(Clone, Debug)]
pub enum Source {
    Binary { data: Vec<u8> },
    Ufo(Box<norad::Font>),
    /// Read from a format Fontworks does not write back (SFD).
    Imported,
}

#[derive(Clone, Debug)]
pub struct Font {
    pub info: Info,
    /// Derived from `info`; kept beside it because drawing reads it often.
    pub metrics: Metrics,
    /// OpenType feature code (`features.fea`). Empty for binary fonts, whose
    /// compiled features stay in their GSUB and GPOS tables.
    pub features: String,
    /// In glyph order. For binary fonts the index is the glyph id.
    pub glyphs: Vec<Glyph>,
    pub path: PathBuf,
    pub format: Format,
    pub source: Source,
    pub kerning: Kerning,
    /// Hand-edited bitmaps; the rest render from outlines.
    pub strikes: crate::bitmaps::Strikes,
    index: HashMap<String, usize>,
}

/// Component nesting deeper than this is treated as a cycle.
const MAX_COMPONENT_DEPTH: usize = 16;

impl Font {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(info: Info, features: String, glyphs: Vec<Glyph>, path: PathBuf, format: Format, source: Source, kerning: Kerning) -> Self {
        let index = glyphs.iter().enumerate().map(|(i, g)| (g.name.clone(), i)).collect();
        Font { metrics: info.metrics(), info, features, glyphs, path, format, source, kerning, strikes: Default::default(), index }
    }

    /// A new, empty font with the basic Latin letters, figures and space,
    /// to be saved as a UFO at `path`.
    pub fn blank(path: PathBuf) -> Font {
        let info = Info {
            family: path.file_stem().map_or("Untitled".to_string(), |s| s.to_string_lossy().into_owned()),
            style: "Regular".into(),
            version: "1.000".into(),
            weight_class: 400.0,
            units_per_em: 1000.0,
            typo_ascender: 750.0,
            typo_descender: -250.0,
            hhea_ascender: 750.0,
            hhea_descender: -250.0,
            win_ascent: 750.0,
            win_descent: 250.0,
            cap_height: 700.0,
            x_height: 500.0,
            ..Default::default()
        };
        let glyph = |name: String, unicodes: Vec<char>, advance: f32| Glyph { name, unicodes, advance, ..Default::default() };
        let glyphs = std::iter::once(glyph(".notdef".into(), vec![], 500.0))
            .chain(std::iter::once(glyph("space".into(), vec![' '], 250.0)))
            .chain(('A'..='Z').map(|c| glyph(c.to_string(), vec![c], 600.0)))
            .chain(('a'..='z').map(|c| glyph(c.to_string(), vec![c], 500.0)))
            .chain(["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"].iter().zip('0'..='9').map(|(n, c)| glyph(n.to_string(), vec![c], 550.0)))
            .collect();
        Font::new(info, String::new(), glyphs, path, Format::Ufo, Source::Imported, Kerning::default())
    }

    pub fn set_info(&mut self, info: Info) {
        self.metrics = info.metrics();
        self.info = info;
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.index.get(name).copied()
    }

    pub fn glyph(&self, name: &str) -> Option<&Glyph> {
        self.index_of(name).map(|i| &self.glyphs[i])
    }

    pub fn index_of_char(&self, c: char) -> Option<usize> {
        self.glyphs.iter().position(|g| g.unicodes.contains(&c))
    }

    pub fn edited_count(&self) -> usize {
        self.glyphs.iter().filter(|g| g.edited).count()
    }

    /// The full outline of a glyph, with components resolved into contours.
    pub fn outline(&self, index: usize) -> Vec<PathEl> {
        let mut out = Vec::new();
        self.collect_outline(index, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, &mut out);
        out
    }

    /// Only the resolved component part of a glyph's outline.
    pub fn component_outline(&self, index: usize) -> Vec<PathEl> {
        let mut out = Vec::new();
        self.glyphs[index].components.iter().for_each(|c| {
            if let Some(base) = self.index_of(&c.base) {
                self.collect_outline(base, &c.transform, 1, &mut out);
            }
        });
        out
    }

    fn collect_outline(&self, index: usize, t: &[f32; 6], depth: usize, out: &mut Vec<PathEl>) {
        if depth > MAX_COMPONENT_DEPTH {
            return;
        }
        let g = &self.glyphs[index];
        out.extend(g.contours.iter().flat_map(|c| c.path()).map(|el| el.transform(t)));
        g.components.iter().for_each(|c| {
            if let Some(base) = self.index_of(&c.base) {
                self.collect_outline(base, &compose(t, &c.transform), depth + 1, out);
            }
        });
    }

    /// Bounds `(x_min, y_min, x_max, y_max)` of every point in the resolved
    /// outline, control points included, the way `glyf` and `hmtx` measure.
    pub fn bounds(&self, index: usize) -> Option<(f32, f32, f32, f32)> {
        let pts = self.outline(index).into_iter().flat_map(|el| match el {
            PathEl::MoveTo(x, y) | PathEl::LineTo(x, y) => vec![(x, y)],
            PathEl::QuadTo(a, b, x, y) => vec![(a, b), (x, y)],
            PathEl::CubicTo(a, b, c, d, x, y) => vec![(a, b), (c, d), (x, y)],
            PathEl::Close => vec![],
        });
        pts.fold(None, |acc, (x, y)| match acc {
            None => Some((x, y, x, y)),
            Some((a, b, c, d)) => Some((a.min(x), b.min(y), c.max(x), d.max(y))),
        })
    }

    /// Glyphs that use `name` as a component.
    pub fn used_by(&self, name: &str) -> Vec<usize> {
        (0..self.glyphs.len()).filter(|&i| self.glyphs[i].components.iter().any(|c| c.base == name)).collect()
    }
}

/// `outer ∘ inner`: apply `inner` first.
fn compose(outer: &[f32; 6], inner: &[f32; 6]) -> [f32; 6] {
    let [a, b, c, d, e, f] = *outer;
    let [ia, ib, ic, id, ie, if_] = *inner;
    [
        a * ia + c * ib,
        b * ia + d * ib,
        a * ic + c * id,
        b * ic + d * id,
        a * ie + c * if_ + e,
        b * ie + d * if_ + f,
    ]
}
