//! Multiple Master fonts as FontForge keeps them: a set of masters at the
//! corners of a blend space of one to four axes, each axis mapping design
//! values to blend coordinates 0 to 1, and the font itself as their blend
//! at the current coordinates. Read from MM SFD files and Multiple Master
//! Type 1 fonts; written back by `ps_write::multiple_master`.

use crate::family::{Axis, Family, Master};
use crate::font::{Font, Glyph};
use crate::outline::{Contour, Point, PointType};

/// One `name` table string FontForge keeps raw (`struct macname`): Mac
/// platform/encoding and language, undecoded bytes as a lossless string
/// (every byte round-trips since `enc`/`lang` say how to read it back).
#[derive(Clone, Debug, PartialEq)]
pub struct MacName {
    pub enc: u16,
    pub lang: u16,
    pub name: String,
}

/// A GX named instance (`fvar`'s instance records): design coordinates and
/// its Mac names.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedInstance {
    pub coords: Vec<f64>,
    pub names: Vec<MacName>,
}

#[derive(Clone, Debug)]
pub struct Mm {
    /// Axes in blend space (minimum 0, maximum 1), each with its design map
    /// as (design, blend) pairs; masters at blend corners.
    pub family: Family,
    pub masters: Vec<Font>,
    /// The blend coordinates the font is drawn at.
    pub blend: Vec<f64>,
    /// GX variations (`fvar`/`gvar`/`avar`/`cvar`) read as Multiple Master,
    /// as opposed to a PostScript or SFD Multiple Master font.
    pub apple: bool,
    /// Each axis's Mac names (`fvar`'s axis name ID), parallel to
    /// `family.axes`.
    pub axis_names: Vec<Vec<MacName>>,
    pub named_instances: Vec<NamedInstance>,
}

/// `PickNameFromMacName`: the current locale's name, else
/// `FindEnglishNameInMacName`'s English one, else the first.
pub fn pick_mac_name(names: &[MacName]) -> Option<String> {
    names.iter().find(|n| n.lang == 0).or_else(|| names.first()).map(|n| n.name.clone())
}

/// `MMAxisAbrev`: the two-letter short name of a standard axis, else the
/// axis's own name.
pub fn axis_abbrev(name: &str) -> &str {
    match name {
        "Weight" => "wt",
        "Width" => "wd",
        "OpticalSize" => "op",
        "Slant" => "sl",
        _ => name,
    }
}

impl Mm {
    /// `_MMMakeFontname`/`MMMakeMasterFontname`: the PostScript name and
    /// full name FontForge gives a master or named instance at blend
    /// coordinates `normalized`, for a font whose family name is `base`
    /// (`mm->normal->familyname`).
    pub fn make_fontname(&self, base: &str, normalized: &[f64]) -> (String, String) {
        let named = self.apple.then(|| {
            self.named_instances.iter().find(|ni| normalized.iter().enumerate().all(|(j, &n)| {
                let a = &self.family.axes[j];
                let want = if n == -1.0 { a.minimum } else if n == 1.0 { a.maximum } else { a.default };
                (n == -1.0 || n == 0.0 || n == 1.0) && (ni.coords[j] - want).abs() < 1e-4
            }))
        }).flatten();
        let (full, hyphen_at) = match named.and_then(|ni| pick_mac_name(&ni.names)) {
            Some(styles) => (format!("{base} {styles}"), Some(base.len())),
            None => {
                let mut s = format!("{base}_");
                self.family.axes.iter().enumerate().for_each(|(i, a)| {
                    let design = self.blend_to_design(i, normalized.get(i).copied().unwrap_or(0.0));
                    if self.apple {
                        s.push_str(&format!(" {design:.1}{}", axis_abbrev(&a.name)));
                    } else {
                        s.push_str(&format!(" {}{}", design.round() as i64, axis_abbrev(&a.name)));
                    }
                });
                if s.ends_with(' ') {
                    s.pop();
                }
                (s, None)
            }
        };
        let postscript: String = full
            .chars()
            .enumerate()
            .filter_map(|(i, c)| if Some(i) == hyphen_at { Some('-') } else if c == ' ' { None } else { Some(c) })
            .collect();
        (postscript, full)
    }
}

impl Mm {
    /// Blend coordinate for a design value on `axis`.
    pub fn design_to_blend(&self, axis: usize, design: f64) -> f64 {
        let map = &self.family.axes[axis].map;
        if map.is_empty() {
            return design;
        }
        let (first, last) = (map[0], map[map.len() - 1]);
        if design <= first.0 {
            return first.1;
        }
        if design >= last.0 {
            return last.1;
        }
        map.windows(2).find(|w| design <= w[1].0).map_or(last.1, |w| if w[1].0 == w[0].0 { w[0].1 } else { w[0].1 + (design - w[0].0) / (w[1].0 - w[0].0) * (w[1].1 - w[0].1) })
    }

    /// Design value for a blend coordinate on `axis`.
    pub fn blend_to_design(&self, axis: usize, blend: f64) -> f64 {
        self.family.axes[axis].design_to_user(blend)
    }

    /// Design bounds of an axis: (lowest, current, highest).
    pub fn axis_bounds(&self, axis: usize) -> (f64, f64, f64) {
        let map = &self.family.axes[axis].map;
        let lo = map.first().map_or(0.0, |m| m.0);
        let hi = map.last().map_or(1.0, |m| m.0);
        (lo, self.blend_to_design(axis, self.blend.get(axis).copied().unwrap_or(0.0)), hi)
    }

    /// Each master's weight at blend coordinates `blend`.
    pub fn weights(&self, blend: &[f64]) -> Vec<f64> {
        self.family
            .masters
            .iter()
            .map(|m| {
                self.family.axes.iter().enumerate().map(|(a, ax)| {
                    let b = blend.get(a).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                    if m.location.get(&ax.name).copied().unwrap_or(0.0) >= 0.5 { b } else { 1.0 - b }
                }).product()
            })
            .collect()
    }

    /// The masters' glyphs blended at `blend`. Glyphs must have the same
    /// points in every master, as Multiple Master requires.
    pub fn blend_glyphs(&self, blend: &[f64]) -> Result<Vec<Glyph>, String> {
        let w = self.weights(blend);
        let first = self.masters.first().ok_or("a Multiple Master font needs masters")?;
        first
            .glyphs
            .iter()
            .map(|g| {
                let all: Vec<&Glyph> = self.masters.iter().map(|m| m.glyph(&g.name).ok_or_else(|| format!("{} is missing from a master", g.name))).collect::<Result<_, _>>()?;
                if all.iter().any(|o| o.contours.len() != g.contours.len() || o.contours.iter().zip(&g.contours).any(|(a, b)| a.points.len() != b.points.len())) {
                    return Err(format!("{} differs in structure between masters", g.name));
                }
                let mut out = g.clone();
                out.contours.iter_mut().enumerate().for_each(|(ci, c)| {
                    c.points.iter_mut().enumerate().for_each(|(pi, p)| {
                        p.x = all.iter().zip(&w).map(|(o, k)| o.contours[ci].points[pi].x * k).sum();
                        p.y = all.iter().zip(&w).map(|(o, k)| o.contours[ci].points[pi].y * k).sum();
                    })
                });
                out.advance = all.iter().zip(&w).map(|(o, k)| o.advance * k).sum();
                out.mark_changed();
                Ok(out)
            })
            .collect()
    }

    /// The font at design values `design` (one per axis): FontForge's
    /// MMChangeWeight. Returns the blended glyphs.
    pub fn reblend(&mut self, design: &[f64]) -> Result<Vec<Glyph>, String> {
        if design.len() != self.family.axes.len() {
            return Err("Incorrect number of blend values".into());
        }
        let blend: Vec<f64> = design.iter().enumerate().map(|(a, d)| self.design_to_blend(a, *d)).collect();
        let glyphs = self.blend_glyphs(&blend)?;
        self.blend = blend;
        Ok(glyphs)
    }
}

/// A glyph pen collecting closed cubic contours.
struct Pen(Vec<Contour>);

impl read_fonts::model::glyph::outline::PathSink for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = (x as f64, y as f64);
        self.0.push(Contour { points: vec![Point::new(x, y, PointType::Line)] });
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = (x as f64, y as f64);
        if let Some(c) = self.0.last_mut() {
            c.points.push(Point::new(x, y, PointType::Line));
        }
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (cx0, cy0, x, y) = (cx0 as f64, cy0 as f64, x as f64, y as f64);
        if let Some(c) = self.0.last_mut() {
            c.points.extend([Point::new(cx0, cy0, PointType::OffCurve), Point::new(x, y, PointType::QCurve)]);
        }
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (cx0, cy0, cx1, cy1, x, y) = (cx0 as f64, cy0 as f64, cx1 as f64, cy1 as f64, x as f64, y as f64);
        if let Some(c) = self.0.last_mut() {
            c.points.extend([Point::new(cx0, cy0, PointType::OffCurve), Point::new(cx1, cy1, PointType::OffCurve), Point::new(x, y, PointType::Curve)]);
        }
    }
    fn close(&mut self) {
        if let Some(c) = self.0.last_mut()
            && c.points.len() > 1
        {
            let (first, last) = (c.points[0], c.points[c.points.len() - 1]);
            if first.x == last.x && first.y == last.y {
                c.points[0].typ = last.typ;
                c.points.pop();
            }
        }
    }
}

/// The masters of a Multiple Master Type 1 font, drawn from its blended
/// charstrings one master at a time. `font` is the default instance as
/// read; `None` for an ordinary Type 1 font.
pub fn from_type1(font: &Font, data: &[u8]) -> Option<Mm> {
    use read_fonts::types::{Fixed, GlyphId};
    let t1 = read_fonts::ps::type1::Type1Font::new(data).ok()?;
    let mm = t1.multiple_master()?;
    let n = mm.num_masters();
    let axes: Vec<Axis> = mm
        .axes()
        .iter()
        .enumerate()
        .map(|(a, ax)| {
            let name = ax.name().map_or_else(|| format!("Axis{a}"), str::to_string);
            Axis { tag: name.to_lowercase().chars().chain(std::iter::repeat(' ')).take(4).collect(), name, minimum: 0.0, default: 0.0, maximum: 1.0, map: ax.design_map().map(|(d, b)| (d as f64, b.to_f64())).collect() }
        })
        .collect();
    let gids: Vec<(GlyphId, String)> = t1.glyph_names().map(|(g, n)| (g, n.to_string())).collect();
    let masters: Vec<Font> = (0..n)
        .map(|m| {
            let weights: Vec<Fixed> = (0..n).map(|k| if k == m { Fixed::ONE } else { Fixed::ZERO }).collect();
            let inst = t1.instance(&weights);
            let mut f = font.clone();
            gids.iter().for_each(|(gid, name)| {
                let Some(i) = f.index_of(name) else { return };
                let mut pen = Pen(Vec::new());
                if let Ok(adv) = inst.draw(*gid, None, &mut pen) {
                    f.glyphs[i].contours = pen.0;
                    if let Some(a) = adv {
                        f.glyphs[i].advance = a as f64;
                    }
                }
            });
            f.mm = None;
            f
        })
        .collect();
    // Standard corner order: master m sits at bit a of m on axis a.
    let family_masters = (0..n)
        .map(|m| Master { name: format!("Master {m}"), path: font.path.with_extension(format!("m{m}.ufo")), location: axes.iter().enumerate().map(|(a, ax)| (ax.name.clone(), ((m >> a) & 1) as f64)).collect() })
        .collect();
    let mut default = vec![Fixed::ZERO; axes.len()];
    mm.default_blend(&mut default);
    let n = axes.len();
    Some(Mm {
        family: Family { path: font.path.with_extension("designspace"), axes, masters: family_masters, instances: Vec::new() },
        masters,
        blend: default.iter().map(|b| b.to_f64()).collect(),
        apple: false,
        axis_names: vec![Vec::new(); n],
        named_instances: Vec::new(),
    })
}

/// The masters of an MM SFD file, with the blend its default sits at.
pub fn from_sfd(path: &std::path::Path) -> Option<Mm> {
    let (family, masters, apple, axis_names, named_instances) = crate::sfd::load_mm(path).ok()??;
    let blend = family.axes.iter().map(|a| family.instances.first().and_then(|i| i.location.get(&a.name).copied()).unwrap_or(0.0)).collect();
    Some(Mm { family, masters, blend, apple, axis_names, named_instances })
}

#[cfg(test)]
mod tests {
    #[test]
    fn multiple_master_fonts_keep_their_masters() {
        let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/CaslonMM.sfd"));
        let font = crate::open(path).unwrap();
        let mut mm = font.mm.clone().expect("CaslonMM opens as Multiple Master");
        assert_eq!(mm.masters.len(), 1 << mm.family.axes.len());
        // At a corner the blend is that master.
        let corner = vec![0.0; mm.family.axes.len()];
        let g = mm.blend_glyphs(&corner).unwrap();
        let a = mm.masters[0].index_of("a").unwrap();
        assert_eq!(g[a].contours, mm.masters[0].glyphs[a].contours);
        let lo: Vec<f64> = (0..mm.family.axes.len()).map(|i| mm.axis_bounds(i).0).collect();
        let hi: Vec<f64> = (0..mm.family.axes.len()).map(|i| mm.axis_bounds(i).2).collect();
        assert_eq!(mm.reblend(&lo).unwrap()[a].advance, mm.masters[0].glyphs[a].advance);
        let top = mm.masters.len() - 1;
        assert!((mm.reblend(&hi).unwrap()[a].advance - mm.masters[top].glyphs[a].advance).abs() < 0.01);
        // Written as MM Type 1 and read back, the masters come back.
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-mm", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mm.pfb");
        crate::generate::generate(&font, &file, &[]).unwrap();
        let back = crate::open(&file).unwrap();
        let bmm = back.mm.as_ref().expect("the MM Type 1 has masters");
        assert_eq!(bmm.masters.len(), mm.masters.len());
        let ba = bmm.masters[0].index_of("a").unwrap();
        let ends = |c: &[crate::outline::Contour]| c.iter().flat_map(|c| c.points.iter().filter(|p| p.on_curve()).map(|p| (p.x.round() as i32, p.y.round() as i32))).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ends(&bmm.masters[0].glyphs[ba].contours), ends(&mm.masters[0].glyphs[a].contours));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
