//! Kerning pairs and kerning groups, in UFO terms.
//!
//! A pair side is a glyph name or a group name (`public.kern1.*` on the
//! left, `public.kern2.*` on the right). Lookup follows the UFO order:
//! glyph+glyph, glyph+group, group+glyph, group+group.

use std::collections::{BTreeMap, HashMap};

pub const LEFT_PREFIX: &str = "public.kern1.";
pub const RIGHT_PREFIX: &str = "public.kern2.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairKind {
    /// Both sides are glyphs.
    Glyph,
    /// One side is a group: an exception or a class-to-glyph pair.
    Mixed,
    /// Both sides are groups.
    Class,
}

/// The pair that supplies a value, and which keys it is stored under.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub left: String,
    pub right: String,
    pub value: f32,
    pub kind: PairKind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kerning {
    pairs: BTreeMap<(String, String), f32>,
    groups: BTreeMap<String, Vec<String>>,
    left_group: HashMap<String, String>,
    right_group: HashMap<String, String>,
}

impl Kerning {
    pub fn new(pairs: BTreeMap<(String, String), f32>, groups: BTreeMap<String, Vec<String>>) -> Self {
        let mut k = Kerning { pairs, groups, ..Default::default() };
        k.reindex();
        k
    }

    fn reindex(&mut self) {
        let side = |prefix: &str| -> HashMap<String, String> {
            self.groups
                .iter()
                .filter(|(g, _)| g.starts_with(prefix))
                .flat_map(|(g, members)| members.iter().map(move |m| (m.clone(), g.clone())))
                .collect()
        };
        self.left_group = side(LEFT_PREFIX);
        self.right_group = side(RIGHT_PREFIX);
    }

    pub fn pairs(&self) -> &BTreeMap<(String, String), f32> {
        &self.pairs
    }

    pub fn groups(&self) -> &BTreeMap<String, Vec<String>> {
        &self.groups
    }

    pub fn left_group(&self, glyph: &str) -> Option<&str> {
        self.left_group.get(glyph).map(String::as_str)
    }

    pub fn right_group(&self, glyph: &str) -> Option<&str> {
        self.right_group.get(glyph).map(String::as_str)
    }

    pub fn get(&self, left: &str, right: &str) -> Option<f32> {
        self.pairs.get(&(left.to_string(), right.to_string())).copied()
    }

    /// The pair that kerns `left` followed by `right`, if any.
    pub fn lookup(&self, left: &str, right: &str) -> Option<Pair> {
        let lg = self.left_group(left);
        let rg = self.right_group(right);
        [(Some(left), Some(right)), (Some(left), rg), (lg, Some(right)), (lg, rg)]
            .into_iter()
            .filter_map(|(l, r)| Some((l?, r?)))
            .find_map(|(l, r)| {
                self.get(l, r).map(|value| Pair {
                    left: l.to_string(),
                    right: r.to_string(),
                    value,
                    kind: match (l.starts_with(LEFT_PREFIX), r.starts_with(RIGHT_PREFIX)) {
                        (false, false) => PairKind::Glyph,
                        (true, true) => PairKind::Class,
                        _ => PairKind::Mixed,
                    },
                })
            })
    }

    pub fn value(&self, left: &str, right: &str) -> f32 {
        self.lookup(left, right).map_or(0.0, |p| p.value)
    }

    /// The keys an edit of `left`/`right` should change: the pair already
    /// supplying the value, or else the class pair, falling back to the
    /// glyph on a side without a group.
    pub fn edit_keys(&self, left: &str, right: &str) -> (String, String) {
        match self.lookup(left, right) {
            Some(p) => (p.left, p.right),
            None => (
                self.left_group(left).unwrap_or(left).to_string(),
                self.right_group(right).unwrap_or(right).to_string(),
            ),
        }
    }

    /// Sets or, with `None`, removes the pair stored under these keys.
    pub fn set(&mut self, left: &str, right: &str, value: Option<f32>) {
        let key = (left.to_string(), right.to_string());
        match value {
            Some(v) => self.pairs.insert(key, v),
            None => self.pairs.remove(&key),
        };
    }

    /// Replaces a group's members. A glyph leaves any other group on the same
    /// side, since UFO allows one kerning group per side.
    pub fn set_group(&mut self, group: &str, members: Vec<String>) {
        let prefix = if group.starts_with(LEFT_PREFIX) { LEFT_PREFIX } else { RIGHT_PREFIX };
        self.groups
            .iter_mut()
            .filter(|(g, _)| g.starts_with(prefix) && g.as_str() != group)
            .for_each(|(_, m)| m.retain(|x| !members.contains(x)));
        self.groups.retain(|g, m| !m.is_empty() || !g.starts_with(prefix));
        if members.is_empty() {
            self.groups.remove(group);
        } else {
            self.groups.insert(group.to_string(), members);
        }
        self.reindex();
    }

    /// Follows a glyph rename in pairs and groups.
    pub fn rename_glyph(&mut self, old: &str, new: &str) {
        let swap = |k: &String| if k == old { new.to_string() } else { k.clone() };
        self.pairs = std::mem::take(&mut self.pairs).into_iter().map(|((l, r), v)| ((swap(&l), swap(&r)), v)).collect();
        self.groups.values_mut().flat_map(|m| m.iter_mut()).filter(|m| *m == old).for_each(|m| *m = new.to_string());
        self.reindex();
    }

    /// Drops a glyph's pairs and group memberships.
    pub fn remove_glyph(&mut self, name: &str) {
        self.pairs.retain(|(l, r), _| l != name && r != name);
        self.groups.values_mut().for_each(|m| m.retain(|x| x != name));
        self.groups.retain(|_, m| !m.is_empty());
        self.reindex();
    }

    /// Groups on one side ranked by how many pairs use them.
    pub fn busiest_groups(&self, left_side: bool) -> Vec<(String, usize)> {
        let prefix = if left_side { LEFT_PREFIX } else { RIGHT_PREFIX };
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        self.pairs.keys().for_each(|(l, r)| {
            let k = if left_side { l } else { r };
            if k.starts_with(prefix) {
                *counts.entry(k).or_default() += 1;
            }
        });
        let mut v: Vec<(String, usize)> = counts.into_iter().map(|(k, n)| (k.to_string(), n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }
}

/// Short display name for a group: `@A` for `public.kern1.A`.
pub fn short_name(key: &str) -> String {
    key.strip_prefix(LEFT_PREFIX).or_else(|| key.strip_prefix(RIGHT_PREFIX)).map_or_else(|| key.to_string(), |n| format!("@{n}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_prefers_exceptions_and_edits_target_the_supplying_pair() {
        let groups = BTreeMap::from([
            (format!("{LEFT_PREFIX}A"), vec!["A".to_string(), "Aacute".to_string()]),
            (format!("{RIGHT_PREFIX}V"), vec!["V".to_string(), "W".to_string()]),
        ]);
        let pairs = BTreeMap::from([
            ((format!("{LEFT_PREFIX}A"), format!("{RIGHT_PREFIX}V")), -80.0),
            (("Aacute".to_string(), "W".to_string()), -20.0),
        ]);
        let mut k = Kerning::new(pairs, groups);
        assert_eq!(k.value("A", "W"), -80.0);
        assert_eq!(k.lookup("A", "V").unwrap().kind, PairKind::Class);
        assert_eq!(k.value("Aacute", "W"), -20.0);
        assert_eq!(k.value("V", "A"), 0.0);
        assert_eq!(k.edit_keys("A", "W"), (format!("{LEFT_PREFIX}A"), format!("{RIGHT_PREFIX}V")));
        assert_eq!(k.edit_keys("V", "A"), ("V".to_string(), "A".to_string()));
        // Moving W into its own group drops it from @V.
        k.set_group(&format!("{RIGHT_PREFIX}W"), vec!["W".to_string()]);
        assert_eq!(k.value("A", "W"), 0.0);
        assert_eq!(short_name(&format!("{RIGHT_PREFIX}V")), "@V");
    }
}

/// The app's quick auto kerning and spacing against a reference glyph:
/// the gap between two glyphs is measured band by band across their shared
/// height, each band's open space capped so a long open side does not
/// dominate, and the pair is kerned toward the gap of a reference pair (HH
/// for capitals, nn for lowercase). FontForge's own algorithms, which the
/// scripting interfaces run, are in [`crate::autowidth`].
pub mod auto {
    use crate::font::Font;
    use crate::outline::PathEl;

    const BANDS: usize = 48;

    /// Leftmost and rightmost ink per horizontal band, in font units.
    fn profile(font: &Font, index: usize, bottom: f32, top: f32) -> Vec<Option<(f32, f32)>> {
        let mut polys: Vec<Vec<(f32, f32)>> = Vec::new();
        let mut cur = (0.0, 0.0);
        font.outline(index).into_iter().for_each(|el| match el {
            PathEl::MoveTo(x, y) => {
                polys.push(vec![(x, y)]);
                cur = (x, y);
            }
            PathEl::LineTo(x, y) => {
                polys.last_mut().into_iter().for_each(|p| p.push((x, y)));
                cur = (x, y);
            }
            PathEl::QuadTo(a, b, x, y) => {
                (1..=6).for_each(|k| {
                    let t = k as f32 / 6.0;
                    let u = 1.0 - t;
                    polys.last_mut().into_iter().for_each(|p| p.push((u * u * cur.0 + 2.0 * u * t * a + t * t * x, u * u * cur.1 + 2.0 * u * t * b + t * t * y)));
                });
                cur = (x, y);
            }
            PathEl::CubicTo(a, b, c, d, x, y) => {
                (1..=6).for_each(|k| {
                    let t = k as f32 / 6.0;
                    let u = 1.0 - t;
                    let f = |p0: f32, p1: f32, p2: f32, p3: f32| u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
                    polys.last_mut().into_iter().for_each(|p| p.push((f(cur.0, a, c, x), f(cur.1, b, d, y))));
                });
                cur = (x, y);
            }
            PathEl::Close => {}
        });
        (0..BANDS)
            .map(|k| {
                let y = bottom + (top - bottom) * (k as f32 + 0.5) / BANDS as f32;
                let xs: Vec<f32> = polys
                    .iter()
                    .flat_map(|p| (0..p.len()).filter_map(move |i| {
                        let (a, b) = (p[i], p[(i + 1) % p.len()]);
                        ((a.1 <= y) != (b.1 <= y)).then(|| a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0))
                    }))
                    .collect();
                let lo = xs.iter().copied().reduce(f32::min)?;
                let hi = xs.iter().copied().reduce(f32::max)?;
                Some((lo, hi))
            })
            .collect()
    }

    /// The optical gap between two glyphs set side by side without kerning.
    fn gap(font: &Font, left: usize, right: usize) -> Option<f32> {
        let m = font.metrics;
        let (bottom, top) = (m.descender.min(0.0), m.ascender.max(m.cap_height));
        let (pl, pr) = (profile(font, left, bottom, top), profile(font, right, bottom, top));
        // Measured on Georgia: 0.4 em gives AV −160, LT −165, TO −50 at 2048
        // units, close to hand-kerned values; 0.25 barely kerned at all.
        let cap = m.units_per_em * 0.4;
        let gaps: Vec<f32> = pl
            .iter()
            .zip(&pr)
            .filter_map(|(l, r)| {
                let (l, r) = ((*l)?, (*r)?);
                Some(((font.glyphs[left].advance - l.1) + r.0).min(cap))
            })
            .collect();
        (!gaps.is_empty()).then(|| gaps.iter().sum::<f32>() / gaps.len() as f32)
    }

    /// Kerning for every ordered pair of `glyphs`, toward the reference pair's
    /// gap. Only tightening is kept: round sides measure wide by profile but
    /// are already spaced for that by the designer. Values under 1% of the
    /// em are dropped; the rest round to 5 units.
    ///
    /// Glyphs in kerning groups are kerned by class: the group's first
    /// member among `glyphs` is measured and the pair goes on the group.
    pub fn kern(font: &Font, glyphs: &[usize], reference: (usize, usize)) -> Vec<(String, String, f32)> {
        let Some(target) = gap(font, reference.0, reference.1) else { return Vec::new() };
        let min = font.metrics.units_per_em * 0.01;
        // One representative per left key and per right key.
        let keyed = |left: bool| {
            let mut seen = std::collections::HashSet::new();
            glyphs
                .iter()
                .filter_map(|&i| {
                    let name = &font.glyphs[i].name;
                    let group = if left { font.kerning.left_group(name) } else { font.kerning.right_group(name) };
                    let key = group.map_or_else(|| name.clone(), str::to_string);
                    seen.insert(key.clone()).then_some((i, key))
                })
                .collect::<Vec<_>>()
        };
        let (lefts, rights) = (keyed(true), keyed(false));
        lefts
            .iter()
            .flat_map(|l| rights.iter().map(move |r| (l, r)))
            .filter_map(|((l, lk), (r, rk))| {
                let v = ((target - gap(font, *l, *r)?) / 5.0).round() * 5.0;
                (v <= -min).then(|| (lk.clone(), rk.clone(), v))
            })
            .collect()
    }

    /// Mean depth of each side's ink from the glyph's box, per band where
    /// it has ink, capped like `gap`: `(left, right)`.
    fn side_depths(font: &Font, index: usize, bottom: f32, top: f32) -> Option<(f32, f32)> {
        let (x0, _, x1, _) = font.bounds(index)?;
        let cap = font.metrics.units_per_em * 0.4;
        let bands: Vec<(f32, f32)> = profile(font, index, bottom, top).into_iter().flatten().collect();
        let n = bands.len() as f32;
        (n > 0.0).then(|| (bands.iter().map(|b| (b.0 - x0).min(cap)).sum::<f32>() / n, bands.iter().map(|b| (x1 - b.1).min(cap)).sum::<f32>() / n))
    }

    /// New sidebearings for `glyphs` so each side's mean optical space
    /// matches the reference glyph's, measured between the baseline and
    /// `top`: `(index, left, right)`, rounded.
    pub fn width(font: &Font, glyphs: &[usize], reference: usize, top: f32) -> Vec<(usize, f32, f32)> {
        let Some((rx0, _, rx1, _)) = font.bounds(reference) else { return Vec::new() };
        let Some((dl, dr)) = side_depths(font, reference, 0.0, top) else { return Vec::new() };
        // Half the depth difference: full equalisation of white space
        // over-corrects (Georgia's v came out at −90 against the designer's
        // −19); half lands within a few units on diagonals.
        const K: f32 = 0.5;
        let (target_l, target_r) = (rx0 + K * dl, font.glyphs[reference].advance - rx1 + K * dr);
        glyphs
            .iter()
            .filter_map(|&i| {
                let (l, r) = side_depths(font, i, 0.0, top)?;
                Some((i, (target_l - K * l).round(), (target_r - K * r).round()))
            })
            .collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::kerning::LEFT_PREFIX as LEFT;

        #[test]
        fn auto_width_lands_near_the_designers_sidebearings() {
            let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
            let letters: Vec<usize> = ('a'..='z').filter_map(|c| font.index_of_char(c)).collect();
            let n = font.index_of_char('n').unwrap();
            let w = width(&font, &letters, n, font.info.x_height);
            let actual = |i: usize| {
                let (x0, _, x1, _) = font.bounds(i).unwrap();
                (x0, font.glyphs[i].advance - x1)
            };
            // The reference keeps its own sidebearings.
            let (_, l, r) = *w.iter().find(|x| x.0 == n).unwrap();
            assert_eq!((l, r), (actual(n).0.round(), actual(n).1.round()));
            // Across a–z the result stays near Georgia's hand spacing: a
            // first pass, not a replacement for the designer.
            let err: f32 = w.iter().map(|&(i, l, r)| (l - actual(i).0).abs() + (r - actual(i).1).abs()).sum::<f32>() / (2 * w.len()) as f32;
            assert!(err < 30.0, "mean error {err} units at 2048 per em");
        }

        #[test]
        fn tightens_open_pairs_and_leaves_straight_ones() {
            let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
            let caps: Vec<usize> = "AHLOTVY".chars().filter_map(|c| font.index_of_char(c)).collect();
            let h = font.index_of_char('H').unwrap();
            let pairs = kern(&font, &caps, (h, h));
            let v = |l: &str, r: &str| pairs.iter().find(|p| p.0 == l && p.1 == r).map_or(0.0, |p| p.2);
            assert!(v("A", "V") <= -120.0, "AV {}", v("A", "V"));
            assert!(v("L", "T") <= -120.0, "LT {}", v("L", "T"));
            assert!(v("T", "O") < 0.0 && v("T", "O") > v("A", "V"), "TO lighter than AV");
            assert_eq!((v("H", "H"), v("H", "O"), v("O", "O")), (0.0, 0.0, 0.0));
            // With A and Á in one left group, the pair goes on the group.
            let mut grouped = font.clone();
            let aacute = grouped.index_of_char('Á').map(|i| grouped.glyphs[i].name.clone()).unwrap();
            grouped.kerning.set_group(&format!("{LEFT}A"), vec!["A".into(), aacute]);
            let mut with: Vec<usize> = caps.clone();
            with.push(grouped.index_of_char('Á').unwrap());
            let pairs = kern(&grouped, &with, (h, h));
            assert!(pairs.iter().any(|p| p.0 == format!("{LEFT}A") && p.1 == "V"));
            assert!(pairs.iter().all(|p| p.0 != "A"), "A is kerned through its group");
        }
    }
}

/// Vertical kerning has no UFO file of its own: it lives in the font lib
/// and reaches the binary as a generated `vkrn` feature appended to the
/// features between markers, so other UFO compilers build it too.
pub mod vertical {
    use std::collections::BTreeMap;

    use super::Kerning;

    pub const LIB_KEY: &str = "com.fontworks.verticalKerning";
    const BEGIN: &str = "# Fontworks vertical kerning: generated from the lib, edits here are replaced.";
    const END: &str = "# End of Fontworks vertical kerning.";

    pub fn to_plist(k: &Kerning) -> plist::Value {
        let mut nested: BTreeMap<&str, plist::Dictionary> = BTreeMap::new();
        k.pairs().iter().for_each(|((l, r), v)| {
            nested.entry(l).or_default().insert(r.clone(), plist::Value::Real(*v as f64));
        });
        let pairs: plist::Dictionary = nested.into_iter().map(|(l, d)| (l.to_string(), plist::Value::Dictionary(d))).collect();
        let groups = k.groups().iter().map(|(g, m)| (g.clone(), plist::Value::Array(m.iter().cloned().map(plist::Value::String).collect()))).collect();
        plist::Value::Dictionary(plist::Dictionary::from_iter([("pairs", plist::Value::Dictionary(pairs)), ("groups", plist::Value::Dictionary(groups))]))
    }

    pub fn from_plist(v: &plist::Value) -> Kerning {
        let dict = |key: &str| v.as_dictionary().and_then(|d| d.get(key)).and_then(plist::Value::as_dictionary);
        let pairs = dict("pairs").map_or(BTreeMap::new(), |d| {
            d.iter()
                .filter_map(|(l, rs)| Some((l, rs.as_dictionary()?)))
                .flat_map(|(l, rs)| rs.iter().filter_map(move |(r, v)| Some(((l.clone(), r.clone()), v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64))? as f32))))
                .collect()
        });
        let groups = dict("groups").map_or(BTreeMap::new(), |d| {
            d.iter().filter_map(|(g, m)| Some((g.clone(), m.as_array()?.iter().filter_map(|n| n.as_string().map(str::to_string)).collect()))).collect()
        });
        Kerning::new(pairs, groups)
    }

    /// The features without a generated vertical kerning block.
    pub fn strip(features: &str) -> String {
        match (features.find(BEGIN), features.find(END)) {
            (Some(b), Some(e)) if e > b => {
                let kept: Vec<&str> = [features[..b].trim_end(), features[e + END.len()..].trim()].into_iter().filter(|s| !s.is_empty()).collect();
                if kept.is_empty() { String::new() } else { kept.join("\n") + "\n" }
            }
            _ => features.to_string(),
        }
    }

    /// The features with the vertical kerning block appended.
    pub fn with_feature(features: &str, k: &Kerning) -> String {
        let base = strip(features);
        if k.is_empty() {
            return base;
        }
        let class = |g: &str| format!("@vkern_{}", g.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>());
        let side = |n: &str| if k.groups().contains_key(n) { class(n) } else { n.to_string() };
        let mut out = format!("{base}{}{BEGIN}\n", if base.is_empty() || base.ends_with('\n') { "" } else { "\n" });
        k.groups().iter().for_each(|(g, m)| out += &format!("{} = [{}];\n", class(g), m.join(" ")));
        out += "feature vkrn {\n";
        // Glyph pairs before class pairs, as feature files require.
        let (glyph, class_pairs): (Vec<_>, Vec<_>) = k.pairs().iter().partition(|((l, r), _)| !k.groups().contains_key(l) && !k.groups().contains_key(r));
        glyph.iter().chain(&class_pairs).for_each(|((l, r), v)| out += &format!("    pos {} {} {};\n", side(l), side(r), v.round()));
        out + "} vkrn;\n" + END + "\n"
    }
}
