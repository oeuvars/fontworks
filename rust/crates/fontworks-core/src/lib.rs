//! Font data model for Fontworks, independent of any UI.
//!
//! Outlines keep TrueType's point structure (on-curve and off-curve points per
//! contour) because that is what the editor shows and moves. Drawing code asks
//! a contour for its path elements instead of walking points itself.

use std::fmt;

use read_fonts::tables::glyf::Glyph as GlyfGlyph;
use read_fonts::{FontRef, TableProvider};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub on_curve: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Contour {
    pub points: Vec<Point>,
}

/// One step of a closed outline, in font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathEl {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    QuadTo(f32, f32, f32, f32),
    Close,
}

impl Contour {
    /// Converts quadratic TrueType points to path elements. Two off-curve
    /// points in a row imply an on-curve point halfway between them, and a
    /// contour may start on an off-curve point.
    pub fn path(&self) -> Vec<PathEl> {
        let pts = &self.points;
        let n = pts.len();
        if n == 0 {
            return Vec::new();
        }
        let mid = |a: Point, b: Point| ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
        let start_idx = pts.iter().position(|p| p.on_curve);
        let start = match start_idx {
            Some(i) => (pts[i].x, pts[i].y),
            None => mid(pts[n - 1], pts[0]),
        };
        let first = start_idx.unwrap_or(0);
        let mut out = vec![PathEl::MoveTo(start.0, start.1)];
        // Without an on-curve start, pts[0] is the first control point.
        let (mut pending, steps) = match start_idx {
            Some(_) => (None, n),
            None => (Some(pts[0]), n - 1),
        };
        (1..=steps).map(|k| pts[(first + k) % n]).for_each(|p| {
            match (p.on_curve, pending) {
                (true, None) => out.push(PathEl::LineTo(p.x, p.y)),
                (true, Some(c)) => {
                    out.push(PathEl::QuadTo(c.x, c.y, p.x, p.y));
                    pending = None;
                }
                (false, None) => pending = Some(p),
                (false, Some(c)) => {
                    let (mx, my) = mid(c, p);
                    out.push(PathEl::QuadTo(c.x, c.y, mx, my));
                    pending = Some(p);
                }
            }
        });
        if let Some(c) = pending {
            out.push(PathEl::QuadTo(c.x, c.y, start.0, start.1));
        }
        out.push(PathEl::Close);
        out
    }

    /// An on-curve point is smooth when both neighbours are off-curve.
    pub fn is_smooth(&self, index: usize) -> bool {
        let n = self.points.len();
        let prev = self.points[(index + n - 1) % n];
        let next = self.points[(index + 1) % n];
        self.points[index].on_curve && !prev.on_curve && !next.on_curve
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub units_per_em: u16,
    pub ascender: i16,
    pub descender: i16,
    pub x_height: i16,
    pub cap_height: i16,
}

#[derive(Clone, Debug)]
pub struct Glyph {
    pub character: char,
    pub advance: u16,
    pub contours: Vec<Contour>,
}

impl Glyph {
    pub fn point_count(&self) -> usize {
        self.contours.iter().map(|c| c.points.len()).sum()
    }

    /// Horizontal extent of the outline, in font units.
    pub fn x_bounds(&self) -> Option<(f32, f32)> {
        let xs = self.contours.iter().flat_map(|c| c.points.iter().map(|p| p.x));
        xs.fold(None, |acc, x| match acc {
            None => Some((x, x)),
            Some((lo, hi)) => Some((lo.min(x), hi.max(x))),
        })
    }
}

#[derive(Clone, Debug)]
pub struct FontFile {
    pub family: String,
    pub metrics: Metrics,
}

#[derive(Debug)]
pub enum LoadError {
    Parse(read_fonts::ReadError),
    NotMapped(char),
    Composite(char),
    Missing(&'static str),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Parse(e) => write!(f, "could not read font: {e}"),
            LoadError::NotMapped(c) => write!(f, "no glyph for {c:?}"),
            LoadError::Composite(c) => write!(f, "{c:?} is a composite glyph"),
            LoadError::Missing(what) => write!(f, "font has no {what}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<read_fonts::ReadError> for LoadError {
    fn from(e: read_fonts::ReadError) -> Self {
        LoadError::Parse(e)
    }
}

/// Reads the font-wide metrics and one simple glyph from TrueType data.
pub fn load_glyph(data: &[u8], character: char) -> Result<(FontFile, Glyph), LoadError> {
    let font = FontRef::new(data)?;
    let os2 = font.os2()?;
    let metrics = Metrics {
        units_per_em: font.head()?.units_per_em(),
        ascender: os2.s_typo_ascender(),
        descender: os2.s_typo_descender(),
        x_height: os2.sx_height().unwrap_or(0),
        cap_height: os2.s_cap_height().unwrap_or(0),
    };
    let family = font
        .name()?
        .name_record()
        .iter()
        .filter(|r| r.name_id().to_u16() == 1)
        .find_map(|r| r.string(font.name().ok()?.string_data()).ok())
        .map(|s| s.chars().collect())
        .unwrap_or_default();

    let gid = font
        .cmap()?
        .map_codepoint(character)
        .ok_or(LoadError::NotMapped(character))?;
    let advance = font.hmtx()?.advance(gid).ok_or(LoadError::Missing("advance"))?;
    let glyf = font.glyf()?;
    let contours = match font.loca(None)?.get_glyf(gid, &glyf)? {
        None => Vec::new(),
        Some(GlyfGlyph::Composite(_)) => return Err(LoadError::Composite(character)),
        Some(GlyfGlyph::Simple(simple)) => {
            let points: Vec<Point> = simple
                .points()
                .map(|p| Point { x: p.x as f32, y: p.y as f32, on_curve: p.on_curve })
                .collect();
            let ends = simple.end_pts_of_contours().iter().map(|e| e.get() as usize);
            let mut start = 0;
            ends.map(|end| {
                let contour = Contour { points: points[start..=end].to_vec() };
                start = end + 1;
                contour
            })
            .collect()
        }
    };
    Ok((FontFile { family, metrics }, Glyph { character, advance, contours }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f32, y: f32, on_curve: bool) -> Point {
        Point { x, y, on_curve }
    }

    #[test]
    fn path_handles_implied_points_and_off_curve_start() {
        let square = Contour { points: vec![pt(0., 0., true), pt(10., 0., true), pt(10., 10., true)] };
        assert_eq!(
            square.path(),
            vec![PathEl::MoveTo(0., 0.), PathEl::LineTo(10., 0.), PathEl::LineTo(10., 10.), PathEl::LineTo(0., 0.), PathEl::Close]
        );

        // All off-curve: a circle-like contour starts at an implied midpoint.
        let round = Contour { points: vec![pt(0., 10., false), pt(10., 10., false), pt(10., 0., false), pt(0., 0., false)] };
        let path = round.path();
        assert_eq!(path[0], PathEl::MoveTo(0., 5.));
        assert_eq!(path[1], PathEl::QuadTo(0., 10., 5., 10.));
        assert_eq!(path.last(), Some(&PathEl::Close));
        assert_eq!(path.iter().filter(|e| matches!(e, PathEl::QuadTo(..))).count(), 4);
        assert!(!round.is_smooth(0));
    }
}
