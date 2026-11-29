//! URW Ikarus (`.ik`) fonts, after FontForge's ikarus.c (format from Peter
//! Karow's "Digital Formats for Typefaces", 1987). Points come on-curve
//! only, typed corner, curve or tangent; control points are placed by
//! FontForge's default rule (along the neighbours, 0.39 of the span).
//! Ikarus fonts live in a 15,000-unit em.

use std::path::Path;

use crate::font::{Font, Format, Glyph, Source};
use crate::info::Info;
use crate::kerning::Kerning;
use crate::outline::{Contour, Point, PointType};
use crate::LoadError;

fn err(m: impl Into<String>) -> LoadError {
    LoadError::Io(std::io::Error::other(m.into()))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Corner,
    Curve,
    Tangent,
}

const NICE: f64 = 0.39;

/// Default handles for a closed run of on-curve points: (prev, next)
/// control points per point; equal to the point means none.
fn handles(pts: &[(f64, f64)], kinds: &[Kind]) -> Vec<((f64, f64), (f64, f64))> {
    let n = pts.len();
    let unit = |a: (f64, f64), b: (f64, f64)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = (dx * dx + dy * dy).sqrt();
        if l == 0.0 { (0.0, 0.0) } else { (dx / l, dy / l) }
    };
    let dist = |a: (f64, f64), b: (f64, f64)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    (0..n)
        .map(|i| {
            let (p, me, nx) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            let (kp, kn) = (kinds[(i + n - 1) % n], kinds[(i + 1) % n]);
            let at = |u: (f64, f64), len: f64| (me.0 + u.0 * len, me.1 + u.1 * len);
            let (lp, ln) = (NICE * dist(me, p), NICE * dist(me, nx));
            let (prev, next) = match kinds[i] {
                Kind::Curve => {
                    let u = unit(p, nx);
                    (at((-u.0, -u.1), lp), at(u, ln))
                }
                Kind::Corner => (if kp == Kind::Curve { at(unit(me, p), lp) } else { me }, if kn == Kind::Curve { at(unit(me, nx), ln) } else { me }),
                Kind::Tangent => (if kp == Kind::Curve { at(unit(nx, me), lp) } else { me }, if kn == Kind::Curve { at(unit(p, me), ln) } else { me }),
            };
            (prev, next)
        })
        .collect()
}

fn be(b: &[u8], word: usize) -> Option<u16> {
    b.get(word..word + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

/// One glyph record at byte offset `at`.
fn read_char(b: &[u8], at: usize) -> Option<Glyph> {
    let w = |k: usize| be(b, at + 2 * k);
    let name_len = w(2)? as usize;
    let number = w(3)?;
    let info_at = 2 + name_len;
    let info_len = w(info_at)? as usize;
    let width = w(info_at + 3)? as i16 as f64;
    let (minx, miny) = (w(info_at + 7)? as i16 as f64, w(info_at + 9)? as i16 as f64);
    let units_at = info_at + info_len;
    let units = w(units_at)? as f64;
    let n = w(units_at + 1)? as usize * 2048 + w(units_at + 2)? as usize;
    let ncontours = n.saturating_sub(2) / 6;
    let table = units_at + 3;
    let base = at + 2 * (table + 6 * ncontours);
    let contours = (0..ncontours)
        .filter_map(|c| {
            let e = table + 6 * c;
            let offset = w(e)? as usize * 4096 + 2 * w(e + 1)? as usize - 2;
            let nest = w(e + 3)?;
            let npts = w(e + 5)? as usize;
            let (mut pts, mut kinds) = (Vec::new(), Vec::new());
            (0..npts).for_each(|j| {
                let (x, y) = (be(b, base + offset + 4 * j).unwrap_or(0) as i16 as i32, be(b, base + offset + 4 * j + 2).unwrap_or(0) as i16 as i32);
                kinds.push(match (x < 0, y > 0) {
                    (true, true) | (true, false) => Kind::Corner,
                    (false, true) => Kind::Curve,
                    (false, false) => Kind::Tangent,
                });
                pts.push(((x.abs() as f64 + minx - 1.0) * units, (y.abs() as f64 + miny - 1.0) * units));
            });
            // The first point is repeated as the last; its type is the last's.
            if pts.len() > 1 {
                pts.pop();
                let last = kinds.pop().unwrap();
                kinds[0] = last;
            }
            if pts.len() < 2 {
                return None;
            }
            let hs = handles(&pts, &kinds);
            let mut points = Vec::new();
            let k = pts.len();
            (0..k).for_each(|i| {
                let j = (i + 1) % k;
                let (nc, pc) = (hs[i].1, hs[j].0);
                let line = nc == pts[i] && pc == pts[j];
                if !line {
                    points.push(Point { x: nc.0 as f64, y: nc.1 as f64, typ: PointType::OffCurve, smooth: false });
                    points.push(Point { x: pc.0 as f64, y: pc.1 as f64, typ: PointType::OffCurve, smooth: false });
                }
                points.push(Point { x: pts[j].0 as f64, y: pts[j].1 as f64, typ: if line { PointType::Line } else { PointType::Curve }, smooth: kinds[j] != Kind::Corner });
            });
            let mut contour = Contour { points };
            // Outer contours (even nesting) run clockwise, as PostScript wants.
            let area: f64 = (0..k).map(|i| pts[i].0 * pts[(i + 1) % k].1 - pts[(i + 1) % k].0 * pts[i].1).sum();
            if (nest % 2 == 0) == (area > 0.0) {
                crate::problems::reverse(&mut contour);
            }
            Some(contour)
        })
        .collect();
    let (name, unicode) = name_of(number);
    Some(Glyph { name, unicodes: unicode.into_iter().collect(), advance: (width * units) as f64, contours, ..Default::default() })
}

fn name_of(number: u16) -> (String, Option<char>) {
    let letter = match number {
        101..=126 => char::from_u32('A' as u32 + number as u32 - 101),
        301..=326 => char::from_u32('a' as u32 + number as u32 - 301),
        _ => None,
    };
    match letter.or_else(|| URW.iter().find(|(n, _)| *n == number).and_then(|(_, u)| char::from_u32(*u))) {
        Some(c) => (crate::agl::name(c).map_or_else(|| format!("uni{:04X}", c as u32), str::to_string), Some(c)),
        None => (
            match number {
                1059 => "apple".into(),
                795 => "copyright.big".into(),
                796 => "registered.big".into(),
                n => format!("urw{n}"),
            },
            None,
        ),
    }
}

pub fn load(path: &Path) -> Result<Font, LoadError> {
    let b = std::fs::read(path)?;
    let w = |k: usize| be(&b, 2 * k);
    let (hlen, ilen) = (w(0).unwrap_or(0) as usize, w(1).unwrap_or(0) as usize);
    let tag = b.get(98..100).unwrap_or(&[0, 0]);
    if !tag.eq_ignore_ascii_case(b"IK") || ilen < 55 || hlen <= ilen {
        return Err(err("only IK-format Ikarus fonts can be read"));
    }
    let fnam = String::from_utf8_lossy(&b[6..18]).trim().to_string();
    let full = String::from_utf8_lossy(&b[18..98]).trim().to_string();
    let jlen = w(ilen + 1).unwrap_or(0) as usize;
    if jlen < 12 || w(ilen + 2) != Some(1) {
        return Err(err("not an Ikarus typeface"));
    }
    let numchars = w(ilen + 3).unwrap_or(0) as usize;
    let italic = w(ilen + 10).unwrap_or(0) as f64 / 10.0;
    let mlen_at = ilen + 1 + jlen + 1;
    let first = mlen_at + 3;
    let glyphs: Vec<Glyph> = (0..numchars)
        .filter_map(|i| {
            let e = first + 3 * i;
            let (rpos, wpos) = (w(e + 1)? as usize, w(e + 2)? as usize);
            read_char(&b, (rpos - 1) * 4096 + 2 * (wpos - 1))
        })
        .collect();
    let name = if !full.is_empty() { full } else if !fnam.is_empty() { fnam.split('.').next().unwrap_or("").to_string() } else { path.file_stem().map_or("Ikarus".into(), |s| s.to_string_lossy().into_owned()) };
    // Weight and slant words come off the family name, as FontForge does.
    let weight = ["Regu", "Medi", "Bold", "Demi", "Gras", "Fett", "Norm", "Nord", "Heav", "Blac", "Ligh", "Thin"].iter().find_map(|k| name.find(k).map(|i| (i, *k)));
    let mut family = weight.map_or(name.clone(), |(i, _)| name[..i].to_string());
    ["Ital", "Slanted", "Obli", "Roma", "Cond", "Expa"].iter().for_each(|k| {
        if let Some(i) = family.find(k) {
            family.truncate(i);
        }
    });
    let info = Info {
        family: family.trim().to_string(),
        style: weight.map_or("Regular".into(), |(_, w)| w.to_string()),
        postscript_name: name.chars().filter(|c| c.is_ascii_alphanumeric() || "-_$".contains(*c)).collect(),
        version: "1.000".into(),
        units_per_em: 15000.0,
        typo_ascender: 12000.0,
        typo_descender: -3000.0,
        hhea_ascender: 12000.0,
        hhea_descender: -3000.0,
        win_ascent: 12000.0,
        win_descent: 3000.0,
        x_height: 7500.0,
        cap_height: 10500.0,
        italic_angle: italic,
        weight_class: 400.0,
        ..Default::default()
    };
    Ok(Font::new(info, String::new(), glyphs, path.to_path_buf(), Format::Sfd, Source::Imported, Kerning::default()))
}

/// URW character numbers to Unicode, from FontForge's ikarus.c (A-Z at
/// 101, a-z at 301, the rest listed).
pub(crate) const URW: &[(u16, u32)] = &[
    (127, 0x00C6),
    (128, 0x0152),
    (129, 0x00D8),
    (200, 0x0132),
    (201, 0x00C4),
    (202, 0x00C1),
    (203, 0x00C0),
    (204, 0x00C2),
    (205, 0x01CD),
    (206, 0x0102),
    (207, 0x00C3),
    (208, 0x00C5),
    (209, 0x0104),
    (210, 0x00C7),
    (211, 0x0106),
    (212, 0x010C),
    (213, 0x010A),
    (214, 0x010E),
    (215, 0x0110),
    (216, 0x00CB),
    (217, 0x00C9),
    (218, 0x00C8),
    (219, 0x00CA),
    (220, 0x011A),
    (221, 0x0116),
    (222, 0x0118),
    (223, 0x01E6),
    (224, 0x011E),
    (225, 0x0120),
    (226, 0x00CF),
    (227, 0x00CD),
    (228, 0x00CC),
    (229, 0x00CE),
    (230, 0x0130),
    (231, 0x0139),
    (233, 0x0141),
    (234, 0x0143),
    (235, 0x0147),
    (236, 0x00D1),
    (237, 0x00D6),
    (238, 0x00D3),
    (239, 0x00D2),
    (240, 0x00D4),
    (241, 0x00D5),
    (242, 0x0150),
    (243, 0x0154),
    (244, 0x015A),
    (246, 0x0160),
    (248, 0x015E),
    (249, 0x0164),
    (251, 0x00DC),
    (252, 0x00DA),
    (253, 0x00D9),
    (254, 0x00DB),
    (255, 0x00DC),
    (256, 0x0170),
    (257, 0x00DD),
    (258, 0x0179),
    (259, 0x017D),
    (260, 0x017B),
    (261, 0x00DE),
    (262, 0x0100),
    (264, 0x0108),
    (265, 0x0174),
    (266, 0x1E84),
    (267, 0x0176),
    (268, 0x0178),
    (269, 0x0126),
    (272, 0x0112),
    (273, 0x011C),
    (274, 0x0124),
    (276, 0x012E),
    (283, 0x014C),
    (286, 0x015C),
    (289, 0x01D3),
    (290, 0x016A),
    (291, 0x0172),
    (296, 0x0114),
    (297, 0x1E1E),
    (298, 0x01F4),
    (327, 0x00E6),
    (328, 0x0153),
    (329, 0x00F8),
    (330, 0x00DF),
    (331, 0x0131),
    (333, 0x0133),
    (336, 0xFB00),
    (337, 0xFB01),
    (338, 0xFB02),
    (341, 0xFB03),
    (342, 0xFB04),
    (401, 0x00E4),
    (402, 0x00E1),
    (402, 0x00E0),
    (404, 0x00E2),
    (405, 0x01CE),
    (406, 0x0103),
    (407, 0x00E3),
    (408, 0x00E5),
    (409, 0x0105),
    (410, 0x0107),
    (411, 0x010D),
    (412, 0x010B),
    (413, 0x00E7),
    (415, 0x0111),
    (416, 0x00EB),
    (417, 0x00E9),
    (418, 0x00E8),
    (419, 0x00EA),
    (420, 0x0119),
    (421, 0x0117),
    (423, 0x01E7),
    (424, 0x011F),
    (425, 0x0121),
    (426, 0x00EF),
    (427, 0x00ED),
    (428, 0x00EC),
    (429, 0x00EE),
    (432, 0x0142),
    (433, 0x0144),
    (434, 0x0148),
    (435, 0x00F1),
    (436, 0x00F6),
    (437, 0x00F3),
    (438, 0x00F2),
    (439, 0x00F4),
    (440, 0x00F5),
    (441, 0x0151),
    (444, 0x015B),
    (445, 0x015D),
    (446, 0x0161),
    (449, 0x00FC),
    (450, 0x00FA),
    (451, 0x00F9),
    (452, 0x00FB),
    (453, 0x016F),
    (454, 0x0171),
    (455, 0x00FD),
    (456, 0x017A),
    (457, 0x017E),
    (458, 0x017C),
    (459, 0x00F0),
    (460, 0x00FE),
    (461, 0x00FF),
    (465, 0x1E85),
    (462, 0x0127),
    (464, 0x0175),
    (466, 0x0101),
    (467, 0x0177),
    (469, 0x0109),
    (472, 0x0113),
    (473, 0x011D),
    (480, 0x1E3F),
    (482, 0x014D),
    (486, 0x016B),
    (487, 0x0173),
    (489, 0x015F),
    (511, 0x00A3),
    (513, 0x00A2),
    (514, 0x0192),
    (516, 0x00A5),
    (519, 0x20A4),
    (523, 0x20A7),
    (524, 0x20A3),
    (575, 0x00B9),
    (576, 0x00B2),
    (577, 0x00B3),
    (584, 0x2070),
    (596, 0x2080),
    (606, 0x2026),
    (609, 0x2019),
    (610, 0x2018),
    (611, 0x201D),
    (612, 0x201C),
    (613, 0x201E),
    (615, 0x00A1),
    (617, 0x00BF),
    (618, 0x00BB),
    (619, 0x00AB),
    (620, 0x203A),
    (621, 0x203A),
    (623, 0x2010),
    (624, 0x2013),
    (625, 0x2014),
    (631, 0x00A7),
    (632, 0x2020),
    (633, 0x2021),
    (639, 0x00B0),
    (642, 0x00D7),
    (643, 0x00F7),
    (648, 0x00A9),
    (649, 0x00AE),
    (650, 0x2122),
    (651, 0x00B6),
    (652, 0x00A4),
    (657, 0x00AA),
    (658, 0x00BA),
    (659, 0x00B1),
    (662, 0x00BD),
    (663, 0x2153),
    (664, 0x2154),
    (665, 0x00BC),
    (666, 0x00BE),
    (667, 0x2155),
    (677, 0x2044),
    (679, 0x2030),
    (701, 0x00A8),
    (702, 0x02D9),
    (703, 0x02DA),
    (704, 0x02CA),
    (705, 0x02CB),
    (706, 0x02C6),
    (707, 0x02C7),
    (708, 0x02D8),
    (709, 0x02DC),
    (710, 0x02DD),
    (711, 0x00B8),
    (712, 0x02DB),
    (713, 0x00AF),
    (714, 0x00AF),
    (765, 0x0323),
    (766, 0x0320),
    (768, 0x0326),
    (769, 0x0313),
    (854, 0x1EBD3),
    (857, 0x01F5),
    (863, 0x012F),
    (866, 0x0140),
    (870, 0x1E45),
    (873, 0x01D2),
    (886, 0x016B),
    (892, 0x1E8F),
    (897, 0x01D4),
    (903, 0x013F),
    (905, 0x1E44),
    (908, 0x014E),
    (916, 0x016C),
    (933, 0x0145),
    (934, 0x0166),
    (935, 0x0146),
    (936, 0x0147),
    (937, 0x0138),
    (939, 0x0168),
    (1003, 0x2665),
    (1004, 0x2666),
    (1005, 0x2663),
    (1006, 0x2660),
    (1011, 0x2642),
    (1012, 0x2640),
    (1016, 0x2022),
    (1036, 0x2192),
    (1037, 0x2190),
    (1038, 0x2194),
    (1039, 0x2191),
    (1040, 0x2193),
    (1041, 0x2195),
    (1049, 0x25CA),
    (1085, 0x2206),
    (1101, 0x2260),
    (1103, 0x2261),
    (1104, 0x221A),
    (1105, 0x222B),
    (1108, 0x223C),
    (1109, 0x2248),
    (1113, 0x2264),
    (1114, 0x2265),
    (1117, 0x00AC),
    (1124, 0x221E),
    (1133, 0x220F),
    (1134, 0x2211),
    (1137, 0x2202),
    (1199, 0x03C0),
    (1342, 0x00B5),
    (1412, 0x2126),
];

#[cfg(test)]
mod tests {
    /// An IK file in the layout ikarus.c reads: one glyph, a square of
    /// corners and a curved bump, URW number 101 (A).
    #[test]
    fn ikarus_glyphs_read_with_default_handles() {
        let words = |v: &[i32]| v.iter().flat_map(|x| (*x as i16).to_be_bytes()).collect::<Vec<u8>>();
        let ilen = 55;
        let jlen = 12;
        let mut head = words(&[0, ilen, 7]);
        head.extend(b"TESTFONT.IK ");
        let mut full = b"Test Bold".to_vec();
        full.resize(80, b' ');
        head.extend(full);
        head.extend(b"IK");
        head.resize(2 * (ilen as usize + 1), 0);
        // Font info: typeface, 1 char, metrics, italic angle 0.
        head.extend(words(&[jlen, 1, 1, 10000, 15000, 7000, 3000, 100, 100, 0, 12, 500]));
        head.extend(words(&[1, 3 * 1 + 3, 0, 0]));
        let entry_at = head.len();
        head.extend(words(&[101, 0, 0]));
        head.resize(head.len().div_ceil(2) * 2, 0);
        let hlen = (head.len() / 2) as i32 + 1;
        head[0..2].copy_from_slice(&(hlen as i16).to_be_bytes());
        // The glyph at the next 4096-byte record.
        let char_at = 4096usize;
        // Points are offsets from (minx-1, miny-1); negative x marks a corner.
        let pts: [(i32, i32); 6] = [(-1, 1), (-1001, -1), (1001, 501), (-1001, -1001), (-1, -1001), (-1, 1)];
        let mut ch = words(&[0, 0, 3, 101, 0]);
        ch.extend(words(&[12, 0, pts.len() as i32, 1200, 100, 1000, 100, 0, 1000, 0, 1000, 0]));
        ch.extend(words(&[1]));
        ch.extend(words(&[0, 8]));
        ch.extend(words(&[0, 1, 0, 0, 0, pts.len() as i32]));
        pts.iter().for_each(|(x, y)| ch.extend(words(&[*x, *y])));
        let mut file = head;
        file.resize(char_at, 0);
        file.extend(ch);
        let rpos = char_at / 4096 + 1;
        file[entry_at + 2..entry_at + 4].copy_from_slice(&(rpos as i16).to_be_bytes());
        file[entry_at + 4..entry_at + 6].copy_from_slice(&1i16.to_be_bytes());
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-ik", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("T.ik"), &file).unwrap();
        let f = crate::open(dir.join("T.ik")).unwrap();
        assert_eq!((f.info.family.as_str(), f.info.style.as_str(), f.info.units_per_em), ("Test", "Bold", 15000.0));
        let a = f.glyph("A").unwrap();
        assert_eq!((a.advance, a.unicode()), (1200.0, Some('A')));
        // Four corners and one curve point; the curve point's handles lie
        // along its neighbours' direction.
        let c = &a.contours[0];
        assert_eq!(c.points.iter().filter(|p| p.typ != crate::outline::PointType::OffCurve).count(), 5);
        assert!(c.points.iter().any(|p| p.typ == crate::outline::PointType::OffCurve));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
