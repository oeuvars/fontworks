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
