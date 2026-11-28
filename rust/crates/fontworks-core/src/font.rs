//! The in-memory font: every glyph by name, plus where it came from so saving
//! can preserve what the model does not hold.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::info::Info;
use crate::kerning::Kerning;
use crate::outline::{Contour, PathEl};

/// The character collection of a CID-keyed font, as `Adobe-Japan1-6`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cid {
    pub registry: String,
    pub ordering: String,
    pub supplement: i32,
    /// Font dict (FontForge subfont) names; glyphs point in with `fd`.
    pub fds: Vec<String>,
}

impl std::fmt::Display for Cid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}-{}", self.registry, self.ordering, self.supplement)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Metrics {
    pub units_per_em: f32,
    pub ascender: f32,
    pub descender: f32,
    pub x_height: f32,
    pub cap_height: f32,
}

/// A named attachment point. Marks carry `_name` anchors that land on a
/// base's `name` anchor (UFO convention).
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    pub name: String,
    pub x: f32,
    pub y: f32,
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
    /// Vertical advance (UFO `height`, `vmtx`); None when the font has no
    /// vertical metrics.
    pub height: Option<f32>,
    /// Top of the glyph's vertical layout box (UFO lib
    /// `public.verticalOrigin`, `VORG`, or `vmtx` top bearing plus yMax).
    pub vertical_origin: Option<f32>,
    pub contours: Vec<Contour>,
    pub components: Vec<Component>,
    pub anchors: Vec<Anchor>,
    /// The background layer: reference outlines drawn behind the glyph and
    /// never exported (UFO layer `public.background`).
    pub background: Vec<Contour>,
    /// Further named layers (UFO layers other than the default and
    /// `public.background`), by layer name. Never exported.
    pub layers: std::collections::BTreeMap<String, Vec<Contour>>,
    /// Glyph colour as UFO `public.markColor`: "r,g,b,a", each 0 to 1.
    pub mark: Option<String>,
    /// PostScript stem hints (UFO glyph lib `public.postscript.hints`,
    /// CFF and Type 1 `hstem`/`vstem`, SFD `HStem`/`VStem`).
    pub stems: crate::pshints::Stems,
    /// A background image to trace over (UFO glyph `image`), kept as PNG.
    pub image: Option<GlyphImage>,
    /// The font dict a CID-keyed font's glyph belongs to (FDSelect).
    pub fd: Option<u16>,
    /// A TrueType program typed in by hand; `None` keeps the source's.
    pub instructions: Option<Vec<u8>>,
    /// Glyph attributes with no field of their own (FontForge comment,
    /// glyph class, TeX metrics, ligature carets...), saved in the UFO
    /// glyph lib under `com.fontworks.attr.<key>`.
    pub lib: std::collections::BTreeMap<String, plist::Value>,
    /// Changed since the font was opened. Saving rewrites only these glyphs
    /// so untouched glyphs keep their hinting and source formatting.
    pub edited: bool,
}

/// A glyph's background image: PNG bytes, and the transform from image
/// pixels (origin at the bottom left, y up) to font units.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphImage {
    pub png: Vec<u8>,
    pub transform: [f32; 6],
}

/// The UFO name of the background layer, which [`Glyph::background`] holds.
pub const BACKGROUND: &str = "public.background";

impl Glyph {
    /// The outlines of a non-default layer, created empty when missing.
    pub fn layer_mut(&mut self, name: &str) -> &mut Vec<Contour> {
        if name == BACKGROUND { &mut self.background } else { self.layers.entry(name.to_string()).or_default() }
    }

    /// Equal in everything but the edited flag.
    pub fn same_design(&self, other: &Glyph) -> bool {
        Glyph { edited: false, ..self.clone() } == Glyph { edited: false, ..other.clone() }
    }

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
    /// The `.ttc`/`.otc` this face came from, and how many faces it holds.
    pub collection: Option<(PathBuf, u32)>,
    pub format: Format,
    pub source: Source,
    pub kerning: Kerning,
    /// Vertical kerning (`vkrn`): values adjust the vertical advance.
    pub vkerning: Kerning,
    /// `fpgm`, `prep` and `cvt` of a TrueType font.
    pub programs: Option<crate::hinting::Programs>,
    pub math: Option<crate::tables::MathInfo>,
    pub base: Option<crate::tables::Base>,
    /// Scripts with JSTF data; the table itself is copied on TrueType save.
    pub jstf: Vec<crate::jstf::JstfScript>,
    /// Set for CID-keyed fonts; glyph names are then `cidNNNNN`.
    pub cid: Option<Cid>,
    /// Hand-edited bitmaps; the rest render from outlines.
    pub strikes: crate::bitmaps::Strikes,
    /// Named layers in source order, beyond the default and background.
    /// Glyphs hold their outlines; this keeps the order and empty layers.
    pub layers: Vec<String>,
    /// FontForge lookups made through the scripting interfaces; compiled
    /// into `features` between markers by [`crate::lookups::sync`].
    pub lookups: Vec<crate::lookups::Lookup>,
    pub extra: Extra,
    /// Masters and axes when the font is a Multiple Master; the glyphs
    /// are then their blend.
    pub mm: Option<Box<crate::mm::Mm>>,
    index: HashMap<String, usize>,
}

/// Font data the model has no field for, kept so it reaches the output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extra {
    /// fontinfo.plist keys (OS/2 vendor, panose, gasp, underline...),
    /// applied over the model's own when the font is saved or compiled.
    pub info: std::collections::BTreeMap<String, plist::Value>,
    /// Font lib entries (TeX parameters, design size, mark classes...).
    pub lib: std::collections::BTreeMap<String, plist::Value>,
    /// Tables FontForge preserves: written into sfnt output as they are.
    pub tables: std::collections::BTreeMap<String, Vec<u8>>,
}

/// Component nesting deeper than this is treated as a cycle.
const MAX_COMPONENT_DEPTH: usize = 16;

impl Font {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(info: Info, features: String, glyphs: Vec<Glyph>, path: PathBuf, format: Format, source: Source, kerning: Kerning) -> Self {
        let index = glyphs.iter().enumerate().map(|(i, g)| (g.name.clone(), i)).collect();
        Font { metrics: info.metrics(), info, features, glyphs, path, collection: None, format, source, kerning, vkerning: Kerning::default(), programs: None, math: None, base: None, jstf: Vec::new(), cid: None, strikes: Default::default(), layers: Vec::new(), lookups: Vec::new(), extra: Extra::default(), mm: None, index }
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

    pub fn reindex(&mut self) {
        self.index = self.glyphs.iter().enumerate().map(|(i, g)| (g.name.clone(), i)).collect();
    }

    /// Renames a glyph and every component and kerning entry that names it.
    pub fn rename_glyph(&mut self, old: &str, new: &str) -> Result<(), String> {
        if old == new && self.index_of(old).is_some() {
            return Ok(());
        }
        if new.is_empty() || new.chars().any(char::is_whitespace) {
            return Err("glyph names have no spaces".into());
        }
        if self.index_of(new).is_some() {
            return Err(format!("{new} already exists"));
        }
        let i = self.index_of(old).ok_or_else(|| format!("no glyph named {old}"))?;
        self.glyphs[i].name = new.to_string();
        self.glyphs[i].edited = true;
        self.glyphs.iter_mut().flat_map(|g| g.components.iter_mut()).filter(|c| c.base == old).for_each(|c| c.base = new.to_string());
        self.kerning.rename_glyph(old, new);
        self.vkerning.rename_glyph(old, new);
        self.reindex();
        Ok(())
    }

    /// Adds an empty glyph at the end of the glyph order.
    pub fn add_glyph(&mut self, name: &str, unicode: Option<char>, advance: f32) -> Result<usize, String> {
        if name.is_empty() || name.chars().any(char::is_whitespace) {
            return Err("glyph names have no spaces".into());
        }
        if self.index_of(name).is_some() {
            return Err(format!("{name} already exists"));
        }
        self.glyphs.push(Glyph { name: name.to_string(), unicodes: unicode.into_iter().collect(), advance, edited: true, ..Default::default() });
        self.reindex();
        Ok(self.glyphs.len() - 1)
    }

    /// Removes a glyph. Composites that used it keep its outline, and its
    /// kerning pairs and group memberships go with it.
    pub fn remove_glyph(&mut self, name: &str) -> Result<(), String> {
        let i = self.index_of(name).ok_or_else(|| format!("no glyph named {name}"))?;
        let users = self.used_by(name);
        users.into_iter().for_each(|u| {
            let mut g = self.glyphs[u].clone();
            let keep: Vec<Component> = g.components.iter().filter(|c| c.base != name).cloned().collect();
            g.components.retain(|c| c.base == name);
            crate::ops::decompose(self, &mut g);
            g.components = keep;
            g.edited = true;
            self.glyphs[u] = g;
        });
        self.glyphs.remove(i);
        self.kerning.remove_glyph(name);
        self.vkerning.remove_glyph(name);
        self.reindex();
        Ok(())
    }

    /// Adds every glyph of `other` this font lacks, with its kerning pairs
    /// between glyphs that now exist. Returns how many glyphs came over.
    pub fn merge_from(&mut self, other: &Font) -> usize {
        let scale = self.metrics.units_per_em / other.metrics.units_per_em;
        let mut added = 0;
        let missing: Vec<&Glyph> = other.glyphs.iter().filter(|g| self.index_of(&g.name).is_none()).collect();
        missing.into_iter().for_each(|g| {
            let mut g = Glyph { edited: true, ..g.clone() };
            if scale != 1.0 {
                crate::ops::transform(&mut g, [scale, 0.0, 0.0, scale, 0.0, 0.0]);
                g.advance = (g.advance * scale).round();
            }
            // A Unicode value already taken here stays with the old glyph.
            g.unicodes.retain(|c| self.index_of_char(*c).is_none());
            // The glyph's MATH data comes with it.
            if let Some(om) = &other.math {
                let m = self.math.get_or_insert_with(|| crate::tables::MathInfo { constants: om.constants.clone(), min_connector_overlap: om.min_connector_overlap, ..Default::default() });
                let n = &g.name;
                if let Some(v) = om.italics.get(n) { m.italics.insert(n.clone(), *v); }
                if let Some(v) = om.accents.get(n) { m.accents.insert(n.clone(), *v); }
                if om.extended.contains(n) { m.extended.insert(n.clone()); }
                if let Some(v) = om.kerns.get(n) { m.kerns.insert(n.clone(), v.clone()); }
                if let Some(v) = om.vertical.get(n) { m.vertical.insert(n.clone(), v.clone()); }
                if let Some(v) = om.horizontal.get(n) { m.horizontal.insert(n.clone(), v.clone()); }
            }
            self.glyphs.push(g);
            added += 1;
        });
        self.reindex();
        other.kerning.pairs().iter().for_each(|((l, r), v)| {
            let known = |k: &str| self.index_of(k).is_some() || other.kerning.groups().contains_key(k);
            if known(l) && known(r) && self.kerning.get(l, r).is_none() {
                self.kerning.set(l, r, Some(v * scale));
            }
        });
        added
    }

    pub fn set_info(&mut self, info: Info) {
        self.metrics = info.metrics();
        self.info = info;
    }

    /// Named layers in source order, then any first drawn on since.
    pub fn layer_names(&self) -> Vec<String> {
        let mut names = self.layers.clone();
        self.glyphs.iter().flat_map(|g| g.layers.keys()).for_each(|n| {
            if !names.contains(n) {
                names.push(n.clone());
            }
        });
        names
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
