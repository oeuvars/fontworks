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
    crate::order2::is_quadratic_font(font)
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
        open.font.glyphs[i].mark_changed();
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
        // One entry per encoding slot, as FontForge's fv->selected.
        "selection" => {
            let slots = crate::encoding::encoding_slots(&open.font);
            let count = crate::encoding::enc_count(&open.font);
            let mut v = vec![Value::Int(0); count as usize];
            slots.iter().zip(&open.selected).filter(|(_, b)| **b).for_each(|(e, _)| v[*e as usize] = Value::Int(1));
            Value::Arr(v)
        }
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
        "italicangle" => info.italic_angle = v.as_f64().unwrap_or(0.0) as f64,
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

/// bDoSelect: arguments in pairs select ranges of encoding slots (or one
/// at a time with `by_ranges` off); an array sets the whole selection.
/// Names, integers (slots) and 0uXXXX code points are taken as
/// ParseCharIdent takes them. The count selected, or -1/-2 for a failure
/// after or before any, when errors are not raised.
fn select(session: &mut Session, args: &[Value], value: bool, clear: bool, by_ranges: bool, signal: bool) -> R {
    let open = session.font()?;
    // FontForge selects an encoding slot whether or not a glyph is there;
    // here the glyph is made for an encoded character with none yet, as
    // FontForge makes it once the slot is used (SFMakeChar).
    for v in args {
        let c = match v {
            Value::Unicode(u) => char::from_u32(*u as u32),
            Value::Str(n) if open.font.index_of(n).is_none() => crate::agl::unicode(n).or_else(|| {
                let mut ch = n.chars();
                match (ch.next(), ch.next()) {
                    (Some(c), None) => Some(c),
                    _ => None,
                }
            }),
            _ => None,
        };
        let Some(c) = c.filter(|c| open.font.index_of_char(*c).is_none()) else { continue };
        let enc = crate::encoding::encoding_name(&open.font);
        let encoded = enc.to_lowercase().starts_with("unicode") || crate::encoding::code_page(&enc).is_some_and(|(_, e)| e.chars().contains(&c));
        if !encoded {
            continue;
        }
        let name = crate::encoding::name_for(c, crate::encoding::Names::Friendly);
        let em = open.font.info.units_per_em;
        if let Ok(i) = open.font.add_glyph(&name, Some(c), em) {
            open.font.glyphs[i].lib.insert(format!("{}widthset", crate::ufo::ATTR_PREFIX), plist::Value::Boolean(false));
            open.selected.resize(open.font.glyphs.len(), false);
        }
    }
    let slots = crate::encoding::encoding_slots(&open.font);
    let enc_count = crate::encoding::enc_count(&open.font);
    if clear {
        open.selected.iter_mut().for_each(|b| *b = false);
    }
    if let [Value::Arr(items)] = args {
        let mut any = 0;
        for (i, v) in items.iter().enumerate().take(enc_count as usize) {
            let Value::Int(n) = v else {
                return if signal { Err("Bad type within selection array".into()) } else { Ok(Value::Int(if any > 0 { -1 } else { -2 })) };
            };
            slots.iter().enumerate().filter(|(_, e)| **e == i as i64).for_each(|(g, _)| open.selected[g] = *n != 0);
            any += 1;
        }
        return Ok(Value::Int(any));
    }
    let ident = |v: &Value| -> Result<i64, String> {
        let slot = match v {
            Value::Int(n) => *n,
            Value::Unicode(u) => char::from_u32(*u as u32).and_then(|c| open.font.index_of_char(c)).map_or(-1, |g| slots[g]),
            // A name, or a one-character string for that character (UniFromName).
            Value::Str(n) => open.font.index_of(n).or_else(|| {
                let mut ch = n.chars();
                match (ch.next(), ch.next()) {
                    (Some(c), None) => open.font.index_of_char(c),
                    _ => None,
                }
            }).map_or(-1, |g| slots[g]),
            _ => return Err("Bad type for argument".into()),
        };
        if slot < 0 || slot >= enc_count {
            let name = match v {
                Value::Int(n) => n.to_string(),
                Value::Unicode(u) => format!("U+{u:04X}"),
                other => s(other),
            };
            return Err(format!("{}: {name}", if slot == -1 { "Character not found" } else { "Character is not in font" }));
        }
        Ok(slot)
    };
    let mut any = 0i64;
    let step = if by_ranges { 2 } else { 1 };
    let mut k = 0;
    while k < args.len() {
        let bottom = ident(&args[k]);
        let top = if by_ranges && k + 1 < args.len() { ident(&args[k + 1]) } else { bottom.clone() };
        let (bottom, top) = match (bottom, top) {
            (Ok(b), Ok(t)) => (b.min(t), b.max(t)),
            (Err(e), _) | (_, Err(e)) => return if signal { Err(e) } else { Ok(Value::Int(if any > 0 { -1 } else { -2 })) },
        };
        slots.iter().enumerate().filter(|(_, e)| (bottom..=top).contains(*e)).for_each(|(g, _)| open.selected[g] = value);
        any += top - bottom + 1;
        k += step;
    }
    Ok(Value::Int(any))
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
            // PrintVal on each argument, with nothing between them.
            let line = a.iter().map(s).collect::<Vec<_>>().join("");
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
            let font = Font::ff_new();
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
            let pfed = crate::pfed::Flags { no_fftm: has(0x8000), comments: has(0x20), colors: has(0x40), lookups: has(0x800000), guides: has(0x1000000), background: has(0x2000000), layers: has(0x2000000) };
            let open = session.font()?;
            crate::generate::prepare(&mut open.font, path);
            crate::generate::generate_all(&open.font, path, &sizes, &pfed, &metrics)?;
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
            open.font.glyphs[i].mark_changed();
            open.changed = true;
            Ok(Value::Void)
        }
        "Export" => {
            // bExport: Export(format[, pixelsize[, flags]]); the format is
            // a file name pattern ("%n_%f.xbm") or just its extension.
            if a.is_empty() || a.len() > 3 {
                return Err("Wrong number of arguments".into());
            }
            let Value::Str(spec) = &a[0] else { return Err("Bad type for argument".into()) };
            if a.get(1).is_some_and(|v| !matches!(v, Value::Int(_))) || a.get(2).is_some_and(|v| !matches!(v, Value::Int(_))) {
                return Err("Bad type for argument".into());
            }
            let (pattern, ext) = match spec.rfind('.') {
                Some(p) => (spec.clone(), spec[p + 1..].to_string()),
                None => (format!("%n_%f.{}", spec.chars().take(4).collect::<String>()), spec.clone()),
            };
            let format = ["eps", "fig", "svg", "glif", "pdf", "plate", "xbm", "bmp", "png"].iter().position(|f| f.eq_ignore_ascii_case(&ext)).ok_or("Bad format (first arg must be eps/fig/xbm/bmp/png)")?;
            if format >= 4 && a.len() < 2 {
                return Err("Wrong number of arguments".into());
            }
            let size = match a.get(1) {
                Some(Value::Int(v)) => *v,
                _ => 0,
            };
            let open = session.font()?;
            let strike = if format > 4 {
                // The C's test: a 1-bit strike of that size, or (as it is
                // written) a strike of another size with that depth.
                let found = open.font.strikes.keys().copied().find(|p| *p as i64 == size || (*p as i64 != size & 0xffff && (size >> 16) == 1));
                Some(found.ok_or("No bitmap font matches the specified size")?)
            } else {
                None
            };
            let slot_key = format!("{}slot", crate::ufo::ATTR_PREFIX);
            for i in selected(open) {
                if !open.font.worth_outputting(i) {
                    continue;
                }
                let font = &open.font;
                let slot = font.glyphs[i].lib.get(&slot_key).and_then(plist::Value::as_signed_integer).unwrap_or(i as i64);
                let file = crate::cvexport::export_name(&pattern, font, i, slot);
                let fore = crate::cvexport::Layer::Fore;
                let good = match format {
                    0 => std::fs::write(&file, crate::cvexport::eps(font, i, fore, true)).is_ok(),
                    1 => std::fs::write(&file, crate::cvexport::fig(font, i)).is_ok(),
                    2 => std::fs::write(&file, crate::svgexport::export(font, i)).is_ok(),
                    3 => std::fs::write(&file, crate::cvexport::glif(font, i, fore, 3)).is_ok(),
                    4 => std::fs::write(&file, crate::cvexport::pdf(font, i, fore)).is_ok(),
                    5 => return Err("Plate export is not available".into()),
                    _ => match strike.and_then(|p| font.strikes.get(&p)).and_then(|st| st.get(&font.glyphs[i].name)) {
                        Some(b) => {
                            let fmt = [crate::cvexport::ImageFormat::Xbm, crate::cvexport::ImageFormat::Bmp, crate::cvexport::ImageFormat::Png][format - 6];
                            crate::cvexport::export_bitmap(&file, &crate::splinefill::BdfChar::from_bitmap(b), 1, fmt)
                        }
                        None => true,
                    },
                };
                if !good {
                    eprintln!("Save Failed");
                }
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
            let (dx, dy) = (n(arg(0), 0.0) as f64, n(arg(1), 0.0) as f64);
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
                g.mark_changed();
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
                        ng.mark_changed();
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
            let fudge = n(arg(0), 0.0).max(0.01) as f64;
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
            crate::ops::unlink_refs(f, g, None);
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
        "Select" => select(session, &a, true, true, true, true).map(|_| Value::Void),
        "SelectSingletons" => select(session, &a, true, true, false, true).map(|_| Value::Void),
        "SelectMore" | "SelectMoreSingletons" | "SelectFewer" | "SelectFewerSingletons" => {
            if a.is_empty() {
                return Err(format!("{} needs at least one argument", if name.starts_with("SelectMore") { "SelectMore" } else { "SelectFewer" }));
            }
            select(session, &a, name.starts_with("SelectMore"), false, !name.ends_with("Singletons"), true).map(|_| Value::Void)
        }
        "SelectIf" | "SelectSingletonsIf" => select(session, &a, true, true, name == "SelectIf", false),
        "SelectMoreIf" | "SelectMoreSingletonsIf" => {
            if a.is_empty() {
                return Err("SelectMore needs at least one argument".into());
            }
            select(session, &a, true, false, name == "SelectMoreIf", false)
        }
        "SelectAllInstancesOf" => {
            let open = session.font()?;
            open.selected.iter_mut().for_each(|b| *b = false);
            for v in &a {
                match v {
                    Value::Unicode(u) => open.font.glyphs.iter().enumerate().filter(|(_, g)| g.unicodes.iter().any(|c| *c as i64 == *u as i64)).map(|(i, _)| i).collect::<Vec<_>>().into_iter().for_each(|i| open.selected[i] = true),
                    Value::Str(n) => open.font.glyphs.iter().enumerate().filter(|(_, g)| g.name == *n).map(|(i, _)| i).collect::<Vec<_>>().into_iter().for_each(|i| open.selected[i] = true),
                    _ => return Err("Bad type for argument".into()),
                }
            }
            Ok(Value::Void)
        }
        "SelectChanged" | "SelectHintingNeeded" | "SelectWorthOutputting" | "SelectGlyphsSplines" | "SelectGlyphsReferences" | "SelectGlyphsBoth" | "SelectByColor" | "SelectByColour" => {
            let merge = n(arg(1), 0.0);
            let color = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            open.font.glyphs.iter().enumerate().for_each(|(i, g)| {
                let hit = match name {
                    "SelectChanged" => g.edited,
                    "SelectHintingNeeded" => g.stems.is_empty() && !g.contours.is_empty(),
                    "SelectWorthOutputting" => open.font.worth_outputting(i),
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
            info.italic_angle = f(arg(0))? as f64;
            open.font.set_info(info);
            Ok(Value::Void)
        }
        "SetMacStyle" | "SetPanose" | "SetUniqueID" | "SetGasp" | "SetTeXParams" | "SetMaxpValue" | "SetOS2Value" | "SetFontOrder" | "SetFontHasVerticalMetrics" => {
            let open = session.font()?;
            let int = |v: i64| plist::Value::Integer(v.into());
            match name {
                "SetOS2Value" => set_os2(&mut open.font, &arg(0).map(s).unwrap_or_default(), arg(1).cloned().unwrap_or(Value::Int(0)))?,
                // bSetPanose: SFDefaultOS2Info, then the digits.
                "SetPanose" => {
                    let mut p = crate::pfminfo::effective(&open.font, &crate::pfminfo::state(&open.font));
                    match arg(0) {
                        Some(Value::Arr(v)) if v.len() == 10 => v.iter().enumerate().for_each(|(k, x)| p.panose[k] = x.as_i64().unwrap_or(0) as i8),
                        Some(Value::Arr(_)) => return Err("Wrong size of array".into()),
                        _ => {
                            let k = n(arg(0), 0.0) as i64;
                            if !(0..10).contains(&k) {
                                return Err("Bad argument value must be between [0,9]".into());
                            }
                            p.panose[k as usize] = n(arg(1), 0.0) as i8;
                        }
                    }
                    (p.pfmset, p.panose_set) = (true, true);
                    crate::pfminfo::store(&mut open.font, &p);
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
                    // SetFontOrder: converts every layer when the order differs.
                    let order2 = n(arg(0), 3.0) == 2.0;
                    if quadratic(&open.font) != order2 {
                        crate::order2::convert_font(&mut open.font, order2);
                    }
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
            let b = (0..font.glyphs.len()).filter_map(|i| font.bounds(i)).fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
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
                g.mark = (c >= 0).then(|| format!("{},{},{},1", ((c >> 16) & 255) as f64 / 255.0, ((c >> 8) & 255) as f64 / 255.0, (c & 255) as f64 / 255.0));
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
                        g.mark_changed();
                    }
                    "SetGlyphTeX" => {
                        let g = &mut open.font.glyphs[i];
                        g.lib.insert(attr("texheight"), plist::Value::Integer((n(arg(0), 0.0) as i64).into()));
                        g.lib.insert(attr("texdepth"), plist::Value::Integer((n(arg(1), 0.0) as i64).into()));
                        g.mark_changed();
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
                    (g.contours, g.components, g.advance) = (src.contours, src.components, src.advance);
                    g.mark_changed();
                }
            }
            open.changed = true;
            Ok(Value::Void)
        }
        "BitmapsAvail" | "BitmapsRegen" => {
            // Bitmapper: an array of pixel sizes (depth in the upper 16
            // bits); BitmapsAvail takes a rasterize flag too.
            let avail = name == "BitmapsAvail";
            if a.is_empty() || a.len() > if avail { 2 } else { 1 } {
                return Err("Wrong number of arguments".into());
            }
            let Value::Arr(v) = &a[0] else { return Err("Bad type for argument".into()) };
            let mut sizes = Vec::new();
            for x in v.iter() {
                match x {
                    Value::Int(p) if *p > 2 => sizes.push(if (*p >> 16) == 0 { (*p | 0x10000) as i32 } else { *p as i32 }),
                    _ => return Err("Bad type of array component".into()),
                }
            }
            let rasterize = match a.get(1) {
                None => true,
                Some(Value::Int(r)) => *r != 0,
                Some(_) => return Err("Bad type for argument".into()),
            };
            let open = session.font()?;
            if avail {
                crate::bitmapcontrol::figure_bitmaps(&mut open.font, &sizes, rasterize);
            } else {
                let sel = selected(open);
                crate::bitmapcontrol::regen_bitmaps(&mut open.font, &sizes, &sel).map_err(|e| {
                    eprintln!("{e}");
                    "Bitmap operation failed".to_string()
                })?;
            }
            open.changed = true;
            Ok(Value::Void)
        }

        // ---- transforms and outlines ----
        // The transforms of scripting.cpp, all through FVTransFunc on every
        // layer; otype 1 (no origin given) works about each glyph's centre.
        "Transform" | "HFlip" | "VFlip" | "Rotate" | "Scale" | "Skew" | "Move" => {
            let nums: Vec<f64> = a.iter().map(|v| v.as_f64().ok_or_else(|| format!("Bad argument type in {name}"))).collect::<Result<_, _>>()?;
            let wrong = || Err::<Value, String>("Wrong number of arguments".into());
            let around = |m: [f64; 4], ox: f64, oy: f64| [m[0], m[1], m[2], m[3], ox - (m[0] * ox + m[2] * oy), oy - (m[1] * ox + m[3] * oy)];
            let (t, centre): ([f64; 6], bool) = match (name, nums.len()) {
                ("Transform", 6) => ([nums[0] / 100.0, nums[1] / 100.0, nums[2] / 100.0, nums[3] / 100.0, nums[4] / 100.0, nums[5] / 100.0], false),
                ("HFlip", 0) => ([-1.0, 0.0, 0.0, 1.0, 0.0, 0.0], true),
                ("HFlip", 1) => ([-1.0, 0.0, 0.0, 1.0, 2.0 * nums[0], 0.0], false),
                ("VFlip", 0) => ([1.0, 0.0, 0.0, -1.0, 0.0, 0.0], true),
                ("VFlip", 1) => ([1.0, 0.0, 0.0, -1.0, 0.0, 2.0 * nums[0]], false),
                ("Rotate", 1 | 3) => {
                    let mut ang = nums[0] % 360.0;
                    if ang < 0.0 {
                        ang += 360.0;
                    }
                    let r = ang * std::f64::consts::PI / 180.0;
                    let m = [r.cos(), r.sin(), -r.sin(), r.cos()];
                    if nums.len() == 3 { (around(m, nums[1], nums[2]), false) } else { ([m[0], m[1], m[2], m[3], 0.0, 0.0], true) }
                }
                ("Scale", 1..=4) => {
                    // An even argument count gives both factors.
                    let (xf, yf, at) = if nums.len() % 2 == 0 { (nums[0] / 100.0, nums[1] / 100.0, 2) } else { (nums[0] / 100.0, nums[0] / 100.0, 1) };
                    if nums.len() > at { ([xf, 0.0, 0.0, yf, nums[at] - xf * nums[at], nums[at + 1] - yf * nums[at + 1]], false) } else { ([xf, 0.0, 0.0, yf, 0.0, 0.0], true) }
                }
                ("Skew", 1..=4) => {
                    let mut ang = if nums.len() == 2 || nums.len() == 4 { nums[0] / nums[1] } else { nums[0] } % 360.0;
                    if ang < 0.0 {
                        ang += 360.0;
                    }
                    let m = [1.0, 0.0, (ang * std::f64::consts::PI / 180.0).tan(), 1.0];
                    match nums.len() {
                        3 => (around(m, nums[1], nums[2]), false),
                        4 => (around(m, nums[2], nums[3]), false),
                        _ => ([m[0], m[1], m[2], m[3], 0.0, 0.0], true),
                    }
                }
                ("Move", 2) => ([1.0, 0.0, 0.0, 1.0, nums[0], nums[1]], true),
                _ => return wrong(),
            };
            let open = session.font()?;
            let sel = open.selected.clone();
            crate::fvtrans::trans_font(&mut open.font, &sel, t, centre, crate::fvtrans::Flags { all_layers: true, ..Default::default() });
            open.changed = true;
            Ok(Value::Void)
        }
        "ScaleToEm" => {
            let want = if a.len() >= 2 { n(arg(0), 800.0) + n(arg(1), 200.0) } else { n(arg(0), 1000.0) };
            let open = session.font()?;
            let k = (want / open.font.info.units_per_em as f64) as f64;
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
            // bItalic: its settings live in a static ItalicInfo, so each
            // argument stays for later calls in the same process.
            use crate::splineutil::scstyles::italic::{make_italic, ItalicInfo, SerifType};
            static NATIVE_II: std::sync::Mutex<Option<ItalicInfo>> = std::sync::Mutex::new(None);
            if a.len() > 9 {
                return Err("Wrong number of arguments".into());
            }
            let mut guard = NATIVE_II.lock().unwrap();
            let ii = guard.get_or_insert_with(ItalicInfo::default);
            let num = |v: &Value| match v {
                Value::Int(i) => Some(*i as f64),
                Value::Real(r) => Some(*r),
                _ => None,
            };
            for (k, v) in a.iter().enumerate() {
                let i = k + 1;
                let ok = match i {
                    1 => num(v).map(|x| ii.italic_angle = x).is_some(),
                    2 => num(v).map(|x| ii.xheight_percent = x).is_some(),
                    3 => match v {
                        Value::Int(flags) => {
                            if *flags >= 0 {
                                let b = |m: i64| flags & m != 0;
                                ii.transform_bottom_serifs = b(0x1);
                                ii.transform_top_xh_serifs = b(0x2);
                                ii.transform_top_as_serifs = b(0x4);
                                ii.transform_diagon_serifs = b(0x8);
                                ii.a_from_d = b(0x10);
                                ii.f_long_tail = b(0x20);
                                ii.f_rotate_top = b(0x40);
                                ii.pq_deserif = b(0x80);
                                ii.cyrl_phi = b(0x100);
                                ii.cyrl_i = b(0x200);
                                ii.cyrl_pi = b(0x400);
                                ii.cyrl_te = b(0x800);
                                ii.cyrl_sha = b(0x1000);
                                ii.cyrl_dje = b(0x2000);
                                ii.cyrl_dzhe = b(0x4000);
                            }
                            true
                        }
                        _ => false,
                    },
                    4 => match v {
                        Value::Int(t) => {
                            match t {
                                1 => ii.secondary_serif = SerifType::Flat,
                                2 => ii.secondary_serif = SerifType::SimpleSlant,
                                3 => ii.secondary_serif = SerifType::ComplexSlant,
                                _ => {}
                            }
                            true
                        }
                        _ => false,
                    },
                    5 => num(v)
                        .map(|x| {
                            for q in [&mut ii.lc, &mut ii.uc, &mut ii.neither] {
                                q.lsb = x;
                                q.rsb = x;
                            }
                        })
                        .is_some(),
                    6 => num(v).map(|x| [&mut ii.lc, &mut ii.uc, &mut ii.neither].into_iter().for_each(|q| q.stem = x)).is_some(),
                    7 => num(v).map(|x| [&mut ii.lc, &mut ii.uc, &mut ii.neither].into_iter().for_each(|q| q.counter = x)).is_some(),
                    8 => num(v).map(|x| ii.lc.stem = x).is_some(),
                    9 => num(v).map(|x| ii.lc.counter = x).is_some(),
                    _ => false,
                };
                if !ok {
                    return Err(format!("Bad argument {i} type in Italic"));
                }
            }
            let open = session.font()?;
            let sel = open.selected.clone();
            // References keep the outlines they were made with (see RefSnapshot).
            let snap = crate::splineutil::scstyles::change::reference_snapshot(&open.font);
            crate::splineutil::scstyles::change::with_reference_snapshot(snap, || make_italic(&mut open.font, &sel, ii));
            open.changed = true;
            Ok(Value::Void)
        }
        "ChangeWeight" => {
            // bChangeWeight: FVEmbolden, automatic type and counters,
            // overlap removed, no serif height.
            use crate::splineutil::scstyles::{embolden, CounterType, EmboldenType, LcgZones};
            let d = n(arg(0), 0.0);
            let open = session.font()?;
            let mut zones = LcgZones::new(d, CounterType::Auto, 0.0, 0.9, true);
            zones.init(&open.font, EmboldenType::Auto);
            for i in selected(open) {
                embolden(&mut open.font, i, EmboldenType::Auto, &mut zones);
            }
            open.changed = true;
            Ok(Value::Void)
        }
        "SmallCaps" => {
            // bSmallCaps: FVAddSmallCaps with symbols, the baseline and the
            // cap height mapped.
            use crate::splineutil::scstyles::change::{add_small_caps, small_caps_find_constants, GenericChange, GlyphChangeType, PositionMap};
            if a.len() > 4 {
                return Err("Wrong number of arguments".into());
            }
            let num = |i: usize, v: &Value| match v {
                Value::Real(r) => Ok(*r),
                Value::Int(n) => Ok(*n as f64),
                _ => Err(format!("Bad argument {i} type in SmallCaps")),
            };
            // FontForge tests `u.ival` whatever the type: for a real, the low
            // 32 bits of the double, so 0.5 or 0.75 count as unset.
            let set = |v: &Value| match v {
                Value::Real(r) => r.to_bits() as u32 != 0,
                Value::Int(n) => *n as i32 != 0,
                _ => true,
            };
            let open = session.font()?;
            let mut small = small_caps_find_constants(&mut open.font);
            let mut gc = GenericChange {
                gc: GlyphChangeType::SmallCaps,
                extension_for_letters: "sc".into(),
                extension_for_symbols: "taboldstyle".into(),
                hcounter_scale: 0.66,
                lsb_scale: 0.66,
                rsb_scale: 0.66,
                use_vert_mapping: true,
                do_smallcap_symbols: true,
                v_scale: 0.675,
                dstem_control: true,
                ..Default::default()
            };
            let mut v_scale = 0.66;
            if let Some(v) = a.first() {
                v_scale = num(1, v)?;
            }
            small.vscale = v_scale;
            gc.v_scale = v_scale;
            let mut h_scale = v_scale;
            if let Some(v) = a.get(1).filter(|v| set(v)) {
                h_scale = num(2, v)?;
            }
            (gc.hcounter_scale, gc.lsb_scale, gc.rsb_scale) = (h_scale, h_scale, h_scale);
            let mut stem_w = 0.93;
            if let Some(v) = a.get(2) {
                stem_w = num(3, v)?;
            }
            let mut stem_h = stem_w;
            if let Some(v) = a.get(3).filter(|v| set(v)) {
                stem_h = num(4, v)?;
            }
            gc.stem_height_scale = stem_h;
            gc.stem_width_scale = stem_w;
            small.scheight = small.capheight * small.vscale;
            gc.m = vec![PositionMap { cur_width: -1.0, ..Default::default() }, PositionMap { current: small.capheight, desired: small.scheight, cur_width: 1.0, ..Default::default() }];
            let sel = open.selected.clone();
            add_small_caps(&mut open.font, &sel, &mut gc);
            open.selected.resize(open.font.glyphs.len(), false);
            open.changed = true;
            Ok(Value::Void)
        }
        "MoveReference" | "PositionReference" => {
            let (dx, dy) = (n(arg(0), 0.0) as f64, n(arg(1), 0.0) as f64);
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
            use crate::splineutil::nonlineartrans as nl;
            if quadratic(&session.font()?.font) {
                return Err("Can only be applied to cubic (PostScript) fonts".into());
            }
            let (xe, ye) = nl::parse_pair(&xe, &ye).map_err(|_| "Bad expression".to_string())?;
            each(session, move |f, g, q| {
                nl::trans_glyph(g, q, &xe, &ye, nl::two_layers(f));
                Ok(())
            })
        }
        "ExpandStroke" => {
            use crate::splineutil::splinestroke::{get_convex, ArcLimit, Cap, Join, Rmov, StrokeInfo, StrokeType};
            // Indices as bExpandStroke counts them, the name being 0.
            let argc = a.len() + 1;
            if argc < 2 || (argc > 7 && argc != 11) {
                return Err("Wrong number of arguments".into());
            }
            let num = |i: usize| match &a[i - 1] {
                Value::Int(v) => Ok(*v as f64),
                Value::Real(v) => Ok(*v),
                _ => Err::<f64, String>("Bad argument type".into()),
            };
            let int = |i: usize| match &a[i - 1] {
                Value::Int(v) => Ok(*v),
                _ => Err::<i64, String>("Bad argument type".into()),
            };
            for i in 1..argc {
                num(i)?;
            }
            let join_cap = |si: &mut StrokeInfo, ci: usize, ji: usize| -> Result<(), String> {
                let (ci, ji) = (int(ci)?, int(ji)?);
                const CAPS: [Cap; 5] = [Cap::Butt, Cap::Round, Cap::Square, Cap::Nib, Cap::Inherited];
                const JOINS: [Join; 7] = [Join::Miter, Join::Round, Join::Bevel, Join::Nib, Join::MiterClip, Join::Arcs, Join::Inherited];
                if (0..=4).contains(&ci) {
                    si.cap = CAPS[ci as usize];
                }
                if si.cap == Cap::Square {
                    si.cap = Cap::Butt;
                    si.extendcap = 0.5;
                }
                if (0..=6).contains(&ji) {
                    si.join = JOINS[ji as usize];
                }
                Ok(())
            };
            let flags = |si: &mut StrokeInfo, fi: usize| -> Result<(), String> {
                let f = int(fi)?;
                si.removeinternal = f & 1 != 0;
                si.removeexternal = f & 2 != 0;
                si.rmov = if f & 4 != 0 { Rmov::Contour } else if f & 8 != 0 { Rmov::None } else { Rmov::Layer };
                si.simplify = f & 16 == 0;
                si.extrema = f & 32 == 0;
                si.jlrelative = f & 64 == 0;
                si.ecrelative = f & 128 == 0;
                si.al = if f & 256 != 0 { ArcLimit::Svg2 } else if f & 512 != 0 { ArcLimit::Ratio } else { ArcLimit::Auto };
                Ok(())
            };
            let mut si = StrokeInfo { width: num(if argc == 11 { 2 } else { 1 })?, ..Default::default() };
            si.height = si.width;
            si.stroke_type = StrokeType::Round;
            match argc {
                2 => {
                    si.join = Join::Round;
                    si.cap = Cap::Butt;
                }
                4 => join_cap(&mut si, 2, 3)?,
                6 => {
                    join_cap(&mut si, 2, 3)?;
                    if int(4).ok() != Some(0) {
                        return Err("If 5 arguments are given, the fourth must be zero".into());
                    }
                    flags(&mut si, 5)?;
                }
                5 | 7 => {
                    si.stroke_type = StrokeType::Calligraphic;
                    si.penangle = std::f64::consts::PI * num(2)? / 180.0;
                    si.height = si.width * num(3)? / num(4)?;
                    if argc == 7 {
                        if int(5).ok() != Some(0) {
                            return Err("If 6 arguments are given, the fifth must be zero".into());
                        }
                        flags(&mut si, 6)?;
                    }
                }
                _ => {
                    let i = int(1)?;
                    si.stroke_type = match i {
                        0 => StrokeType::Round,
                        1 => StrokeType::Calligraphic,
                        2 => StrokeType::Nib,
                        _ => return Err("Unrecognized stroke type".into()),
                    };
                    if si.stroke_type == StrokeType::Nib {
                        let slot = int(2)?;
                        si.nib = if slot == 0 { get_convex() } else { None };
                        if si.nib.is_none() {
                            return Err("Convex nib unknown or not defined".into());
                        }
                    } else {
                        si.height = num(3)?;
                    }
                    si.penangle = std::f64::consts::PI * num(4)? / 180.0;
                    let rok = si.stroke_type == StrokeType::Round && (si.width == si.height || si.height == 0.0);
                    let _ = rok;
                    join_cap(&mut si, 5, 6)?;
                    if num(7)? > 0.0 {
                        si.joinlimit = num(7)?;
                    }
                    if num(8)? >= 0.0 {
                        si.extendcap = num(8)?;
                    }
                    if num(9)? > 0.0 {
                        si.accuracy_target = num(9)?;
                    }
                    flags(&mut si, 10)?;
                }
            }
            each(session, move |_, g, q| {
                crate::splineutil::splinestroke::stroke_glyph(g, &si, q);
                Ok(())
            })
        }
        "Inline" => {
            let (w, inset) = (n(arg(0), 0.0), n(arg(1), 0.0));
            each(session, move |_, g, q| {
                crate::splineutil::splinestroke::inline(g, w, inset, q);
                Ok(())
            })
        }
        "Outline" => {
            let w = n(arg(0), 0.0);
            each(session, move |_, g, q| {
                crate::splineutil::splinestroke::outline(g, w, q);
                Ok(())
            })
        }
        "Shadow" | "Wireframe" => {
            // bShadow/bWireframe: Wireframe divides by 360, not 180.
            let wire = name == "Wireframe";
            let angle = n(arg(0), 0.0) * std::f64::consts::PI / if wire { 360.0 } else { 180.0 };
            let (ow, len) = (n(arg(1), 0.0), n(arg(2), 0.0));
            each(session, move |_, g, q| crate::ops::shadow(g, angle, ow, len, wire, q))
        }
        "RemoveOverlap" | "OverlapIntersect" | "FindIntersections" => {
            use crate::splineutil::splineoverlap::{overlap, Overlap};
            let ot = match name {
                "RemoveOverlap" => Overlap::Remove,
                "OverlapIntersect" => Overlap::Intersect,
                _ => Overlap::FindInter,
            };
            each(session, move |_, g, q| {
                overlap(g, ot, q);
                Ok(())
            })
        }
        "CanonicalStart" => each(session, |_, g, q| {
            crate::splineutil::canonical_start(g, q);
            Ok(())
        }),
        "CanonicalContours" => each(session, |_, g, _| {
            crate::splineutil::canonical_contours(g);
            Ok(())
        }),
        "Simplify" => {
            // bSimplify keeps its flags and tangent bound in a static.
            static KEPT: std::sync::Mutex<(i32, f64)> = std::sync::Mutex::new((0, 0.2));
            let em = session.font()?.font.metrics.units_per_em as f64;
            let mut kept = KEPT.lock().unwrap();
            let mut smpl = crate::splineutil::Simplify { flags: kept.0, tan_bounds: kept.1, ..crate::splineutil::Simplify::for_em(em) };
            match a.len() {
                0 => {}
                2..=6 => {
                    let Some(Value::Int(flags)) = arg(0) else { return Err("Bad type for argument".into()) };
                    smpl.flags = *flags as i32;
                    smpl.err = f(arg(1)).map_err(|_| "Bad type for argument".to_string())?;
                    if let Some(v) = arg(2) {
                        smpl.tan_bounds = v.as_f64().ok_or("Bad type for argument")? / 100.0;
                    }
                    if let Some(v) = arg(3) {
                        smpl.linefixup = v.as_f64().ok_or("Bad type for argument")? / 100.0;
                    }
                    if let Some(v) = arg(4) {
                        let Value::Int(d) = v else { return Err("Bad type for argument".into()) };
                        if *d == 0 {
                            return Err("Bad type for argument".into());
                        }
                        smpl.err /= *d as f64;
                    }
                    if let Some(v) = arg(5) {
                        smpl.linelenmax = v.as_f64().unwrap_or(0.0);
                    }
                    *kept = (smpl.flags, smpl.tan_bounds);
                }
                _ => return Err("Wrong number of arguments".into()),
            }
            drop(kept);
            each(session, move |font, g, q| {
                if font.index_of(&g.name).is_some_and(|i| font.worth_outputting(i)) {
                    crate::splineutil::simplify(g, &smpl, Some(em), q);
                }
                Ok(())
            })
        }
        "NearlyHvCps" | "NearlyHvLines" | "NearlyLines" => {
            let lines = name == "NearlyLines";
            if a.len() > if lines { 1 } else { 2 } {
                return Err("Too many arguments".into());
            }
            let mut err = n(arg(0), if lines { 1.0 } else { 0.1 });
            if let Some(v) = arg(1) {
                let Value::Int(d) = v else { return Err("Bad type for argument".into()) };
                err /= *d as f64;
            }
            each(session, move |_, g, q| {
                match name {
                    "NearlyHvCps" => crate::splineutil::nearly_hv_cps(g, err, q),
                    "NearlyHvLines" => crate::splineutil::nearly_hv_lines(g, err, q),
                    _ => drop(crate::splineutil::nearly_lines(g, err, q)),
                }
                Ok(())
            })
        }
        "Balance" | "Harmonize" | "AddInflections" => {
            if !a.is_empty() {
                return Err("Wrong number of arguments".into());
            }
            // _FVElementAction: glyphs worth outputting only.
            each(session, move |font, g, q| {
                if font.index_of(&g.name).is_some_and(|i| font.worth_outputting(i)) {
                    match name {
                        "Balance" => crate::splineutil::balance(g, q),
                        "Harmonize" => crate::splineutil::harmonize(g, q),
                        _ => crate::splineutil::add_inflections(g, q),
                    }
                }
                Ok(())
            })
        }
        "AddExtrema" => {
            let mode = match arg(0) {
                None => crate::splineutil::Extrema::OnlyGood,
                Some(Value::Int(0)) => crate::splineutil::Extrema::OnlyGood,
                Some(Value::Int(_)) => crate::splineutil::Extrema::All,
                Some(_) => return Err("Bad type for argument".into()),
            };
            if a.len() > 1 {
                return Err("Wrong number of arguments".into());
            }
            each(session, move |font, g, q| {
                if font.index_of(&g.name).is_some_and(|i| font.worth_outputting(i)) {
                    crate::splineutil::add_extrema(g, mode, font.metrics.units_per_em as f64, q);
                }
                Ok(())
            })
        }
        "RoundToInt" => {
            if a.len() > 1 {
                return Err("Wrong number of arguments".into());
            }
            let factor = match arg(0) {
                None => 1.0,
                Some(v) => v.as_f64().ok_or("Bad type for argument")?,
            };
            each(session, move |_, g, q| {
                crate::splineutil::round_glyph(g, factor, q);
                Ok(())
            })
        }
        "RoundToCluster" => {
            if a.len() > 2 {
                return Err("Wrong number of arguments".into());
            }
            let within = n(arg(0), 0.1);
            let max = match (arg(0), arg(1)) {
                (_, Some(m)) => m.as_f64().ok_or("Bad type for argument")? * within,
                (Some(_), None) => 4.0 * within,
                _ => 0.5,
            };
            each(session, move |_, g, q| {
                crate::splineutil::cluster(g, true, within, max, q);
                Ok(())
            })
        }
        "Autotrace" | "AutoTrace" => each(session, |_, g, q| {
            if let Some(img) = &g.image {
                g.contours.extend(crate::autotrace::trace(img, q)?);
            }
            Ok(())
        }),
        "CorrectDirection" => each(session, |f, g, q| {
            crate::ops::ff_correct_direction_unlinking(f, g, q);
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
            let (class, kind, x, y) = (arg(0).map(s).unwrap_or_default(), arg(1).map(s).unwrap_or_default(), n(arg(2), 0.0) as f64, n(arg(3), 0.0) as f64);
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
        "BuildComposit" | "BuildComposite" | "BuildAccented" => {
            // FVBuildAccent over the selected glyphs, in encoding order
            // (BuildAccented only where an accent goes on).
            let open = session.font()?;
            let slots = crate::encoding::encoding_slots(&open.font);
            let mut sel: Vec<(i64, Option<usize>, i64, String)> = selected(open).into_iter().map(|i| (slots[i], Some(i), -1, String::new())).collect();
            sel.sort_by_key(|s| s.0);
            let mut cache = crate::splineutil::fvcomposite::RefCache::of(&open.font);
            crate::splineutil::fvcomposite::build_accent(&mut open.font, &sel, name == "BuildAccented", &mut cache);
            open.changed = true;
            Ok(Value::Void)
        }
        "AddAccent" => {
            // bAppendAccent: SCAppendAccent on the selected glyph.
            if !(1..=2).contains(&a.len()) {
                return Err("Wrong number of arguments".into());
            }
            let (glyph_name, uni) = match arg(0) {
                Some(Value::Str(n)) => (Some(n.clone()), -1),
                Some(Value::Int(i)) => (None, *i as i64),
                Some(Value::Unicode(u)) => (None, *u as i64),
                _ => return Err("Bad argument type".into()),
            };
            let pos = match arg(1) {
                None => u32::MAX,
                Some(Value::Int(p)) => *p as u32,
                _ => return Err("Bad argument type".into()),
            };
            let (open, i) = one(session)?;
            let mut cache = crate::splineutil::fvcomposite::RefCache::of(&open.font);
            match crate::splineutil::fvcomposite::append_accent(&mut open.font, i, glyph_name.as_deref(), uni, pos, &mut cache) {
                Err(1) => return Err("No base character reference found".into()),
                Err(_) => return Err("Could not find that accent".into()),
                Ok(()) => {}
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
                    g.mark_changed();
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
            let t = n(arg(0), 50.0) as f64 / 100.0;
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
        "AutoHint" => {
            // FVAutoHint: the selected glyphs worth outputting.
            let open = session.font()?;
            let mut sel = vec![false; open.font.glyphs.len()];
            selected(open).into_iter().for_each(|i| sel[i] = true);
            crate::splinesave::autohint_selected(&mut open.font, &sel);
            Ok(Value::Void)
        }
        "SubstitutionPoints" | "AutoCounter" | "bSubstitutionPoints" | "bAutoCounter" => {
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
            let (at, w) = (n(arg(0), 0.0) as f64, n(arg(1), 0.0) as f64);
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
        // The Private dictionary, entry by entry (psdict).
        "ClearPrivateEntry" | "ChangePrivateEntry" | "HasPrivateEntry" | "GetPrivateEntry" | "PrivateGuess" => {
            let key = arg(0).map(s).unwrap_or_default();
            let open = session.font()?;
            let current = crate::psdict::entries(&open.font).into_iter().find(|(k, _)| *k == key).map(|(_, v)| v);
            Ok(match name {
                "GetPrivateEntry" => Value::Str(current.unwrap_or_default()),
                "HasPrivateEntry" => Value::Int(current.is_some() as i64),
                "ClearPrivateEntry" => {
                    crate::psdict::remove(&mut open.font, &key);
                    Value::Void
                }
                "ChangePrivateEntry" => {
                    crate::psdict::change(&mut open.font, &key, &arg(1).map(s).unwrap_or_default());
                    Value::Void
                }
                _ => {
                    let m = crate::pshints::measure(&open.font);
                    let list = |v: &[f64]| format!("[{}]", v.iter().map(|x| super::format_g(*x as f64)).collect::<Vec<_>>().join(" "));
                    let value = match key.as_str() {
                        "BlueValues" => list(&m.blue_values),
                        "OtherBlues" => list(&m.other_blues),
                        "StemSnapH" => list(&m.stem_snap_h),
                        "StemSnapV" => list(&m.stem_snap_v),
                        "StdHW" => list(&m.stem_snap_h[..m.stem_snap_h.len().min(1)]),
                        "StdVW" => list(&m.stem_snap_v[..m.stem_snap_v.len().min(1)]),
                        _ => return Ok(Value::Void),
                    };
                    crate::psdict::change(&mut open.font, &key, &value);
                    Value::Void
                }
            })
        }
        "AutoInstr" => {
            // FVAutoInstr: the selected glyphs worth outputting.
            let open = session.font()?;
            let mut sel = vec![false; open.font.glyphs.len()];
            selected(open).into_iter().for_each(|i| sel[i] = true);
            let all = !sel.is_empty() && sel.iter().all(|b| *b);
            crate::splinesave::auto_instr_selected(&mut open.font, &sel, all);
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
            let (v, rel) = (n(arg(0), 0.0) as f64, n(arg(1), 0.0) != 0.0);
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
            let (other, v) = (arg(0).cloned().unwrap_or(Value::Void), n(arg(1), 0.0) as f64);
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
                    let design: Vec<f64> = match arg(0) {
                        Some(Value::Arr(v)) => v.iter().map(|x| match x {
                            Value::Int(i) => *i as f64 / 65536.0,
                            other => other.as_f64().unwrap_or(0.0) as f64,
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
            if a.len() > 1 {
                return Err("Wrong number of arguments".into());
            }
            let open = session.font()?;
            // An integer is an encoding slot; a name or code point finds its glyph.
            let i = match arg(0) {
                Some(Value::Int(e)) => crate::encoding::encoding_slots(&open.font).iter().position(|s| s == e),
                Some(v @ (Value::Str(_) | Value::Unicode(_))) => glyph_index(&open.font, v),
                Some(_) => return Err("Bad type of argument".into()),
                // An empty slot selected is not worth outputting.
                None => selected(open).first().copied(),
            };
            Ok(Value::Int(i.is_some_and(|i| if name == "WorthOutputting" { open.font.worth_outputting(i) } else { open.font.draws_something(i) }) as i64))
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
                "PointCount" => Value::Int(if g.components.is_empty() { crate::order2::tt_point_count(&open.font, g) } else { g.point_count() } as i64),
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

/// SetOS2Value's and GetOS2Value's names over pfminfo fields (scripting.cpp).
const OS2_FIELDS: [(&str, &str); 25] = [
    ("Weight", "weight"),
    ("Width", "width"),
    ("StyleMap", "stylemap"),
    ("FSType", "fstype"),
    ("IBMFamily", "os2_family_class"),
    ("WinAscent", "os2_winascent"),
    ("WinDescent", "os2_windescent"),
    ("typoAscent", "os2_typoascent"),
    ("typoDescent", "os2_typodescent"),
    ("typoLineGap", "os2_typolinegap"),
    ("hheadAscent", "hhead_ascent"),
    ("hheadDescent", "hhead_descent"),
    ("LineGap", "linegap"),
    ("HHeadLineGap", "linegap"),
    ("VLineGap", "vlinegap"),
    ("VHeadLineGap", "vlinegap"),
    ("SubXSize", "os2_subxsize"),
    ("SubYSize", "os2_subysize"),
    ("SubXOffset", "os2_subxoff"),
    ("SubYOffset", "os2_subyoff"),
    ("supXSize", "os2_supxsize"),
    ("supYSize", "os2_supysize"),
    ("supXOffset", "os2_supxoff"),
    ("supYOffset", "os2_supyoff"),
    ("StrikeOutSize", "os2_strikeysize"),
];

/// The rest of the 16-bit fields, and the offset flags.
const OS2_MORE: [(&str, &str); 3] = [("StrikeOutPos", "os2_strikeypos"), ("CapHeight", "os2_capheight"), ("XHeight", "os2_xheight")];
const OS2_FLAGS: [(&str, &str); 6] = [
    ("WinAscentIsOffset", "winascent_add"),
    ("WinDescentIsOffset", "windescent_add"),
    ("typoAscentIsOffset", "typoascent_add"),
    ("typoDescentIsOffset", "typodescent_add"),
    ("hheadAscentIsOffset", "hheadascent_add"),
    ("hheadDescentIsOffset", "hheaddescent_add"),
];

fn os2_field(name: &str) -> Option<&'static str> {
    OS2_FIELDS.iter().chain(&OS2_MORE).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, f)| *f)
}

/// bSetOS2Value: FontForge's defaults filled in first (SFDefaultOS2Info),
/// then the raw field set, and the pfminfo marked set.
fn set_os2(font: &mut Font, name: &str, v: Value) -> Result<(), String> {
    let mut p = crate::pfminfo::effective(font, &crate::pfminfo::state(font));
    let int = || v.as_i64().ok_or_else(|| "Bad argument type".to_string());
    if let Some(field) = os2_field(name) {
        let x = int()?;
        if field == "stylemap" && !(0..0x400).contains(&x) {
            return Err("StyleMap value should be a positive value less than 0x400".into());
        }
        *p.int_mut(field).unwrap() = x as i16;
        // setss16: the sub- and superscript and strikeout sizes, and the
        // cap and x heights, mark the sub/super values set.
        if field.starts_with("os2_sub") || field.starts_with("os2_sup") || field.starts_with("os2_strike") || field == "os2_capheight" || field == "os2_xheight" {
            p.subsuper_set = true;
        }
    } else if let Some((_, field)) = OS2_FLAGS.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
        *p.flag_mut(field).unwrap() = int()? & 1 == 1;
    } else if name.eq_ignore_ascii_case("VendorID") {
        let Value::Str(t) = &v else { return Err("Bad argument type".into()) };
        if t.len() > 4 {
            return Err("VendorID string limited to 4 (ASCII) characters".into());
        }
        p.os2_vendor = *b"    ";
        t.bytes().enumerate().for_each(|(k, b)| p.os2_vendor[k] = b);
    } else if name.eq_ignore_ascii_case("Panose") {
        let Value::Arr(a) = &v else { return Err("Bad argument type".into()) };
        if a.len() != 10 {
            return Err("Wrong size of array".into());
        }
        a.iter().enumerate().for_each(|(k, x)| p.panose[k] = x.as_i64().unwrap_or(0) as i8);
        p.panose_set = true;
    } else if name.eq_ignore_ascii_case("UseTypoMetrics") {
        // Not one of FontForge's names; kept for scripts written for Fontworks.
        let mut info = font.info.clone();
        info.use_typo_metrics = int()? != 0;
        font.set_info(info);
        return Ok(());
    } else {
        return Err(format!("Unknown OS/2 field: {name}"));
    }
    p.pfmset = true;
    crate::pfminfo::store(font, &p);
    Ok(())
}

/// bGetOS2Value: the raw fields, without defaults.
fn get_os2(font: &Font, name: &str) -> R {
    let mut p = crate::pfminfo::state(font);
    Ok(if let Some(field) = os2_field(name) {
        Value::Int(*p.int_mut(field).unwrap() as i64)
    } else if let Some((_, field)) = OS2_FLAGS.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
        Value::Int(*p.flag_mut(field).unwrap() as i64)
    } else if name.eq_ignore_ascii_case("VendorID") {
        Value::Str(p.os2_vendor.iter().take_while(|c| **c != 0).map(|c| *c as char).collect())
    } else if name.eq_ignore_ascii_case("Panose") {
        Value::Arr(p.panose.iter().map(|x| Value::Int(*x as i64)).collect())
    } else if name.eq_ignore_ascii_case("UseTypoMetrics") {
        Value::Int(font.info.use_typo_metrics as i64)
    } else {
        return Err(format!("Unknown OS/2 field: {name}"));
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
