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
    pub units_per_em: f64,
    pub ascender: f64,
    pub descender: f64,
    pub x_height: f64,
    pub cap_height: f64,
}

/// A named attachment point. Marks carry `_name` anchors that land on a
/// base's `name` anchor (UFO convention).
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    pub name: String,
    pub x: f64,
    pub y: f64,
}

/// Each anchor's FontForge type (`mark`, `base`, `ligature`, `basemark`,
/// `entry`, `exit`) and ligature index (-1 for none), kept in the glyph
/// lib beside the anchors; without that, `_name` anchors are marks and
/// the rest bases.
pub fn anchor_kinds(g: &Glyph) -> Vec<(String, i64)> {
    // Stored for the anchors that are not ligature carets (caret_N).
    let real = g.anchors.iter().filter(|a| !a.name.starts_with("caret_")).count();
    let stored = g.lib.get(&format!("{}anchorkinds", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_array).filter(|a| a.len() == real);
    let mut k = 0;
    g.anchors
        .iter()
        .map(|a| {
            if a.name.starts_with("caret_") {
                return ("base".to_string(), -1);
            }
            k += 1;
            stored
                .and_then(|s| s[k - 1].as_array())
                .and_then(|e| Some((e.first()?.as_string()?.to_string(), e.get(1)?.as_signed_integer()?)))
                .unwrap_or_else(|| (if a.name.starts_with('_') { "mark" } else { "base" }.to_string(), -1))
        })
        .collect()
}

/// Stores [`anchor_kinds`] for the glyph's anchors.
pub fn set_anchor_kinds(g: &mut Glyph, kinds: &[(String, i64)]) {
    let v = kinds.iter().zip(&g.anchors).filter(|(_, a)| !a.name.starts_with("caret_")).map(|(k, _)| k).map(|(k, i)| plist::Value::Array(vec![plist::Value::String(k.clone()), plist::Value::Integer((*i).into())])).collect();
    g.lib.insert(format!("{}anchorkinds", crate::ufo::ATTR_PREFIX), plist::Value::Array(v));
}

/// A reference to another glyph, drawn through an affine transform
/// `[xx, xy, yx, yy, dx, dy]` (UFO component order).
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    pub base: String,
    pub transform: [f64; 6],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Glyph {
    pub name: String,
    pub unicodes: Vec<char>,
    pub advance: f64,
    /// Vertical advance (UFO `height`, `vmtx`); None when the font has no
    /// vertical metrics.
    pub height: Option<f64>,
    /// Top of the glyph's vertical layout box (UFO lib
    /// `public.verticalOrigin`, `VORG`, or `vmtx` top bearing plus yMax).
    pub vertical_origin: Option<f64>,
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
    pub transform: [f64; 6],
}

/// The UFO name of the background layer, which [`Glyph::background`] holds.
pub const BACKGROUND: &str = "public.background";

impl Glyph {
    /// SCCharChangedUpdate: the glyph changed, and so changed since it
    /// was last hinted (the next PostScript output hints it again).
    pub fn mark_changed(&mut self) {
        self.edited = true;
        self.lib.insert(format!("{}changedsincelasthinted", crate::ufo::ATTR_PREFIX), plist::Value::Boolean(true));
    }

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

    /// A new font as FontForge's SplineFontNew makes one: no glyphs, an
    /// ISO 8859-1 encoding, named UntitledN (counting up per session), an
    /// em of 1000 with an 800 ascent, version 001.000.
    pub fn ff_new() -> Font {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
        let name = format!("Untitled{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let mut font = Font::blank(PathBuf::from(format!("{name}.sfd")));
        font.glyphs.clear();
        font.reindex();
        let year = crate::fontinfo::date(get_time()).get(..4).and_then(|y| y.parse::<i64>().ok()).unwrap_or(1970);
        let mut info = font.info.clone();
        info.family = name.clone();
        info.postscript_name = name.clone();
        info.style = "Regular".into();
        info.version = "001.000".into();
        info.copyright = format!("Copyright (c) {year}, {}", author().unwrap_or_else(|| "Anonymous".into()));
        (info.typo_ascender, info.typo_descender, info.hhea_ascender, info.hhea_descender, info.win_ascent, info.win_descent) = (800.0, -200.0, 800.0, -200.0, 800.0, 200.0);
        font.set_info(info);
        let attr = |k: &str| format!("{}{k}", crate::ufo::ATTR_PREFIX);
        font.extra.lib.insert(attr("encoding"), plist::Value::String("ISO8859-1".into()));
        font.extra.lib.insert(attr("fullname"), plist::Value::String(name));
        font.extra.lib.insert(attr("ascent"), plist::Value::Integer(800.into()));
        font.extra.lib.insert(attr("descent"), plist::Value::Integer(200.into()));
        font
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
        let glyph = |name: String, unicodes: Vec<char>, advance: f64| Glyph { name, unicodes, advance, ..Default::default() };
        let glyphs = std::iter::once(glyph(".notdef".into(), vec![], 500.0))
            .chain(std::iter::once(glyph("space".into(), vec![' '], 250.0)))
            .chain(('A'..='Z').map(|c| glyph(c.to_string(), vec![c], 600.0)))
            .chain(('a'..='z').map(|c| glyph(c.to_string(), vec![c], 500.0)))
            .chain(["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"].iter().zip('0'..='9').map(|(n, c)| glyph(n.to_string(), vec![c], 550.0)))
            .collect();
        Font::new(info, String::new(), glyphs, path, Format::Ufo, Source::Imported, Kerning::default())
    }

    pub fn reindex(&mut self) {
        // A name used twice finds its first glyph, as FontForge's lookup does.
        self.index = self.glyphs.iter().enumerate().rev().map(|(i, g)| (g.name.clone(), i)).collect();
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
        self.glyphs[i].mark_changed();
        self.glyphs.iter_mut().flat_map(|g| g.components.iter_mut()).filter(|c| c.base == old).for_each(|c| c.base = new.to_string());
        self.kerning.rename_glyph(old, new);
        self.vkerning.rename_glyph(old, new);
        self.reindex();
        Ok(())
    }

    /// Adds an empty glyph at the end of the glyph order.
    pub fn add_glyph(&mut self, name: &str, unicode: Option<char>, advance: f64) -> Result<usize, String> {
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
            g.mark_changed();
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
            // Its slot belonged to the other font's encoding.
            g.lib.remove(&format!("{}slot", crate::ufo::ATTR_PREFIX));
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

    fn collect_outline(&self, index: usize, t: &[f64; 6], depth: usize, out: &mut Vec<PathEl>) {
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
    pub fn bounds(&self, index: usize) -> Option<(f64, f64, f64, f64)> {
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

    /// A reference's splines as SCReinstanciateRefChar builds them: the
    /// base glyph's contours and its own references' splines, moved by the
    /// transform with every point trimmed to 1/1024 (_BpTransform).
    pub fn ref_splines(&self, c: &Component) -> Vec<PathEl> {
        fn inner(font: &Font, c: &Component, depth: usize) -> Vec<PathEl> {
            let Some(base) = font.index_of(&c.base).filter(|_| depth <= MAX_COMPONENT_DEPTH) else { return Vec::new() };
            let g = &font.glyphs[base];
            let t = c.transform;
            let trim = |v: f64| (1024.0 * v).round_ties_even() / 1024.0;
            let at = |x: f64, y: f64| (trim(t[0] * x + t[2] * y + t[4]), trim(t[1] * x + t[3] * y + t[5]));
            let own = g.contours.iter().flat_map(|c| c.path());
            let subs = g.components.iter().flat_map(|s| inner(font, s, depth + 1));
            own.chain(subs)
                .map(|el| match el {
                    PathEl::MoveTo(x, y) => {
                        let p = at(x, y);
                        PathEl::MoveTo(p.0, p.1)
                    }
                    PathEl::LineTo(x, y) => {
                        let p = at(x, y);
                        PathEl::LineTo(p.0, p.1)
                    }
                    PathEl::QuadTo(a, b, x, y) => {
                        let (q, p) = (at(a, b), at(x, y));
                        PathEl::QuadTo(q.0, q.1, p.0, p.1)
                    }
                    PathEl::CubicTo(a, b, c, d, x, y) => {
                        let (p1, p2, p) = (at(a, b), at(c, d), at(x, y));
                        PathEl::CubicTo(p1.0, p1.1, p2.0, p2.1, p.0, p.1)
                    }
                    PathEl::Close => PathEl::Close,
                })
                .collect()
        }
        inner(self, c, 1)
    }

    /// The glyph's bounds at its curves' extrema, in doubles, as FontForge's
    /// SplineCharFindBounds finds them (control points do not count).
    pub fn exact_bounds(&self, index: usize) -> Option<(f64, f64, f64, f64)> {
        let g = &self.glyphs[index];
        let path: Vec<PathEl> = g.contours.iter().flat_map(|c| c.path()).chain(g.components.iter().flat_map(|c| self.ref_splines(c))).collect();
        path_bounds(&path)
    }


    /// The outline for a PostScript output: every contour, references
    /// included, reversed to PostScript direction with its first point
    /// kept, as FontForge's splinesave.c reverses them.
    pub fn ps_outline(&self, index: usize) -> Vec<PathEl> {
        let mut g = self.glyphs[index].clone();
        crate::ops::decompose(self, &mut g);
        g.contours.iter_mut().for_each(|c| {
            crate::problems::reverse_keeping_start(c);
            // path() starts a closed contour at its last on-curve point;
            // FontForge starts at the first point.
            if c.is_closed() && c.points.first().is_some_and(|p| p.on_curve()) {
                c.points.rotate_left(1);
            }
        });
        g.contours.iter().flat_map(|c| c.path()).collect()
    }

    /// SCDrawsSomething: the glyph has outlines, an image, or references
    /// that bring outlines.
    pub fn draws_something(&self, index: usize) -> bool {
        !self.outline(index).is_empty() || self.glyphs[index].image.is_some()
    }

    /// SCWorthOutputting: it draws, its width was set, it has anchors, or
    /// other glyphs use it.
    pub fn worth_outputting(&self, index: usize) -> bool {
        let g = &self.glyphs[index];
        let width_set = g.lib.get(&format!("{}widthset", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_boolean) != Some(false);
        self.draws_something(index) || width_set || !g.anchors.is_empty() || !self.used_by(&g.name).is_empty()
    }

    /// Glyphs that use `name` as a component.
    pub fn used_by(&self, name: &str) -> Vec<usize> {
        (0..self.glyphs.len()).filter(|&i| self.glyphs[i].components.iter().any(|c| c.base == name)).collect()
    }
}

/// `outer ∘ inner`: apply `inner` first.
fn compose(outer: &[f64; 6], inner: &[f64; 6]) -> [f64; 6] {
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

/// One step of a path in doubles.
#[derive(Clone, Copy)]
enum Step {
    Move(f64, f64),
    Line(f64, f64),
    Quad(f64, f64, f64, f64),
    Cubic(f64, f64, f64, f64, f64, f64),
}

/// Exact bounds of a path at its curves' extrema (SplineSetFindBounds).
pub fn path_bounds(path: &[PathEl]) -> Option<(f64, f64, f64, f64)> {
    let steps: Vec<Step> = path
        .iter()
        .filter_map(|el| match *el {
            PathEl::MoveTo(x, y) => Some(Step::Move(x, y)),
            PathEl::LineTo(x, y) => Some(Step::Line(x, y)),
            PathEl::QuadTo(a, b, x, y) => Some(Step::Quad(a, b, x, y)),
            PathEl::CubicTo(a, b, c, d, x, y) => Some(Step::Cubic(a, b, c, d, x, y)),
            PathEl::Close => None,
        })
        .collect();
    steps_bounds(&steps)
}

/// Bounds computed as FontForge's SplineFindBounds does: end points, then
/// the zeros of each spline's derivative (`a t³ + b t² + c t + d` per axis,
/// SplineRefigure's coefficients) inside (0, 1).
fn steps_bounds(path: &[Step]) -> Option<(f64, f64, f64, f64)> {
    let mut b: Option<[f64; 4]> = None;
    let mut last = (0.0f64, 0.0f64);
    let point = |b: &mut Option<[f64; 4]>, x: f64, y: f64| {
        let r = b.get_or_insert([x, y, x, y]);
        *r = [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)];
    };
    let axis = |(min, max): (f64, f64), a: f64, bb: f64, c: f64, d: f64| {
        let (mut min, mut max) = (min, max);
        let mut try_t = |t: f64, v: f64| {
            if t > 0.0 && t < 1.0 {
                min = min.min(v);
                max = max.max(v);
            }
        };
        if a != 0.0 {
            let disc = 4.0 * bb * bb - 12.0 * a * c;
            if disc >= 0.0 {
                let sq = disc.sqrt();
                for t in [(-2.0 * bb + sq) / (6.0 * a), (-2.0 * bb - sq) / (6.0 * a)] {
                    try_t(t, ((a * t + bb) * t + c) * t + d);
                }
            }
        } else if bb != 0.0 {
            let t = -c / (2.0 * bb);
            try_t(t, (bb * t + c) * t + d);
        }
        (min, max)
    };
    let spline = |b: &mut Option<[f64; 4]>, cx: [f64; 4], cy: [f64; 4], to: (f64, f64)| {
        point(b, to.0, to.1);
        let r = b.as_mut().unwrap();
        (r[0], r[2]) = axis((r[0], r[2]), cx[0], cx[1], cx[2], cx[3]);
        (r[1], r[3]) = axis((r[1], r[3]), cy[0], cy[1], cy[2], cy[3]);
    };
    for st in path.iter().copied() {
        match st {
            Step::Move(x, y) | Step::Line(x, y) => {
                last = (x, y);
                point(&mut b, x, y);
            }
            Step::Quad(qx, qy, x, y) => {
                // Second order: d = from, c = 2 (cp - from), b = to - from - c.
                let co = |f: f64, p: f64, t: f64| [0.0, t - f - 2.0 * (p - f), 2.0 * (p - f), f];
                spline(&mut b, co(last.0, qx, x), co(last.1, qy, y), (x, y));
                last = (x, y);
            }
            Step::Cubic(ax, ay, bx, by, x, y) => {
                // d = from, c = 3 (cp1 - from), b = 3 (cp2 - cp1) - c, a = to - from - c - b.
                let co = |f: f64, c1: f64, c2: f64, t: f64| {
                    let c = 3.0 * (c1 - f);
                    let bb = 3.0 * (c2 - c1) - c;
                    [t - f - c - bb, bb, c, f]
                };
                spline(&mut b, co(last.0, ax, bx, x), co(last.1, ay, by, y), (x, y));
                last = (x, y);
            }
        }
    }
    b.map(|r| (r[0], r[1], r[2], r[3]))
}

/// GetTime: SOURCE_DATE_EPOCH when set, else now (seconds since 1970).
pub fn get_time() -> i64 {
    std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64))
}

/// GetAuthor: $USER for reproducible builds (SOURCE_DATE_EPOCH), else
/// the account's real name.
pub fn author() -> Option<String> {
    static AUTHOR: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    AUTHOR
        .get_or_init(|| {
            if std::env::var_os("SOURCE_DATE_EPOCH").is_some() {
                if let Ok(u) = std::env::var("USER") {
                    return Some(u);
                }
            }
            // The passwd entry's full name (g_get_real_name).
            let out = std::process::Command::new("id").arg("-F").output().ok().filter(|o| o.status.success());
            let name = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|n| !n.is_empty());
            name.or_else(|| {
                let user = std::env::var("USER").ok()?;
                let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
                passwd.lines().find(|l| l.split(':').next() == Some(user.as_str())).and_then(|l| l.split(':').nth(4)).map(|g| g.split(',').next().unwrap_or("").to_string()).filter(|n| !n.is_empty())
            })
        })
        .clone()
}
