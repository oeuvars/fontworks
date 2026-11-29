//! The layout tables FontForge edits beside GSUB and GPOS: MATH (math
//! constants and glyph data) and BASE (baselines per script). JSTF is in
//! `jstf.rs`.
//!
//! In a UFO, MATH constants live in the font lib under `com.nagwa.MathTable`
//! (the key ufo2ft compiles) and BASE is kept in the lib and written into the
//! features as a generated `table BASE` block, so any UFO compiler builds it.

use std::collections::{BTreeMap, BTreeSet};

use read_fonts::tables::base::BaseCoord;
use read_fonts::{FontRef, TableProvider};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MathInfo {
    /// Every MathConstants value by its OpenType name, in table order.
    pub constants: Vec<(String, i32)>,
    pub min_connector_overlap: i32,
    pub italics: BTreeMap<String, i32>,
    pub accents: BTreeMap<String, i32>,
    /// Glyphs with extended shapes (MathGlyphInfo extendedShapeCoverage).
    pub extended: BTreeSet<String>,
    /// Math kerns per glyph, by corner in [`CORNERS`] order.
    pub kerns: BTreeMap<String, [Option<MathKern>; 4]>,
    /// Size variants and assemblies for shapes growing vertically.
    pub vertical: BTreeMap<String, Construction>,
    /// The same for shapes growing horizontally.
    pub horizontal: BTreeMap<String, Construction>,
}

/// A corner's kern: `values` has one more entry than `heights`; value i
/// applies below height i, the last above every height.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MathKern {
    pub heights: Vec<i32>,
    pub values: Vec<i32>,
}

/// One part of a glyph assembly. Its full advance is measured from the
/// part glyph's bounds when the table is built.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub glyph: String,
    pub extender: bool,
    pub start: i32,
    pub end: i32,
}

/// A stretchy glyph's ready-made variants, smallest first, and the parts
/// to build larger sizes from. Variant advances are measured when built.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Construction {
    pub variants: Vec<String>,
    pub assembly: Vec<Part>,
    pub italic: i32,
}

/// MathKern corners, in MathKernInfoRecord order, as written in the text
/// form and as ufo2ft anchor prefixes.
pub const CORNERS: [(&str, &str); 4] = [("TopRight", "tr"), ("TopLeft", "tl"), ("BottomRight", "br"), ("BottomLeft", "bl")];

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

/// ufo2ft's MATH keys (as glyphsLib writes the Glyphs MATH plugin data):
/// constants and extended shapes in the font lib, variants and assemblies
/// in each glyph's lib. Italic corrections, accent attachments and math
/// kerns are `math.ic`, `math.ta` and `math.tr…`/`tl`/`br`/`bl` anchors.
pub const MATH_KEY: &str = "com.nagwa.MATHPlugin.constants";
pub const MATH_EXTENDED_KEY: &str = "com.nagwa.MATHPlugin.extendedShape";
pub const MATH_VARIANTS_KEY: &str = "com.nagwa.MATHPlugin.variants";
/// Where earlier Fontworks versions kept the constants.
pub const LEGACY_MATH_KEY: &str = "com.nagwa.MathTable";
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
    let extended = info.as_ref().and_then(|i| i.extended_shape_coverage()).and_then(Result::ok).map_or(BTreeSet::new(), |c| c.iter().filter_map(name).collect());
    let kerns = info.as_ref().and_then(|i| i.math_kern_info()).and_then(Result::ok).map_or(BTreeMap::new(), |k| {
        let data = k.offset_data();
        let read = |m: Option<Result<read_fonts::tables::math::MathKern, read_fonts::ReadError>>| {
            m.and_then(Result::ok).map(|m| MathKern { heights: m.correction_height().iter().map(|v| v.value().to_i16() as i32).collect(), values: m.kern_values().iter().map(|v| v.value().to_i16() as i32).collect() })
        };
        k.math_kern_coverage().map_or(BTreeMap::new(), |cov| {
            cov.iter()
                .zip(k.math_kern_info_records())
                .filter_map(|(g, r)| Some((name(g)?, [read(r.top_right_math_kern(data)), read(r.top_left_math_kern(data)), read(r.bottom_right_math_kern(data)), read(r.bottom_left_math_kern(data))])))
                .filter(|(_, corners)| corners.iter().any(Option::is_some))
                .collect()
        })
    });
    let variants = math.math_variants().ok();
    fn constructions<'a>(
        cov: Option<Result<read_fonts::tables::layout::CoverageTable<'a>, read_fonts::ReadError>>,
        list: read_fonts::ArrayOfOffsets<'a, read_fonts::tables::math::MathGlyphConstruction<'a>, read_fonts::types::Offset16>,
        name: &dyn Fn(read_fonts::types::GlyphId) -> Option<String>,
    ) -> BTreeMap<String, Construction> {
        let Some(Ok(cov)) = cov else { return BTreeMap::new() };
        cov.iter()
            .zip(list.iter())
            .filter_map(|(g, c)| {
                let c = c.ok()?;
                let assembly = c.glyph_assembly().and_then(Result::ok);
                Some((
                    name(g)?,
                    Construction {
                        variants: c.math_glyph_variant_records().iter().filter_map(|v| name(v.variant_glyph().into())).collect(),
                        italic: assembly.as_ref().map_or(0, |a| a.italics_correction().value().to_i16() as i32),
                        assembly: assembly.map_or(Vec::new(), |a| {
                            a.part_records()
                                .iter()
                                .filter_map(|p| {
                                    Some(Part {
                                        glyph: name(p.glyph_id().into())?,
                                        extender: p.part_flags().contains(read_fonts::tables::math::PartFlags::EXTENDER_FLAG),
                                        start: p.start_connector_length().to_u16() as i32,
                                        end: p.end_connector_length().to_u16() as i32,
                                    })
                                })
                                .collect()
                        }),
                    },
                ))
            })
            .collect()
    }
    let vertical = variants.as_ref().map_or(BTreeMap::new(), |v| constructions(v.vert_glyph_coverage(), v.vert_glyph_constructions(), &name));
    let horizontal = variants.as_ref().map_or(BTreeMap::new(), |v| constructions(v.horiz_glyph_coverage(), v.horiz_glyph_constructions(), &name));
    let min_connector_overlap = variants.as_ref().map_or(0, |v| v.min_connector_overlap().to_u16() as i32);
    Some(MathInfo { constants, min_connector_overlap, italics, accents, extended, kerns, vertical, horizontal })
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


/// MATH as editable text: the constants as `Name value` lines, then one
/// line per piece of glyph data:
///
/// ```text
/// italic f 50
/// accent a 250
/// extended integral
/// kern f TopRight 20 100 -10        (value, height, value, …)
/// vvariants parenleft parenleft.s1 parenleft.s2
/// vassembly parenleft italic 0: parenleftbt 0 200, parenleftex 200 200 extender
/// ```
pub fn math_text(m: &MathInfo) -> String {
    let mut out: String = m.constants.iter().map(|(n, v)| format!("{n} {v}\n")).collect();
    out += &format!("MinConnectorOverlap {}\n", m.min_connector_overlap);
    m.italics.iter().for_each(|(g, v)| out += &format!("italic {g} {v}\n"));
    m.accents.iter().for_each(|(g, v)| out += &format!("accent {g} {v}\n"));
    m.extended.iter().for_each(|g| out += &format!("extended {g}\n"));
    m.kerns.iter().for_each(|(g, corners)| {
        corners.iter().zip(CORNERS).for_each(|(k, (corner, _))| {
            if let Some(k) = k {
                let nums: Vec<String> = k.values.iter().enumerate().flat_map(|(i, v)| std::iter::once(v.to_string()).chain(k.heights.get(i).map(|h| h.to_string()))).collect();
                out += &format!("kern {g} {corner} {}\n", nums.join(" "));
            }
        });
    });
    [("v", &m.vertical), ("h", &m.horizontal)].into_iter().for_each(|(d, map)| {
        map.iter().for_each(|(g, c)| {
            if !c.variants.is_empty() {
                out += &format!("{d}variants {g} {}\n", c.variants.join(" "));
            }
            if !c.assembly.is_empty() {
                let parts: Vec<String> = c.assembly.iter().map(|p| format!("{} {} {}{}", p.glyph, p.start, p.end, if p.extender { " extender" } else { "" })).collect();
                out += &format!("{d}assembly {g} italic {}: {}\n", c.italic, parts.join(", "));
            }
        });
    });
    out
}

/// Reads [`math_text`] back. Constants not named keep their old values;
/// glyph data is exactly what the text lists. `known` says whether a glyph
/// name exists in the font.
pub fn parse_math(text: &str, old: &MathInfo, known: &dyn Fn(&str) -> bool) -> Result<MathInfo, String> {
    let mut m = MathInfo { constants: old.constants.clone(), min_connector_overlap: old.min_connector_overlap, ..Default::default() };
    if m.constants.is_empty() {
        m.constants = NAMES.iter().map(|n| (n.to_string(), 0)).collect();
    }
    text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#')).try_for_each(|(n, l)| {
        let at = |msg: String| format!("Line {}: {msg}", n + 1);
        let num = |t: &str| t.replace('\u{2212}', "-").parse::<i32>().map_err(|_| at(format!("{t} is not a number")));
        let glyph = |t: &str| if known(t) { Ok(t.to_string()) } else { Err(at(format!("the font has no glyph {t}"))) };
        let t: Vec<&str> = l.split_whitespace().collect();
        match t[..] {
            ["italic", g, v] => drop(m.italics.insert(glyph(g)?, num(v)?)),
            ["accent", g, v] => drop(m.accents.insert(glyph(g)?, num(v)?)),
            ["extended", g] => drop(m.extended.insert(glyph(g)?)),
            ["kern", g, corner, ref nums @ ..] => {
                let i = CORNERS.iter().position(|c| c.0.eq_ignore_ascii_case(corner)).ok_or_else(|| at(format!("{corner} is not TopRight, TopLeft, BottomRight or BottomLeft")))?;
                let nums = nums.iter().map(|v| num(v)).collect::<Result<Vec<_>, _>>()?;
                if nums.len() % 2 == 0 {
                    return Err(at("a kern lists values with a height between each two".into()));
                }
                let k = MathKern { values: nums.iter().step_by(2).copied().collect(), heights: nums.iter().skip(1).step_by(2).copied().collect() };
                m.kerns.entry(glyph(g)?).or_default()[i] = Some(k);
            }
            [kind, g, ref names @ ..] if kind == "vvariants" || kind == "hvariants" => {
                let map = if kind.starts_with('v') { &mut m.vertical } else { &mut m.horizontal };
                map.entry(glyph(g)?).or_default().variants = names.iter().map(|v| glyph(v)).collect::<Result<_, _>>()?;
            }
            [kind, g, ..] if kind == "vassembly" || kind == "hassembly" => {
                let (head, parts) = l.split_once(':').ok_or_else(|| at("an assembly lists its parts after a colon".into()))?;
                let italic = match head.split_whitespace().collect::<Vec<_>>()[..] {
                    [_, _] => 0,
                    [_, _, "italic", v] => num(v)?,
                    _ => return Err(at("write vassembly NAME italic N: parts".into())),
                };
                let assembly = parts
                    .split(',')
                    .map(|p| match p.split_whitespace().collect::<Vec<_>>()[..] {
                        [g, a, b] => Ok(Part { glyph: glyph(g)?, start: num(a)?, end: num(b)?, extender: false }),
                        [g, a, b, "extender"] => Ok(Part { glyph: glyph(g)?, start: num(a)?, end: num(b)?, extender: true }),
                        _ => Err(at(format!("{} is not a part (glyph start end [extender])", p.trim()))),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let map = if kind.starts_with('v') { &mut m.vertical } else { &mut m.horizontal };
                let c = map.entry(glyph(g)?).or_default();
                (c.assembly, c.italic) = (assembly, italic);
            }
            ["MinConnectorOverlap", v] => m.min_connector_overlap = num(v)?,
            [name, v] => {
                let v = num(v)?;
                m.constants.iter_mut().find(|c| c.0 == name).ok_or_else(|| at(format!("{name} is not a MATH constant")))?.1 = v;
            }
            _ => return Err(at("write a constant name and a number, or italic, accent, extended, kern, vvariants, hvariants, vassembly or hassembly".into())),
        }
        Ok(())
    })?;
    Ok(m)
}

/// A MATH table with every constant at zero but the script scale-downs.
pub fn blank_math() -> MathInfo {
    let constants = NAMES.iter().map(|n| (n.to_string(), match *n { "ScriptPercentScaleDown" => 70, "ScriptScriptPercentScaleDown" => 50, _ => 0 })).collect();
    MathInfo { constants, ..Default::default() }
}

/// Builds the MATH table. `gid` maps glyph names to ids in the font the
/// table goes into; `bounds` gives a glyph's (xMin, yMin, xMax, yMax), from
/// which variant and part advances are measured, as ufo2ft does. Glyphs
/// the font lacks are left out.
pub fn compile_math(m: &MathInfo, gid: &dyn Fn(&str) -> Option<u16>, bounds: &dyn Fn(&str) -> Option<(f64, f64, f64, f64)>) -> Result<Vec<u8>, String> {
    use write_fonts::tables::layout::CoverageTable;
    use write_fonts::tables::math as w;
    use write_fonts::types::{FWord, GlyphId16, UfWord};
    let rec = |v: i32| w::MathValueRecord::new(FWord::new(v.clamp(i16::MIN as i32, i16::MAX as i32) as i16), None);
    let uf = |v: f64| UfWord::new(v.round().clamp(0.0, u16::MAX as f64) as u16);
    let c = |name: &str| m.constants.iter().find(|c| c.0 == name).map_or(0, |c| c.1);
    let k: Vec<i32> = NAMES.iter().map(|n| c(n)).collect();
    let constants = w::MathConstants::new(
        k[0] as i16, k[1] as i16, uf(k[2] as f64), uf(k[3] as f64),
        rec(k[4]), rec(k[5]), rec(k[6]), rec(k[7]), rec(k[8]), rec(k[9]), rec(k[10]), rec(k[11]), rec(k[12]), rec(k[13]), rec(k[14]), rec(k[15]),
        rec(k[16]), rec(k[17]), rec(k[18]), rec(k[19]), rec(k[20]), rec(k[21]), rec(k[22]), rec(k[23]), rec(k[24]), rec(k[25]), rec(k[26]), rec(k[27]),
        rec(k[28]), rec(k[29]), rec(k[30]), rec(k[31]), rec(k[32]), rec(k[33]), rec(k[34]), rec(k[35]), rec(k[36]), rec(k[37]), rec(k[38]), rec(k[39]),
        rec(k[40]), rec(k[41]), rec(k[42]), rec(k[43]), rec(k[44]), rec(k[45]), rec(k[46]), rec(k[47]), rec(k[48]), rec(k[49]), rec(k[50]), rec(k[51]),
        rec(k[52]), rec(k[53]), rec(k[54]), k[55] as i16,
    );
    // Coverage-keyed lists must run in glyph id order.
    fn by_gid<'a, T>(items: impl Iterator<Item = (&'a String, T)>, gid: &dyn Fn(&str) -> Option<u16>) -> Vec<(GlyphId16, T)> {
        let mut v: Vec<(GlyphId16, T)> = items.filter_map(|(n, t)| Some((GlyphId16::new(gid(n)?), t))).collect();
        v.sort_by_key(|(g, _)| *g);
        v.dedup_by_key(|(g, _)| *g);
        v
    }
    let coverage = |gs: &[GlyphId16]| gs.iter().copied().collect::<CoverageTable>();
    let italics = by_gid(m.italics.iter(), gid);
    let accents = by_gid(m.accents.iter(), gid);
    let extended = by_gid(m.extended.iter().map(|g| (g, ())), gid);
    let kerns = by_gid(m.kerns.iter(), gid);
    let kern = |k: &Option<MathKern>| k.as_ref().map(|k| w::MathKern::new(k.heights.iter().map(|&h| rec(h)).collect(), k.values.iter().map(|&v| rec(v)).collect()));
    let info = w::MathGlyphInfo::new(
        (!italics.is_empty()).then(|| w::MathItalicsCorrectionInfo::new(coverage(&italics.iter().map(|x| x.0).collect::<Vec<_>>()), italics.iter().map(|x| rec(*x.1)).collect())),
        (!accents.is_empty()).then(|| w::MathTopAccentAttachment::new(coverage(&accents.iter().map(|x| x.0).collect::<Vec<_>>()), accents.iter().map(|x| rec(*x.1)).collect())),
        (!extended.is_empty()).then(|| coverage(&extended.iter().map(|x| x.0).collect::<Vec<_>>())),
        (!kerns.is_empty()).then(|| {
            w::MathKernInfo::new(
                coverage(&kerns.iter().map(|x| x.0).collect::<Vec<_>>()),
                kerns.iter().map(|(_, ks)| w::MathKernInfoRecord::new(kern(&ks[0]), kern(&ks[1]), kern(&ks[2]), kern(&ks[3]))).collect(),
            )
        }),
    );
    let constructions = |map: &BTreeMap<String, Construction>, vertical: bool| -> Vec<(GlyphId16, w::MathGlyphConstruction)> {
        let size = |n: &str| bounds(n).map_or(0.0, |b| if vertical { b.3 - b.1 } else { b.2 - b.0 });
        by_gid(map.iter(), gid)
            .into_iter()
            .map(|(g, c)| {
                let variants = c.variants.iter().filter_map(|v| Some(w::MathGlyphVariantRecord::new(GlyphId16::new(gid(v)?), uf(size(v))))).collect();
                let parts: Vec<w::GlyphPartRecord> = c
                    .assembly
                    .iter()
                    .filter_map(|p| {
                        let flags = if p.extender { w::PartFlags::EXTENDER_FLAG } else { w::PartFlags::empty() };
                        Some(w::GlyphPartRecord::new(GlyphId16::new(gid(&p.glyph)?), uf(p.start as f64), uf(p.end as f64), uf(size(&p.glyph)), flags))
                    })
                    .collect();
                (g, w::MathGlyphConstruction::new((!parts.is_empty()).then(|| w::GlyphAssembly::new(rec(c.italic), parts)), variants))
            })
            .collect()
    };
    let (v, h) = (constructions(&m.vertical, true), constructions(&m.horizontal, false));
    let variants = w::MathVariants::new(
        uf(m.min_connector_overlap as f64),
        (!v.is_empty()).then(|| coverage(&v.iter().map(|x| x.0).collect::<Vec<_>>())),
        (!h.is_empty()).then(|| coverage(&h.iter().map(|x| x.0).collect::<Vec<_>>())),
        v.into_iter().map(|x| x.1).collect(),
        h.into_iter().map(|x| x.1).collect(),
    );
    write_fonts::dump_table(&w::Math::new(constants, info, variants)).map_err(|e| e.to_string())
}

/// Builds the BASE table: format 1 coordinates, scripts in tag order.
pub fn compile_base(b: &Base) -> Result<Vec<u8>, String> {
    use write_fonts::tables::base as w;
    use write_fonts::types::Tag;
    let tag = |t: &str| Tag::new_checked(format!("{t:<4}").as_bytes()).map_err(|_| format!("{t} is not a tag"));
    let axis = |a: &Option<BaseAxis>| -> Result<Option<w::Axis>, String> {
        let Some(a) = a else { return Ok(None) };
        let tags = a.tags.iter().map(|t| tag(t)).collect::<Result<Vec<_>, _>>()?;
        let mut scripts = a.scripts.clone();
        scripts.sort_by(|x, y| x.0.cmp(&y.0));
        let records = scripts
            .iter()
            .map(|(script, default, coords)| {
                let index = a.tags.iter().position(|t| t == default).ok_or_else(|| format!("{default} is not in the tag list"))? as u16;
                let values = w::BaseValues::new(index, coords.iter().map(|&c| w::BaseCoord::Format1(w::BaseCoordFormat1::new(c as i16))).collect());
                Ok(w::BaseScriptRecord::new(tag(script)?, w::BaseScript::new(Some(values), None, Vec::new())))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Some(w::Axis::new(Some(w::BaseTagList::new(tags)), w::BaseScriptList::new(records))))
    };
    write_fonts::dump_table(&w::Base::new(axis(&b.horizontal)?, axis(&b.vertical)?)).map_err(|e| e.to_string())
}

/// Puts the font's MATH table into compiled font bytes (fontc does not
/// build MATH), with glyph ids looked up in those bytes.
pub fn add_math(bytes: &[u8], font: &crate::Font) -> Result<Vec<u8>, String> {
    let Some(m) = &font.math else { return Ok(bytes.to_vec()) };
    let compiled = crate::open_bytes(bytes).map_err(|e| e.to_string())?;
    let table = compile_math(m, &|n| compiled.index_of(n).map(|i| i as u16), &|n| font.index_of(n).and_then(|i| font.bounds(i)))?;
    let src = FontRef::new(bytes).map_err(|e| e.to_string())?;
    Ok(write_fonts::FontBuilder::new().add_raw(read_fonts::types::Tag::new(b"MATH"), table).copy_missing_tables(src).build())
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

/// The constants as ufo2ft reads them, MinConnectorOverlap included.
pub fn math_to_plist(m: &MathInfo) -> plist::Value {
    let int = |v: i32| plist::Value::Integer((v as i64).into());
    let mut d: plist::Dictionary = m.constants.iter().map(|(n, v)| (n.clone(), int(*v))).collect();
    d.insert("MinConnectorOverlap".into(), int(m.min_connector_overlap));
    plist::Value::Dictionary(d)
}

/// Constants from [`MATH_KEY`], or from the `MathConstants` dictionary
/// under [`LEGACY_MATH_KEY`]. Glyph data is added by the UFO loader.
pub fn math_from_plist(v: &plist::Value) -> Option<MathInfo> {
    let top = v.as_dictionary()?;
    let d = top.get("MathConstants").and_then(plist::Value::as_dictionary).unwrap_or(top);
    let get = |n: &str| d.get(n).and_then(|v| v.as_signed_integer().or_else(|| v.as_real().map(|r| r.round() as i64))).map(|v| v as i32);
    // Table order, whatever order the lib holds them in.
    let constants = NAMES.iter().map(|n| (n.to_string(), get(n).unwrap_or(0))).collect();
    Some(MathInfo { constants, min_connector_overlap: get("MinConnectorOverlap").unwrap_or(0), ..Default::default() })
}

/// A glyph's MATH anchors (ufo2ft names): italic correction and accent
/// attachment at their x, kern points at (value, height) per corner, x
/// measured from the advance on the right and mirrored on the left.
pub fn math_anchors(m: &MathInfo, glyph: &str, width: f64) -> Vec<(String, f64, f64)> {
    let mut out = Vec::new();
    if let Some(v) = m.italics.get(glyph) {
        out.push(("math.ic".to_string(), width + *v as f64, 0.0));
    }
    if let Some(v) = m.accents.get(glyph) {
        out.push(("math.ta".to_string(), *v as f64, 0.0));
    }
    m.kerns.get(glyph).into_iter().for_each(|corners| {
        corners.iter().zip(CORNERS).for_each(|(k, (side, short))| {
            let Some(k) = k else { return };
            let x = |v: i32| if side.ends_with("Right") { width + v as f64 } else { -(v as f64) };
            k.values.iter().enumerate().for_each(|(i, v)| {
                // The last value has no height of its own; it sits above the rest.
                let y = k.heights.get(i).copied().unwrap_or_else(|| k.heights.last().map_or(0, |h| h + 1));
                out.push((format!("math.{short}{i}"), x(*v), y as f64));
            });
        });
    });
    out
}

/// Takes a `math.*` anchor into `m`; false when the anchor is not one.
/// Call [`finish_math_anchors`] after the last glyph.
pub fn read_math_anchor(m: &mut MathInfo, kern_points: &mut BTreeMap<(String, usize), Vec<(f64, f64)>>, glyph: &str, width: f64, name: &str, x: f64, y: f64) -> bool {
    let Some(rest) = name.strip_prefix("math.") else { return false };
    match rest {
        "ic" => drop(m.italics.insert(glyph.to_string(), (x - width).round() as i32)),
        "ta" => drop(m.accents.insert(glyph.to_string(), x.round() as i32)),
        _ => match CORNERS.iter().position(|c| rest.starts_with(c.1)) {
            Some(i) => {
                let v = if CORNERS[i].0.ends_with("Right") { x - width } else { -x };
                kern_points.entry((glyph.to_string(), i)).or_default().push((v, y));
            }
            None => return false,
        },
    }
    true
}

/// Turns collected kern points into kerns, and takes each assembly's
/// italic correction from its last part, as ufo2ft does.
pub fn finish_math_anchors(m: &mut MathInfo, kern_points: BTreeMap<(String, usize), Vec<(f64, f64)>>) {
    kern_points.into_iter().for_each(|((g, i), mut pts)| {
        pts.sort_by(|a, b| a.1.total_cmp(&b.1));
        let k = MathKern { heights: pts[..pts.len() - 1].iter().map(|p| p.1.round() as i32).collect(), values: pts.iter().map(|p| p.0.round() as i32).collect() };
        m.kerns.entry(g).or_default()[i] = Some(k);
    });
    // An italic kept in the glyph lib wins; the last part's anchor then
    // only mirrors it for ufo2ft and is dropped.
    let mut mirrored = BTreeSet::new();
    let italics = &m.italics;
    m.vertical.values_mut().chain(m.horizontal.values_mut()).for_each(|c| {
        let Some(last) = c.assembly.last() else { return };
        if c.italic == 0 {
            c.italic = italics.get(&last.glyph).copied().unwrap_or(0);
        }
        if italics.get(&last.glyph) == Some(&c.italic) {
            mirrored.insert(last.glyph.clone());
        }
    });
    mirrored.iter().for_each(|g| {
        m.italics.remove(g);
    });
}

/// The italic corrections to write as anchors: the glyphs' own, plus each
/// assembly's on its last part.
pub fn italics_with_assemblies(m: &MathInfo) -> MathInfo {
    let mut out = m.clone();
    m.vertical.values().chain(m.horizontal.values()).filter(|c| c.italic != 0).for_each(|c| {
        if let Some(last) = c.assembly.last() {
            out.italics.entry(last.glyph.clone()).or_insert(c.italic);
        }
    });
    out
}

/// A glyph's variants and assemblies in ufo2ft's glyph lib form.
pub fn variants_to_plist(m: &MathInfo, glyph: &str) -> Option<plist::Value> {
    let mut d = plist::Dictionary::new();
    let int = |v: i64| plist::Value::Integer(v.into());
    [("v", m.vertical.get(glyph)), ("h", m.horizontal.get(glyph))].into_iter().for_each(|(dir, c)| {
        let Some(c) = c else { return };
        if !c.variants.is_empty() {
            d.insert(format!("{dir}Variants"), plist::Value::Array(c.variants.iter().cloned().map(plist::Value::String).collect()));
        }
        if !c.assembly.is_empty() {
            let parts = c.assembly.iter().map(|p| plist::Value::Array(vec![plist::Value::String(p.glyph.clone()), int(p.extender as i64), int(p.start as i64), int(p.end as i64)])).collect();
            d.insert(format!("{dir}Assembly"), plist::Value::Array(parts));
            // ufo2ft takes the italic from the last part's math.ic anchor,
            // which assemblies sharing a last part cannot each set.
            if c.italic != 0 {
                d.insert(format!("{dir}AssemblyItalic"), int(c.italic as i64));
            }
        }
    });
    (!d.is_empty()).then_some(plist::Value::Dictionary(d))
}

pub fn variants_from_plist(m: &mut MathInfo, glyph: &str, v: &plist::Value) {
    let Some(d) = v.as_dictionary() else { return };
    let int = |v: &plist::Value| v.as_signed_integer().or_else(|| v.as_real().map(|r| r as i64)).unwrap_or(0) as i32;
    [("v", &mut m.vertical), ("h", &mut m.horizontal)].into_iter().for_each(|(dir, map)| {
        let variants: Vec<String> = d.get(&format!("{dir}Variants")).and_then(plist::Value::as_array).map_or(Vec::new(), |a| a.iter().filter_map(|n| n.as_string().map(str::to_string)).collect());
        let assembly: Vec<Part> = d.get(&format!("{dir}Assembly")).and_then(plist::Value::as_array).map_or(Vec::new(), |a| {
            a.iter()
                .filter_map(|p| match p.as_array()?.as_slice() {
                    [g, flags, start, end] => Some(Part { glyph: g.as_string()?.to_string(), extender: int(flags) & 1 == 1, start: int(start), end: int(end) }),
                    _ => None,
                })
                .collect()
        });
        let italic = d.get(&format!("{dir}AssemblyItalic")).map_or(0, int);
        if !variants.is_empty() || !assembly.is_empty() {
            map.insert(glyph.to_string(), Construction { variants, assembly, italic });
        }
    });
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
        assert!(!m.extended.is_empty() && !m.kerns.is_empty() && m.min_connector_overlap > 0);
        let paren = m.vertical.get("parenleft").expect("parenleft grows vertically");
        assert!(paren.variants.len() > 1 && paren.assembly.iter().any(|p| p.extender), "{paren:?}");
        let known = |n: &str| stix.index_of(n).is_some();
        // The text form round-trips all of it.
        assert_eq!(parse_math(&math_text(&m), &m, &known).unwrap(), m);
        let edited = parse_math(&math_text(&m).replace(&format!("AxisHeight {axis}"), "AxisHeight 260"), &m, &known).unwrap();
        assert_eq!(edited.constants.iter().find(|c| c.0 == "AxisHeight").unwrap().1, 260);
        assert!(parse_math("AxisHeight x", &m, &known).unwrap_err().starts_with("Line 1"));
        assert!(parse_math("italic nosuchglyph 4", &m, &known).unwrap_err().contains("no glyph nosuchglyph"));
        assert!(parse_math("kern f TopRight 1 2", &m, &known).is_err());
        assert_eq!(math_from_plist(&math_to_plist(&edited)).unwrap().constants, edited.constants);

        // UFO in ufo2ft's form, then compiled: fontc leaves MATH out and
        // the export adds it back from the UFO.
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-math", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ufo = dir.join("M.ufo");
        crate::save_ufo(&stix, &ufo).unwrap();
        let lib = std::fs::read_to_string(ufo.join("lib.plist")).unwrap();
        assert!(lib.contains(MATH_KEY) && lib.contains(MATH_EXTENDED_KEY));
        let reopened = crate::open(&ufo).unwrap();
        assert_eq!(reopened.math.as_ref(), Some(&m));
        assert!(reopened.glyphs.iter().all(|g| g.anchors.iter().all(|a| !a.name.starts_with("math."))));
        let bytes = crate::export::compile_hinted(&ufo).unwrap();
        let compiled = crate::open_bytes(&bytes).unwrap();
        let back = compiled.math.expect("MATH compiled");
        assert_eq!((back.constants, back.italics.len(), back.kerns.len(), back.vertical.get("parenleft")), (m.constants.clone(), m.italics.len(), m.kerns.len(), Some(paren)));
        let _ = std::fs::remove_dir_all(&dir);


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
        assert_eq!(bin.base, Some(base.clone()));
        // A TrueType save writes edited baselines into BASE, and drops it
        // when they are removed.
        let saved = crate::open_bytes(&crate::binary::save(&font).unwrap()).unwrap();
        assert_eq!(saved.base, Some(base));
        let mut bare = saved;
        bare.base = None;
        assert_eq!(crate::open_bytes(&crate::binary::save(&bare).unwrap()).unwrap().base, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
