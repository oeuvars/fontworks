//! An open font with undo history and save state.

use std::path::PathBuf;

use crate::font::{Font, Format, Glyph};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::{SaveError, encode_ttf, save_ufo};

/// One undoable step.
#[derive(Clone, Debug)]
enum Change {
    Glyph { index: usize, before: Glyph, after: Glyph },
    /// A kerning pair under its stored keys; `None` means no pair.
    /// `vertical` picks the vertical kerning.
    Kern { vertical: bool, left: String, right: String, before: Option<f64>, after: Option<f64> },
    Info { before: Box<Info>, after: Box<Info> },
    Features { before: String, after: String },
    /// MATH constants and BASE baselines.
    Tables { before: Box<(Option<crate::tables::MathInfo>, Option<crate::tables::Base>)>, after: Box<(Option<crate::tables::MathInfo>, Option<crate::tables::Base>)> },
    Jstf { before: Vec<crate::jstf::JstfScript>, after: Vec<crate::jstf::JstfScript> },
    /// The TrueType `fpgm`, `prep` and `cvt`.
    Programs { before: Box<Option<crate::hinting::Programs>>, after: Box<Option<crate::hinting::Programs>> },
    /// One glyph's bitmap at one size; `None` means rendered from the outline.
    Bitmap { ppem: u16, glyph: String, before: Option<crate::bitmaps::Bitmap>, after: Option<crate::bitmaps::Bitmap> },
    /// The whole glyph list and kerning, for changes that add, remove or
    /// rename glyphs.
    Structure { before: Box<(Vec<Glyph>, Kerning)>, after: Box<(Vec<Glyph>, Kerning)> },
    /// Several glyphs and the kerning, changed together (a script run).
    Batch { glyphs: Vec<(usize, Glyph, Glyph)>, kerning: Option<Box<(Kerning, Kerning)>> },
}

#[derive(Debug)]
pub struct Document {
    pub font: Font,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// Snapshot taken by `begin`, committed by `end`.
    pending: Option<(usize, Glyph)>,
    /// Undo depth at the last save; `None` once that state is unreachable.
    saved_at: Option<usize>,
    /// Bumped on every committed change, undo and redo, for caches.
    revision: u64,
}

impl Document {
    pub fn new(font: Font) -> Self {
        Document { font, undo: Vec::new(), redo: Vec::new(), pending: None, saved_at: Some(0), revision: 0 }
    }

    /// A document for a font made in memory (interpolated, built), which
    /// counts as unsaved until it is written.
    pub fn new_unsaved(font: Font) -> Self {
        Document { saved_at: None, ..Document::new(font) }
    }

    /// Changes whenever the font's committed state does.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_at != Some(self.undo.len())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Starts an edit of one glyph; changes made through `glyph_mut` until
    /// `end` become a single undo step. A drag is one begin/end pair.
    pub fn begin(&mut self, index: usize) {
        self.end();
        self.pending = Some((index, self.font.glyphs[index].clone()));
    }

    pub fn glyph_mut(&mut self, index: usize) -> &mut Glyph {
        debug_assert!(self.pending.as_ref().is_some_and(|(i, _)| *i == index), "edit outside begin/end");
        let g = &mut self.font.glyphs[index];
        g.mark_changed();
        g
    }

    pub fn end(&mut self) {
        let Some((index, before)) = self.pending.take() else { return };
        let after = self.font.glyphs[index].clone();
        if after.same_design(&before) {
            self.font.glyphs[index].edited = before.edited;
            return;
        }
        self.push(Change::Glyph { index, before, after });
    }

    fn push(&mut self, change: Change) {
        if self.saved_at.is_some_and(|s| s > self.undo.len()) {
            self.saved_at = None;
        }
        self.undo.push(change);
        self.redo.clear();
        self.revision += 1;
    }

    /// Sets the pair stored under `left`/`right` (glyph or group names) as
    /// one undo step; `None` removes it.
    pub fn set_kerning(&mut self, left: &str, right: &str, value: Option<f64>) {
        self.set_kerning_on(false, left, right, value);
    }

    /// `set_kerning` for the horizontal (`false`) or vertical kerning.
    pub fn set_kerning_on(&mut self, vertical: bool, left: &str, right: &str, value: Option<f64>) {
        self.end();
        let kerning = if vertical { &mut self.font.vkerning } else { &mut self.font.kerning };
        let before = kerning.get(left, right);
        if before == value {
            return;
        }
        kerning.set(left, right, value);
        self.push(Change::Kern { vertical, left: left.to_string(), right: right.to_string(), before, after: value });
    }

    /// Moves a glyph's outline and components sideways and changes its
    /// advance, so the left sidebearing grows by `left` units and the right
    /// one by `right`.
    pub fn adjust_sidebearings(&mut self, index: usize, left: f64, right: f64) {
        self.edit(index, |g| {
            g.contours.iter_mut().flat_map(|c| c.points.iter_mut()).for_each(|p| p.x += left);
            g.components.iter_mut().for_each(|c| c.transform[4] += left);
            g.advance = (g.advance + left + right).max(0.0);
        });
    }

    /// Runs `f` on the whole font as one undo step; returns how many glyphs
    /// it changed. Glyph count and order must stay the same.
    pub fn edit_many<R>(&mut self, f: impl FnOnce(&mut Font) -> R) -> (R, usize) {
        self.end();
        let (glyphs, kerning) = (self.font.glyphs.clone(), self.font.kerning.clone());
        let r = f(&mut self.font);
        let changed: Vec<(usize, Glyph, Glyph)> = glyphs
            .into_iter()
            .enumerate()
            .filter_map(|(i, before)| {
                let after = self.font.glyphs.get_mut(i)?;
                (!after.same_design(&before)).then(|| {
                    after.mark_changed();
                    (i, before, after.clone())
                })
            })
            .collect();
        let count = changed.len();
        let kern = (self.font.kerning != kerning).then(|| Box::new((kerning, self.font.kerning.clone())));
        if count > 0 || kern.is_some() {
            self.push(Change::Batch { glyphs: changed, kerning: kern });
        }
        (r, count)
    }

    /// Sets one pixel of a glyph's bitmap at `ppem` (column and row in
    /// pixels, row counted up from the baseline), as one undo step. The
    /// grid grows to hold pixels outside it.
    pub fn set_pixel(&mut self, index: usize, ppem: u16, col: i32, row: i32, on: bool) {
        self.end();
        let name = self.font.glyphs[index].name.clone();
        let (mut b, stored) = crate::bitmaps::bitmap(&self.font, index, ppem);
        let before = stored.then(|| b.clone());
        let width = b.width() as i32;
        if col < b.left {
            let pad = (b.left - col) as usize;
            b.rows.iter_mut().for_each(|r| {
                r.splice(0..0, std::iter::repeat_n(false, pad));
            });
            b.left = col;
        }
        if col >= b.left + width.max(b.width() as i32) {
            let extra = (col - b.left + 1) as usize - b.width();
            b.rows.iter_mut().for_each(|r| r.extend(std::iter::repeat_n(false, extra)));
        }
        let w = b.width().max(1);
        if row >= b.top {
            (0..(row - b.top + 1)).for_each(|_| b.rows.insert(0, vec![false; w]));
            b.top = row + 1;
        }
        while b.top - (b.rows.len() as i32) > row {
            b.rows.push(vec![false; w]);
        }
        let (c, r) = ((col - b.left) as usize, (b.top - 1 - row) as usize);
        if b.rows[r].len() < w {
            b.rows[r].resize(w, false);
        }
        if b.rows[r][c] == on {
            return;
        }
        b.rows[r][c] = on;
        self.font.strikes.entry(ppem).or_default().insert(name.clone(), b.clone());
        self.push(Change::Bitmap { ppem, glyph: name, before, after: Some(b) });
    }

    /// Drops a glyph's hand edits at `ppem` so it renders from the outline.
    pub fn regenerate_bitmap(&mut self, index: usize, ppem: u16) {
        self.end();
        let name = self.font.glyphs[index].name.clone();
        let Some(before) = self.font.strikes.get_mut(&ppem).and_then(|s| s.remove(&name)) else { return };
        self.push(Change::Bitmap { ppem, glyph: name, before: Some(before), after: None });
    }

    /// Runs a change that may add, remove or rename glyphs, as one undo step.
    pub fn restructure<R>(&mut self, f: impl FnOnce(&mut Font) -> Result<R, String>) -> Result<R, String> {
        self.end();
        let before = Box::new((self.font.glyphs.clone(), self.font.kerning.clone()));
        match f(&mut self.font) {
            Ok(r) => {
                let after = Box::new((self.font.glyphs.clone(), self.font.kerning.clone()));
                self.push(Change::Structure { before, after });
                Ok(r)
            }
            Err(e) => {
                (self.font.glyphs, self.font.kerning) = *before;
                self.font.reindex();
                Err(e)
            }
        }
    }

    /// Replaces the font info as one undo step.
    pub fn set_info(&mut self, info: Info) {
        self.end();
        if info == self.font.info {
            return;
        }
        let before = Box::new(self.font.info.clone());
        self.font.set_info(info.clone());
        self.push(Change::Info { before, after: Box::new(info) });
    }

    /// Replaces the feature code as one undo step. Typing is coalesced by
    /// the caller, which commits a whole editing session at once.
    pub fn set_features(&mut self, text: String) {
        self.end();
        if text == self.font.features {
            return;
        }
        let before = std::mem::replace(&mut self.font.features, text.clone());
        self.push(Change::Features { before, after: text });
    }

    /// Replaces the JSTF scripts as one undo step.
    pub fn set_jstf(&mut self, jstf: Vec<crate::jstf::JstfScript>) {
        self.end();
        if jstf == self.font.jstf {
            return;
        }
        let before = std::mem::replace(&mut self.font.jstf, jstf);
        self.push(Change::Jstf { before, after: self.font.jstf.clone() });
    }

    /// Replaces MATH and BASE as one undo step. A TrueType save rebuilds
    /// the tables that changed.
    pub fn set_tables(&mut self, math: Option<crate::tables::MathInfo>, base: Option<crate::tables::Base>) {
        self.end();
        if (&math, &base) == (&self.font.math, &self.font.base) {
            return;
        }
        let before = Box::new((std::mem::replace(&mut self.font.math, math), std::mem::replace(&mut self.font.base, base)));
        self.push(Change::Tables { before, after: Box::new((self.font.math.clone(), self.font.base.clone())) });
    }

    /// Replaces the TrueType programs as one undo step.
    pub fn set_programs(&mut self, programs: crate::hinting::Programs) {
        self.end();
        if self.font.programs.as_ref() == Some(&programs) {
            return;
        }
        let before = Box::new(self.font.programs.replace(programs));
        self.push(Change::Programs { before, after: Box::new(self.font.programs.clone()) });
    }

    /// True when unsaved history holds changes TrueType saving cannot
    /// write: kerning, font info or features.
    fn ufo_only_unsaved(&self) -> bool {
        let since = self.saved_at.unwrap_or(0).min(self.undo.len());
        self.saved_at.is_none() || self.undo[since..].iter().any(|c| !matches!(c, Change::Glyph { .. } | Change::Batch { kerning: None, .. } | Change::Programs { .. }))
            // Glyph-count changes are UFO-only too: TrueType saving keeps glyph ids.
            || self.undo[since..].iter().any(|c| matches!(c, Change::Structure { .. }))
    }

    fn apply(&mut self, change: &Change, forward: bool) -> Option<usize> {
        self.revision += 1;
        match change {
            Change::Glyph { index, before, after } => {
                self.font.glyphs[*index] = if forward { after } else { before }.clone();
                Some(*index)
            }
            Change::Kern { vertical, left, right, before, after } => {
                let kerning = if *vertical { &mut self.font.vkerning } else { &mut self.font.kerning };
                kerning.set(left, right, if forward { *after } else { *before });
                None
            }
            Change::Info { before, after } => {
                self.font.set_info(if forward { after } else { before }.as_ref().clone());
                None
            }
            Change::Features { before, after } => {
                self.font.features = if forward { after } else { before }.clone();
                None
            }
            Change::Tables { before, after } => {
                (self.font.math, self.font.base) = (**if forward { after } else { before }).clone();
                None
            }
            Change::Jstf { before, after } => {
                self.font.jstf = (if forward { after } else { before }).clone();
                None
            }
            Change::Programs { before, after } => {
                self.font.programs = (**if forward { after } else { before }).clone();
                None
            }
            Change::Bitmap { ppem, glyph, before, after } => {
                let strike = self.font.strikes.entry(*ppem).or_default();
                match if forward { after } else { before } {
                    Some(b) => strike.insert(glyph.clone(), b.clone()),
                    None => strike.remove(glyph),
                };
                self.font.index_of(glyph)
            }
            Change::Structure { before, after } => {
                let (glyphs, kerning) = if forward { after.as_ref() } else { before.as_ref() }.clone();
                (self.font.glyphs, self.font.kerning) = (glyphs, kerning);
                self.font.reindex();
                None
            }
            Change::Batch { glyphs, kerning } => {
                glyphs.iter().for_each(|(i, before, after)| self.font.glyphs[*i] = if forward { after } else { before }.clone());
                if let Some(k) = kerning {
                    self.font.kerning = if forward { &k.1 } else { &k.0 }.clone();
                }
                glyphs.first().map(|(i, _, _)| *i)
            }
        }
    }

    pub fn edit(&mut self, index: usize, f: impl FnOnce(&mut Glyph)) {
        self.begin(index);
        f(self.glyph_mut(index));
        self.end();
    }

    /// Returns the glyph index the step touched; `None` for kerning steps
    /// and when there was nothing to undo.
    pub fn undo(&mut self) -> Option<usize> {
        self.end();
        let change = self.undo.pop()?;
        let touched = self.apply(&change, false);
        self.redo.push(change);
        touched
    }

    pub fn redo(&mut self) -> Option<usize> {
        self.end();
        let change = self.redo.pop()?;
        let touched = self.apply(&change, true);
        self.undo.push(change);
        touched
    }

    /// Saves in the font's own format: a UFO in place, a TrueType file in
    /// place. CFF fonts are saved as a UFO beside the original; the returned
    /// path says where the font went.
    pub fn save(&mut self) -> Result<PathBuf, SaveError> {
        self.end();
        let path = match self.font.format {
            Format::Ufo => {
                save_ufo(&self.font, &self.font.path)?;
                self.font.path.clone()
            }
            Format::TrueType => {
                if self.ufo_only_unsaved() {
                    return Err(SaveError::UfoOnly);
                }
                let bytes = encode_ttf(&self.font)?;
                let tmp = self.font.path.with_extension("fontworks-tmp");
                std::fs::write(&tmp, &bytes)?;
                std::fs::rename(&tmp, &self.font.path)?;
                self.font.path.clone()
            }
            Format::Cff | Format::Sfd => {
                let path = self.font.path.with_extension("ufo");
                save_ufo(&self.font, &path)?;
                path
            }
        };
        self.saved_at = Some(self.undo.len());
        Ok(path)
    }

    /// Writes a UFO beside the source file and makes it the document's
    /// source, so later saves go to the UFO.
    pub fn save_as_ufo(&mut self) -> Result<PathBuf, SaveError> {
        self.end();
        let path = self.font.path.with_extension("ufo");
        save_ufo(&self.font, &path)?;
        self.font = crate::open(&path).map_err(|e| SaveError::Write(e.to_string()))?;
        self.revision += 1;
        self.undo.clear();
        self.redo.clear();
        self.saved_at = Some(0);
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn move_point(doc: &mut Document, name: &str, dx: f64) -> (f64, f64) {
        let i = doc.font.index_of(name).unwrap();
        doc.begin(i);
        let p = &mut doc.glyph_mut(i).contours[0].points[0];
        p.x += dx;
        let moved = (p.x, p.y);
        doc.end();
        moved
    }

    /// The M1 criterion as a test: open TTF and UFO, drag, undo, drag again,
    /// save, reopen, and the change is there.
    #[test]
    fn edit_undo_save_reopen_round_trips_ttf_and_ufo() {
        let dir = scratch("roundtrip");
        let ttf = dir.join("Georgia.ttf");
        std::fs::copy("/System/Library/Fonts/Supplemental/Georgia.ttf", &ttf).unwrap();

        let mut doc = Document::new(crate::open(&ttf).unwrap());
        let original = doc.font.glyph("a").unwrap().contours[0].points[0];
        move_point(&mut doc, "a", 40.0);
        assert!(doc.is_dirty());
        doc.undo();
        assert_eq!(doc.font.glyph("a").unwrap().contours[0].points[0], original);
        assert!(!doc.is_dirty() && !doc.font.glyph("a").unwrap().edited);
        let moved = move_point(&mut doc, "a", -25.0);
        doc.save().unwrap();
        assert!(!doc.is_dirty());

        let reopened = crate::open(&ttf).unwrap();
        let p = reopened.glyph("a").unwrap().contours[0].points[0];
        assert_eq!((p.x, p.y), moved);
        assert_eq!(reopened.glyphs.len(), doc.font.glyphs.len());
        // Untouched glyphs come back identical, composites included.
        assert_eq!(reopened.glyph("b").unwrap().contours, doc.font.glyph("b").unwrap().contours);
        assert_eq!(reopened.glyph("aacute").unwrap().components, doc.font.glyph("aacute").unwrap().components);

        // Hand-edited instructions and control values are TrueType edits.
        let a = doc.font.index_of("a").unwrap();
        let code = crate::hinting::assemble("PUSH 3\nSRP0").unwrap();
        doc.edit(a, |g| g.instructions = Some(code.clone()));
        let mut programs = doc.font.programs.clone().unwrap();
        programs.cvt[0] += 1;
        doc.set_programs(programs.clone());
        doc.save().unwrap();
        let reopened = crate::open(&ttf).unwrap();
        assert_eq!(crate::hinting::glyph_program(&reopened, a), code);
        assert_eq!(reopened.programs, Some(programs));

        // TTF to UFO, then the same edit cycle on the UFO.
        let ufo = dir.join("Georgia.ufo");
        save_ufo(&reopened, &ufo).unwrap();
        let mut doc = Document::new(crate::open(&ufo).unwrap());
        assert_eq!(doc.font.glyphs.len(), reopened.glyphs.len());
        assert_eq!(doc.font.glyphs[1].name, reopened.glyphs[1].name, "glyph order survives");
        let moved = move_point(&mut doc, "a", 7.0);
        doc.save().unwrap();
        let back = crate::open(&ufo).unwrap();
        let p = back.glyph("a").unwrap().contours[0].points[0];
        assert_eq!((p.x, p.y), moved);
        assert_eq!(back.glyph("b").unwrap().contours, reopened.glyph("b").unwrap().contours);
        assert_eq!(back.outline(back.index_of("a").unwrap()), {
            let mut f = reopened.clone();
            let i = f.index_of("a").unwrap();
            f.glyphs[i].contours[0].points[0].x = moved.0;
            f.outline(i)
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kerning_and_sidebearings_undo_and_round_trip_through_ufo() {
        let dir = scratch("kerning");
        let ufo = dir.join("G.ufo");
        save_ufo(&crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap(), &ufo).unwrap();
        let mut doc = Document::new(crate::open(&ufo).unwrap());
        let group = format!("{}A", crate::kerning::LEFT_PREFIX);
        doc.font.kerning.set_group(&group, vec!["A".into(), "Aacute".into()]);
        doc.set_kerning(&group, "V", Some(-120.0));
        doc.set_kerning("T", "o", Some(-60.0));
        doc.set_kerning_on(true, "A", "V", Some(-80.0));
        assert_eq!((doc.font.vkerning.value("A", "V"), doc.font.kerning.value("A", "V")), (-80.0, -120.0));
        doc.undo();
        assert!(doc.font.vkerning.is_empty());
        doc.redo();
        assert_eq!(doc.font.kerning.value("Aacute", "V"), -120.0);
        doc.undo();
        assert_eq!(doc.undo(), None);
        assert_eq!(doc.font.kerning.value("T", "o"), 0.0);
        doc.redo();
        doc.redo();

        let a = doc.font.index_of("A").unwrap();
        let (adv, x0) = (doc.font.glyphs[a].advance, doc.font.bounds(a).unwrap().0);
        doc.adjust_sidebearings(a, 10.0, -4.0);
        assert_eq!((doc.font.glyphs[a].advance, doc.font.bounds(a).unwrap().0), (adv + 6.0, x0 + 10.0));
        doc.save().unwrap();

        let back = crate::open(&ufo).unwrap();
        assert_eq!(back.kerning.value("Aacute", "V"), -120.0);
        assert_eq!(back.kerning.value("T", "o"), -60.0);
        assert_eq!(back.vkerning.value("A", "V"), -80.0);
        assert_eq!(back.kerning.left_group("Aacute"), Some(group.as_str()));
        assert_eq!(back.glyph("A").unwrap().advance, adv + 6.0);

        // A TrueType file refuses to save kerning it cannot write.
        let ttf = dir.join("G.ttf");
        std::fs::copy("/System/Library/Fonts/Supplemental/Georgia.ttf", &ttf).unwrap();
        let mut bin = Document::new(crate::open(&ttf).unwrap());
        bin.set_kerning("T", "o", Some(-50.0));
        assert!(matches!(bin.save(), Err(SaveError::UfoOnly)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_remove_add_and_background_survive_undo_and_ufo() {
        let dir = scratch("structure");
        let ufo = dir.join("G.ufo");
        save_ufo(&crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap(), &ufo).unwrap();
        let mut doc = Document::new(crate::open(&ufo).unwrap());
        let count = doc.font.glyphs.len();
        doc.restructure(|f| f.rename_glyph("a", "a.ss01")).unwrap();
        assert!(doc.font.glyph("aacute").unwrap().components.iter().any(|c| c.base == "a.ss01"));
        assert!(doc.restructure(|f| f.rename_glyph("b", "c")).is_err(), "names stay unique");
        doc.restructure(|f| f.remove_glyph("e")).unwrap();
        // Composites that used e keep its outline.
        assert!(doc.font.glyph("eacute").unwrap().contours.len() >= 2);
        doc.restructure(|f| f.add_glyph("newglyph", Some('\u{E000}'), 500.0)).unwrap();
        assert_eq!(doc.font.glyphs.len(), count);
        doc.undo();
        doc.undo();
        assert!(doc.font.glyph("e").is_some() && doc.font.glyph("newglyph").is_none());
        doc.redo();
        doc.redo();
        let c = doc.font.index_of("c").unwrap();
        doc.edit(c, |g| {
            g.background = g.contours.clone();
            *g.layer_mut("sketch") = g.contours[..1].to_vec();
            g.mark = Some("1,0,0,1".into());
        });
        doc.save().unwrap();
        let back = crate::open(&ufo).unwrap();
        assert!(back.glyph("e").is_none() && back.glyph("a").is_none() && back.glyph("a.ss01").is_some());
        assert_eq!(back.glyphs.last().unwrap().name, "newglyph");
        assert_eq!(back.glyph("c").unwrap().background, back.glyph("c").unwrap().contours);
        assert_eq!(back.glyph("c").unwrap().mark.as_deref(), Some("1,0,0,1"));
        assert_eq!(back.layers, ["sketch"]);
        assert_eq!(back.glyph("c").unwrap().layers["sketch"], back.glyph("c").unwrap().contours[..1]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}