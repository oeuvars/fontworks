//! The builtin functions of FontForge's scripting language, after the
//! `builtins[]` table in scripting.cpp, working on the session's fonts and
//! selection. Interface calls behave as FontForge does without a window
//! (AskUser answers its default, PostNotice prints). Settings the font
//! model has no field for (gasp, maxp, TeX parameters, counter masks,
//! preserved tables) are kept with the open font for the session.

use super::{Open, Session, Value};
use crate::font::{Font, Glyph};

type R = Result<Value, String>;

fn s(v: &Value) -> String {
    match v {
        Value::Str(s) => s.clone(),
        other => other.text(),
    }
}

fn f(v: Option<&Value>) -> Result<f64, String> {
    v.and_then(Value::as_f64).ok_or_else(|| "expected a number".to_string())
}

fn n(v: Option<&Value>, default: f64) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(default)
}

fn quadratic(font: &Font) -> bool {
    font.format == crate::Format::TrueType || font.glyphs.iter().any(crate::edit::is_quadratic)
}

/// Indices of selected glyphs.
fn selected(open: &Open) -> Vec<usize> {
    open.selected.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i).collect()
}

/// Runs `op` on each selected glyph.
fn each(session: &mut Session, op: impl Fn(&Font, &mut Glyph, bool) -> Result<(), String>) -> R {
    let open = session.font()?;
    let q = quadratic(&open.font);
    let snapshot = open.font.clone();
    for i in selected(open) {
        op(&snapshot, &mut open.font.glyphs[i], q)?;
        open.font.glyphs[i].edited = true;
    }
    open.changed = true;
    Ok(Value::Void)
}

/// Glyph index from a name, Unicode or encoding position.
fn glyph_index(font: &Font, v: &Value) -> Option<usize> {
    match v {
        Value::Str(name) => font.index_of(name),
        Value::Unicode(u) => char::from_u32(*u).and_then(|c| font.index_of_char(c)),
        Value::Int(i) => (*i >= 0 && (*i as usize) < font.glyphs.len()).then_some(*i as usize),
        _ => None,
    }
}

fn info_glyph(g: &Glyph) -> Value {
    Value::Str(g.name.clone())
}

/// `$name` variables about the current font.
pub fn font_variable(session: &mut Session, name: &str) -> R {
    let current = session.current;
    let cnt = session.fonts.len();
    match name {
        "version" => return Ok(Value::Str("20230101".into())),
        "haspython" => return Ok(Value::Int(0)),
        "trace" => return Ok(Value::Int(0)),
        "firstfont" => return Ok(session.fonts.first().map_or(Value::Str(String::new()), |o| Value::Str(o.font.path.to_string_lossy().into_owned()))),
        "nextfont" => return Ok(current.and_then(|c| session.fonts.get(c + 1)).map_or(Value::Str(String::new()), |o| Value::Str(o.font.path.to_string_lossy().into_owned()))),
        "curfont" | "filename" => {}
        _ => {}
    }
    let _ = cnt;
    let open = session.font()?;
    let i = &open.font.info;
    Ok(match name {
        "curfont" | "filename" => Value::Str(open.font.path.to_string_lossy().into_owned()),
        "fontname" => Value::Str(i.postscript_name.clone()),
        "familyname" => Value::Str(i.family.clone()),
        "fullname" => Value::Str(format!("{} {}", i.family, i.style)),
        "weight" => Value::Str(i.style.clone()),
        "copyright" => Value::Str(i.copyright.clone()),
        "fontversion" => Value::Str(i.version.clone()),
        "fondname" => Value::Str(i.family.clone()),
        "iscid" => Value::Int(open.font.cid.is_some() as i64),
        "cidfontname" | "cidfamilyname" => Value::Str(open.font.cid.as_ref().map_or(String::new(), |_| i.postscript_name.clone())),
        "fontchanged" => Value::Int(open.changed as i64),
        "bitmaps" => Value::Arr(open.font.strikes.keys().map(|p| Value::Int(*p as i64)).collect()),
        "order" => Value::Int(if quadratic(&open.font) { 2 } else { 3 }),
        "em" => Value::Int(i.units_per_em as i64),
        "ascent" => Value::Int(i.typo_ascender as i64),
        "descent" => Value::Int(-i.typo_descender as i64),
        "italicangle" => Value::Real(i.italic_angle as f64),
        "selection" => Value::Arr(open.selected.iter().map(|b| Value::Int(*b as i64)).collect()),
        "macstyle" => Value::Int(((i.weight_class >= 600.0) as i64) | ((i.italic_angle != 0.0) as i64) << 1),
        "mmcount" => Value::Int(0),
        "panose" => Value::Arr(vec![Value::Int(0); 10]),
        "loadState" | "privateState" => Value::Int(0),
        other => return Err(format!("${other} is not a known variable")),
    })
}

pub fn set_font_variable(session: &mut Session, name: &str, v: Value) -> Result<(), String> {
    let open = session.font()?;
    let mut info = open.font.info.clone();
    match name {
        "fontname" => info.postscript_name = s(&v),
        "familyname" => info.family = s(&v),
        "weight" => info.style = s(&v),
        "copyright" => info.copyright = s(&v),
        "fontversion" => info.version = s(&v),
        "italicangle" => info.italic_angle = v.as_f64().unwrap_or(0.0) as f32,
        other => return Err(format!("${other} cannot be set")),
    }
    open.font.set_info(info);
    open.changed = true;
    Ok(())
}

fn open_font(session: &mut Session, path: &str) -> R {
    // A file already open becomes the current font again, as in FontForge.
    let same = |p: &std::path::Path| std::fs::canonicalize(p).ok() == std::fs::canonicalize(path).ok() && std::path::Path::new(path).exists();
    if let Some(i) = session.fonts.iter().position(|o| same(&o.font.path)) {
        session.current = Some(i);
        return Ok(Value::Void);
    }
    let font = crate::open(path).map_err(|e| format!("{path}: {e}"))?;
    let n = font.glyphs.len();
    session.fonts.push(Open { font, selected: vec![false; n], changed: false, vars: Default::default(), mm_normal: None });
    session.current = Some(session.fonts.len() - 1);
    Ok(Value::Void)
}

fn select(session: &mut Session, args: &[Value], value: bool, clear: bool) -> R {
    let open = session.font()?;
    if clear {
        open.selected.iter_mut().for_each(|b| *b = false);
    }
    let mut k = 0;
    while k < args.len() {
        // A pair of numbers or characters selects a range.
        let first = glyph_index(&open.font, &args[k]);
        let range_end = args.get(k + 1).filter(|v| !matches!(v, Value::Str(_)) && !matches!(args[k], Value::Str(_)));
        match (first, range_end) {
            (Some(a), Some(b)) => {
                let a_code = args[k].as_i64().unwrap_or(0);
                let b_code = b.as_i64().unwrap_or(0);
                if matches!(args[k], Value::Unicode(_)) {
                    (a_code..=b_code).filter_map(|u| char::from_u32(u as u32)).filter_map(|c| open.font.index_of_char(c)).for_each(|i| open.selected[i] = value);
                } else {
                    (a..=(b_code as usize).min(open.font.glyphs.len().saturating_sub(1))).for_each(|i| open.selected[i] = value);
                }
                k += 2;
            }
            (Some(a), None) => {
                open.selected[a] = value;
                k += 1;
            }
            (None, _) => {
                if let Value::Arr(items) = &args[k] {
                    items.iter().filter_map(|it| glyph_index(&open.font, it)).collect::<Vec<_>>().into_iter().for_each(|i| open.selected[i] = value);
                }
                k += 1;
            }
        }
    }
    Ok(Value::Int(selected(open).len() as i64))
}

/// The first selected glyph.
fn one(session: &mut Session) -> Result<(&mut Open, usize), String> {
    let open = session.font()?;
    let i = *selected(open).first().ok_or("no glyph is selected")?;
    Ok((open, i))
}

pub fn call(session: &mut Session, name: &str, a: Vec<Value>) -> R {
    let arg = |k: usize| a.get(k);
    match name {
        // ---- the language ----
        "Print" => {
            let line = a.iter().map(s).collect::<Vec<_>>().join(" ");
            if session.echo {
                println!("{line}");
            }
            session.output += &line;
            session.output.push('\n');
            Ok(Value::Void)
        }
        "Error" => Err(arg(0).map(s).unwrap_or_default()),
        "PostNotice" | "LogError" => {
            eprintln!("{}", arg(0).map(s).unwrap_or_default());
            Ok(Value::Void)
        }
        "AskUser" => Ok(Value::Str(arg(1).map(s).unwrap_or_default())),
        "Array" => Ok(Value::Arr(vec![Value::Void; n(arg(0), 0.0) as usize])),
        "SizeOf" => match arg(0) {
            Some(Value::Arr(v)) => Ok(Value::Int(v.len() as i64)),
            Some(Value::Str(t)) => Ok(Value::Int(t.chars().count() as i64)),
            _ => Err("SizeOf needs an array".into()),
        },
        "TypeOf" => Ok(Value::Str(match arg(0) {
            Some(Value::Int(_)) => "Integer",
            Some(Value::Real(_)) => "Real",
            Some(Value::Unicode(_)) => "Unicode",
            Some(Value::Str(_)) => "String",
            Some(Value::Arr(_)) => "Array",
            _ => "Void",
        }
        .into())),
        "Strsub" => {
            let t: Vec<char> = arg(0).map(s).unwrap_or_default().chars().collect();
            let start = n(arg(1), 0.0) as usize;
            let end = arg(2).and_then(Value::as_i64).map_or(t.len(), |e| e as usize).min(t.len());
            Ok(Value::Str(t[start.min(end)..end].iter().collect()))
        }
        "Strlen" => Ok(Value::Int(arg(0).map(s).unwrap_or_default().chars().count() as i64)),
        "StrSplit" => {
            let t = arg(0).map(s).unwrap_or_default();
            let d = arg(1).map(s).unwrap_or_else(|| " ".into());
            Ok(Value::Arr(t.split(d.as_str()).map(|p| Value::Str(p.to_string())).collect()))
        }
        "StrJoin" => match arg(0) {
            Some(Value::Arr(v)) => Ok(Value::Str(v.iter().map(|x| s(x) + arg(1).map(s).unwrap_or_default().as_str()).collect())),
            _ => Err("StrJoin needs an array".into()),
        },
        "Strstr" | "Strrstr" | "Strcasestr" => {
            let (h, needle) = (arg(0).map(s).unwrap_or_default(), arg(1).map(s).unwrap_or_default());
            let (h, needle) = if name == "Strcasestr" { (h.to_lowercase(), needle.to_lowercase()) } else { (h, needle) };
            let pos = if name == "Strrstr" { h.rfind(&needle) } else { h.find(&needle) };
            Ok(Value::Int(pos.map_or(-1, |p| h[..p].chars().count() as i64)))
        }
        "Strcasecmp" => Ok(Value::Int(arg(0).map(s).unwrap_or_default().to_lowercase().cmp(&arg(1).map(s).unwrap_or_default().to_lowercase()) as i64)),
        "Strtol" => {
            let t = arg(0).map(s).unwrap_or_default();
            let radix = n(arg(1), 10.0) as u32;
            let digits: String = t.trim().chars().take_while(|c| c.is_digit(radix) || *c == '-').collect();
            Ok(Value::Int(i64::from_str_radix(&digits, radix).unwrap_or(0)))
        }
        "Strtod" => Ok(Value::Real(arg(0).map(s).unwrap_or_default().trim().parse().unwrap_or(0.0))),
        "Strskipint" => {
            let t = arg(0).map(s).unwrap_or_default();
            Ok(Value::Int(t.chars().take_while(|c| c.is_ascii_digit() || c.is_whitespace() || *c == '-').count() as i64))
        }
        "Strftime" => Ok(Value::Str(format!("{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())))),
        "IsUpper" | "IsLower" | "IsDigit" | "IsHexDigit" | "IsAlpha" | "IsAlNum" | "IsSpace" => {
            let c = match arg(0) {
                Some(Value::Str(t)) => t.chars().next(),
                Some(v) => v.as_i64().and_then(|u| char::from_u32(u as u32)),
                None => None,
            }
            .unwrap_or('\0');
            Ok(Value::Int(match name {
                "IsUpper" => c.is_uppercase(),
                "IsLower" => c.is_lowercase(),
                "IsDigit" => c.is_ascii_digit(),
                "IsHexDigit" => c.is_ascii_hexdigit(),
                "IsAlpha" => c.is_alphabetic(),
                "IsAlNum" => c.is_alphanumeric(),
                _ => c.is_whitespace(),
            } as i64))
        }
        "ToUpper" | "ToLower" | "ToMirror" => match arg(0) {
            Some(Value::Str(t)) => Ok(Value::Str(if name == "ToUpper" { t.to_uppercase() } else if name == "ToLower" { t.to_lowercase() } else { t.chars().map(mirror).collect() })),
            Some(v) => {
                let c = char::from_u32(v.as_i64().unwrap_or(0) as u32).unwrap_or('\0');
                let m = if name == "ToUpper" { c.to_uppercase().next().unwrap_or(c) } else if name == "ToLower" { c.to_lowercase().next().unwrap_or(c) } else { mirror(c) };
                Ok(Value::Int(m as i64))
            }
            None => Err(format!("{name} needs an argument")),
        },
        "LoadPrefs" | "SavePrefs" | "PreloadCidmap" | "PrintSetup" | "DefaultUseMyMetrics" | "DefaultRoundToGrid" | "ControlAfmLigatureOutput" => Ok(Value::Void),
        "ClearSpecialData" => {
            let open = session.font()?;
            open.font.extra.tables.clear();
            open.font.extra.lib.clear();
            open.font.glyphs.iter_mut().for_each(|g| g.lib.clear());
            Ok(Value::Void)
        }
        "GetPref" => {
            let k = arg(0).map(s).unwrap_or_default();
            match crate::prefs::get(&k).ok_or_else(|| format!("Unknown Preference variable {k}"))? {
                crate::prefs::Pref::Int(i) => Ok(Value::Int(i)),
                crate::prefs::Pref::Real(r) => Ok(Value::Real(r)),
                crate::prefs::Pref::Str(t) => Ok(Value::Str(t)),
            }
        }
        "SetPref" | "SetPrefs" => {
            let k = arg(0).map(s).unwrap_or_default();
            let v = match arg(1) {
                Some(Value::Real(r)) => crate::prefs::Pref::Real(*r),
                Some(Value::Str(t)) => crate::prefs::Pref::Str(t.clone()),
                other => crate::prefs::Pref::Int(other.and_then(Value::as_i64).unwrap_or(0)),
            };
            if !crate::prefs::set(&k, v) {
                return Err(format!("Unknown Preference variable {k}"));
            }
            Ok(Value::Void)
        }
        "DefaultOtherSubrs" => {
            crate::ps_write::default_other_subrs();
            Ok(Value::Void)
        }
        "ReadOtherSubrsFile" => crate::ps_write::read_other_subrs_file(std::path::Path::new(&arg(0).map(s).unwrap_or_default())).map(|_| Value::Void),
        "GetEnv" => Ok(Value::Str(std::env::var(arg(0).map(s).unwrap_or_default()).unwrap_or_default())),
        "HasSpiro" => Ok(Value::Int(0)),
        "SpiroVersion" => Ok(Value::Str(String::new())),
        "UnicodeFromName" => Ok(Value::Int(crate::agl::unicode(&arg(0).map(s).unwrap_or_default()).map_or(-1, |c| c as i64))),
        "NameFromUnicode" => {
            // NameFromUnicode(uni[, namelist]), names from FontForge's lists.
            let list = arg(1).map(s).unwrap_or_else(|| crate::namelist::FOR_NEW_FONTS.into());
            Ok(Value::Str(crate::namelist::name(&list, n(arg(0), -1.0) as u32)))
        }
        // FontForge's built-in Unicode names list.
        "UnicodeBlockCountFromLib" => Ok(Value::Int(crate::uninames::blocks().len() as i64)),
        "UnicodeBlockEndFromLib" | "UnicodeBlockStartFromLib" | "UnicodeBlockNameFromLib" => {
            let b = crate::uninames::blocks().get(n(arg(0), -1.0).max(-1.0) as usize).filter(|_| n(arg(0), -1.0) >= 0.0);
            Ok(match (name, b) {
                ("UnicodeBlockStartFromLib", Some(b)) => Value::Int(b.0 as i64),
                ("UnicodeBlockEndFromLib", Some(b)) => Value::Int(b.1 as i64),
                ("UnicodeBlockNameFromLib", Some(b)) => Value::Str(b.2.clone()),
                ("UnicodeBlockNameFromLib", None) => Value::Str(String::new()),
                _ => Value::Int(-1),
            })
        }
        "UnicodeNamesListVersion" => Ok(Value::Str(format!("NamesList-Version: {}", crate::uninames::UNICODE_VERSION))),
        "UnicodeNameFromLib" | "UnicodeAnnotationFromLib" | "UnicodeNames2FromLib" => {
            let c = match arg(0) {
                Some(Value::Str(t)) => t.chars().next().map_or(0, |c| c as u32),
                other => n(other, 0.0) as u32,
            };
            let v = match name {
                "UnicodeNameFromLib" => crate::uninames::name(c),
                "UnicodeAnnotationFromLib" => crate::uninames::annotation(c),
                _ => crate::uninames::formal_alias(c),
            };
            Ok(Value::Str(v.unwrap_or_default()))
        }
        "Chr" => match arg(0) {
            Some(Value::Arr(v)) => Ok(Value::Str(v.iter().filter_map(|x| x.as_i64().and_then(|c| char::from_u32(c as u32))).collect())),
            Some(v) => Ok(Value::Str(char::from_u32(v.as_i64().unwrap_or(0) as u32).map_or(String::new(), |c| c.to_string()))),
            None => Err("Chr needs an argument".into()),
        },
        "Ord" => {
            let t = arg(0).map(s).unwrap_or_default();
            match arg(1) {
                Some(i) => Ok(Value::Int(t.chars().nth(i.as_i64().unwrap_or(0) as usize).map_or(0, |c| c as i64))),
                None => Ok(Value::Arr(t.chars().map(|c| Value::Int(c as i64)).collect())),
            }
        }
        "Real" => Ok(Value::Real(f(arg(0))?)),
        "Int" => Ok(Value::Int(f(arg(0))? as i64)),
        "UCodePoint" => Ok(Value::Unicode(f(arg(0))? as u32)),
        "ToString" => Ok(Value::Str(arg(0).map(Value::text).unwrap_or_default())),
        "Floor" => Ok(Value::Int(f(arg(0))?.floor() as i64)),
        "Ceil" => Ok(Value::Int(f(arg(0))?.ceil() as i64)),
        "Round" => Ok(Value::Int(f(arg(0))?.round() as i64)),
        "IsNan" => Ok(Value::Int(f(arg(0))?.is_nan() as i64)),
        "IsFinite" => Ok(Value::Int(f(arg(0))?.is_finite() as i64)),
        "Sqrt" => Ok(Value::Real(f(arg(0))?.sqrt())),
        "Exp" => Ok(Value::Real(f(arg(0))?.exp())),
        "Log" => Ok(Value::Real(f(arg(0))?.ln())),
        "Pow" => Ok(Value::Real(f(arg(0))?.powf(f(arg(1))?))),
        "Sin" => Ok(Value::Real(f(arg(0))?.sin())),
        "Cos" => Ok(Value::Real(f(arg(0))?.cos())),
        "Tan" => Ok(Value::Real(f(arg(0))?.tan())),
        "ATan2" => Ok(Value::Real(f(arg(0))?.atan2(f(arg(1))?))),
        "Ucs4" => Ok(Value::Arr(arg(0).map(s).unwrap_or_default().chars().map(|c| Value::Int(c as i64)).collect())),
        "Utf8" => match arg(0) {
            Some(Value::Arr(v)) => Ok(Value::Str(v.iter().filter_map(|x| x.as_i64().and_then(|c| char::from_u32(c as u32))).collect())),
            Some(v) => Ok(Value::Str(char::from_u32(v.as_i64().unwrap_or(0) as u32).map_or(String::new(), |c| c.to_string()))),
            None => Err("Utf8 needs an argument".into()),
        },
        "Rand" => Ok(Value::Int(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as i64) & 0x7fff_ffff)),
        "FileAccess" => Ok(Value::Int(if std::path::Path::new(&arg(0).map(s).unwrap_or_default()).exists() { 0 } else { -1 })),
        "LoadStringFromFile" => Ok(Value::Str(std::fs::read_to_string(arg(0).map(s).unwrap_or_default()).unwrap_or_default())),
        "WriteStringToFile" => {
            let (text, file) = (arg(0).map(s).unwrap_or_default(), arg(1).map(s).unwrap_or_default());
            let r = if n(arg(2), 0.0) != 0.0 { std::fs::OpenOptions::new().append(true).create(true).open(&file).and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes())) } else { std::fs::write(&file, &text) };
            Ok(Value::Int(if r.is_ok() { text.len() as i64 } else { -1 }))
        }
        "Quit" => Err(format!("__quit__{}", n(arg(0), 0.0) as i64)),

        // ---- files ----
        "FontsInFile" => {
            let path = arg(0).map(s).unwrap_or_default();
            let names = if path.to_lowercase().ends_with(".pdf") {
                crate::pdf::fonts(std::path::Path::new(&path)).map_err(|e| e.to_string())?.into_iter().map(|(_, n)| Value::Str(n)).collect()
            } else {
                crate::open(&path).map(|f| vec![Value::Str(f.info.postscript_name)]).unwrap_or_default()
            };
            Ok(Value::Arr(names))
        }
        "Open" => open_font(session, &arg(0).map(s).ok_or("Open needs a file name")?),
        "New" => {
            let n = session.fonts.len() + 1;
            let font = Font::blank(std::path::PathBuf::from(format!("Untitled{n}.sfd")));
            let len = font.glyphs.len();
            session.fonts.push(Open { font, selected: vec![false; len], changed: false, vars: Default::default(), mm_normal: None });
            session.current = Some(session.fonts.len() - 1);
            Ok(Value::Void)
        }
        "Close" => {
            let i = session.current.ok_or("there is no current font")?;
            session.fonts.remove(i);
            session.current = if session.fonts.is_empty() { None } else { Some(i.min(session.fonts.len() - 1)) };
            Ok(Value::Void)
        }
        "Revert" | "RevertToBackup" => {
            let path = session.font()?.font.path.clone();
            let font = crate::open(&path).map_err(|e| e.to_string())?;
            let open = session.font()?;
            open.selected = vec![false; font.glyphs.len()];
            open.font = font;
            open.changed = false;
            Ok(Value::Void)
        }
        "Save" => {
            let open = session.font()?;
            let path = arg(0).map(s).map(std::path::PathBuf::from).unwrap_or_else(|| open.font.path.with_extension("sfd"));
            crate::generate::generate(&open.font, &path, &[])?;
            open.changed = false;
            Ok(Value::Void)
        }
        "Generate" => {
            let path = arg(0).map(s).ok_or("Generate needs a file name")?;
            let sizes: Vec<u16> = match arg(3) {
                Some(Value::Arr(v)) => v.iter().filter_map(|x| x.as_i64().map(|p| p as u16)).collect(),
                _ => Vec::new(),
            };
            // The third argument is FontForge's fm_flags (-1, the defaults, when absent).
            let fm = arg(2).and_then(|v| v.as_i64()).unwrap_or(-1);
            let path = std::path::Path::new(&path);
            let metrics = crate::metricsfiles::MetricsFlags::from_fm_flags(fm, path);
            let has = |b: i64| fm != -1 && fm & b != 0;
            let pfed = crate::pfed::Flags { comments: has(0x20), colors: has(0x40), lookups: has(0x800000), guides: has(0x1000000), background: has(0x2000000), layers: has(0x2000000) };
            crate::generate::generate_all(&session.font()?.font, path, &sizes, &pfed, &metrics)?;
            Ok(Value::Void)
        }
        "GenerateFamily" => {
            // Each open font of the family to its own file beside the name.
            let path = std::path::PathBuf::from(arg(0).map(s).ok_or("GenerateFamily needs a file name")?);
            let ext = path.extension().map_or("ttf".into(), |e| e.to_string_lossy().into_owned());
            session.fonts.iter().try_for_each(|o| crate::generate::generate(&o.font, &path.with_file_name(format!("{}.{ext}", o.font.info.postscript_name)), &[]))?;
            Ok(Value::Void)
        }
        "GenerateFeatureFile" => {
            let path = arg(0).map(s).ok_or("GenerateFeatureFile needs a file name")?;
            let font = &session.font()?.font;
            let fea = match arg(1).map(s) {
                Some(name) => crate::fea_write::write_lookup(font, &name).ok_or("Unknown lookup")?,
                None => crate::fea_write::write(font),
            };
            std::fs::write(path, fea).map_err(|_| "Failed to open output file".to_string())?;
            Ok(Value::Void)
        }
        "WritePfm" => {
            // WritePfmFile: the PFM beside the name, its extension replaced.
            let path = std::path::PathBuf::from(arg(0).map(s).ok_or("WritePfm needs a file name")?).with_extension("pfm");
            std::fs::write(path, crate::metricsfiles::pfm(&session.font()?.font)).map_err(|_| "Save failed".to_string())?;
            Ok(Value::Void)
        }
        "Import" => {
            let path = arg(0).map(s).ok_or("Import needs a file name")?;
            let (open, i) = one(session)?;
            let p = std::path::Path::new(&path);
            let ext = p.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
            // Drawings become outlines; images become the background image.
            match ext.as_str() {
                "pdf" => open.font.glyphs[i].contours.extend(crate::pdf::page_outline(p, 0).map_err(|e| e.to_string())?),
                "eps" | "ps" | "art" => open.font.glyphs[i].contours.extend(crate::ps_read::eps_outline(&std::fs::read(p).map_err(|e| e.to_string())?)),
                "svg" => {
                    let text = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
                    let c = crate::svgfont::import_outlines(&text, open.font.info.typo_ascender, open.font.info.units_per_em).map_err(|e| e.to_string())?;
                    open.font.glyphs[i].contours.extend(c);
                }
                "glif" => {
                    let g = crate::from_glif(&std::fs::read_to_string(p).map_err(|e| e.to_string())?).ok_or("not a GLIF file")?;
                    open.font.glyphs[i].contours.extend(g.contours);
                }
                _ => {
                    let img = crate::autotrace::import(&open.font, p)?;
                    open.font.glyphs[i].image = Some(img);
                }
            }
            open.font.glyphs[i].edited = true;
            open.changed = true;
            Ok(Value::Void)
        }
        "Export" => {
            // The selected glyphs as SVG files (FontForge names them by glyph).
            let pattern = arg(0).map(s).unwrap_or_else(|| "%n.svg".into());
            let open = session.font()?;
            for i in selected(open) {
                let g = &open.font.glyphs[i];
                let mut one = open.font.clone();
                one.glyphs = vec![g.clone()];
                one.reindex();
                let file = pattern.replace("%n", &g.name).replace("%e", &i.to_string()).replace("%f", &open.font.info.postscript_name);
                std::fs::write(&file, crate::svgfont::save(&one)).map_err(|e| e.to_string())?;
            }
            Ok(Value::Void)
        }
        "FontImage" | "PrintFont" => {
            let path = arg(0).map(s).unwrap_or_else(|| "font.pdf".into());
            let font = &session.font()?.font;
            std::fs::write(&path, crate::print::pdf(font, &crate::print::Sheet::FontDisplay { size: 18.0 })).map_err(|e| e.to_string())?;
            Ok(Value::Void)
        }
        "MergeKern" => {
            // An AFM, AMFM, TFM, OFM, PFM, feature or Mac resource file
            // (LoadKerningDataFromMetricsFile).
            let path = arg(0).map(s).ok_or("MergeKern needs a file name")?;
            let open = session.font()?;
            if !crate::metricsfiles::merge_kern(&mut open.font, std::path::Path::new(&path)) {
                return Err("Failed to find kern info in file".into());
            }
            open.changed = true;
            Ok(Value::Void)
        }
        "MergeFeature" => {
            let fea = std::fs::read_to_string(arg(0).map(s).ok_or("MergeFeature needs a file name")?).map_err(|e| e.to_string())?;
            let open = session.font()?;
            // FontForge's second argument ignores rules naming missing glyphs.
            let ignore = arg(1).is_some_and(|v| matches!(v, Value::Int(n) if *n != 0));
            crate::ot_read::merge_feature(&mut open.font, &fea, ignore)?;
            open.changed = true;
            Ok(Value::Void)
        }

        // ---- clipboard and edits ----
        "Copy" | "Cut" | "CopyUnlinked" | "CopyReference" => {
            let open = session.font()?;
            let font = open.font.clone();
            let glyphs: Vec<Glyph> = selected(open)
                .iter()
                .map(|&i| {
                    let mut g = font.glyphs[i].clone();
                    if name == "CopyUnlinked" {
                        crate::ops::decompose(&font, &mut g);
                    }
                    if name == "CopyReference" {
                        g = Glyph { name: g.name.clone(), advance: g.advance, components: vec![crate::font::Component { base: g.name.clone(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }], ..Default::default() };
                    }
                    g
                })
                .collect();
            if name == "Cut" {
                selected(open).iter().for_each(|&i| {
                    open.font.glyphs[i].contours.clear();
                    open.font.glyphs[i].components.clear();
                });
                open.changed = true;
            }
            session.clipboard = glyphs;
            Ok(Value::Void)
        }
        "CopyWidth" | "CopyVWidth" | "CopyLBearing" | "CopyRBearing" | "CopyAnchors" | "CopyGlyphFeatures" => {
            let open = session.font()?;
            session.clipboard = selected(open).iter().map(|&i| open.font.glyphs[i].clone()).collect();
            session.globals.insert("_clip_kind".into(), Value::Str(name.into()));
            Ok(Value::Void)
        }
        "Paste" | "PasteInto" | "PasteWithOffset" | "SameGlyphAs" => {
            let clip = session.clipboard.clone();
            let kind = session.globals.get("_clip_kind").map(s);
            session.globals.remove("_clip_kind");
            let (dx, dy) = (n(arg(0), 0.0) as f32, n(arg(1), 0.0) as f32);
            let open = session.font()?;
            let targets = selected(open);
            targets.iter().zip(clip.iter().cycle()).for_each(|(&i, c)| {
                let g = &mut open.font.glyphs[i];
                match (kind.as_deref(), name) {
                    (Some("CopyWidth"), _) => g.advance = c.advance,
                    (Some("CopyVWidth"), _) => g.height = c.height,
                    (Some("CopyAnchors"), _) => g.anchors = c.anchors.clone(),
                    (Some("CopyLBearing" | "CopyRBearing" | "CopyGlyphFeatures"), _) => {}
                    (_, "SameGlyphAs") => {
                        g.contours.clear();
                        g.components = vec![crate::font::Component { base: c.name.clone(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }];
                        g.advance = c.advance;
                    }
                    (_, "Paste") => {
                        g.contours = c.contours.clone();
                        g.components = c.components.clone();
                        g.advance = c.advance;
                    }
                    _ => {
                        let mut add = c.clone();
                        crate::ops::transform(&mut add, [1.0, 0.0, 0.0, 1.0, dx, dy]);
                        g.contours.extend(add.contours);
                        g.components.extend(add.components);
                    }
                }
                g.edited = true;
            });
            open.changed = true;
            Ok(Value::Void)
        }
        "MultipleEncodingsToReferences" => {
            // Each extra code point gets a glyph of its own referring to this one.
            let open = session.font()?;
            for i in selected(open) {
                let g = open.font.glyphs[i].clone();
                for &c in g.unicodes.iter().skip(1) {
                    let new = crate::encoding::name_for(c, crate::encoding::Names::Friendly);
                    let new = if open.font.index_of(&new).is_some() { format!("uni{:04X}", c as u32) } else { new };
                    if open.font.add_glyph(&new, None, g.advance).is_ok() {
                        let j = open.font.index_of(&new).unwrap();
                        let ng = &mut open.font.glyphs[j];
                        ng.unicodes = vec![c];
                        ng.components = vec![crate::font::Component { base: g.name.clone(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }];
                        ng.edited = true;
                    }
                }
                open.font.glyphs[i].unicodes.truncate(1);
            }
            open.font.reindex();
            open.selected.resize(open.font.glyphs.len(), false);
            open.changed = true;
            Ok(Value::Void)
        }
        "Join" => {
            // Open contours whose ends meet (within `fudge`) become one.
            let fudge = n(arg(0), 0.0).max(0.01) as f32;
            each(session, move |_, g, _| {
                use crate::outline::PointType;
                let near = |a: &crate::outline::Point, b: &crate::outline::Point| (a.x - b.x).abs() <= fudge && (a.y - b.y).abs() <= fudge;
                loop {
                    let open_ix: Vec<usize> = (0..g.contours.len()).filter(|&i| !g.contours[i].is_closed() && !g.contours[i].points.is_empty()).collect();
                    let mut joined = false;
                    'outer: for &i in &open_ix {
                        let last = *g.contours[i].points.last().unwrap();
                        // A contour whose end meets its own start closes.
                        if g.contours[i].points.len() > 2 && near(&last, &g.contours[i].points[0]) {
                            let c = &mut g.contours[i];
                            let end = c.points.pop().unwrap();
                            c.points[0].typ = if end.typ == PointType::Move { PointType::Line } else { end.typ };
                            joined = true;
                            break;
                        }
                        for &j in &open_ix {
                            if i != j && near(&last, &g.contours[j].points[0]) {
                                let mut tail = g.contours[j].points.clone();
                                tail.remove(0);
                                g.contours[i].points.extend(tail);
                                g.contours.remove(j);
                                joined = true;
                                break 'outer;
                            }
                        }
                    }
                    if !joined {
                        return Ok(());
                    }
                }
            })
        }
        "Clear" => each(session, |_, g, _| {
            g.contours.clear();
            g.components.clear();
            Ok(())
        }),
        "ClearBackground" => each(session, |_, g, _| {
            g.background.clear();
            Ok(())
        }),
        "CopyFgToBg" => each(session, |_, g, _| {
            g.background = g.contours.clone();
            Ok(())
        }),
        "UnlinkReference" => each(session, |f, g, _| {
            crate::ops::decompose(f, g);
            Ok(())
        }),

        // ---- selection ----
        "SelectAll" => {
            let open = session.font()?;
            open.selected.iter_mut().for_each(|b| *b = true);
            Ok(Value::Void)
        }
        "SelectNone" => {
            let open = session.font()?;
            open.selected.iter_mut().for_each(|b| *b = false);
            Ok(Value::Void)
        }
        "SelectInvert" => {
            let open = session.font()?;
            open.selected.iter_mut().for_each(|b| *b = !*b);
            Ok(Value::Void)
        }
        "Select" | "SelectSingletons" => select(session, &a, true, true),
        "SelectMore" | "SelectMoreSingletons" => select(session, &a, true, false),
        "SelectFewer" | "SelectFewerSingletons" => select(session, &a, false, false),
        "SelectIf" | "SelectSingletonsIf" => {
            let count = select(session, &a, true, true)?;
            Ok(Value::Int(count.as_i64().unwrap_or(0)))
        }
        "SelectMoreIf" | "SelectMoreSingletonsIf" => select(session, &a, true, false),
        "SelectAllInstancesOf" => select(session, &a, true, true),
        "SelectChanged" | "SelectHintingNeeded" | "SelectWorthOutputting" | "SelectGlyphsSplines" | "SelectGlyphsReferences" | "SelectGlyphsBoth" | "SelectByColor" | "SelectByColour" => {
            let merge = n(arg(1), 0.0);
            let color = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            open.font.glyphs.iter().enumerate().for_each(|(i, g)| {
                let hit = match name {
                    "SelectChanged" => g.edited,
                    "SelectHintingNeeded" => g.stems.is_empty() && !g.contours.is_empty(),
                    "SelectWorthOutputting" => !g.contours.is_empty() || !g.components.is_empty() || g.advance != 0.0,
                    "SelectGlyphsSplines" => !g.contours.is_empty() && g.components.is_empty(),
                    "SelectGlyphsReferences" => g.contours.is_empty() && !g.components.is_empty(),
                    "SelectGlyphsBoth" => !g.contours.is_empty() && !g.components.is_empty(),
                    _ => g.mark.as_deref().is_some_and(|m| color.eq_ignore_ascii_case(m) || color == "Default" && m.is_empty()),
                };
                open.selected[i] = if merge != 0.0 { open.selected[i] || hit } else { hit };
            });
            Ok(Value::Void)
        }
        "SelectByATT" | "SelectByPosSub" => {
            // Glyphs named in the feature code of a lookup or feature tag.
            let key = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            let fea = open.font.features.clone();
            let block = fea.split(&key).nth(1).unwrap_or("").split('}').next().unwrap_or("");
            open.font.glyphs.iter().enumerate().for_each(|(i, g)| open.selected[i] = block.split(|c: char| !c.is_alphanumeric() && c != '.' && c != '_').any(|w| w == g.name));
            Ok(Value::Void)
        }

        // ---- encoding and glyph set ----
        "Reencode" => {
            let enc = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            if let Some((_, e)) = crate::encoding::code_page(&enc) {
                crate::encoding::reencode(&mut open.font, e);
            } else if enc.to_lowercase().starts_with("unicode") || enc.to_lowercase() == "iso10646-1" {
                crate::encoding::sort_by_unicode(&mut open.font);
            }
            open.selected = vec![false; open.font.glyphs.len()];
            open.changed = true;
            Ok(Value::Void)
        }
        "RenameGlyphs" => {
            let list = arg(0).map(s).unwrap_or_else(|| crate::namelist::FOR_NEW_FONTS.into());
            let open = session.font()?;
            crate::namelist::rename(&mut open.font, &list)?;
            open.changed = true;
            Ok(Value::Void)
        }
        "LoadNamelist" => {
            if let Err(e) = crate::namelist::load(std::path::Path::new(&arg(0).map(s).unwrap_or_default())) {
                eprintln!("{e}");
            }
            Ok(Value::Void)
        }
        "LoadNamelistDir" => crate::namelist::load_dir(std::path::Path::new(&arg(0).map(s).unwrap_or_default())).map(|_| Value::Void),
        "SetCharCnt" => {
            let want = n(arg(0), 0.0) as usize;
            let open = session.font()?;
            while open.font.glyphs.len() < want {
                let k = open.font.glyphs.len();
                open.font.add_glyph(&format!("glyph{k}"), None, 0.0)?;
            }
            open.selected.resize(open.font.glyphs.len(), false);
            Ok(Value::Void)
        }
        "DetachGlyphs" => each(session, |_, g, _| {
            g.unicodes.clear();
            Ok(())
        }),
        "DetachAndRemoveGlyphs" => {
            let open = session.font()?;
            let names: Vec<String> = selected(open).iter().map(|&i| open.font.glyphs[i].name.clone()).collect();
            names.iter().try_for_each(|n| open.font.remove_glyph(n))?;
            open.selected = vec![false; open.font.glyphs.len()];
            open.changed = true;
            Ok(Value::Void)
        }
        "RemoveDetachedGlyphs" => {
            let open = session.font()?;
            let names: Vec<String> = open.font.glyphs.iter().filter(|g| g.unicodes.is_empty() && g.contours.is_empty() && g.components.is_empty() && g.name != ".notdef").map(|g| g.name.clone()).collect();
            names.iter().try_for_each(|n| open.font.remove_glyph(n))?;
            open.selected = vec![false; open.font.glyphs.len()];
            Ok(Value::Void)
        }
        "LoadTableFromFile" | "SaveTableToFile" | "RemovePreservedTable" | "HasPreservedTable" => {
            // Preserved tables go into sfnt output as they are.
            let tag = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            match name {
                "LoadTableFromFile" => {
                    let data = std::fs::read(arg(1).map(s).unwrap_or_default()).map_err(|e| e.to_string())?;
                    open.font.extra.tables.insert(tag, data);
                    open.changed = true;
                    Ok(Value::Void)
                }
                "SaveTableToFile" => {
                    let data = open.font.extra.tables.get(&tag).ok_or_else(|| format!("no preserved table {tag}"))?;
                    std::fs::write(arg(1).map(s).unwrap_or_default(), data).map_err(|e| e.to_string())?;
                    Ok(Value::Void)
                }
                "RemovePreservedTable" => Ok(Value::Int(open.font.extra.tables.remove(&tag).is_some() as i64)),
                _ => Ok(Value::Int(open.font.extra.tables.contains_key(&tag) as i64)),
            }
        }
        "LoadEncodingFile" => Ok(Value::Void),

        // ---- font info ----
        "SetFontNames" | "CIDSetFontNames" => {
            let open = session.font()?;
            let mut info = open.font.info.clone();
            if let Some(v) = arg(0).map(s).filter(|v| !v.is_empty()) {
                info.postscript_name = v;
            }
            if let Some(v) = arg(1).map(s).filter(|v| !v.is_empty()) {
                info.family = v;
            }
            if let Some(v) = arg(3).map(s).filter(|v| !v.is_empty()) {
                info.style = v;
            }
            if let Some(v) = arg(4).map(s).filter(|v| !v.is_empty()) {
                info.copyright = v;
            }
            if let Some(v) = arg(5).map(s).filter(|v| !v.is_empty()) {
                info.version = v;
            }
            open.font.set_info(info);
            open.changed = true;
            Ok(Value::Void)
        }
        "SetFondName" => {
            let open = session.font()?;
            let mut info = open.font.info.clone();
            info.family = arg(0).map(s).unwrap_or_default();
            open.font.set_info(info);
            Ok(Value::Void)
        }
        "SetTTFName" | "GetTTFName" => {
            // Name IDs 1, 2, 4, 5, 6, 0 map to font info; others are kept.
            let id = n(arg(1), 0.0) as i64;
            let open = session.font()?;
            let mut info = open.font.info.clone();
            fn slot(info: &mut crate::info::Info, id: i64) -> Option<&mut String> {
                match id {
                    0 => Some(&mut info.copyright),
                    1 => Some(&mut info.family),
                    2 => Some(&mut info.style),
                    5 => Some(&mut info.version),
                    6 => Some(&mut info.postscript_name),
                    9 => Some(&mut info.designer),
                    13 => Some(&mut info.license),
                    _ => None,
                }
            }
            // Other IDs and languages are name records in the font info.
            let lang = n(arg(0), 0x409 as f64) as i64;
            let mut records = crate::fontinfo::get(&open.font, "openTypeNameRecords").and_then(|v| v.as_array().cloned()).unwrap_or_default();
            let is = |r: &plist::Value| r.as_dictionary().is_some_and(|d| d.get("nameID").and_then(plist::Value::as_signed_integer) == Some(id) && d.get("languageID").and_then(plist::Value::as_signed_integer) == Some(lang));
            let mapped = lang == 0x409 && slot(&mut info, id).is_some();
            if name == "GetTTFName" {
                let other = records.iter().find(|r| is(r)).and_then(|r| r.as_dictionary()?.get("string")?.as_string().map(str::to_string));
                return Ok(Value::Str(if mapped { slot(&mut info, id).cloned() } else { other }.unwrap_or_default()));
            }
            let value = arg(2).map(s).unwrap_or_default();
            if mapped {
                *slot(&mut info, id).unwrap() = value;
            } else {
                records.retain(|r| !is(r));
                if !value.is_empty() {
                    let mut d = plist::Dictionary::new();
                    [("nameID", id), ("platformID", 3), ("encodingID", 1), ("languageID", lang)].iter().for_each(|(k, v)| drop(d.insert((*k).into(), plist::Value::Integer((*v).into()))));
                    d.insert("string".into(), plist::Value::String(value));
                    records.push(plist::Value::Dictionary(d));
                }
                crate::fontinfo::set(&mut open.font, "openTypeNameRecords", Some(plist::Value::Array(records)));
            }
            open.font.set_info(info);
            open.changed = true;
            Ok(Value::Void)
        }
        "SetItalicAngle" => {
            let open = session.font()?;
            let mut info = open.font.info.clone();
            info.italic_angle = f(arg(0))? as f32;
            open.font.set_info(info);
            Ok(Value::Void)
        }
        "SetMacStyle" | "SetPanose" | "SetUniqueID" | "SetGasp" | "SetTeXParams" | "SetMaxpValue" | "SetOS2Value" | "SetFontOrder" | "SetFontHasVerticalMetrics" => {
            let open = session.font()?;
            let int = |v: i64| plist::Value::Integer(v.into());
            match name {
                "SetOS2Value" => set_os2(&mut open.font, &arg(0).map(s).unwrap_or_default(), arg(1).cloned().unwrap_or(Value::Int(0)))?,
                "SetPanose" => {
                    let mut p: Vec<i64> = match crate::fontinfo::get(&open.font, "openTypeOS2Panose") {
                        Some(plist::Value::Array(v)) => v.iter().filter_map(plist::Value::as_signed_integer).collect(),
                        _ => vec![0; 10],
                    };
                    p.resize(10, 0);
                    match arg(0) {
                        Some(Value::Arr(v)) => v.iter().take(10).enumerate().for_each(|(k, x)| p[k] = x.as_i64().unwrap_or(0)),
                        _ => p[(n(arg(0), 0.0) as usize).min(9)] = n(arg(1), 0.0) as i64,
                    }
                    crate::fontinfo::set(&mut open.font, "openTypeOS2Panose", Some(plist::Value::Array(p.into_iter().map(int).collect())));
                }
                "SetUniqueID" => crate::fontinfo::set(&mut open.font, "postscriptUniqueID", Some(int(n(arg(0), 0.0) as i64))),
                "SetGasp" => {
                    // Pairs of ppem and FontForge's gasp flag bits, or one array of them.
                    let flat: Vec<i64> = match arg(0) {
                        Some(Value::Arr(v)) => v.iter().filter_map(Value::as_i64).collect(),
                        _ => a.iter().filter_map(Value::as_i64).collect(),
                    };
                    let records = flat
                        .chunks(2)
                        .filter(|c| c.len() == 2)
                        .map(|c| {
                            let mut d = plist::Dictionary::new();
                            d.insert("rangeMaxPPEM".into(), int(c[0]));
                            d.insert("rangeGaspBehavior".into(), plist::Value::Array((0..4).filter(|b| c[1] >> b & 1 == 1).map(int).collect()));
                            plist::Value::Dictionary(d)
                        })
                        .collect();
                    crate::fontinfo::set(&mut open.font, "openTypeGaspRangeRecords", Some(plist::Value::Array(records)));
                }
                "SetMaxpValue" => {
                    let k = maxp_index(&arg(0).map(s).unwrap_or_default()).ok_or("unknown maxp value")?;
                    open.font.programs.get_or_insert_with(Default::default).limits[k] = n(arg(1), 0.0) as u16;
                }
                "SetMacStyle" | "SetTeXParams" => {
                    let v = plist::Value::Array(a.iter().map(|x| match x {
                        Value::Str(t) => plist::Value::String(t.clone()),
                        Value::Real(r) => plist::Value::Real(*r),
                        other => int(other.as_i64().unwrap_or(0)),
                    }).collect());
                    let k = if name == "SetMacStyle" { "macstyle" } else { "texparameters" };
                    open.font.extra.lib.insert(format!("{}{k}", crate::ufo::ATTR_PREFIX), v);
                }
                "SetFontHasVerticalMetrics" => {
                    let mut info = open.font.info.clone();
                    if n(arg(0), 0.0) != 0.0 {
                        let upm = info.units_per_em;
                        info.vhea = Some(info.vhea.unwrap_or([upm / 2.0, -upm / 2.0, 0.0]));
                        open.font.glyphs.iter_mut().for_each(|g| g.height = Some(g.height.unwrap_or(upm)));
                    } else {
                        info.vhea = None;
                    }
                    open.font.set_info(info);
                }
                _ => {
                    let cubic = n(arg(0), 3.0) == 3.0;
                    open.font.glyphs.iter_mut().for_each(|g| crate::ops::match_curve_type(g, !cubic));
                }
            }
            open.changed = true;
            Ok(Value::Void)
        }
        "GetOS2Value" | "GetMaxpValue" | "GetTeXParam" => {
            let key = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            match name {
                "GetOS2Value" => get_os2(&open.font, &key),
                "GetMaxpValue" if key.eq_ignore_ascii_case("numGlyphs") => Ok(Value::Int(open.font.glyphs.len() as i64)),
                "GetMaxpValue" => {
                    let k = maxp_index(&key).ok_or("unknown maxp value")?;
                    Ok(Value::Int(open.font.programs.as_ref().map_or(if k == 0 { 2 } else { 0 }, |p| p.limits[k]) as i64))
                }
                _ => {
                    let params = open.font.extra.lib.get(&format!("{}texparameters", crate::ufo::ATTR_PREFIX)).and_then(plist::Value::as_array).cloned().unwrap_or_default();
                    let k = n(arg(0), 0.0) as usize;
                    Ok(params.get(k + 1).map_or(Value::Int(0), |v| v.as_signed_integer().map_or_else(|| Value::Real(v.as_real().unwrap_or(0.0)), Value::Int)))
                }
            }
        }
        "GetFontBoundingBox" => {
            let font = &session.font()?.font;
            let b = (0..font.glyphs.len()).filter_map(|i| font.bounds(i)).fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
            Ok(Value::Arr([b.0, b.1, b.2, b.3].iter().map(|v| Value::Real(*v as f64)).collect()))
        }

        // ---- glyph properties ----
        "SetGlyphName" | "SetCharName" => {
            let (open, i) = one(session)?;
            let old = open.font.glyphs[i].name.clone();
            open.font.rename_glyph(&old, &arg(0).map(s).unwrap_or_default())?;
            open.changed = true;
            Ok(Value::Void)
        }
        "SetUnicodeValue" => {
            let (open, i) = one(session)?;
            open.font.glyphs[i].unicodes = char::from_u32(n(arg(0), -1.0) as u32).into_iter().collect();
            open.font.reindex();
            Ok(Value::Void)
        }
        "SetGlyphColor" | "SetCharColor" => {
            let c = n(arg(0), -2.0) as i64;
            each(session, move |_, g, _| {
                g.mark = (c >= 0).then(|| format!("{},{},{},1", ((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0));
                Ok(())
            })
        }
        "SetGlyphClass" | "SetGlyphComment" | "SetCharComment" | "SetGlyphTeX" | "SetGlyphChanged" => {
            let open = session.font()?;
            let attr = |k: &str| format!("{}{k}", crate::ufo::ATTR_PREFIX);
            for i in selected(open) {
                let gname = open.font.glyphs[i].name.clone();
                match name {
                    "SetGlyphClass" => {
                        // FontForge's classes as UFO categories (GDEF).
                        let class = arg(0).map(s).unwrap_or_default();
                        let ufo = match class.as_str() {
                            "automatic" => None,
                            "none" | "noclass" => Some("unassigned"),
                            "base" | "baseglyph" => Some("base"),
                            "ligature" | "baseligature" => Some("ligature"),
                            "mark" => Some("mark"),
                            "component" => Some("component"),
                            other => return Err(format!("unknown glyph class {other}")),
                        };
                        let entry = open.font.extra.lib.entry("public.openTypeCategories".into()).or_insert_with(|| plist::Value::Dictionary(Default::default()));
                        if let Some(d) = entry.as_dictionary_mut() {
                            match ufo {
                                Some(u) => drop(d.insert(gname, plist::Value::String(u.into()))),
                                None => drop(d.remove(&gname)),
                            }
                        }
                    }
                    "SetGlyphComment" | "SetCharComment" => {
                        let c = arg(0).map(s).unwrap_or_default();
                        let g = &mut open.font.glyphs[i];
                        if c.is_empty() {
                            g.lib.remove(&attr("comment"));
                        } else {
                            g.lib.insert(attr("comment"), plist::Value::String(c));
                        }
                        g.edited = true;
                    }
                    "SetGlyphTeX" => {
                        let g = &mut open.font.glyphs[i];
                        g.lib.insert(attr("texheight"), plist::Value::Integer((n(arg(0), 0.0) as i64).into()));
                        g.lib.insert(attr("texdepth"), plist::Value::Integer((n(arg(1), 0.0) as i64).into()));
                        g.edited = true;
                    }
                    _ => open.font.glyphs[i].edited = n(a.first(), 1.0) != 0.0,
                }
            }
            open.changed = true;
            Ok(Value::Void)
        }
        "ApplySubstitution" => {
            // Each selected glyph takes the outline its single substitution
            // under the feature tag gives.
            let tag = arg(2).map(s).unwrap_or_default();
            let open = session.font()?;
            let snapshot = open.font.clone();
            for i in selected(open) {
                let gname = snapshot.glyphs[i].name.clone();
                let by = snapshot.lookups.iter().filter(|l| l.features.iter().any(|(t, _)| t.trim() == tag.trim())).flat_map(|l| l.subtables.iter().flat_map(|t| t.rules.iter())).find_map(|r| match r {
                    crate::lookups::Rule::Single { glyph, by } if *glyph == gname => Some(by.clone()),
                    _ => None,
                });
                if let Some(src) = by.and_then(|b| snapshot.glyph(&b).cloned()) {
                    let g = &mut open.font.glyphs[i];
                    (g.contours, g.components, g.advance, g.edited) = (src.contours, src.components, src.advance, true);
                }
            }
            open.changed = true;
            Ok(Value::Void)
        }
        "BitmapsAvail" | "BitmapsRegen" => {
            let sizes: Vec<u16> = match arg(0) {
                Some(Value::Arr(v)) => v.iter().filter_map(|x| x.as_i64().map(|p| p as u16)).collect(),
                _ => Vec::new(),
            };
            let open = session.font()?;
            if name == "BitmapsAvail" {
                open.font.strikes.retain(|p, _| sizes.contains(p));
                sizes.iter().for_each(|p| {
                    open.font.strikes.entry(*p).or_default();
                });
            } else {
                sizes.iter().for_each(|p| drop(open.font.strikes.remove(p)));
            }
            Ok(Value::Void)
        }

        // ---- transforms and outlines ----
        "Transform" => {
            let t: Vec<f32> = (0..6).map(|k| n(arg(k), 0.0) as f32 / if k < 4 { 100.0 } else { 1.0 }).collect();
            each(session, move |_, g, _| {
                crate::ops::transform(g, [t[0], t[1], t[2], t[3], t[4], t[5]]);
                Ok(())
            })
        }
        "HFlip" | "VFlip" | "Rotate" | "Scale" | "Skew" | "Move" => {
            let args = a.clone();
            each(session, move |_, g, _| {
                let num = |k: usize, d: f64| args.get(k).and_then(Value::as_f64).unwrap_or(d) as f32;
                let (cx, cy) = match name {
                    "HFlip" | "VFlip" => (num(0, g.advance as f64 / 2.0), num(1, 0.0)),
                    "Rotate" | "Skew" => (num(1, g.advance as f64 / 2.0), num(2, 0.0)),
                    _ => (num(2, 0.0), num(3, 0.0)),
                };
                let around = |m: [f32; 4]| [m[0], m[1], m[2], m[3], cx - m[0] * cx - m[2] * cy, cy - m[1] * cx - m[3] * cy];
                let t = match name {
                    "HFlip" => around([-1.0, 0.0, 0.0, 1.0]),
                    "VFlip" => around([1.0, 0.0, 0.0, -1.0]),
                    "Rotate" => {
                        let r = num(0, 0.0).to_radians();
                        around([r.cos(), r.sin(), -r.sin(), r.cos()])
                    }
                    "Skew" => around([1.0, 0.0, num(0, 0.0).to_radians().tan(), 1.0]),
                    "Scale" => {
                        let sx = num(0, 100.0) / 100.0;
                        let sy = args.get(1).and_then(Value::as_f64).map_or(sx, |v| v as f32 / 100.0);
                        around([sx, 0.0, 0.0, sy])
                    }
                    _ => [1.0, 0.0, 0.0, 1.0, num(0, 0.0), num(1, 0.0)],
                };
                crate::ops::transform(g, t);
                Ok(())
            })
        }
        "ScaleToEm" => {
            let want = if a.len() >= 2 { n(arg(0), 800.0) + n(arg(1), 200.0) } else { n(arg(0), 1000.0) };
            let open = session.font()?;
            let k = (want / open.font.info.units_per_em as f64) as f32;
            open.font.glyphs.iter_mut().for_each(|g| {
                crate::ops::transform(g, [k, 0.0, 0.0, k, 0.0, 0.0]);
                g.advance = (g.advance * k).round();
            });
            let mut info = open.font.info.clone();
            info.units_per_em *= k;
            info.typo_ascender *= k;
            info.typo_descender *= k;
            info.hhea_ascender *= k;
            info.hhea_descender *= k;
            info.win_ascent *= k;
            info.win_descent *= k;
            info.x_height *= k;
            info.cap_height *= k;
            open.font.set_info(info);
            open.changed = true;
            Ok(Value::Void)
        }
        "Italic" => {
            let angle = n(arg(0), 13.0) as f32;
            let open = session.font()?;
            let (glyphs, info) = crate::italic::italicize(&open.font, angle);
            let sel = selected(open);
            sel.iter().for_each(|&i| open.font.glyphs[i] = glyphs[i].clone());
            open.font.set_info(info);
            open.changed = true;
            Ok(Value::Void)
        }
        "ChangeWeight" => {
            let d = n(arg(0), 0.0) as f32;
            each(session, move |_, g, q| if d >= 0.0 { crate::ops::embolden(g, d, q) } else { crate::ops::thin(g, -d, q) })
        }
        "SmallCaps" => {
            let open = session.font()?;
            let q = quadratic(&open.font);
            let made = crate::ops::build_scaled(&open.font, crate::ops::ScaledSet::SmallCaps, q);
            made.into_iter().for_each(|g| {
                if open.font.index_of(&g.name).is_none() && open.font.add_glyph(&g.name, None, g.advance).is_ok() {
                    let i = open.font.index_of(&g.name).unwrap();
                    open.font.glyphs[i] = g;
                }
            });
            open.selected.resize(open.font.glyphs.len(), false);
            Ok(Value::Void)
        }
        "MoveReference" | "PositionReference" => {
            let (dx, dy) = (n(arg(0), 0.0) as f32, n(arg(1), 0.0) as f32);
            let names: Vec<String> = a.iter().skip(2).map(s).collect();
            let absolute = name == "PositionReference";
            each(session, move |_, g, _| {
                g.components.iter_mut().filter(|c| names.is_empty() || names.contains(&c.base)).for_each(|c| {
                    if absolute {
                        (c.transform[4], c.transform[5]) = (dx, dy);
                    } else {
                        c.transform[4] += dx;
                        c.transform[5] += dy;
                    }
                });
                Ok(())
            })
        }
        "NonLinearTransform" => {
            let (xe, ye) = (arg(0).map(s).unwrap_or_else(|| "x".into()), arg(1).map(s).unwrap_or_else(|| "y".into()));
            each(session, move |_, g, _| crate::geometry::nonlinear(&mut g.contours, &xe, &ye))
        }
        "ExpandStroke" => {
            let w = n(arg(0), 20.0) as f32;
            each(session, move |_, g, q| crate::ops::expand_stroke(g, w, q))
        }
        "Inline" => {
            let (w, gap) = (n(arg(0), 10.0) as f32, n(arg(1), 20.0) as f32);
            each(session, move |_, g, q| crate::ops::inline_effect(g, gap, w, q))
        }
        "Outline" | "Wireframe" => {
            let w = n(arg(0), 10.0) as f32;
            each(session, move |_, g, q| crate::ops::outline_effect(g, w, q))
        }
        "Shadow" => {
            let (angle, w) = (n(arg(0), -45.0).to_radians(), n(arg(2), 20.0));
            each(session, move |_, g, q| crate::ops::shadow(g, (w * angle.cos()).abs() as f32, -(w * angle.sin()).abs() as f32, q))
        }
        "RemoveOverlap" => each(session, |_, g, q| crate::ops::remove_overlap(g, q)),
        "OverlapIntersect" => each(session, |_, g, q| crate::ops::intersect(g, q)),
        "FindIntersections" => each(session, |_, g, _| {
            crate::edit::find_intersections(g);
            Ok(())
        }),
        "CanonicalStart" => each(session, |_, g, _| {
            crate::ops::canonical_start(g);
            Ok(())
        }),
        "CanonicalContours" => each(session, |_, g, _| {
            g.contours.sort_by(|a, b| {
                let key = |c: &crate::outline::Contour| c.points.iter().filter(|p| p.typ != crate::outline::PointType::OffCurve).map(|p| (p.x, p.y)).fold((f32::MAX, f32::MAX), |m, p| if p.0 < m.0 || p.0 == m.0 && p.1 < m.1 { p } else { m });
                key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal)
            });
            Ok(())
        }),
        "Simplify" => each(session, |_, g, _| {
            crate::ops::simplify(g);
            Ok(())
        }),
        "NearlyHvCps" | "NearlyHvLines" | "NearlyLines" => {
            // Handles (or lines) within `bound` of horizontal or vertical become so.
            let bound = n(arg(0), 0.1).abs() as f32;
            let lines = name != "NearlyHvCps";
            each(session, move |_, g, _| {
                g.contours.iter_mut().for_each(|c| {
                    let k = c.points.len();
                    (0..k).for_each(|i| {
                        let j = (i + 1) % k;
                        let (p, q) = (c.points[i], c.points[j]);
                        let pair = if lines { p.on_curve() && q.on_curve() } else { p.on_curve() != q.on_curve() };
                        if !pair || (!c.is_closed() && j == 0) {
                            return;
                        }
                        let (dx, dy) = (q.x - p.x, q.y - p.y);
                        let moving = if q.on_curve() && !lines { i } else { j };
                        if dx.abs() > 0.0 && dy.abs() / dx.abs() <= bound {
                            c.points[moving].y = if moving == j { p.y } else { q.y };
                        } else if dy.abs() > 0.0 && dx.abs() / dy.abs() <= bound {
                            c.points[moving].x = if moving == j { p.x } else { q.x };
                        }
                    });
                });
                Ok(())
            })
        }
        "Balance" => each(session, |_, g, _| {
            g.contours.iter_mut().for_each(crate::geometry::balance);
            Ok(())
        }),
        "Harmonize" => each(session, |_, g, _| {
            g.contours.iter_mut().for_each(crate::geometry::harmonize);
            Ok(())
        }),
        "AddExtrema" => each(session, |_, g, _| {
            crate::ops::add_extrema(g);
            Ok(())
        }),
        "AddInflections" => each(session, |_, g, _| {
            g.contours.iter_mut().for_each(|c| {
                crate::geometry::add_inflections(c);
            });
            Ok(())
        }),
        "RoundToInt" => each(session, |_, g, _| {
            crate::ops::round(g);
            Ok(())
        }),
        "RoundToCluster" => {
            let (within, max) = (n(arg(0), 0.1), n(arg(1), 0.5));
            each(session, move |_, g, _| {
                crate::geometry::cluster(&mut g.contours, within, max);
                Ok(())
            })
        }
        "Autotrace" | "AutoTrace" => each(session, |_, g, q| {
            if let Some(img) = &g.image {
                g.contours.extend(crate::autotrace::trace(img, q)?);
            }
            Ok(())
        }),
        "CorrectDirection" => each(session, |_, g, q| {
            crate::ops::correct_direction(g, q);
            Ok(())
        }),
        "MakeLine" => each(session, |_, g, _| {
            // Every curve becomes a line between its ends (the whole glyph is selected).
            g.contours.iter_mut().for_each(|c| {
                c.points.retain(|p| p.on_curve());
                c.points.iter_mut().filter(|p| p.typ != crate::outline::PointType::Move).for_each(|p| p.typ = crate::outline::PointType::Line);
            });
            Ok(())
        }),

        // ---- lookups, on the feature code ----
        "GetLookups" => {
            let gpos = arg(0).map(s).unwrap_or_default().eq_ignore_ascii_case("GPOS");
            let font = &session.font()?.font;
            let names = font.lookups.iter().filter(|l| l.is_gpos() == gpos).map(|l| l.name.clone()).chain(crate::lookups::fea_lookups(&font.features, gpos));
            Ok(Value::Arr(names.map(Value::Str).collect()))
        }
        "GetLookupSubtables" => {
            let lookup = arg(0).map(s).unwrap_or_default();
            let font = &session.font()?.font;
            let lk = font.lookups.iter().find(|l| l.name == lookup).ok_or_else(|| format!("no lookup named {lookup}"))?;
            Ok(Value::Arr(lk.subtables.iter().map(|t| Value::Str(t.name.clone())).collect()))
        }
        "GetLookupOfSubtable" => {
            let sub = arg(0).map(s).unwrap_or_default();
            let font = &session.font()?.font;
            let (l, _) = crate::lookups::find_subtable(&font.lookups, &sub).ok_or_else(|| format!("no subtable named {sub}"))?;
            Ok(Value::Str(font.lookups[l].name.clone()))
        }
        "GetSubtableOfAnchorClass" => {
            let class = arg(0).map(s).unwrap_or_default();
            let font = &session.font()?.font;
            let (l, t) = crate::lookups::anchor_subtable(&font.lookups, &class).ok_or_else(|| format!("no anchor class named {class}"))?;
            Ok(Value::Str(font.lookups[l].subtables[t].name.clone()))
        }
        "GetLookupInfo" => {
            let lookup = arg(0).map(s).unwrap_or_default();
            let font = &session.font()?.font;
            let lk = font.lookups.iter().find(|l| l.name == lookup).ok_or_else(|| format!("no lookup named {lookup}"))?;
            let fsl = lk.features.iter().map(|(t, sc)| Value::Arr(vec![Value::Str(t.clone()), Value::Arr(sc.iter().map(|(s, ls)| Value::Arr(vec![Value::Str(s.clone()), Value::Arr(ls.iter().cloned().map(Value::Str).collect())])).collect())])).collect();
            Ok(Value::Arr(vec![Value::Str(lk.kind.clone()), Value::Arr(lk.flags.iter().cloned().map(Value::Str).collect()), Value::Arr(fsl)]))
        }
        "AddLookup" => {
            let (lookup, kind) = (arg(0).map(s).unwrap_or_default(), arg(1).map(s).unwrap_or_default());
            if !crate::lookups::KINDS.contains(&kind.as_str()) {
                return Err(format!("unknown lookup type {kind}"));
            }
            let flags = lookup_flags(arg(2));
            let features = fsl_arg(arg(3));
            let after = arg(4).map(s);
            let open = session.font()?;
            if open.font.lookups.iter().any(|l| l.name == lookup) {
                return Err(format!("a lookup named {lookup} already exists"));
            }
            let at = after.and_then(|a| open.font.lookups.iter().position(|l| l.name == a)).map_or(open.font.lookups.len(), |i| i + 1);
            open.font.lookups.insert(at, crate::lookups::Lookup { name: lookup, kind, flags, features, ..Default::default() });
            crate::lookups::sync(&mut open.font);
            open.changed = true;
            Ok(Value::Void)
        }
        "AddLookupSubtable" => {
            let (lookup, sub, after) = (arg(0).map(s).unwrap_or_default(), arg(1).map(s).unwrap_or_default(), arg(2).map(s));
            let open = session.font()?;
            if crate::lookups::find_subtable(&open.font.lookups, &sub).is_some() {
                return Err(format!("a subtable named {sub} already exists"));
            }
            let lk = open.font.lookups.iter_mut().find(|l| l.name == lookup).ok_or_else(|| format!("no lookup named {lookup}"))?;
            let at = after.and_then(|a| lk.subtables.iter().position(|t| t.name == a)).map_or(lk.subtables.len(), |i| i + 1);
            lk.subtables.insert(at, crate::lookups::Subtable { name: sub, ..Default::default() });
            open.changed = true;
            Ok(Value::Void)
        }
        "RemoveLookupSubtable" => {
            let sub = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            let (l, t) = crate::lookups::find_subtable(&open.font.lookups, &sub).ok_or_else(|| format!("no subtable named {sub}"))?;
            open.font.lookups[l].subtables.remove(t);
            crate::lookups::sync(&mut open.font);
            Ok(Value::Void)
        }
        "MergeLookupSubtables" => {
            let (into, from) = (arg(0).map(s).unwrap_or_default(), arg(1).map(s).unwrap_or_default());
            let open = session.font()?;
            let ls = &mut open.font.lookups;
            let (fl, ft) = crate::lookups::find_subtable(ls, &from).ok_or_else(|| format!("no subtable named {from}"))?;
            let (il, _) = crate::lookups::find_subtable(ls, &into).ok_or_else(|| format!("no subtable named {into}"))?;
            if fl != il {
                return Err("the subtables are in different lookups".into());
            }
            let moved = ls[fl].subtables.remove(ft);
            let (_, it) = crate::lookups::find_subtable(ls, &into).unwrap();
            ls[il].subtables[it].rules.extend(moved.rules);
            ls[il].subtables[it].anchor_classes.extend(moved.anchor_classes);
            crate::lookups::sync(&mut open.font);
            Ok(Value::Void)
        }
        "MergeLookups" => {
            let (into, from) = (arg(0).map(s).unwrap_or_default(), arg(1).map(s).unwrap_or_default());
            let open = session.font()?;
            let ls = &mut open.font.lookups;
            let j = ls.iter().position(|l| l.name == from).ok_or_else(|| format!("no lookup named {from}"))?;
            let i = ls.iter().position(|l| l.name == into).ok_or_else(|| format!("no lookup named {into}"))?;
            if ls[i].kind != ls[j].kind {
                return Err("the lookups have different types".into());
            }
            let moved = ls.remove(j);
            let i = ls.iter().position(|l| l.name == into).unwrap();
            ls[i].subtables.extend(moved.subtables);
            crate::lookups::sync(&mut open.font);
            Ok(Value::Void)
        }
        "SetFeatureList" => {
            let lookup = arg(0).map(s).unwrap_or_default();
            let features = fsl_arg(arg(1));
            let open = session.font()?;
            open.font.lookups.iter_mut().find(|l| l.name == lookup).ok_or_else(|| format!("no lookup named {lookup}"))?.features = features;
            crate::lookups::sync(&mut open.font);
            Ok(Value::Void)
        }
        "LookupStoreLigatureInAfm" => {
            let (lookup, store) = (arg(0).map(s).unwrap_or_default(), n(arg(1), 0.0) != 0.0);
            let open = session.font()?;
            open.font.lookups.iter_mut().find(|l| l.name == lookup).ok_or_else(|| format!("no lookup named {lookup}"))?.store_in_afm = store;
            Ok(Value::Void)
        }
        "AddAnchorClass" => {
            let (class, sub) = (arg(0).map(s).unwrap_or_default(), arg(1).map(s).unwrap_or_default());
            let open = session.font()?;
            let (l, t) = crate::lookups::find_subtable(&open.font.lookups, &sub).ok_or_else(|| format!("no subtable named {sub}"))?;
            open.font.lookups[l].subtables[t].anchor_classes.push(class);
            Ok(Value::Void)
        }
        "RemoveAnchorClass" => {
            let class = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            open.font.lookups.iter_mut().flat_map(|l| l.subtables.iter_mut()).for_each(|t| t.anchor_classes.retain(|a| *a != class));
            open.font.glyphs.iter_mut().for_each(|g| g.anchors.retain(|a| a.name.trim_start_matches('_') != class));
            Ok(Value::Void)
        }
        "AddSizeFeature" => {
            // Design size in points, then optionally the range, style id and menu names.
            let open = session.font()?;
            let v = plist::Value::Array(a.iter().map(|x| match x {
                Value::Arr(names) => plist::Value::Array(names.iter().map(|e| match e {
                    Value::Arr(p) => plist::Value::Array(p.iter().map(|q| match q {
                        Value::Str(t) => plist::Value::String(t.clone()),
                        other => plist::Value::Integer(other.as_i64().unwrap_or(0).into()),
                    }).collect()),
                    other => plist::Value::String(other.text()),
                }).collect()),
                other => plist::Value::Real(other.as_f64().unwrap_or(0.0)),
            }).collect());
            open.font.extra.lib.insert(format!("{}size_feature", crate::ufo::ATTR_PREFIX), v);
            crate::lookups::sync(&mut open.font);
            Ok(Value::Void)
        }
        "AddATT" => Err("This scripting function no longer works, replaced by AddPosSub.".into()),
        "DefaultATT" => Err("This scripting function no longer works.".into()),
        "RemoveATT" => Err("This scripting function no longer works. Try RemoveLookupSubtable or RemovePosSub.".into()),
        "CheckForAnchorClass" => {
            let class = arg(0).map(s).unwrap_or_default();
            let font = &session.font()?.font;
            Ok(Value::Int((crate::lookups::anchor_subtable(&font.lookups, &class).is_some() || font.glyphs.iter().any(|g| g.anchors.iter().any(|a| a.name.trim_start_matches('_') == class))) as i64))
        }
        "RemoveLookup" => {
            let lookup = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            let before = open.font.lookups.len();
            open.font.lookups.retain(|l| l.name != lookup);
            if open.font.lookups.len() == before {
                let fea = &open.font.features;
                match (fea.find(&format!("lookup {lookup} {{")), fea.find(&format!("}} {lookup};"))) {
                    (Some(start), Some(end)) => {
                        let end = end + lookup.len() + 3;
                        open.font.features = format!("{}{}", &fea[..start], &fea[end.min(fea.len())..]);
                    }
                    _ => return Err(format!("no lookup named {lookup}")),
                }
            }
            crate::lookups::sync(&mut open.font);
            Ok(Value::Void)
        }
        "AddPosSub" => {
            let sub = arg(0).map(s).unwrap_or_default();
            let (open, i) = one(session)?;
            let me = open.font.glyphs[i].name.clone();
            let (l, t) = crate::lookups::find_subtable(&open.font.lookups, &sub).ok_or_else(|| format!("no subtable named {sub}"))?;
            let names = |k: usize| -> Vec<String> { a.iter().skip(k).flat_map(|v| s(v).split_whitespace().map(str::to_string).collect::<Vec<_>>()).collect() };
            let nums = |k: usize| -> [i32; 4] { [0, 1, 2, 3].map(|j| a.get(k + j).and_then(Value::as_f64).unwrap_or(0.0) as i32) };
            use crate::lookups::Rule;
            let rule = match open.font.lookups[l].kind.as_str() {
                "gsub_single" => Rule::Single { glyph: me, by: names(1).into_iter().next().ok_or("a replacement glyph is needed")? },
                "gsub_multiple" => Rule::Multiple { glyph: me, by: names(1) },
                "gsub_alternate" => Rule::Alternate { glyph: me, alternates: names(1) },
                "gsub_ligature" => Rule::Ligature { glyph: me, parts: names(1) },
                "gpos_single" => Rule::Position { glyph: me, value: nums(1) },
                "gpos_pair" => Rule::Pair { glyph: me, other: arg(1).map(s).unwrap_or_default(), first: nums(2), second: nums(6) },
                other => return Err(format!("{other} lookups do not take glyph entries")),
            };
            open.font.lookups[l].subtables[t].rules.push(rule);
            crate::lookups::sync(&mut open.font);
            open.changed = true;
            Ok(Value::Void)
        }
        "RemovePosSub" => {
            let sub = arg(0).map(s).unwrap_or_default();
            let (open, i) = one(session)?;
            let me = open.font.glyphs[i].name.clone();
            open.font.lookups.iter_mut().flat_map(|l| l.subtables.iter_mut()).filter(|t| sub == "*" || t.name == sub).for_each(|t| t.rules.retain(|r| r.glyph() != me));
            crate::lookups::sync(&mut open.font);
            Ok(Value::Void)
        }
        "GetPosSub" => {
            use crate::lookups::Rule;
            let sub = arg(0).map(s).unwrap_or_default();
            let (open, i) = one(session)?;
            let me = open.font.glyphs[i].name.clone();
            let out = open
                .font
                .lookups
                .iter()
                .flat_map(|l| l.subtables.iter())
                .filter(|t| sub == "*" || t.name == sub)
                .flat_map(|t| t.rules.iter().filter(|r| r.glyph() == me).map(move |r| (t.name.clone(), r)))
                .map(|(name, r)| {
                    let mut v = vec![Value::Str(name)];
                    let strs = |x: &[String]| x.iter().cloned().map(Value::Str).collect::<Vec<_>>();
                    match r {
                        Rule::Single { by, .. } => v.extend([Value::Str("Substitution".into()), Value::Str(by.clone())]),
                        Rule::Multiple { by, .. } => v.extend(std::iter::once(Value::Str("MultSubs".into())).chain(strs(by))),
                        Rule::Alternate { alternates, .. } => v.extend(std::iter::once(Value::Str("AltSubs".into())).chain(strs(alternates))),
                        Rule::Ligature { parts, .. } => v.extend(std::iter::once(Value::Str("Ligature".into())).chain(strs(parts))),
                        Rule::Position { value, .. } => v.extend(std::iter::once(Value::Str("Position".into())).chain(value.iter().map(|x| Value::Int(*x as i64)))),
                        Rule::Pair { other, first, second, .. } => v.extend([Value::Str("Pair".into()), Value::Str(other.clone())].into_iter().chain(first.iter().chain(second).map(|x| Value::Int(*x as i64)))),
                    }
                    Value::Arr(v)
                })
                .collect();
            Ok(Value::Arr(out))
        }
        "AddAnchorPoint" => {
            let (class, kind, x, y) = (arg(0).map(s).unwrap_or_default(), arg(1).map(s).unwrap_or_default(), n(arg(2), 0.0) as f32, n(arg(3), 0.0) as f32);
            let (open, i) = one(session)?;
            open.font.glyphs[i].anchors.push(crate::font::Anchor { name: if kind == "mark" { format!("_{class}") } else { class }, x, y });
            open.changed = true;
            Ok(Value::Void)
        }
        "GetAnchorPoints" => {
            let (open, i) = one(session)?;
            Ok(Value::Arr(open.font.glyphs[i].anchors.iter().map(|a| Value::Arr(vec![Value::Str(a.name.trim_start_matches('_').to_string()), Value::Str(if a.name.starts_with('_') { "mark" } else { "base" }.into()), Value::Real(a.x as f64), Value::Real(a.y as f64)])).collect()))
        }

        // ---- composites ----
        "BuildComposit" | "BuildComposite" | "BuildAccented" | "AddAccent" => {
            let open = session.font()?;
            let snapshot = open.font.clone();
            for i in selected(open) {
                let gname = open.font.glyphs[i].name.clone();
                let built = if name == "BuildAccented" { crate::ops::build_accented(&snapshot, &gname) } else { crate::ops::build_composite(&snapshot, &gname) };
                if let Some(b) = built {
                    let g = &mut open.font.glyphs[i];
                    (g.contours, g.components, g.advance, g.edited) = (b.contours, b.components, b.advance, true);
                }
            }
            open.changed = true;
            Ok(Value::Void)
        }
        "BuildDuplicate" => {
            // A glyph whose character is a canonical duplicate of another
            // (Ohm of Omega, Angstrom of Aring) becomes a reference to it.
            let open = session.font()?;
            let snapshot = open.font.clone();
            let nfd = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd();
            for i in selected(open) {
                let Some(c) = snapshot.glyphs[i].unicode() else { continue };
                let decomposed = nfd.normalize(&c.to_string()).into_owned();
                let recomposed = icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(&decomposed).into_owned();
                let mut chars = recomposed.chars();
                let (Some(d), None) = (chars.next(), chars.next()) else { continue };
                if d == c {
                    continue;
                }
                if let Some(j) = snapshot.index_of_char(d) {
                    let g = &mut open.font.glyphs[i];
                    g.contours.clear();
                    g.components = vec![crate::font::Component { base: snapshot.glyphs[j].name.clone(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }];
                    g.advance = snapshot.glyphs[j].advance;
                    g.edited = true;
                }
            }
            open.changed = true;
            Ok(Value::Void)
        }
        "ReplaceWithReference" => {
            // Glyphs whose outlines equal another's become references to it.
            let open = session.font()?;
            let snapshot = open.font.clone();
            open.font.glyphs.iter_mut().enumerate().for_each(|(i, g)| {
                if g.contours.is_empty() {
                    return;
                }
                if let Some(j) = snapshot.glyphs.iter().position(|o| o.contours == g.contours && o.name != g.name) {
                    if j < i {
                        g.contours.clear();
                        g.components = vec![crate::font::Component { base: snapshot.glyphs[j].name.clone(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }];
                    }
                }
            });
            Ok(Value::Void)
        }
        "InterpolateFonts" => {
            let t = n(arg(0), 50.0) as f32 / 100.0;
            let other = crate::open(arg(1).map(s).ok_or("InterpolateFonts needs a file")?).map_err(|e| e.to_string())?;
            let (made, _) = crate::compare::interpolate(&session.font()?.font, &other, t);
            let len = made.glyphs.len();
            session.fonts.push(Open { font: made, selected: vec![false; len], changed: true, vars: Default::default(), mm_normal: None });
            session.current = Some(session.fonts.len() - 1);
            Ok(Value::Void)
        }
        "MergeFonts" => {
            let other = crate::open(arg(0).map(s).ok_or("MergeFonts needs a file")?).map_err(|e| e.to_string())?;
            let open = session.font()?;
            open.font.merge_from(&other);
            open.selected.resize(open.font.glyphs.len(), false);
            open.changed = true;
            Ok(Value::Void)
        }

        // ---- hints and instructions ----
        "AutoHint" | "SubstitutionPoints" | "AutoCounter" | "bSubstitutionPoints" | "bAutoCounter" => {
            let open = session.font()?;
            let upm = open.font.info.units_per_em;
            for i in selected(open) {
                let outline = open.font.outline(i);
                open.font.glyphs[i].stems = crate::pshints::autohint(&outline, upm);
            }
            Ok(Value::Void)
        }
        "DontAutoHint" | "bDontAutoHint" | "ClearGlyphCounterMasks" | "SetGlyphCounterMask" | "ReplaceGlyphCounterMasks" | "ClearCharCounterMasks" | "SetCharCounterMask" | "ReplaceCharCounterMasks" => {
            // Hint settings FontForge keeps per glyph, in the glyph lib.
            let key = |k: &str| format!("{}{k}", crate::ufo::ATTR_PREFIX);
            let args: Vec<plist::Value> = a.iter().map(|v| match v {
                Value::Arr(x) => plist::Value::Array(x.iter().map(|y| plist::Value::Integer(y.as_i64().unwrap_or(0).into())).collect()),
                other => plist::Value::Integer(other.as_i64().unwrap_or(0).into()),
            }).collect();
            let name = name.to_string();
            each(session, move |_, g, _| {
                match name.as_str() {
                    "DontAutoHint" | "bDontAutoHint" => drop(g.lib.insert(key("manualHints"), plist::Value::Boolean(true))),
                    n if n.starts_with("Clear") => drop(g.lib.remove(&key("counterMasks"))),
                    n if n.starts_with("Replace") => drop(g.lib.insert(key("counterMasks"), plist::Value::Array(args.clone()))),
                    _ => {
                        // SetGlyphCounterMask(index, hint numbers...)
                        let mut masks = g.lib.get(&key("counterMasks")).and_then(plist::Value::as_array).cloned().unwrap_or_default();
                        let at = args.first().and_then(plist::Value::as_signed_integer).unwrap_or(0).max(0) as usize;
                        masks.resize(masks.len().max(at + 1), plist::Value::Array(Vec::new()));
                        masks[at] = plist::Value::Array(args[1..].to_vec());
                        g.lib.insert(key("counterMasks"), plist::Value::Array(masks));
                    }
                }
                Ok(())
            })
        }
        "AddHHint" | "AddVHint" | "AddDHint" => {
            let (at, w) = (n(arg(0), 0.0) as f32, n(arg(1), 0.0) as f32);
            let horizontal = name == "AddHHint";
            each(session, move |_, g, _| {
                g.stems.add(horizontal, at, w);
                Ok(())
            })
        }
        "ClearHints" => each(session, |_, g, _| {
            g.stems = Default::default();
            Ok(())
        }),
        "ClearPrivateEntry" | "ChangePrivateEntry" | "HasPrivateEntry" | "GetPrivateEntry" | "PrivateGuess" => {
            let key = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            let mut info = open.font.info.clone();
            let list = |v: &[f32]| format!("[{}]", v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" "));
            let field: Option<&mut Vec<f32>> = match key.as_str() {
                "BlueValues" => Some(&mut info.ps.blue_values),
                "OtherBlues" => Some(&mut info.ps.other_blues),
                "StemSnapH" | "StdHW" => Some(&mut info.ps.stem_snap_h),
                "StemSnapV" | "StdVW" => Some(&mut info.ps.stem_snap_v),
                _ => None,
            };
            let out = match (name, field) {
                ("GetPrivateEntry", Some(v)) => Value::Str(list(v)),
                ("HasPrivateEntry", Some(v)) => Value::Int(!v.is_empty() as i64),
                ("ClearPrivateEntry", Some(v)) => {
                    v.clear();
                    Value::Void
                }
                ("ChangePrivateEntry", Some(v)) => {
                    *v = crate::pshints::parse_list(&arg(1).map(s).unwrap_or_default())?;
                    Value::Void
                }
                ("PrivateGuess", _) => {
                    info.ps = crate::pshints::measure(&open.font);
                    Value::Void
                }
                ("GetPrivateEntry", None) => Value::Str(String::new()),
                ("HasPrivateEntry", None) => Value::Int(0),
                _ => Value::Void,
            };
            open.font.set_info(info);
            Ok(out)
        }
        "AutoInstr" => {
            let open = session.font()?;
            let (programs, _) = crate::autohint::autohint(&mut open.font)?;
            open.font.programs = Some(programs);
            Ok(Value::Void)
        }
        "AddInstrs" => {
            let code = crate::hinting::assemble(&arg(2).map(s).unwrap_or_default())?;
            let replace = n(arg(1), 0.0) != 0.0;
            each(session, move |_, g, _| {
                let mut c = if replace { Vec::new() } else { g.instructions.clone().unwrap_or_default() };
                c.extend(&code);
                g.instructions = Some(c);
                Ok(())
            })
        }
        "ClearInstrs" => each(session, |_, g, _| {
            g.instructions = Some(Vec::new());
            Ok(())
        }),
        "FindOrAddCvtIndex" | "GetCvtAt" | "ReplaceCvtAt" | "PrivateToCvt" | "ClearTable" => {
            let open = session.font()?;
            let programs = open.font.programs.get_or_insert_with(Default::default);
            match name {
                "FindOrAddCvtIndex" => {
                    let v = n(arg(0), 0.0) as i16;
                    let at = programs.cvt.iter().position(|x| *x == v).unwrap_or_else(|| {
                        programs.cvt.push(v);
                        programs.cvt.len() - 1
                    });
                    Ok(Value::Int(at as i64))
                }
                "GetCvtAt" => Ok(Value::Int(programs.cvt.get(n(arg(0), 0.0) as usize).copied().unwrap_or(0) as i64)),
                "ReplaceCvtAt" => {
                    let k = n(arg(0), 0.0) as usize;
                    if k < programs.cvt.len() {
                        programs.cvt[k] = n(arg(1), 0.0) as i16;
                    }
                    Ok(Value::Void)
                }
                "ClearTable" => {
                    match arg(0).map(s).as_deref() {
                        Some("fpgm") => programs.fpgm.clear(),
                        Some("prep") => programs.prep.clear(),
                        Some("cvt ") | Some("cvt") => programs.cvt.clear(),
                        _ => {}
                    }
                    Ok(Value::Void)
                }
                _ => {
                    let stems: Vec<i16> = open.font.info.ps.stem_snap_h.iter().chain(&open.font.info.ps.stem_snap_v).map(|v| *v as i16).collect();
                    let programs = open.font.programs.get_or_insert_with(Default::default);
                    stems.into_iter().for_each(|v| {
                        if !programs.cvt.contains(&v) {
                            programs.cvt.push(v);
                        }
                    });
                    Ok(Value::Void)
                }
            }
        }

        // ---- metrics and kerning ----
        "SelectBitmap" => {
            let size = n(arg(0), -1.0) as i64;
            session.globals.insert("_bitmap".into(), Value::Int(size));
            Ok(Value::Void)
        }
        "SetWidth" | "SetVWidth" | "SetLBearing" | "SetRBearing" => {
            let (v, rel) = (n(arg(0), 0.0) as f32, n(arg(1), 0.0) != 0.0);
            each(session, move |f, g, _| {
                let idx = f.index_of(&g.name).unwrap_or(0);
                let b = f.bounds(idx);
                match name {
                    "SetWidth" => g.advance = if rel { g.advance + v } else { v },
                    "SetVWidth" => g.height = Some(if rel { g.height.unwrap_or(0.0) + v } else { v }),
                    "SetLBearing" => {
                        let lsb = b.map_or(0.0, |b| b.0);
                        let d = if rel { v } else { v - lsb };
                        crate::ops::transform(g, [1.0, 0.0, 0.0, 1.0, d, 0.0]);
                        g.advance += d;
                    }
                    _ => {
                        let rsb = b.map_or(0.0, |b| g.advance - b.2);
                        g.advance += if rel { v } else { v - rsb };
                    }
                }
                Ok(())
            })
        }
        "CenterInWidth" => each(session, |f, g, _| {
            if let Some(b) = f.index_of(&g.name).and_then(|i| f.bounds(i)) {
                let d = (g.advance - (b.2 - b.0)) / 2.0 - b.0;
                crate::ops::transform(g, [1.0, 0.0, 0.0, 1.0, d, 0.0]);
            }
            Ok(())
        }),
        // bAutoWidth: AutoWidth(separation[, min[, max]]), FontForge's
        // AutoWidth2 with a maximum of twice the separation by default.
        "AutoWidth" => {
            if a.is_empty() || a.len() > 3 {
                return Err("Wrong number of arguments".into());
            }
            let int = |v: Option<&Value>| match v {
                Some(Value::Int(i)) => Ok(*i as i32),
                _ => Err("Bad argument type in AutoWidth".to_string()),
            };
            let sep = int(arg(0))?;
            let min = if a.len() > 1 { int(arg(1))? } else { 10 };
            let max = if a.len() > 2 { int(arg(2))? } else { 2 * sep };
            let open = session.font()?;
            let sel = open.selected.clone();
            crate::autowidth::auto_width2(&mut open.font, &sel, sep, min, max, 0, 1, None);
            open.changed = true;
            Ok(Value::Void)
        }
        // bAutoKern: AutoKern(spacing, threshold, subtable[, kernfile]),
        // FontForge's AutoKernScript.
        "AutoKern" => {
            if a.len() == 2 {
                return Err("This scripting function now needs the name of a lookup-subtable too.".into());
            }
            if a.len() != 3 && a.len() != 4 {
                return Err("Wrong number of arguments".into());
            }
            let (Some(Value::Int(spacing)), Some(Value::Int(threshold)), Some(Value::Str(sub))) = (arg(0), arg(1), arg(2)) else { return Err("Bad argument type".into()) };
            let kernfile = match arg(3) {
                None => None,
                Some(Value::Str(f)) => Some(f.clone()),
                Some(_) => return Err("Bad argument type".into()),
            };
            let open = session.font()?;
            let (l, t) = crate::lookups::find_subtable(&open.font.lookups, sub).ok_or_else(|| format!("Unknown lookup subtable: {sub}"))?;
            let sel = open.selected.clone();
            if !crate::autowidth::auto_kern_script(&mut open.font, &sel, *spacing as i32, *threshold as i32, l, t, kernfile.as_deref()) {
                return Err("No characters selected.".into());
            }
            open.changed = true;
            Ok(Value::Void)
        }
        "SetKern" | "SetVKern" => {
            let (other, v) = (arg(0).cloned().unwrap_or(Value::Void), n(arg(1), 0.0) as f32);
            let (open, i) = one(session)?;
            let left = open.font.glyphs[i].name.clone();
            let right = glyph_index(&open.font, &other).map(|j| open.font.glyphs[j].name.clone()).ok_or("no such glyph")?;
            let k = if name == "SetKern" { &mut open.font.kerning } else { &mut open.font.vkerning };
            k.set(&left, &right, (v != 0.0).then_some(v));
            open.changed = true;
            Ok(Value::Void)
        }
        "RemoveAllKerns" => {
            session.font()?.font.kerning = Default::default();
            Ok(Value::Void)
        }
        "RemoveAllVKerns" => {
            session.font()?.font.vkerning = Default::default();
            Ok(Value::Void)
        }
        "VKernFromHKern" => {
            let open = session.font()?;
            open.font.vkerning = crate::lookups::vkern_from_hkern(&open.font);
            Ok(Value::Void)
        }

        // ---- Multiple Master and CID ----
        "MMInstanceNames" | "MMAxisNames" | "MMAxisBounds" | "MMWeightedName" | "MMChangeInstance" | "MMChangeWeight" | "MMBlendToNewFont" => {
            let open = session.font()?;
            // While a master is being edited, the MM set lives on the normal font.
            let normal: &mut Font = match &mut open.mm_normal {
                Some((n, _)) => n,
                None => &mut open.font,
            };
            let mm = normal.mm.as_mut().ok_or("Not a multiple master font")?;
            match name {
                "MMInstanceNames" => Ok(Value::Arr(mm.masters.iter().map(|m| Value::Str(m.info.postscript_name.clone())).collect())),
                "MMAxisNames" => Ok(Value::Arr(mm.family.axes.iter().map(|a| Value::Str(a.name.clone())).collect())),
                "MMAxisBounds" => {
                    let axis = n(arg(0), 0.0) as i64;
                    if axis < 0 || axis as usize >= mm.family.axes.len() {
                        return Err("Axis out of range".into());
                    }
                    let (lo, def, hi) = mm.axis_bounds(axis as usize);
                    Ok(Value::Arr([lo, def, hi].iter().map(|v| Value::Int((*v as f64 * 65536.0).round() as i64)).collect()))
                }
                "MMWeightedName" => Ok(Value::Str(normal.info.postscript_name.clone())),
                "MMChangeInstance" => {
                    let target = match arg(0) {
                        Some(Value::Str(t)) if *t == normal.info.postscript_name => -1,
                        Some(Value::Str(t)) => mm.masters.iter().position(|m| m.info.postscript_name == *t).ok_or_else(|| format!("No instance named {t}"))? as i64,
                        other => n(other, -1.0) as i64,
                    };
                    if target >= mm.masters.len() as i64 {
                        return Err("Mutilple Master instance index out of bounds".into());
                    }
                    // Put back the master being edited, then take out the new one.
                    if let Some((back, at)) = open.mm_normal.take() {
                        let edited = std::mem::replace(&mut open.font, *back);
                        open.font.mm.as_mut().unwrap().masters[at] = edited;
                    }
                    if target >= 0 {
                        let master = open.font.mm.as_ref().unwrap().masters[target as usize].clone();
                        let normal = std::mem::replace(&mut open.font, master);
                        open.mm_normal = Some((Box::new(normal), target as usize));
                    }
                    open.selected = vec![false; open.font.glyphs.len()];
                    Ok(Value::Void)
                }
                _ => {
                    let design: Vec<f32> = match arg(0) {
                        Some(Value::Arr(v)) => v.iter().map(|x| match x {
                            Value::Int(i) => *i as f32 / 65536.0,
                            other => other.as_f64().unwrap_or(0.0) as f32,
                        }).collect(),
                        _ => return Err("Bad argument type".into()),
                    };
                    let glyphs = mm.reblend(&design)?;
                    let blended = normal.glyphs.len() == glyphs.len();
                    if name == "MMBlendToNewFont" {
                        let mut made = normal.clone();
                        made.glyphs = glyphs;
                        made.mm = None;
                        made.reindex();
                        let len = made.glyphs.len();
                        session.fonts.push(Open { font: made, selected: vec![false; len], changed: true, vars: Default::default(), mm_normal: None });
                        session.current = Some(session.fonts.len() - 1);
                    } else if blended {
                        normal.glyphs = glyphs;
                        normal.reindex();
                        open.changed = true;
                    }
                    Ok(Value::Void)
                }
            }
        }
        "ConvertToCID" | "ConvertByCMap" => {
            let (registry, ordering, supplement) = (arg(0).map(s).unwrap_or_else(|| "Adobe".into()), arg(1).map(s).unwrap_or_else(|| "Identity".into()), n(arg(2), 0.0) as i32);
            let open = session.font()?;
            open.font.cid = Some(crate::font::Cid { registry, ordering, supplement, fds: vec![open.font.info.postscript_name.clone()] });
            let names: Vec<String> = open.font.glyphs.iter().map(|g| g.name.clone()).collect();
            names.iter().enumerate().for_each(|(k, n)| {
                let new = if k == 0 { ".notdef".to_string() } else { format!("cid{k:05}") };
                let _ = open.font.rename_glyph(n, &new);
            });
            Ok(Value::Void)
        }
        "CIDChangeSubFont" => {
            let sub = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            let cid = open.font.cid.as_ref().ok_or("not a CID-keyed font")?;
            let i = cid.fds.iter().position(|f| *f == sub).ok_or_else(|| format!("no subfont named {sub}"))?;
            open.vars.insert("@cidsubfont".into(), Value::Int(i as i64));
            Ok(Value::Void)
        }
        "CIDFlatten" | "CIDFlattenByCMap" => {
            session.font()?.font.cid = None;
            Ok(Value::Void)
        }

        // ---- questions about glyphs and fonts ----
        "CharCnt" => Ok(Value::Int(session.font()?.font.glyphs.len() as i64)),
        "InFont" => {
            let open = session.font()?;
            Ok(Value::Int(arg(0).and_then(|v| glyph_index(&open.font, v)).is_some() as i64))
        }
        "DrawsSomething" | "WorthOutputting" => {
            let open = session.font()?;
            let i = match arg(0) {
                Some(v) => glyph_index(&open.font, v),
                None => selected(open).first().copied(),
            };
            Ok(Value::Int(i.is_some_and(|i| {
                let g = &open.font.glyphs[i];
                !g.contours.is_empty() || !g.components.is_empty() || name == "WorthOutputting" && g.advance != 0.0
            }) as i64))
        }
        "CharInfo" | "GlyphInfo" => {
            let what = arg(0).map(s).unwrap_or_default();
            let (open, i) = one(session)?;
            let g = &open.font.glyphs[i];
            let b = open.font.bounds(i).unwrap_or_default();
            Ok(match what.as_str() {
                "Name" => info_glyph(g),
                "Unicode" => Value::Int(g.unicode().map_or(-1, |c| c as i64)),
                "Encoding" | "GlyphIndex" => Value::Int(i as i64),
                "Width" => Value::Int(g.advance.round() as i64),
                "VWidth" => Value::Int(g.height.unwrap_or(0.0).round() as i64),
                "LBearing" => Value::Int(b.0.round() as i64),
                "RBearing" => Value::Int((g.advance - b.2).round() as i64),
                "BBox" => Value::Arr([b.0, b.1, b.2, b.3].iter().map(|v| Value::Real(*v as f64)).collect()),
                "Changed" => Value::Int(g.edited as i64),
                "PointCount" => Value::Int(g.point_count() as i64),
                "LayerCount" => Value::Int(2 + g.layers.len() as i64),
                "Color" => Value::Int(g.mark.is_some() as i64),
                "RefCount" | "ReferenceCount" => Value::Int(g.components.len() as i64),
                "References" => Value::Arr(g.components.iter().map(|c| Value::Str(c.base.clone())).collect()),
                "Kern" => Value::Int(arg(1).and_then(|o| glyph_index(&open.font, o)).map_or(0.0, |j| open.font.kerning.value(&g.name, &open.font.glyphs[j].name)).round() as i64),
                "VKern" => Value::Int(arg(1).and_then(|o| glyph_index(&open.font, o)).map_or(0.0, |j| open.font.vkerning.value(&g.name, &open.font.glyphs[j].name)).round() as i64),
                "Class" => {
                    let cat = open.font.extra.lib.get("public.openTypeCategories").and_then(|v| v.as_dictionary()).and_then(|d| d.get(&g.name)).and_then(|v| v.as_string()).map(str::to_string);
                    Value::Str(match cat.as_deref() {
                        Some("unassigned") => "none",
                        Some("base") => "base",
                        Some("ligature") => "ligature",
                        Some("mark") => "mark",
                        Some("component") => "component",
                        _ => "automatic",
                    }.into())
                }
                "Comment" => Value::Str(g.lib.get(&format!("{}comment", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_string()).unwrap_or_default().to_string()),
                "XProfile" | "YProfile" => Value::Arr(Vec::new()),
                other => return Err(format!("CharInfo does not know {other}")),
            })
        }
        "CompareGlyphs" => {
            // The selected glyphs against the clipboard: 0 when they match.
            let clip = session.clipboard.clone();
            let open = session.font()?;
            let differ = selected(open).iter().zip(&clip).any(|(&i, c)| open.font.glyphs[i].contours != c.contours);
            Ok(Value::Int(differ as i64))
        }
        "CompareFonts" => {
            let other = crate::open(arg(0).map(s).ok_or("CompareFonts needs a file")?).map_err(|e| e.to_string())?;
            let problems = crate::compare::compare(&session.font()?.font, &other);
            let out = arg(1).map(s);
            let text: String = problems.iter().map(|p| format!("{p:?}\n")).collect();
            if let Some(file) = out.filter(|f| !f.is_empty() && f != "-") {
                std::fs::write(file, &text).map_err(|e| e.to_string())?;
            } else if session.echo {
                print!("{text}");
            }
            Ok(Value::Int(problems.len() as i64))
        }
        "Validate" => {
            let font = &session.font()?.font;
            Ok(Value::Int(crate::problems::check(font).len() as i64))
        }
        "DebugCrashFontForge" => Err("crash requested".into()),
        "Integer" | "mark" | "base" | "ligature" | "basemark" | "entry" | "exit" | "baselig" => Ok(Value::Str(name.to_string())),
        other => Err(format!("{other} is not a FontForge function")),
    }
}

/// Mirrored characters for ToMirror.
/// The Unicode Bidi_Mirroring_Glyph of a character, else the character.
fn mirror(c: char) -> char {
    icu_properties::CodePointMapData::<icu_properties::props::BidiMirroringGlyph>::new().get(c).mirroring_glyph.unwrap_or(c)
}


/// maxp limits by SetMaxpValue's names, as indices into `Programs::limits`.
fn maxp_index(name: &str) -> Option<usize> {
    ["Zones", "TwilightPntCnt", "StorageCnt", "FDEFs", "IDEFs", "MaxStackDepth"].iter().position(|n| n.eq_ignore_ascii_case(name))
}

/// SetOS2Value's names: model fields, or fontinfo keys for the rest.
const OS2_INFO: [(&str, &str); 13] = [
    ("Width", "openTypeOS2WidthClass"),
    ("VendorID", "openTypeOS2VendorID"),
    ("SubXSize", "openTypeOS2SubscriptXSize"),
    ("SubYSize", "openTypeOS2SubscriptYSize"),
    ("SubXOffset", "openTypeOS2SubscriptXOffset"),
    ("SubYOffset", "openTypeOS2SubscriptYOffset"),
    ("SupXSize", "openTypeOS2SuperscriptXSize"),
    ("SupYSize", "openTypeOS2SuperscriptYSize"),
    ("SupXOffset", "openTypeOS2SuperscriptXOffset"),
    ("SupYOffset", "openTypeOS2SuperscriptYOffset"),
    ("StrikeOutSize", "openTypeOS2StrikeoutSize"),
    ("StrikeOutPos", "openTypeOS2StrikeoutPosition"),
    ("FSType", "openTypeOS2Type"),
];

fn set_os2(font: &mut Font, name: &str, v: Value) -> Result<(), String> {
    let x = v.as_f64().unwrap_or(0.0) as f32;
    let mut info = font.info.clone();
    match name.to_ascii_lowercase().as_str() {
        "weight" => info.weight_class = x,
        "winascent" => info.win_ascent = x,
        "windescent" => info.win_descent = x,
        "typoascent" => info.typo_ascender = x,
        "typodescent" => info.typo_descender = x,
        "typolinegap" => info.typo_line_gap = x,
        "hheadascent" => info.hhea_ascender = x,
        "hheaddescent" => info.hhea_descender = x,
        "hheadlinegap" => info.hhea_line_gap = x,
        "vheadlinegap" => info.vhea = Some({
            let mut h = info.vhea.unwrap_or([info.units_per_em / 2.0, -info.units_per_em / 2.0, 0.0]);
            h[2] = x;
            h
        }),
        "capheight" => info.cap_height = x,
        "xheight" => info.x_height = x,
        "usetypometrics" => info.use_typo_metrics = x != 0.0,
        // Fontworks keeps absolute values; offsets were applied when read.
        n if n.ends_with("isoffset") => {}
        "ibmfamily" => {
            let c = x as i64;
            crate::fontinfo::set(font, "openTypeOS2FamilyClass", Some(plist::Value::Array(vec![plist::Value::Integer((c >> 8).into()), plist::Value::Integer((c & 255).into())])));
        }
        "panose" => {
            let Value::Arr(p) = v else { return Err("Panose needs an array".into()) };
            crate::fontinfo::set(font, "openTypeOS2Panose", Some(plist::Value::Array(p.iter().map(|x| plist::Value::Integer(x.as_i64().unwrap_or(0).into())).collect())));
        }
        n => {
            let (_, key) = OS2_INFO.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).ok_or_else(|| format!("unknown OS/2 value {name}"))?;
            let value = match (*key, &v) {
                ("openTypeOS2VendorID", Value::Str(t)) => plist::Value::String(t.chars().take(4).collect()),
                ("openTypeOS2Type", _) => plist::Value::Array((0..16).filter(|b| (x as i64) >> b & 1 == 1).map(|b| plist::Value::Integer(b.into())).collect()),
                _ => plist::Value::Integer((x.round() as i64).into()),
            };
            crate::fontinfo::set(font, key, Some(value));
            return Ok(());
        }
    }
    font.set_info(info);
    Ok(())
}

fn get_os2(font: &Font, name: &str) -> R {
    let i = &font.info;
    let num = |v: f32| Value::Int(v.round() as i64);
    Ok(match name.to_ascii_lowercase().as_str() {
        "weight" => num(i.weight_class),
        "winascent" => num(i.win_ascent),
        "windescent" => num(i.win_descent),
        "typoascent" => num(i.typo_ascender),
        "typodescent" => num(i.typo_descender),
        "typolinegap" => num(i.typo_line_gap),
        "hheadascent" => num(i.hhea_ascender),
        "hheaddescent" => num(i.hhea_descender),
        "hheadlinegap" => num(i.hhea_line_gap),
        "vheadlinegap" => num(i.vhea.map_or(0.0, |v| v[2])),
        "capheight" => num(i.cap_height),
        "xheight" => num(i.x_height),
        "usetypometrics" => Value::Int(i.use_typo_metrics as i64),
        n if n.ends_with("isoffset") => Value::Int(0),
        "ibmfamily" => match crate::fontinfo::get(font, "openTypeOS2FamilyClass") {
            Some(plist::Value::Array(v)) => Value::Int(v.first().and_then(plist::Value::as_signed_integer).unwrap_or(0) << 8 | v.get(1).and_then(plist::Value::as_signed_integer).unwrap_or(0)),
            _ => Value::Int(0),
        },
        "panose" => match crate::fontinfo::get(font, "openTypeOS2Panose") {
            Some(plist::Value::Array(v)) => Value::Arr(v.iter().map(|x| Value::Int(x.as_signed_integer().unwrap_or(0))).collect()),
            _ => Value::Arr(vec![Value::Int(0); 10]),
        },
        n => {
            let (_, key) = OS2_INFO.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).ok_or_else(|| format!("unknown OS/2 value {name}"))?;
            match crate::fontinfo::get(font, key) {
                Some(plist::Value::String(t)) => Value::Str(t),
                Some(plist::Value::Array(bits)) => Value::Int(bits.iter().filter_map(plist::Value::as_signed_integer).fold(0, |a, b| a | 1 << b)),
                Some(v) => Value::Int(v.as_signed_integer().unwrap_or(0)),
                None => Value::Int(if *key == "openTypeOS2Type" { 8 } else if *key == "openTypeOS2WidthClass" { 5 } else { 0 }),
            }
        }
    })
}

/// AddLookup's flags: FontForge's bits (1 right to left, 2 ignore bases,
/// 4 ignore ligatures, 8 ignore marks) or an array of flag names.
fn lookup_flags(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Arr(a)) => a.iter().map(s).collect(),
        Some(Value::Str(t)) if !t.is_empty() => vec![t.clone()],
        Some(x) => {
            let bits = x.as_i64().unwrap_or(0);
            crate::lookups::FLAGS.iter().enumerate().filter(|(i, _)| bits >> i & 1 == 1).map(|(_, f)| f.to_string()).collect()
        }
        None => Vec::new(),
    }
}

/// A feature-script-language array: [[tag, [[script, [langs]]...]]...].
fn fsl_arg(v: Option<&Value>) -> Vec<(String, Vec<(String, Vec<String>)>)> {
    let Some(Value::Arr(fs)) = v else { return Vec::new() };
    fs.iter()
        .filter_map(|f| {
            let Value::Arr(f) = f else { return None };
            let scripts = match f.get(1) {
                Some(Value::Arr(sc)) => sc
                    .iter()
                    .filter_map(|x| {
                        let Value::Arr(x) = x else { return None };
                        let langs = match x.get(1) {
                            Some(Value::Arr(l)) => l.iter().map(s).collect(),
                            Some(other) => vec![s(other)],
                            None => vec!["dflt".to_string()],
                        };
                        Some((s(x.first()?), langs))
                    })
                    .collect(),
                _ => Vec::new(),
            };
            Some((s(f.first()?), scripts))
        })
        .collect()
}
