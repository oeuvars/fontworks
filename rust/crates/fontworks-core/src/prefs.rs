//! FontForge's preferences as scripts see them without a window
//! (noprefs.c): names, kinds and defaults; GetPref/SetPref and Python's
//! getPrefs/setPrefs read and change them for the process.

use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Int,
    Real,
    Str,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pref {
    Int(i64),
    Real(f64),
    Str(String),
}

pub const DEFAULTS: [(&str, Kind, &str); 55] = [
    ("OtherSubrsFile", Kind::Str, ""),
    ("NewCharset", Kind::Str, "ISO8859-1"),
    ("NewEmSize", Kind::Int, "1000"),
    ("NewFontsQuadratic", Kind::Int, "0"),
    ("FreeTypeInFontView", Kind::Int, "1"),
    ("LoadedFontsAsNew", Kind::Int, "0"),
    ("PreferCJKEncodings", Kind::Int, "0"),
    ("AskUserForCMap", Kind::Int, "0"),
    ("PreserveTables", Kind::Str, ""),
    ("OpenTypeLoadHintEqualityTolerance", Kind::Real, "0.0"),
    ("ItalicConstrained", Kind::Int, "1"),
    ("SnapToInt", Kind::Int, "0"),
    ("JoinSnap", Kind::Real, "0"),
    ("CopyMetaData", Kind::Int, "0"),
    ("UndoDepth", Kind::Int, "12"),
    ("AutoWidthSync", Kind::Int, "1"),
    ("AutoLBearingSync", Kind::Int, "1"),
    ("ClearInstrsBigChanges", Kind::Int, "1"),
    ("CopyTTFInstrs", Kind::Int, "0"),
    ("AccentOffsetPercent", Kind::Int, "6"),
    ("AccentCenterLowest", Kind::Int, "1"),
    ("CharCenterHighest", Kind::Int, "1"),
    ("PreferPotrace", Kind::Int, "0"),
    ("AutotraceArgs", Kind::Str, ""),
    ("AutotraceAsk", Kind::Int, "0"),
    ("MfArgs", Kind::Str, ""),
    ("MfAsk", Kind::Int, "0"),
    ("MfClearBg", Kind::Int, "0"),
    ("MfShowErr", Kind::Int, "0"),
    ("FoundryName", Kind::Str, ""),
    ("TTFFoundry", Kind::Str, ""),
    ("NewFontNameList", Kind::Str, "AGL For New Fonts"),
    ("RecognizePUANames", Kind::Int, "0"),
    ("UnicodeGlyphNames", Kind::Int, "0"),
    ("XUID-Base", Kind::Str, ""),
    ("AskBDFResolution", Kind::Int, "1"),
    ("AutoHint", Kind::Int, "1"),
    ("WritePNGInSFD", Kind::Int, "0"),
    ("GenerateHintWidthEqualityTolerance", Kind::Real, "0.0"),
    ("HintBoundingBoxes", Kind::Int, "1"),
    ("HintDiagonalEnds", Kind::Int, "0"),
    ("HintDiagonalInter", Kind::Int, "0"),
    ("DetectDiagonalStems", Kind::Int, "0"),
    ("UseNewIndicScripts", Kind::Int, "1"),
    ("UsePlugins", Kind::Int, "1"),
    ("ResourceFile", Kind::Str, ""),
    ("SplashScreen", Kind::Int, "1"),
    ("GlyphAutoGoto", Kind::Int, "1"),
    ("OpenCharsInNewWindow", Kind::Int, "1"),
    ("FontViewMetricsViewSelectMax", Kind::Int, "100"),
    ("ArrowMoveSize", Kind::Real, "1"),
    ("ArrowAccelFactor", Kind::Real, "10"),
    ("SnapDistance", Kind::Real, "3.5"),
    ("StopAtJoin", Kind::Int, "0"),
    ("UpdateFlex", Kind::Int, "0"),
];

static SET: Mutex<Option<HashMap<String, Pref>>> = Mutex::new(None);

/// A preference's value, or `None` for a name FontForge does not have.
pub fn get(name: &str) -> Option<Pref> {
    if let Some(v) = SET.lock().unwrap().as_ref().and_then(|m| m.get(name).cloned()) {
        return Some(v);
    }
    let (_, kind, v) = DEFAULTS.iter().find(|(n, _, _)| *n == name)?;
    Some(match kind {
        Kind::Int => Pref::Int(v.parse().unwrap_or(0)),
        Kind::Real => Pref::Real(v.parse().unwrap_or(0.0)),
        Kind::Str => Pref::Str(v.to_string()),
    })
}

/// Sets a known preference, converted to its kind; false for an unknown one.
pub fn set(name: &str, v: Pref) -> bool {
    let Some((_, kind, _)) = DEFAULTS.iter().find(|(n, _, _)| *n == name) else { return false };
    let v = match (kind, v) {
        (Kind::Int, Pref::Real(r)) => Pref::Int(r as i64),
        (Kind::Real, Pref::Int(i)) => Pref::Real(i as f64),
        (_, v) => v,
    };
    SET.lock().unwrap().get_or_insert_with(HashMap::new).insert(name.to_string(), v);
    true
}
