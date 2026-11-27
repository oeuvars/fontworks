//! Font-wide names and metrics, as on the Font info screen.

use crate::font::Metrics;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub family: String,
    pub style: String,
    /// `major.minor`, minor written with three digits as in `name` ID 5.
    pub version: String,
    pub postscript_name: String,
    pub designer: String,
    pub copyright: String,
    pub license: String,
    pub weight_class: f32,
    pub units_per_em: f32,
    pub typo_ascender: f32,
    pub typo_descender: f32,
    pub typo_line_gap: f32,
    pub hhea_ascender: f32,
    pub hhea_descender: f32,
    pub hhea_line_gap: f32,
    pub win_ascent: f32,
    pub win_descent: f32,
    pub cap_height: f32,
    pub x_height: f32,
    pub italic_angle: f32,
    pub use_typo_metrics: bool,
    /// vhea ascender, descender and line gap; all three set means the font
    /// has vertical metrics, and export writes vhea and vmtx.
    pub vhea: Option<[f32; 3]>,
    pub ps: crate::pshints::PsHints,
}

/// Every editable field, in screen order, grouped by section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Family,
    Style,
    Version,
    PostscriptName,
    Designer,
    WeightClass,
    UnitsPerEm,
    TypoAscender,
    TypoDescender,
    TypoLineGap,
    HheaAscender,
    HheaDescender,
    WinAscent,
    WinDescent,
    CapHeight,
    XHeight,
    UseTypoMetrics,
    ItalicAngle,
    VheaAscender,
    VheaDescender,
    VheaLineGap,
    BlueValues,
    OtherBlues,
    StemSnapH,
    StemSnapV,
    Copyright,
    License,
}

impl Field {
    pub const NAMES: [Field; 6] = [Field::Family, Field::Style, Field::Version, Field::PostscriptName, Field::Designer, Field::WeightClass];
    pub const METRICS: [Field; 15] = [
        Field::UnitsPerEm,
        Field::TypoAscender,
        Field::TypoDescender,
        Field::TypoLineGap,
        Field::HheaAscender,
        Field::HheaDescender,
        Field::WinAscent,
        Field::WinDescent,
        Field::CapHeight,
        Field::XHeight,
        Field::UseTypoMetrics,
        Field::ItalicAngle,
        Field::VheaAscender,
        Field::VheaDescender,
        Field::VheaLineGap,
    ];
    pub const POSTSCRIPT: [Field; 4] = [Field::BlueValues, Field::OtherBlues, Field::StemSnapH, Field::StemSnapV];
    pub const LEGAL: [Field; 2] = [Field::Copyright, Field::License];

    pub fn label(self) -> &'static str {
        match self {
            Field::Family => "Family",
            Field::Style => "Style",
            Field::Version => "Version",
            Field::PostscriptName => "PostScript name",
            Field::Designer => "Designer",
            Field::WeightClass => "Weight class",
            Field::UnitsPerEm => "Units per em",
            Field::TypoAscender => "Typo ascender",
            Field::TypoDescender => "Typo descender",
            Field::TypoLineGap => "Line gap",
            Field::HheaAscender => "hhea ascender",
            Field::HheaDescender => "hhea descender",
            Field::WinAscent => "Win ascent",
            Field::WinDescent => "Win descent",
            Field::CapHeight => "Cap height",
            Field::XHeight => "x-height",
            Field::UseTypoMetrics => "Use typo metrics",
            Field::ItalicAngle => "Italic angle",
            Field::VheaAscender => "vhea ascender",
            Field::VheaDescender => "vhea descender",
            Field::VheaLineGap => "vhea line gap",
            Field::BlueValues => "Blue values",
            Field::OtherBlues => "Other blues",
            Field::StemSnapH => "Horizontal stems",
            Field::StemSnapV => "Vertical stems",
            Field::Copyright => "Copyright",
            Field::License => "License",
        }
    }
}

fn num(v: f32) -> String {
    if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") }
}

impl Info {
    pub fn get(&self, f: Field) -> String {
        match f {
            Field::Family => self.family.clone(),
            Field::Style => self.style.clone(),
            Field::Version => self.version.clone(),
            Field::PostscriptName => self.postscript_name.clone(),
            Field::Designer => self.designer.clone(),
            Field::Copyright => self.copyright.clone(),
            Field::License => self.license.clone(),
            Field::UseTypoMetrics => if self.use_typo_metrics { "On" } else { "Off" }.to_string(),
            Field::VheaAscender | Field::VheaDescender | Field::VheaLineGap => self.vhea.map_or(String::new(), |v| num(v[Self::vhea_slot(f)])),
            Field::BlueValues | Field::OtherBlues | Field::StemSnapH | Field::StemSnapV => crate::pshints::list_text(self.ps_list(f)),
            f => num(*self.number(f).expect("numeric field")),
        }
    }

    fn number(&self, f: Field) -> Option<&f32> {
        Some(match f {
            Field::WeightClass => &self.weight_class,
            Field::UnitsPerEm => &self.units_per_em,
            Field::TypoAscender => &self.typo_ascender,
            Field::TypoDescender => &self.typo_descender,
            Field::TypoLineGap => &self.typo_line_gap,
            Field::HheaAscender => &self.hhea_ascender,
            Field::HheaDescender => &self.hhea_descender,
            Field::WinAscent => &self.win_ascent,
            Field::WinDescent => &self.win_descent,
            Field::CapHeight => &self.cap_height,
            Field::XHeight => &self.x_height,
            Field::ItalicAngle => &self.italic_angle,
            _ => return None,
        })
    }

    fn ps_list(&self, f: Field) -> &Vec<f32> {
        match f {
            Field::BlueValues => &self.ps.blue_values,
            Field::OtherBlues => &self.ps.other_blues,
            Field::StemSnapH => &self.ps.stem_snap_h,
            _ => &self.ps.stem_snap_v,
        }
    }

    fn vhea_slot(f: Field) -> usize {
        match f {
            Field::VheaAscender => 0,
            Field::VheaDescender => 1,
            _ => 2,
        }
    }

    /// Sets a field from text typed on the screen. Numbers accept a leading
    /// `−` as well as `-`; the switch accepts on/off, yes/no, true/false.
    pub fn set(&mut self, f: Field, text: &str) -> Result<(), String> {
        let text = text.trim();
        let parse = || text.replace('−', "-").parse::<f32>().map_err(|_| format!("{} needs a number", f.label()));
        match f {
            Field::Family => self.family = text.to_string(),
            Field::Style => self.style = text.to_string(),
            Field::Version => {
                let ok = text.split_once('.').is_some_and(|(a, b)| a.parse::<u32>().is_ok() && b.parse::<u32>().is_ok());
                if !ok {
                    return Err("Version is major.minor, like 1.002".into());
                }
                self.version = text.to_string();
            }
            Field::PostscriptName => {
                if text.chars().any(|c| !c.is_ascii_graphic() || "[](){}<>/%".contains(c)) || text.len() > 63 {
                    return Err("PostScript names are up to 63 printable ASCII characters, without spaces or brackets".into());
                }
                self.postscript_name = text.to_string();
            }
            Field::Designer => self.designer = text.to_string(),
            Field::Copyright => self.copyright = text.to_string(),
            Field::License => self.license = text.to_string(),
            Field::UseTypoMetrics => {
                self.use_typo_metrics = match text.to_ascii_lowercase().as_str() {
                    "on" | "yes" | "true" | "1" => true,
                    "off" | "no" | "false" | "0" => false,
                    _ => return Err("Use typo metrics is On or Off".into()),
                }
            }
            Field::BlueValues | Field::OtherBlues | Field::StemSnapH | Field::StemSnapV => {
                let v = crate::pshints::parse_list(text).map_err(|e| format!("{}: {e}", f.label()))?;
                let zones = matches!(f, Field::BlueValues | Field::OtherBlues);
                if zones && (v.len() % 2 != 0 || v.windows(2).any(|w| w[0] > w[1])) {
                    return Err(format!("{} are bottom and top pairs, ascending", f.label()));
                }
                let max = match f {
                    Field::BlueValues => 14,
                    Field::OtherBlues => 10,
                    _ => 12,
                };
                if v.len() > max {
                    return Err(format!("{} holds at most {max} numbers", f.label()));
                }
                *match f {
                    Field::BlueValues => &mut self.ps.blue_values,
                    Field::OtherBlues => &mut self.ps.other_blues,
                    Field::StemSnapH => &mut self.ps.stem_snap_h,
                    _ => &mut self.ps.stem_snap_v,
                } = v;
            }
            Field::VheaAscender | Field::VheaDescender | Field::VheaLineGap => {
                // Empty clears all three: the font drops vertical metrics.
                if text.is_empty() {
                    self.vhea = None;
                } else {
                    let v = parse()?;
                    let upm = self.units_per_em;
                    let mut vhea = self.vhea.unwrap_or([upm / 2.0, -upm / 2.0, 0.0]);
                    vhea[Self::vhea_slot(f)] = v;
                    self.vhea = Some(vhea);
                }
            }
            Field::UnitsPerEm => {
                let v = parse()?;
                if !(16.0..=16384.0).contains(&v) {
                    return Err("Units per em is between 16 and 16384".into());
                }
                self.units_per_em = v;
            }
            Field::WeightClass => {
                let v = parse()?;
                if !(1.0..=1000.0).contains(&v) {
                    return Err("Weight class is between 1 and 1000".into());
                }
                self.weight_class = v;
            }
            f => {
                let v = parse()?;
                match f {
                    Field::TypoAscender => self.typo_ascender = v,
                    Field::TypoDescender => self.typo_descender = v,
                    Field::TypoLineGap => self.typo_line_gap = v,
                    Field::HheaAscender => self.hhea_ascender = v,
                    Field::HheaDescender => self.hhea_descender = v,
                    Field::WinAscent => self.win_ascent = v,
                    Field::WinDescent => self.win_descent = v,
                    Field::CapHeight => self.cap_height = v,
                    Field::XHeight => self.x_height = v,
                    Field::ItalicAngle => self.italic_angle = v,
                    _ => unreachable!("text fields handled above"),
                }
            }
        }
        Ok(())
    }

    /// Checks that disagree with each other, as the screen flags them:
    /// win metrics that clip, and hhea not matching typo when typo metrics
    /// are not in use.
    pub fn problems(&self) -> Vec<(Field, String)> {
        let mut out = Vec::new();
        if self.win_ascent < self.typo_ascender {
            out.push((Field::WinAscent, "Win ascent is below the typo ascender; tall glyphs clip on Windows".to_string()));
        }
        if self.win_descent < -self.typo_descender {
            out.push((Field::WinDescent, "Win descent is above the typo descender; descenders clip on Windows".to_string()));
        }
        out
    }

    pub fn metrics(&self) -> Metrics {
        Metrics {
            units_per_em: self.units_per_em,
            ascender: self.typo_ascender,
            descender: self.typo_descender,
            x_height: self.x_height,
            cap_height: self.cap_height,
        }
    }

    pub(crate) fn from_ufo(i: &norad::FontInfo) -> Info {
        let list = |v: &Option<Vec<f64>>| v.as_ref().map_or(Vec::new(), |v| v.iter().map(|x| *x as f32).collect());
        let upm = i.units_per_em.map_or(1000.0, |u| u.as_f64() as f32);
        let asc = i.ascender.unwrap_or(upm as f64 * 0.75) as f32;
        let desc = i.descender.unwrap_or(-(upm as f64) * 0.25) as f32;
        let typo_asc = i.open_type_os2_typo_ascender.map_or(asc, |v| v as f32);
        let typo_desc = i.open_type_os2_typo_descender.map_or(desc, |v| v as f32);
        Info {
            family: i.family_name.clone().unwrap_or_default(),
            style: i.style_name.clone().unwrap_or_else(|| "Regular".into()),
            version: format!("{}.{:03}", i.version_major.unwrap_or(1), i.version_minor.unwrap_or(0)),
            postscript_name: i.postscript_font_name.clone().unwrap_or_default(),
            designer: i.open_type_name_designer.clone().unwrap_or_default(),
            copyright: i.copyright.clone().unwrap_or_default(),
            license: i.open_type_name_license.clone().unwrap_or_default(),
            weight_class: i.open_type_os2_weight_class.unwrap_or(400) as f32,
            units_per_em: upm,
            typo_ascender: typo_asc,
            typo_descender: typo_desc,
            typo_line_gap: i.open_type_os2_typo_line_gap.map_or(upm * 0.2, |v| v as f32),
            hhea_ascender: i.open_type_hhea_ascender.map_or(typo_asc, |v| v as f32),
            hhea_descender: i.open_type_hhea_descender.map_or(typo_desc, |v| v as f32),
            hhea_line_gap: i.open_type_hhea_line_gap.map_or(0.0, |v| v as f32),
            win_ascent: i.open_type_os2_win_ascent.map_or(typo_asc, |v| v as f32),
            win_descent: i.open_type_os2_win_descent.map_or(-typo_desc, |v| v as f32),
            cap_height: i.cap_height.unwrap_or(upm as f64 * 0.7) as f32,
            x_height: i.x_height.unwrap_or(upm as f64 * 0.5) as f32,
            italic_angle: i.italic_angle.unwrap_or(0.0) as f32,
            use_typo_metrics: i.open_type_os2_selection.as_ref().is_some_and(|s| s.contains(&7)),
            vhea: match (i.open_type_vhea_vert_typo_ascender, i.open_type_vhea_vert_typo_descender, i.open_type_vhea_vert_typo_line_gap) {
                (Some(a), Some(d), Some(g)) => Some([a as f32, d as f32, g as f32]),
                _ => None,
            },
            ps: crate::pshints::PsHints {
                blue_values: list(&i.postscript_blue_values),
                other_blues: list(&i.postscript_other_blues),
                stem_snap_h: list(&i.postscript_stem_snap_h),
                stem_snap_v: list(&i.postscript_stem_snap_v),
            },
        }
    }

    pub(crate) fn write_ufo(&self, i: &mut norad::FontInfo) {
        let (major, minor) = self.version.split_once('.').map_or((1, 0), |(a, b)| (a.parse().unwrap_or(1), b.parse().unwrap_or(0)));
        let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
        i.family_name = some(&self.family);
        i.style_name = some(&self.style);
        i.version_major = Some(major);
        i.version_minor = Some(minor);
        i.postscript_font_name = some(&self.postscript_name);
        i.open_type_name_designer = some(&self.designer);
        i.copyright = some(&self.copyright);
        i.open_type_name_license = some(&self.license);
        i.open_type_os2_weight_class = Some(self.weight_class.round() as u32);
        i.units_per_em = norad::fontinfo::NonNegativeIntegerOrFloat::new(self.units_per_em as f64);
        i.ascender = Some(self.typo_ascender as f64);
        i.descender = Some(self.typo_descender as f64);
        i.open_type_os2_typo_ascender = Some(self.typo_ascender.round() as i32);
        i.open_type_os2_typo_descender = Some(self.typo_descender.round() as i32);
        i.open_type_os2_typo_line_gap = Some(self.typo_line_gap.round() as i32);
        i.open_type_hhea_ascender = Some(self.hhea_ascender.round() as i32);
        i.open_type_hhea_descender = Some(self.hhea_descender.round() as i32);
        i.open_type_hhea_line_gap = Some(self.hhea_line_gap.round() as i32);
        i.open_type_os2_win_ascent = Some(self.win_ascent.max(0.0).round() as u32);
        i.open_type_os2_win_descent = Some(self.win_descent.max(0.0).round() as u32);
        i.cap_height = Some(self.cap_height as f64);
        i.x_height = Some(self.x_height as f64);
        i.italic_angle = Some(self.italic_angle as f64);
        let mut sel = i.open_type_os2_selection.clone().unwrap_or_default();
        sel.retain(|b| *b != 7);
        if self.use_typo_metrics {
            sel.push(7);
        }
        i.open_type_os2_selection = Some(sel);
        let [a, d, g] = self.vhea.map_or([None; 3], |v| v.map(|x| Some(x.round() as i32)));
        (i.open_type_vhea_vert_typo_ascender, i.open_type_vhea_vert_typo_descender, i.open_type_vhea_vert_typo_line_gap) = (a, d, g);
        let list = |v: &[f32]| (!v.is_empty()).then(|| v.iter().map(|x| *x as f64).collect());
        i.postscript_blue_values = list(&self.ps.blue_values);
        i.postscript_other_blues = list(&self.ps.other_blues);
        i.postscript_stem_snap_h = list(&self.ps.stem_snap_h);
        i.postscript_stem_snap_v = list(&self.ps.stem_snap_v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_parse_validate_and_flag_clipping() {
        let mut i = Info { typo_ascender: 1878.0, typo_descender: -449.0, win_ascent: 1878.0, win_descent: 449.0, ..Default::default() };
        assert!(i.problems().is_empty());
        i.set(Field::WinAscent, "1812").unwrap();
        assert_eq!(i.problems()[0].0, Field::WinAscent);
        i.set(Field::TypoDescender, "−460").unwrap();
        assert_eq!(i.typo_descender, -460.0);
        assert!(i.set(Field::Version, "two").is_err());
        assert!(i.set(Field::PostscriptName, "Has Space").is_err());
        i.set(Field::UseTypoMetrics, "on").unwrap();
        assert_eq!(i.get(Field::UseTypoMetrics), "On");
        i.units_per_em = 1000.0;
        i.set(Field::VheaLineGap, "100").unwrap();
        assert_eq!(i.vhea, Some([500.0, -500.0, 100.0]));
        i.set(Field::VheaAscender, "").unwrap();
        assert_eq!((i.vhea, i.get(Field::VheaDescender)), (None, String::new()));
        i.set(Field::BlueValues, "−12 0 500 512").unwrap();
        assert_eq!(i.get(Field::BlueValues), "-12 0 500 512");
        assert!(i.set(Field::BlueValues, "0 -12").is_err() && i.set(Field::OtherBlues, "-200").is_err());
    }
}
