//! The layout tables FontForge edits beside GSUB and GPOS: MATH (math
//! constants, italic corrections, accent attachments), BASE (baselines per
//! script) and JSTF (justification scripts, listed only).
//!
//! In a UFO, MATH constants live in the font lib under `com.nagwa.MathTable`
//! (the key ufo2ft compiles) and BASE is kept in the lib and written into the
//! features as a generated `table BASE` block, so any UFO compiler builds it.

use std::collections::BTreeMap;

use read_fonts::tables::base::BaseCoord;
use read_fonts::{FontRef, TableProvider};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MathInfo {
    /// Every MathConstants value by its OpenType name, in table order.
    pub constants: Vec<(String, i32)>,
    pub italics: BTreeMap<String, i32>,
    pub accents: BTreeMap<String, i32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BaseAxis {
    pub tags: Vec<String>,
    /// Script, its default baseline, and one coordinate per tag.
    pub scripts: Vec<(String, String, Vec<i32>)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Base {
    pub horizontal: Option<BaseAxis>,
    pub vertical: Option<BaseAxis>,
}

pub const MATH_KEY: &str = "com.nagwa.MathTable";
pub const BASE_KEY: &str = "com.fontworks.base";
const BEGIN: &str = "# Fontworks baselines: generated from the lib, edits here are replaced.";
const END: &str = "# End of Fontworks baselines.";

macro_rules! constants {
    ($($name:literal => $read:expr),* $(,)?) => {
        const NAMES: &[&str] = &[$($name),*];
        fn read_constants(c: &read_fonts::tables::math::MathConstants) -> Vec<(String, i32)> {
            vec![$(($name.to_string(), $read(c))),*]
        }
    };
}

constants! {
    "ScriptPercentScaleDown" => |c: &read_fonts::tables::math::MathConstants| c.script_percent_scale_down() as i32,
    "ScriptScriptPercentScaleDown" => |c: &read_fonts::tables::math::MathConstants| c.script_script_percent_scale_down() as i32,
    "DelimitedSubFormulaMinHeight" => |c: &read_fonts::tables::math::MathConstants| c.delimited_sub_formula_min_height().to_u16() as i32,
    "DisplayOperatorMinHeight" => |c: &read_fonts::tables::math::MathConstants| c.display_operator_min_height().to_u16() as i32,
    "MathLeading" => |c: &read_fonts::tables::math::MathConstants| c.math_leading().value().to_i16() as i32,
    "AxisHeight" => |c: &read_fonts::tables::math::MathConstants| c.axis_height().value().to_i16() as i32,
    "AccentBaseHeight" => |c: &read_fonts::tables::math::MathConstants| c.accent_base_height().value().to_i16() as i32,
    "FlattenedAccentBaseHeight" => |c: &read_fonts::tables::math::MathConstants| c.flattened_accent_base_height().value().to_i16() as i32,
    "SubscriptShiftDown" => |c: &read_fonts::tables::math::MathConstants| c.subscript_shift_down().value().to_i16() as i32,
    "SubscriptTopMax" => |c: &read_fonts::tables::math::MathConstants| c.subscript_top_max().value().to_i16() as i32,
    "SubscriptBaselineDropMin" => |c: &read_fonts::tables::math::MathConstants| c.subscript_baseline_drop_min().value().to_i16() as i32,
    "SuperscriptShiftUp" => |c: &read_fonts::tables::math::MathConstants| c.superscript_shift_up().value().to_i16() as i32,
    "SuperscriptShiftUpCramped" => |c: &read_fonts::tables::math::MathConstants| c.superscript_shift_up_cramped().value().to_i16() as i32,
    "SuperscriptBottomMin" => |c: &read_fonts::tables::math::MathConstants| c.superscript_bottom_min().value().to_i16() as i32,
    "SuperscriptBaselineDropMax" => |c: &read_fonts::tables::math::MathConstants| c.superscript_baseline_drop_max().value().to_i16() as i32,
    "SubSuperscriptGapMin" => |c: &read_fonts::tables::math::MathConstants| c.sub_superscript_gap_min().value().to_i16() as i32,
    "SuperscriptBottomMaxWithSubscript" => |c: &read_fonts::tables::math::MathConstants| c.superscript_bottom_max_with_subscript().value().to_i16() as i32,
    "SpaceAfterScript" => |c: &read_fonts::tables::math::MathConstants| c.space_after_script().value().to_i16() as i32,
    "UpperLimitGapMin" => |c: &read_fonts::tables::math::MathConstants| c.upper_limit_gap_min().value().to_i16() as i32,
    "UpperLimitBaselineRiseMin" => |c: &read_fonts::tables::math::MathConstants| c.upper_limit_baseline_rise_min().value().to_i16() as i32,
    "LowerLimitGapMin" => |c: &read_fonts::tables::math::MathConstants| c.lower_limit_gap_min().value().to_i16() as i32,
    "LowerLimitBaselineDropMin" => |c: &read_fonts::tables::math::MathConstants| c.lower_limit_baseline_drop_min().value().to_i16() as i32,
    "StackTopShiftUp" => |c: &read_fonts::tables::math::MathConstants| c.stack_top_shift_up().value().to_i16() as i32,
    "StackTopDisplayStyleShiftUp" => |c: &read_fonts::tables::math::MathConstants| c.stack_top_display_style_shift_up().value().to_i16() as i32,
    "StackBottomShiftDown" => |c: &read_fonts::tables::math::MathConstants| c.stack_bottom_shift_down().value().to_i16() as i32,
    "StackBottomDisplayStyleShiftDown" => |c: &read_fonts::tables::math::MathConstants| c.stack_bottom_display_style_shift_down().value().to_i16() as i32,
    "StackGapMin" => |c: &read_fonts::tables::math::MathConstants| c.stack_gap_min().value().to_i16() as i32,
    "StackDisplayStyleGapMin" => |c: &read_fonts::tables::math::MathConstants| c.stack_display_style_gap_min().value().to_i16() as i32,
    "StretchStackTopShiftUp" => |c: &read_fonts::tables::math::MathConstants| c.stretch_stack_top_shift_up().value().to_i16() as i32,
    "StretchStackBottomShiftDown" => |c: &read_fonts::tables::math::MathConstants| c.stretch_stack_bottom_shift_down().value().to_i16() as i32,
    "StretchStackGapAboveMin" => |c: &read_fonts::tables::math::MathConstants| c.stretch_stack_gap_above_min().value().to_i16() as i32,
    "StretchStackGapBelowMin" => |c: &read_fonts::tables::math::MathConstants| c.stretch_stack_gap_below_min().value().to_i16() as i32,
    "FractionNumeratorShiftUp" => |c: &read_fonts::tables::math::MathConstants| c.fraction_numerator_shift_up().value().to_i16() as i32,
    "FractionNumeratorDisplayStyleShiftUp" => |c: &read_fonts::tables::math::MathConstants| c.fraction_numerator_display_style_shift_up().value().to_i16() as i32,
    "FractionDenominatorShiftDown" => |c: &read_fonts::tables::math::MathConstants| c.fraction_denominator_shift_down().value().to_i16() as i32,
    "FractionDenominatorDisplayStyleShiftDown" => |c: &read_fonts::tables::math::MathConstants| c.fraction_denominator_display_style_shift_down().value().to_i16() as i32,
    "FractionNumeratorGapMin" => |c: &read_fonts::tables::math::MathConstants| c.fraction_numerator_gap_min().value().to_i16() as i32,
    "FractionNumDisplayStyleGapMin" => |c: &read_fonts::tables::math::MathConstants| c.fraction_num_display_style_gap_min().value().to_i16() as i32,
    "FractionRuleThickness" => |c: &read_fonts::tables::math::MathConstants| c.fraction_rule_thickness().value().to_i16() as i32,
    "FractionDenominatorGapMin" => |c: &read_fonts::tables::math::MathConstants| c.fraction_denominator_gap_min().value().to_i16() as i32,
    "FractionDenomDisplayStyleGapMin" => |c: &read_fonts::tables::math::MathConstants| c.fraction_denom_display_style_gap_min().value().to_i16() as i32,
    "SkewedFractionHorizontalGap" => |c: &read_fonts::tables::math::MathConstants| c.skewed_fraction_horizontal_gap().value().to_i16() as i32,
    "SkewedFractionVerticalGap" => |c: &read_fonts::tables::math::MathConstants| c.skewed_fraction_vertical_gap().value().to_i16() as i32,
    "OverbarVerticalGap" => |c: &read_fonts::tables::math::MathConstants| c.overbar_vertical_gap().value().to_i16() as i32,
    "OverbarRuleThickness" => |c: &read_fonts::tables::math::MathConstants| c.overbar_rule_thickness().value().to_i16() as i32,
    "OverbarExtraAscender" => |c: &read_fonts::tables::math::MathConstants| c.overbar_extra_ascender().value().to_i16() as i32,
    "UnderbarVerticalGap" => |c: &read_fonts::tables::math::MathConstants| c.underbar_vertical_gap().value().to_i16() as i32,
    "UnderbarRuleThickness" => |c: &read_fonts::tables::math::MathConstants| c.underbar_rule_thickness().value().to_i16() as i32,
    "UnderbarExtraDescender" => |c: &read_fonts::tables::math::MathConstants| c.underbar_extra_descender().value().to_i16() as i32,
    "RadicalVerticalGap" => |c: &read_fonts::tables::math::MathConstants| c.radical_vertical_gap().value().to_i16() as i32,
    "RadicalDisplayStyleVerticalGap" => |c: &read_fonts::tables::math::MathConstants| c.radical_display_style_vertical_gap().value().to_i16() as i32,
    "RadicalRuleThickness" => |c: &read_fonts::tables::math::MathConstants| c.radical_rule_thickness().value().to_i16() as i32,
    "RadicalExtraAscender" => |c: &read_fonts::tables::math::MathConstants| c.radical_extra_ascender().value().to_i16() as i32,
    "RadicalKernBeforeDegree" => |c: &read_fonts::tables::math::MathConstants| c.radical_kern_before_degree().value().to_i16() as i32,
    "RadicalKernAfterDegree" => |c: &read_fonts::tables::math::MathConstants| c.radical_kern_after_degree().value().to_i16() as i32,
    "RadicalDegreeBottomRaisePercent" => |c: &read_fonts::tables::math::MathConstants| c.radical_degree_bottom_raise_percent() as i32,
}

pub fn read_math(font: &FontRef, names: &[String]) -> Option<MathInfo> {
    let math = font.math().ok()?;
    let constants = math.math_constants().map(|c| read_constants(&c)).unwrap_or_default();
    let name = |g: read_fonts::types::GlyphId| names.get(g.to_u32() as usize).cloned();
    let info = math.math_glyph_info().ok();
    let italics = info.as_ref().and_then(|i| i.math_italics_correction_info()).and_then(Result::ok).map_or(BTreeMap::new(), |t| {
        t.coverage().map_or(BTreeMap::new(), |cov| cov.iter().zip(t.italics_correction()).filter_map(|(g, v)| Some((name(g)?, v.value().to_i16() as i32))).collect())
    });
    let accents = info.as_ref().and_then(|i| i.math_top_accent_attachment()).and_then(Result::ok).map_or(BTreeMap::new(), |t| {
        t.top_accent_coverage().map_or(BTreeMap::new(), |cov| cov.iter().zip(t.top_accent_attachment()).filter_map(|(g, v)| Some((name(g)?, v.value().to_i16() as i32))).collect())
    });
    Some(MathInfo { constants, italics, accents })
}

pub fn read_base(font: &FontRef) -> Option<Base> {
    let base = font.base().ok()?;
    let axis = |a: Option<Result<read_fonts::tables::base::Axis, read_fonts::ReadError>>| -> Option<BaseAxis> {
        let a = a?.ok()?;
        let tags: Vec<String> = a.base_tag_list()?.ok()?.baseline_tags().iter().map(|t| t.get().to_string()).collect();
        let list = a.base_script_list().ok()?;
        let scripts = list
            .base_script_records()
            .iter()
            .filter_map(|r| {
                let values = r.base_script(list.offset_data()).ok()?.base_values()?.ok()?;
                let coords = values
                    .base_coords()
                    .iter()
                    .flatten()
                    .map(|c| match c {
                        BaseCoord::Format1(f) => f.coordinate() as i32,
                        BaseCoord::Format2(f) => f.coordinate() as i32,
                        BaseCoord::Format3(f) => f.coordinate() as i32,
                    })
                    .collect();
                Some((r.base_script_tag().to_string(), tags.get(values.default_baseline_index() as usize)?.clone(), coords))
            })
            .collect();
        Some(BaseAxis { tags, scripts })
    };
    Some(Base { horizontal: axis(base.horiz_axis()), vertical: axis(base.vert_axis()) })
}

/// JSTF script tags; read-fonts has no JSTF parser, so the header is read
/// by hand (version, script count, then tag and offset records).
pub fn read_jstf(font: &FontRef) -> Vec<String> {
    let Some(data) = font.table_data(read_fonts::types::Tag::new(b"JSTF")) else { return Vec::new() };
    let b = data.as_bytes();
    let count = b.get(4..6).map_or(0, |c| u16::from_be_bytes([c[0], c[1]]) as usize);
    (0..count).filter_map(|i| b.get(6 + i * 6..10 + i * 6)).map(|t| String::from_utf8_lossy(t).trim_end().to_string()).collect()
}

/// MATH constants as editable text, one `Name value` per line.
pub fn math_text(m: &MathInfo) -> String {
    m.constants.iter().map(|(n, v)| format!("{n} {v}\n")).collect()
}

pub fn parse_math(text: &str, old: &MathInfo) -> Result<MathInfo, String> {
    let mut m = old.clone();
    text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#')).try_for_each(|(n, l)| {
        let mut t = l.split_whitespace();
        let (Some(name), Some(v), None) = (t.next(), t.next(), t.next()) else { return Err(format!("Line {}: write a constant name and a number", n + 1)) };
        let v: i32 = v.replace('−', "-").parse().map_err(|_| format!("Line {}: {v} is not a number", n + 1))?;
        let slot = m.constants.iter_mut().find(|c| c.0 == name).ok_or_else(|| format!("Line {}: {name} is not a MATH constant", n + 1))?;
        slot.1 = v;
        Ok(())
    })?;
    Ok(m)
}

/// Baselines as feature-file lines.
pub fn base_text(b: &Base) -> String {
    [("HorizAxis", &b.horizontal), ("VertAxis", &b.vertical)]
        .iter()
        .filter_map(|(axis, a)| a.as_ref().map(|a| (axis, a)))
        .map(|(axis, a)| {
            let scripts = a.scripts.iter().map(|(s, d, c)| format!("{s} {d} {}", c.iter().map(i32::to_string).collect::<Vec<_>>().join(" "))).collect::<Vec<_>>().join(",\n    ");
            format!("{axis}.BaseTagList {};\n{axis}.BaseScriptList {scripts};\n", a.tags.join(" "))
        })
        .collect()
}

pub fn parse_base(text: &str) -> Result<Base, String> {
    let mut base = Base::default();
    // Statements end at `;`, so a script list may span lines.
    let body: String = text.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join(" ");
    body.split(';').map(str::trim).filter(|s| !s.is_empty()).try_for_each(|stmt| {
        let (key, rest) = stmt.split_once(char::is_whitespace).ok_or_else(|| format!("{stmt} needs values"))?;
        let (axis_name, kind) = key.split_once('.').ok_or_else(|| format!("{key} is not HorizAxis or VertAxis"))?;
        let axis = match axis_name {
            "HorizAxis" => &mut base.horizontal,
            "VertAxis" => &mut base.vertical,
            _ => return Err(format!("{axis_name} is not HorizAxis or VertAxis")),
        }
        .get_or_insert_with(BaseAxis::default);
        match kind {
            "BaseTagList" => axis.tags = rest.split_whitespace().map(str::to_string).collect(),
            "BaseScriptList" => {
                axis.scripts = rest
                    .split(',')
                    .map(|s| {
                        let t: Vec<&str> = s.split_whitespace().collect();
                        let [script, default, coords @ ..] = t.as_slice() else { return Err(format!("{} needs a script, a baseline and coordinates", s.trim())) };
                        let coords = coords.iter().map(|c| c.replace('−', "-").parse::<i32>().map_err(|_| format!("{c} is not a number"))).collect::<Result<Vec<_>, _>>()?;
                        Ok((script.to_string(), default.to_string(), coords))
                    })
                    .collect::<Result<_, String>>()?
            }
            _ => return Err(format!("{kind} is not BaseTagList or BaseScriptList")),
        }
        Ok(())
    })?;
    // BASE stores scripts sorted by tag.
    [&mut base.horizontal, &mut base.vertical].into_iter().flatten().for_each(|a| a.scripts.sort_by(|x, y| x.0.cmp(&y.0)));
    [&base.horizontal, &base.vertical].into_iter().flatten().try_for_each(|a| {
        a.scripts.iter().try_for_each(|(s, d, c)| {
            if c.len() != a.tags.len() {
                return Err(format!("{s} has {} coordinates for {} baselines", c.len(), a.tags.len()));
            }
            if !a.tags.contains(d) {
                return Err(format!("{s}'s default baseline {d} is not in the tag list"));
            }
            Ok(())
        })
    })?;
    Ok(base)
}

/// Features without the generated baseline block.
pub fn strip(features: &str) -> String {
    match (features.find(BEGIN), features.find(END)) {
        (Some(b), Some(e)) if e > b => {
            let kept: Vec<&str> = [features[..b].trim_end(), features[e + END.len()..].trim()].into_iter().filter(|s| !s.is_empty()).collect();
            if kept.is_empty() { String::new() } else { kept.join("\n") + "\n" }
        }
        _ => features.to_string(),
    }
}

/// Features with the baselines appended as `table BASE`.
pub fn with_base(features: &str, base: Option<&Base>) -> String {
    let rest = strip(features);
    let Some(b) = base.filter(|b| b.horizontal.is_some() || b.vertical.is_some()) else { return rest };
    let sep = if rest.is_empty() || rest.ends_with('\n') { "" } else { "\n" };
    format!("{rest}{sep}{BEGIN}\ntable BASE {{\n{}}} BASE;\n{END}\n", base_text(b).lines().map(|l| format!("    {l}\n")).collect::<String>())
}

pub fn base_to_plist(b: &Base) -> plist::Value {
    plist::Value::String(base_text(b))
}

pub fn base_from_plist(v: &plist::Value) -> Option<Base> {
    parse_base(v.as_string()?).ok()
}

pub fn math_to_plist(m: &MathInfo) -> plist::Value {
    let constants: plist::Dictionary = m.constants.iter().map(|(n, v)| (n.clone(), plist::Value::Integer((*v as i64).into()))).collect();
    plist::Value::Dictionary(plist::Dictionary::from_iter([("MathConstants", plist::Value::Dictionary(constants))]))
}

pub fn math_from_plist(v: &plist::Value) -> Option<MathInfo> {
    let d = v.as_dictionary()?.get("MathConstants")?.as_dictionary()?;
    // Table order, whatever order the lib holds them in.
    let constants = NAMES.iter().filter_map(|n| Some((n.to_string(), d.get(*n)?.as_signed_integer()? as i32))).collect();
    Some(MathInfo { constants, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_jstf_and_base_read_edit_and_round_trip() {
        let stix = crate::open("/System/Library/Fonts/Supplemental/STIXTwoMath.otf").unwrap();
        let m = stix.math.clone().expect("STIX Two Math has MATH");
        assert_eq!(m.constants.len(), 56);
        let axis = m.constants.iter().find(|c| c.0 == "AxisHeight").unwrap().1;
        assert!(axis > 200 && axis < 300, "axis height {axis}");
        assert!(m.italics.len() > 100 && m.accents.len() > 100, "{} italics, {} accents", m.italics.len(), m.accents.len());
        let edited = parse_math(&math_text(&m).replace(&format!("AxisHeight {axis}"), "AxisHeight 260"), &m).unwrap();
        assert_eq!(edited.constants.iter().find(|c| c.0 == "AxisHeight").unwrap().1, 260);
        assert!(parse_math("AxisHeight x", &m).unwrap_err().starts_with("Line 1"));
        assert_eq!(math_from_plist(&math_to_plist(&edited)).unwrap().constants, edited.constants);

        let times = crate::open("/System/Library/Fonts/Supplemental/Times New Roman.ttf").unwrap();
        assert!(!times.jstf.is_empty(), "Times New Roman carries JSTF");
        assert!(times.jstf.iter().all(|t| t.len() == 4));

        // Baselines compile through the features and read back from BASE.
        let text = "HorizAxis.BaseTagList ideo romn;\nHorizAxis.BaseScriptList cyrl romn -120 0,\n    latn romn -120 0;\n";
        let base = parse_base(text).unwrap();
        assert_eq!(base_text(&base), text);
        assert!(parse_base("HorizAxis.BaseTagList romn;\nHorizAxis.BaseScriptList latn romn 1 2;").is_err());
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-base", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut font = crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap();
        font.base = Some(base.clone());
        let ufo = dir.join("B.ufo");
        crate::save_ufo(&font, &ufo).unwrap();
        let back = crate::open(&ufo).unwrap();
        assert_eq!(back.base, Some(base.clone()));
        assert!(!back.features.contains("BASE"), "the generated block is stripped on load");
        let bin = crate::open_bytes(&crate::export::compile(&ufo).unwrap()).unwrap();
        assert_eq!(bin.base, Some(base));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
