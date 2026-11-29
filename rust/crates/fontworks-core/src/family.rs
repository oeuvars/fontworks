//! Designspaces: axes, masters (one UFO each) and instances, with the
//! compatibility checks and interpolation behind the Masters screen.
//!
//! Interpolation follows fontTools' `VariationModel`: master locations are
//! normalized to -1..1 per axis, each master gets a support region, and a
//! location's value is the default plus weighted deltas.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use norad::designspace::{DesignSpaceDocument, Dimension};

use crate::font::{Font, Glyph};
use crate::{LoadError, outline::Point};

#[derive(Clone, Debug, PartialEq)]
pub struct Axis {
    pub name: String,
    pub tag: String,
    /// Design-space bounds (user values mapped through the axis map).
    pub minimum: f64,
    pub default: f64,
    pub maximum: f64,
    /// User value to design value, sorted by input.
    pub map: Vec<(f64, f64)>,
}

impl Axis {
    fn user_to_design(&self, v: f64) -> f64 {
        piecewise(&self.map, v)
    }

    pub fn design_to_user(&self, v: f64) -> f64 {
        let inverse: Vec<(f64, f64)> = self.map.iter().map(|&(a, b)| (b, a)).collect();
        piecewise(&inverse, v)
    }

    /// Design value to -1..1, with 0 at the default.
    fn normalize(&self, v: f64) -> f64 {
        let v = v.clamp(self.minimum, self.maximum);
        if v < self.default {
            if self.default == self.minimum { 0.0 } else { (v - self.default) / (self.default - self.minimum) }
        } else if self.maximum == self.default {
            0.0
        } else {
            (v - self.default) / (self.maximum - self.default)
        }
    }
}

fn piecewise(map: &[(f64, f64)], v: f64) -> f64 {
    if map.is_empty() {
        return v;
    }
    if v <= map[0].0 {
        return map[0].1 + (v - map[0].0);
    }
    for w in map.windows(2) {
        let ((a, b), (c, d)) = (w[0], w[1]);
        if v <= c {
            return if c == a { b } else { b + (v - a) / (c - a) * (d - b) };
        }
    }
    let (a, b) = map[map.len() - 1];
    b + (v - a)
}

/// A location in design coordinates, by axis name.
pub type Location = BTreeMap<String, f64>;

#[derive(Clone, Debug, PartialEq)]
pub struct Master {
    pub name: String,
    pub path: PathBuf,
    pub location: Location,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    pub name: String,
    pub location: Location,
}

#[derive(Clone, Debug)]
pub struct Family {
    pub path: PathBuf,
    pub axes: Vec<Axis>,
    pub masters: Vec<Master>,
    pub instances: Vec<Instance>,
}

fn location(axes: &[Axis], dims: &[Dimension]) -> Location {
    axes.iter()
        .map(|a| {
            let d = dims.iter().find(|d| d.name == a.name);
            let v = d.and_then(|d| d.xvalue.map(|x| x as f64)).or_else(|| d.and_then(|d| d.uservalue).map(|u| a.user_to_design(u as f64)));
            (a.name.clone(), v.unwrap_or(a.default))
        })
        .collect()
}

/// Writes the family as a designspace: axes in user values with their map,
/// masters by file name beside it, and instances.
pub fn save_designspace(family: &Family) -> Result<(), crate::SaveError> {
    use norad::designspace::{Axis as DsAxis, AxisMapping, DesignSpaceDocument, Dimension, Instance as DsInstance, Source};
    let dims = |loc: &Location| loc.iter().map(|(n, v)| Dimension { name: n.clone(), xvalue: Some(*v as f64), ..Default::default() }).collect::<Vec<_>>();
    let dir = family.path.parent().unwrap_or(Path::new("."));
    let doc = DesignSpaceDocument {
        format: 5.0,
        axes: family
            .axes
            .iter()
            .map(|a| DsAxis {
                name: a.name.clone(),
                tag: a.tag.clone(),
                minimum: Some(a.design_to_user(a.minimum) as f64),
                default: a.design_to_user(a.default) as f64,
                maximum: Some(a.design_to_user(a.maximum) as f64),
                map: (!a.map.is_empty()).then(|| a.map.iter().map(|(i, o)| AxisMapping { input: *i as f64, output: *o as f64 }).collect()),
                ..Default::default()
            })
            .collect(),
        sources: family
            .masters
            .iter()
            .map(|m| Source {
                name: Some(m.name.clone()),
                stylename: Some(m.name.clone()),
                filename: m.path.strip_prefix(dir).unwrap_or(&m.path).to_string_lossy().into_owned(),
                location: dims(&m.location),
                ..Default::default()
            })
            .collect(),
        instances: family.instances.iter().map(|i| DsInstance { name: Some(i.name.clone()), stylename: Some(i.name.clone()), location: dims(&i.location), ..Default::default() }).collect(),
        ..Default::default()
    };
    doc.save(&family.path).map_err(|e| crate::SaveError::Write(e.to_string()))
}

/// Opens a designspace and every master UFO it lists.
pub fn open_family(path: impl AsRef<Path>) -> Result<(Family, Vec<Font>), LoadError> {
    let path = path.as_ref();
    let doc = DesignSpaceDocument::load(path).map_err(|e| LoadError::Io(std::io::Error::other(e.to_string())))?;
    let axes: Vec<Axis> = doc
        .axes
        .iter()
        .map(|a| {
            let mut map: Vec<(f64, f64)> = a.map.iter().flatten().map(|m| (m.input as f64, m.output as f64)).collect();
            map.sort_by(|x, y| x.0.total_cmp(&y.0));
            let axis = Axis { name: a.name.clone(), tag: a.tag.clone(), minimum: 0.0, default: 0.0, maximum: 0.0, map };
            let d = |v: f64| axis.user_to_design(v as f64);
            Axis { minimum: d(a.minimum.unwrap_or(a.default)), default: d(a.default), maximum: d(a.maximum.unwrap_or(a.default)), ..axis.clone() }
        })
        .collect();
    let dir = path.parent().unwrap_or(Path::new("."));
    let masters: Vec<Master> = doc
        .sources
        .iter()
        .map(|s| Master {
            name: s.stylename.clone().or_else(|| s.name.clone()).unwrap_or_else(|| s.filename.clone()),
            path: dir.join(&s.filename),
            location: location(&axes, &s.location),
        })
        .collect();
    let instances = doc
        .instances
        .iter()
        .map(|i| Instance { name: i.stylename.clone().or_else(|| i.name.clone()).unwrap_or_default(), location: location(&axes, &i.location) })
        .collect();
    let fonts = masters.iter().map(|m| crate::open(&m.path)).collect::<Result<Vec<_>, _>>()?;
    Ok((Family { path: path.to_path_buf(), axes, masters, instances }, fonts))
}

/// Why a glyph cannot interpolate between masters.
#[derive(Clone, Debug, PartialEq)]
pub struct Incompatible {
    pub glyph: String,
    pub reason: String,
}

/// Compares each glyph's structure across masters against the first.
pub fn check_compatibility(family: &Family, fonts: &[&Font]) -> Vec<Incompatible> {
    let Some(base) = fonts.first() else { return Vec::new() };
    base.glyphs
        .iter()
        .filter_map(|g| {
            let reason = fonts.iter().zip(&family.masters).skip(1).find_map(|(f, m)| {
                let Some(o) = f.glyph(&g.name) else { return Some(format!("missing from {}", m.name)) };
                glyph_difference(g, o).map(|r| format!("{r} in {}", m.name))
            })?;
            Some(Incompatible { glyph: g.name.clone(), reason })
        })
        .collect()
}

fn glyph_difference(a: &Glyph, b: &Glyph) -> Option<String> {
    if a.contours.len() != b.contours.len() {
        return Some(format!("{} contours against {}", a.contours.len(), b.contours.len()));
    }
    if a.point_count() != b.point_count() {
        return Some(format!("{} points against {}", a.point_count(), b.point_count()));
    }
    if let Some(i) = a.contours.iter().zip(&b.contours).position(|(x, y)| x.points.len() != y.points.len()) {
        return Some(format!("contour order differs (contour {})", i + 1));
    }
    let types = |g: &Glyph| -> Vec<bool> { g.contours.iter().flat_map(|c| c.points.iter().map(Point::on_curve)).collect() };
    if types(a) != types(b) {
        return Some("start point moved or point types differ".into());
    }
    let bases = |g: &Glyph| -> Vec<String> { g.components.iter().map(|c| c.base.clone()).collect() };
    if bases(a) != bases(b) {
        return Some("components differ".into());
    }
    None
}

/// fontTools' variation model over normalized master locations.
pub struct Model {
    /// Index into the masters, in model order (default first).
    order: Vec<usize>,
    supports: Vec<BTreeMap<String, (f64, f64, f64)>>,
    /// For each model position, the earlier positions' weights.
    delta_weights: Vec<Vec<(usize, f64)>>,
}

fn support_scalar(loc: &BTreeMap<String, f64>, support: &BTreeMap<String, (f64, f64, f64)>) -> f64 {
    support.iter().fold(1.0, |s, (axis, &(lower, peak, upper))| {
        if s == 0.0 || peak == 0.0 {
            return s;
        }
        let v = loc.get(axis).copied().unwrap_or(0.0);
        if v == peak {
            s
        } else if v <= lower || upper <= v {
            0.0
        } else if v < peak {
            s * (v - lower) / (peak - lower)
        } else {
            s * (upper - v) / (upper - peak)
        }
    })
}

impl Family {
    pub fn normalize(&self, loc: &Location) -> BTreeMap<String, f64> {
        self.axes
            .iter()
            .map(|a| (a.name.clone(), a.normalize(loc.get(&a.name).copied().unwrap_or(a.default))))
            .filter(|(_, v)| *v != 0.0)
            .collect()
    }

    /// The master at the default location, if any.
    pub fn default_master(&self) -> Option<usize> {
        self.masters.iter().position(|m| self.normalize(&m.location).is_empty())
    }

    pub fn model(&self) -> Model {
        let locs: Vec<BTreeMap<String, f64>> = self.masters.iter().map(|m| self.normalize(&m.location)).collect();
        let mut order: Vec<usize> = (0..locs.len()).collect();
        // Default first, then by how many axes a master moves on, then by
        // distance; fontTools sorts the same way in spirit.
        order.sort_by(|&a, &b| {
            let key = |i: usize| (locs[i].len(), locs[i].values().map(|v| (v.abs() * 1000.0) as i64).sum::<i64>());
            key(a).cmp(&key(b))
        });
        let sorted: Vec<&BTreeMap<String, f64>> = order.iter().map(|&i| &locs[i]).collect();
        let supports: Vec<BTreeMap<String, (f64, f64, f64)>> = (0..sorted.len())
            .map(|i| {
                let loc = sorted[i];
                let mut bx: BTreeMap<String, (f64, f64, f64)> = loc.iter().map(|(a, &v)| (a.clone(), (v.min(0.0), v, v.max(0.0)))).collect();
                sorted[..i].iter().for_each(|m| {
                    if !m.keys().all(|a| loc.contains_key(a)) {
                        return;
                    }
                    let relevant = bx.iter().all(|(a, &(lower, peak, upper))| m.get(a).is_some_and(|&v| v == peak || (lower < v && v < upper)));
                    if !relevant {
                        return;
                    }
                    let mut best: BTreeMap<String, (f64, f64, f64)> = BTreeMap::new();
                    let mut best_ratio = -1.0;
                    m.iter().for_each(|(a, &val)| {
                        let (lower, loc_v, upper) = bx[a];
                        let (triple, ratio) = if val < loc_v {
                            ((val, loc_v, upper), (val - loc_v) / (lower - loc_v))
                        } else if loc_v < val {
                            ((lower, loc_v, val), (val - loc_v) / (upper - loc_v))
                        } else {
                            return;
                        };
                        if ratio > best_ratio {
                            best.clear();
                            best_ratio = ratio;
                        }
                        if ratio == best_ratio {
                            best.insert(a.clone(), triple);
                        }
                    });
                    bx.extend(best);
                });
                bx
            })
            .collect();
        let delta_weights = (0..sorted.len())
            .map(|i| (0..i).filter_map(|j| Some((j, support_scalar(sorted[i], &supports[j]))).filter(|(_, w)| *w != 0.0)).collect())
            .collect();
        Model { order, supports, delta_weights }
    }

    /// Interpolates one glyph at `loc` from every master's copy. Returns
    /// `None` when the masters are not compatible for it.
    pub fn interpolate_glyph(&self, model: &Model, fonts: &[&Font], name: &str, loc: &Location) -> Option<Glyph> {
        let glyphs: Vec<&Glyph> = fonts.iter().map(|f| f.glyph(name)).collect::<Option<_>>()?;
        if glyphs.iter().skip(1).any(|g| glyph_difference(glyphs[0], g).is_some()) {
            return None;
        }
        // Every number that varies, flattened: advance, points, component offsets.
        let values = |g: &Glyph| -> Vec<f64> {
            std::iter::once(g.advance)
                .chain(g.contours.iter().flat_map(|c| c.points.iter().flat_map(|p| [p.x, p.y])))
                .chain(g.components.iter().flat_map(|c| [c.transform[4], c.transform[5]]))
                .collect()
        };
        let per_master: Vec<Vec<f64>> = glyphs.iter().map(|g| values(g)).collect();
        let n = per_master[0].len();
        let mut deltas: Vec<Vec<f64>> = Vec::with_capacity(model.order.len());
        model.order.iter().enumerate().for_each(|(pos, &m)| {
            let mut d = per_master[m].clone();
            model.delta_weights[pos].iter().for_each(|&(j, w)| (0..n).for_each(|k| d[k] -= w * deltas[j][k]));
            deltas.push(d);
        });
        let target = self.normalize(loc);
        let mut out = vec![0.0; n];
        model.supports.iter().zip(&deltas).for_each(|(s, d)| {
            let w = support_scalar(&target, s);
            if w != 0.0 {
                (0..n).for_each(|k| out[k] += w * d[k]);
            }
        });
        let mut g = glyphs[0].clone();
        let mut it = out.into_iter();
        g.advance = it.next()?;
        g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| {
            p.x = it.next().unwrap_or(p.x);
            p.y = it.next().unwrap_or(p.y);
        });
        g.components.iter_mut().for_each(|c| {
            c.transform[4] = it.next().unwrap_or(c.transform[4]);
            c.transform[5] = it.next().unwrap_or(c.transform[5]);
        });
        Some(g)
    }

    /// The full outline of a glyph at `loc`, components interpolated and
    /// resolved, with its advance.
    pub fn interpolate_outline(&self, model: &Model, fonts: &[&Font], name: &str, loc: &Location) -> Option<(Vec<crate::PathEl>, f64)> {
        let g = self.interpolate_glyph(model, fonts, name, loc)?;
        let mut els: Vec<crate::PathEl> = g.contours.iter().flat_map(|c| c.path()).collect();
        g.components.iter().try_for_each(|c| {
            let (base, _) = self.interpolate_outline(model, fonts, &c.base, loc)?;
            els.extend(base.into_iter().map(|e| e.transform(&c.transform)));
            Some(())
        })?;
        Some((els, g.advance))
    }

    /// A user-facing location label: `wght 568, ital 0`.
    pub fn describe(&self, loc: &Location) -> String {
        self.axes
            .iter()
            .map(|a| format!("{} {}", a.tag, a.design_to_user(loc.get(&a.name).copied().unwrap_or(a.default)).round() as i32))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn family(masters: &[(f64, f64)]) -> Family {
        let axes = vec![
            Axis { name: "Weight".into(), tag: "wght".into(), minimum: 400.0, default: 400.0, maximum: 700.0, map: vec![] },
            Axis { name: "Italic".into(), tag: "ital".into(), minimum: 0.0, default: 0.0, maximum: 1.0, map: vec![] },
        ];
        let masters = masters
            .iter()
            .enumerate()
            .map(|(i, &(w, it))| Master { name: format!("m{i}"), path: PathBuf::new(), location: Location::from([("Weight".into(), w), ("Italic".into(), it)]) })
            .collect();
        Family { path: PathBuf::new(), axes, masters, instances: vec![] }
    }

    fn glyph(x: f64) -> Glyph {
        let mut g = Glyph { name: "a".into(), advance: 500.0 + x, ..Default::default() };
        crate::edit::add_rectangle(&mut g, (0.0, 0.0), (100.0 + x, 100.0), false);
        g
    }

    fn font_with(g: Glyph) -> Font {
        Font::new(Default::default(), String::new(), vec![g], PathBuf::new(), crate::Format::Ufo, crate::Source::Binary { data: vec![] }, Default::default())
    }

    #[test]
    fn interpolates_two_axes_bilinearly_and_flags_incompatible_glyphs() {
        // Corners: Regular, Bold, Italic, Bold Italic with x offsets 0, 100, 20, 140.
        let fam = family(&[(400.0, 0.0), (700.0, 0.0), (400.0, 1.0), (700.0, 1.0)]);
        let owned: Vec<Font> = [0.0, 100.0, 20.0, 140.0].iter().map(|&x| font_with(glyph(x))).collect();
        let fonts: Vec<&Font> = owned.iter().collect();
        let model = fam.model();
        let at = |w: f64, i: f64| fam.interpolate_glyph(&model, &fonts, "a", &Location::from([("Weight".into(), w), ("Italic".into(), i)])).unwrap().advance;
        assert_eq!(at(400.0, 0.0), 500.0);
        assert_eq!(at(700.0, 1.0), 640.0);
        assert!((at(550.0, 0.0) - 550.0).abs() < 0.01);
        // Bilinear middle: (0 + 100 + 20 + 140) / 4 = 65.
        assert!((at(550.0, 0.5) - 565.0).abs() < 0.01);
        assert!(check_compatibility(&fam, &fonts).is_empty());

        let mut broken_owned = owned.clone();
        broken_owned[1].glyphs[0].contours[0].points.pop();
        let broken: Vec<&Font> = broken_owned.iter().collect();
        let bad = check_compatibility(&fam, &broken);
        assert_eq!(bad[0].reason, "4 points against 3 in m1");
        assert!(fam.interpolate_glyph(&model, &broken, "a", &Location::new()).is_none());
        let (els, adv) = fam.interpolate_outline(&model, &fonts, "a", &Location::new()).unwrap();
        assert_eq!((els.len(), adv), (6, 500.0));
        assert_eq!(fam.describe(&Location::from([("Weight".into(), 568.0), ("Italic".into(), 0.0)])), "wght 568, ital 0");
    }
}
