//! PostScript hinting values: blue zones and standard stems, measured from
//! the outlines the way FontForge's histograms and autohinter find them,
//! and kept as the UFO `postscript*` font info.

use std::collections::BTreeMap;

use crate::font::Font;
use crate::outline::PathEl;

/// The font-wide PostScript hint values, as UFO font info.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PsHints {
    /// Pairs of bottom and top: the baseline zone, then top zones.
    pub blue_values: Vec<f32>,
    /// Pairs below the baseline (descender zones).
    pub other_blues: Vec<f32>,
    /// Common horizontal stem widths, ascending.
    pub stem_snap_h: Vec<f32>,
    /// Common vertical stem widths, ascending.
    pub stem_snap_v: Vec<f32>,
}

/// The UFO glyph lib key for PostScript hints (as psautohint writes it).
pub const GLYPH_KEY: &str = "public.postscript.hints";

/// One glyph's stem hints as (position, width): horizontal stems by bottom
/// edge and height, vertical stems by left edge and width. Ghost hints keep
/// their negative widths (-20 top, -21 bottom).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stems {
    pub h: Vec<(f32, f32)>,
    pub v: Vec<(f32, f32)>,
}

impl Stems {
    pub fn is_empty(&self) -> bool {
        self.h.is_empty() && self.v.is_empty()
    }

    /// Adds a stem unless it is there already; keeps each list sorted.
    pub fn add(&mut self, horizontal: bool, at: f32, width: f32) {
        let list = if horizontal { &mut self.h } else { &mut self.v };
        if !list.iter().any(|&(a, w)| (a - at).abs() < 0.5 && (w - width).abs() < 0.5) {
            list.push((at, width));
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
    }

    /// The UFO glyph lib form (`public.postscript.hints`, one hint set).
    pub fn to_plist(&self) -> plist::Value {
        let stems: Vec<plist::Value> = self
            .h
            .iter()
            .map(|(a, w)| format!("hstem {} {}", fmt(*a), fmt(*w)))
            .chain(self.v.iter().map(|(a, w)| format!("vstem {} {}", fmt(*a), fmt(*w))))
            .map(plist::Value::String)
            .collect();
        let mut set = plist::Dictionary::new();
        set.insert("pointTag".into(), plist::Value::String(String::new()));
        set.insert("stems".into(), plist::Value::Array(stems));
        let mut d = plist::Dictionary::new();
        d.insert("formatVersion".into(), plist::Value::String("1".into()));
        d.insert("hintSetList".into(), plist::Value::Array(vec![plist::Value::Dictionary(set)]));
        plist::Value::Dictionary(d)
    }

    /// Reads every hint set's stems from `public.postscript.hints`.
    pub fn from_plist(v: &plist::Value) -> Stems {
        let mut s = Stems::default();
        v.as_dictionary()
            .and_then(|d| d.get("hintSetList"))
            .and_then(|l| l.as_array())
            .into_iter()
            .flatten()
            .filter_map(|set| set.as_dictionary()?.get("stems")?.as_array())
            .flatten()
            .filter_map(|t| t.as_string())
            .for_each(|t| {
                let parts: Vec<&str> = t.split_whitespace().collect();
                if let [kind, a, w] = parts[..]
                    && let (Ok(a), Ok(w)) = (a.parse(), w.parse())
                {
                    match kind {
                        "hstem" => s.add(true, a, w),
                        "vstem" => s.add(false, a, w),
                        _ => {}
                    }
                }
            });
        s
    }
}

fn fmt(v: f32) -> String {
    if v.fract() == 0.0 { format!("{}", v as i32) } else { format!("{v}") }
}

/// Finds a glyph's stems from its outline, as Auto Hint does: at every
/// on-curve point where the outline runs flat (a horizontal edge for
/// `hstem`, a vertical one for `vstem`), the ink run across that edge is a
/// stem when it starts or ends there and is at most a quarter em thick.
pub fn autohint(outline: &[PathEl], units_per_em: f32) -> Stems {
    let segs = segments(outline);
    let limit = units_per_em * 0.25;
    let mut stems = Stems::default();
    // Flat edges: segments that run (nearly) along one axis, at least 8 units long.
    [true, false].into_iter().for_each(|horizontal| {
        let edges: Vec<(f32, f32)> = segs
            .iter()
            .filter_map(|&(a, b)| {
                let (along, across) = if horizontal { ((a.0, b.0), (a.1, b.1)) } else { ((a.1, b.1), (a.0, b.0)) };
                ((across.0 - across.1).abs() < 0.5 && (along.0 - along.1).abs() >= 8.0).then(|| ((along.0 + along.1) / 2.0, across.0))
            })
            .collect();
        edges.iter().for_each(|&(mid, at)| {
            spans(&segs, mid, horizontal).into_iter().for_each(|(lo, hi)| {
                let w = hi - lo;
                if w >= 1.0 && w <= limit && ((lo - at).abs() < 0.5 || (hi - at).abs() < 0.5) {
                    stems.add(horizontal, lo.round(), w.round());
                }
            });
        });
    });
    // Overlapping hints of one direction conflict without hint
    // replacement; keep the narrower of any two that overlap.
    [&mut stems.h, &mut stems.v].into_iter().for_each(|list| {
        let mut kept: Vec<(f32, f32)> = Vec::new();
        let mut by_width = list.clone();
        by_width.sort_by(|a, b| a.1.total_cmp(&b.1));
        by_width.into_iter().for_each(|(a, w)| {
            if !kept.iter().any(|&(b, v)| a < b + v && b < a + w) {
                kept.push((a, w));
            }
        });
        kept.sort_by(|a, b| a.0.total_cmp(&b.0));
        *list = kept;
    });
    stems
}

/// Flattened outline segments of one glyph.
pub(crate) fn segments(els: &[PathEl]) -> Vec<((f32, f32), (f32, f32))> {
    let mut out = Vec::new();
    let (mut start, mut at) = ((0.0, 0.0), (0.0, 0.0));
    let push = |a: (f32, f32), b: (f32, f32), out: &mut Vec<_>| out.push((a, b));
    els.iter().for_each(|el| match *el {
        PathEl::MoveTo(x, y) => {
            start = (x, y);
            at = start;
        }
        PathEl::LineTo(x, y) => {
            push(at, (x, y), &mut out);
            at = (x, y);
        }
        PathEl::QuadTo(x1, y1, x, y) => {
            let p0 = at;
            (1..=12).for_each(|k| {
                let t = k as f32 / 12.0;
                let u = 1.0 - t;
                let p = (u * u * p0.0 + 2.0 * u * t * x1 + t * t * x, u * u * p0.1 + 2.0 * u * t * y1 + t * t * y);
                push(at, p, &mut out);
                at = p;
            });
        }
        PathEl::CubicTo(x1, y1, x2, y2, x, y) => {
            let p0 = at;
            (1..=16).for_each(|k| {
                let t = k as f32 / 16.0;
                let u = 1.0 - t;
                let p = (
                    u * u * u * p0.0 + 3.0 * u * u * t * x1 + 3.0 * u * t * t * x2 + t * t * t * x,
                    u * u * u * p0.1 + 3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t * y,
                );
                push(at, p, &mut out);
                at = p;
            });
        }
        PathEl::Close => {
            push(at, start, &mut out);
            at = start;
        }
    });
    out
}

/// Ink runs along a line through the glyph: horizontal at `y` when
/// `across` is false, vertical at `x` otherwise. Nonzero winding.
fn runs(segs: &[((f32, f32), (f32, f32))], at: f32, across: bool) -> Vec<f32> {
    spans(segs, at, across).into_iter().map(|(a, b)| b - a).collect()
}

/// Ink runs as start and end positions; see [`runs`].
pub(crate) fn spans(segs: &[((f32, f32), (f32, f32))], at: f32, across: bool) -> Vec<(f32, f32)> {
    let mut hits: Vec<(f32, i32)> = segs
        .iter()
        .filter_map(|&(a, b)| {
            let (a, b) = if across { ((a.1, a.0), (b.1, b.0)) } else { (a, b) };
            // Half-open rule so a vertex is counted once.
            ((a.1 <= at) != (b.1 <= at)).then(|| (a.0 + (at - a.1) / (b.1 - a.1) * (b.0 - a.0), if b.1 > a.1 { 1 } else { -1 }))
        })
        .collect();
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let (mut winding, mut start) = (0, 0.0);
    hits.iter().for_each(|&(x, d)| {
        let was = winding != 0;
        winding += d;
        match (was, winding != 0) {
            (false, true) => start = x,
            (true, false) => out.push((start, x)),
            _ => {}
        }
    });
    out
}

/// Stem widths and how often they occur in the letters, sampled across
/// each glyph at a quarter, half and three quarters of its box. With
/// `horizontal` the lines run vertically and measure horizontal stems.
pub fn histogram(font: &Font, horizontal: bool) -> BTreeMap<i32, usize> {
    let mut counts = BTreeMap::new();
    let limit = font.info.units_per_em * 0.25;
    font.glyphs.iter().enumerate().filter(|(_, g)| g.unicode().is_some_and(char::is_alphanumeric)).for_each(|(i, _)| {
        let Some((x0, y0, x1, y1)) = font.bounds(i) else { return };
        let segs = segments(&font.outline(i));
        [0.25, 0.5, 0.75].iter().for_each(|f| {
            let at = if horizontal { x0 + (x1 - x0) * f } else { y0 + (y1 - y0) * f };
            runs(&segs, at, horizontal).into_iter().filter(|w| *w >= 1.0 && *w <= limit).for_each(|w| *counts.entry(w.round() as i32).or_insert(0) += 1);
        });
    });
    counts
}

/// The most common widths, pooled within 2 units, up to `n`, ascending.
fn snaps(h: &BTreeMap<i32, usize>, n: usize) -> Vec<f32> {
    let pooled = |w: i32| (w - 2..=w + 2).map(|k| h.get(&k).copied().unwrap_or(0)).sum::<usize>();
    let mut ranked: Vec<(i32, usize)> = h.keys().map(|&w| (w, pooled(w))).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut picked: Vec<i32> = Vec::new();
    ranked.iter().for_each(|(w, _)| {
        if picked.len() < n && picked.iter().all(|p| (p - w).abs() > 4) {
            // Report the commonest exact width in the pool.
            let peak = (w - 2..=w + 2).max_by_key(|k| (h.get(k).copied().unwrap_or(0), -(k - w).abs())).unwrap_or(*w);
            picked.push(peak);
        }
    });
    picked.sort();
    picked.into_iter().map(|w| w as f32).collect()
}

/// Measures blue zones from flat and round letters and the standard stems
/// from the histograms. Zones a font lacks the letters for are left out.
pub fn measure(font: &Font) -> PsHints {
    let edge = |chars: &str, top: bool| -> Option<f32> {
        let values: Vec<f32> = chars.chars().filter_map(|c| font.index_of_char(c)).filter_map(|i| font.bounds(i)).map(|b| if top { b.3 } else { b.1 }).collect();
        if values.is_empty() {
            None
        } else if top {
            Some(values.iter().copied().fold(f32::MIN, f32::max))
        } else {
            Some(values.iter().copied().fold(f32::MAX, f32::min))
        }
    };
    let i = &font.info;
    let zone = |flat: Option<f32>, round: Option<f32>| -> Option<(f32, f32)> {
        let flat = flat?;
        let round = round.unwrap_or(flat);
        Some((flat.min(round).round(), flat.max(round).round()))
    };
    let mut blues: Vec<(f32, f32)> = [
        zone(Some(0.0), edge("oOceCsS", false)),
        zone(edge("xvwz", true).or(Some(i.x_height)), edge("oces", true)),
        zone(edge("HEFIT", true).or(Some(i.cap_height)), edge("OCGQS", true)),
        zone(edge("bdhkl", true), None),
    ]
    .into_iter()
    .flatten()
    .collect();
    blues.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Zones must not overlap; a later one that does is dropped.
    let mut kept: Vec<(f32, f32)> = Vec::new();
    blues.into_iter().for_each(|z| {
        if kept.last().is_none_or(|l| z.0 > l.1) {
            kept.push(z);
        }
    });
    let other = zone(edge("pq", false), edge("gjy", false)).filter(|z| z.1 < 0.0);
    PsHints {
        blue_values: kept.into_iter().take(7).flat_map(|(a, b)| [a, b]).collect(),
        other_blues: other.map_or(Vec::new(), |(a, b)| vec![a, b]),
        stem_snap_h: snaps(&histogram(font, true), 2),
        stem_snap_v: snaps(&histogram(font, false), 2),
    }
}

/// A list of numbers as typed on Font info.
pub fn list_text(v: &[f32]) -> String {
    v.iter().map(|x| if x.fract() == 0.0 { format!("{}", *x as i64) } else { format!("{x}") }).collect::<Vec<_>>().join(" ")
}

pub fn parse_list(text: &str) -> Result<Vec<f32>, String> {
    text.replace('−', "-").split([' ', ',']).filter(|t| !t.is_empty()).map(|t| t.parse::<f32>().map_err(|_| format!("{t} is not a number"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn georgia_zones_and_stems_are_measured_from_its_letters() {
        let font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let h = measure(&font);
        // Baseline zone first: round overshoot below 0, flat at 0.
        assert_eq!(h.blue_values.len() % 2, 0);
        assert!(h.blue_values[0] < 0.0 && h.blue_values[1] == 0.0, "{:?}", h.blue_values);
        assert!(h.blue_values.windows(2).all(|w| w[0] <= w[1]), "ascending: {:?}", h.blue_values);
        // x-height zone holds the font's x-height.
        assert!(h.blue_values.chunks(2).any(|z| z[0] <= font.info.x_height && font.info.x_height <= z[1]), "{:?} vs {}", h.blue_values, font.info.x_height);
        assert_eq!(h.other_blues.len(), 2);
        // Georgia is a Didone-leaning serif: vertical stems are much thicker
        // than horizontal ones.
        let (hs, vs) = (h.stem_snap_h[0], h.stem_snap_v[h.stem_snap_v.len() - 1]);
        assert!(vs > hs * 1.5, "h {:?} v {:?}", h.stem_snap_h, h.stem_snap_v);
        assert_eq!(parse_list(&list_text(&h.blue_values)).unwrap(), h.blue_values);
    }

    #[test]
    fn glyph_stems_load_from_every_format_round_trip_and_autohint() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/");
        // CFF charstrings.
        let stix = crate::open("/System/Library/Fonts/Supplemental/STIXGeneral.otf").unwrap();
        assert_eq!(stix.glyph("n").unwrap().stems, Stems { h: vec![(0.0, 20.0), (405.0, 55.0)], v: vec![(80.0, 84.0), (340.0, 84.0)] });
        // FontForge SFD, masks and ghost hints included: Ambrosia's first
        // glyph with hints lists `0 21G` as a ghost.
        let sfd = crate::open(format!("{root}Ambrosia.sfd")).unwrap();
        assert!(sfd.glyphs.iter().any(|g| g.stems.h.iter().any(|&(a, w)| a == 0.0 && w == -21.0)));
        assert!(sfd.glyphs.iter().any(|g| g.stems.v.contains(&(72.0, 84.0))));
        // Type 1 charstrings.
        let t1 = crate::open(format!("{root}cmbsy10.pfb")).unwrap();
        assert!(t1.glyphs.iter().filter(|g| !g.stems.is_empty()).count() > 50);
        // UFO glyph lib round trip.
        let stems = Stems { h: vec![(0.0, 20.0), (700.0, -20.0)], v: vec![(50.5, 80.0)] };
        assert_eq!(Stems::from_plist(&stems.to_plist()), stems);
        // Autohint: Georgia H has two vertical stems and a crossbar.
        let georgia = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        let i = georgia.index_of_char('H').unwrap();
        let auto = autohint(&georgia.outline(i), georgia.info.units_per_em);
        assert_eq!(auto.v.len(), 2, "{auto:?}");
        assert!(auto.v.iter().all(|s| (150.0..260.0).contains(&s.1)), "{auto:?}");
        assert!(auto.h.iter().any(|&(a, _)| a > 500.0 && a < 900.0), "crossbar {auto:?}");
    }
}
