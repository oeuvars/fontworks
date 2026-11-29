//! FontForge's name lists: its built-in lists (AGL For New Fonts, Adobe
//! Glyph List, AGL without afii, AGL with PUA, Greek small caps, TeX and
//! AMS names, from namelist.c) and lists loaded from `.nam` files, each
//! optionally based on another. A character's name comes from the first
//! list along the chain that names it, else `uniXXXX`.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Mutex;

#[derive(Clone, Debug, Default)]
pub struct NameList {
    pub title: String,
    pub based_on: Option<String>,
    pub names: HashMap<u32, String>,
    /// `Rename: from -> to` lines.
    pub renames: Vec<(String, String)>,
}

static LISTS: Mutex<Vec<NameList>> = Mutex::new(Vec::new());

fn with_lists<R>(f: impl FnOnce(&mut Vec<NameList>) -> R) -> R {
    let mut l = LISTS.lock().unwrap();
    if l.is_empty() {
        let mut text = String::new();
        flate2::read::ZlibDecoder::new(&include_bytes!("../data/namelists.txt.z")[..]).read_to_string(&mut text).expect("namelist data");
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("#\t") {
                let (title, base) = rest.split_once('\t').unwrap_or((rest, ""));
                l.push(NameList { title: title.to_string(), based_on: (!base.is_empty()).then(|| base.to_string()), ..Default::default() });
            } else if let (Some(nl), Some((code, name))) = (l.last_mut(), line.split_once('\t')) {
                if let Ok(c) = u32::from_str_radix(code, 16) {
                    nl.names.insert(c, name.to_string());
                }
            }
        }
    }
    f(&mut l)
}

/// The titles of every list, built-in first.
pub fn titles() -> Vec<String> {
    with_lists(|l| l.iter().map(|n| n.title.clone()).collect())
}

/// The list new fonts name their glyphs with.
pub const FOR_NEW_FONTS: &str = "AGL For New Fonts";

/// A character's name in the named list (FontForge's StdGlyphName).
pub fn name(list: &str, c: u32) -> String {
    let found = with_lists(|l| {
        let mut at = Some(list.to_string());
        let mut guard = 0;
        while let Some(t) = at {
            guard += 1;
            let Some(nl) = l.iter().find(|n| n.title == t) else { break };
            if let Some(n) = nl.names.get(&c) {
                return Some(n.clone());
            }
            at = nl.based_on.clone();
            if guard > 16 {
                break;
            }
        }
        None
    });
    let control = c < 0x20 || (0x7f..0xa0).contains(&c);
    match found {
        Some(n) if !control => n,
        _ if c >= 0x10000 => format!("u{c:04X}"),
        _ => format!("uni{c:04X}"),
    }
}

/// Reads a `.nam` file (FontForge's LoadNamelist): `Based: list`, `Name:
/// title`, `0xXXXX name` lines and `Rename: a -> b`. Returns its title.
pub fn load(path: &std::path::Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut nl = NameList { title: path.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned()), ..Default::default() };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(b) = line.strip_prefix("Based:") {
            if nl.based_on.is_some() {
                return Err(format!("NameList {} based on two NameLists", nl.title));
            }
            let b = b.trim().to_string();
            if !with_lists(|l| l.iter().any(|n| n.title == b)) {
                return Err(format!("NameList {} based on {b} which could not be found", nl.title));
            }
            nl.based_on = Some(b);
        } else if let Some(t) = line.strip_prefix("Name:") {
            nl.title = t.trim().to_string();
        } else if line.starts_with("Lang:") {
        } else if let Some(r) = line.strip_prefix("Rename:") {
            if let Some((a, b)) = r.split_once("->") {
                nl.renames.push((a.trim().to_string(), b.trim().to_string()));
            }
        } else {
            let (code, name) = line.split_once(char::is_whitespace).ok_or_else(|| format!("bad name list line {line}"))?;
            let c = u32::from_str_radix(code.trim_start_matches("0x").trim_start_matches("0X").trim_start_matches("U+"), 16).map_err(|_| format!("bad code point {code}"))?;
            nl.names.insert(c, name.trim().to_string());
        }
    }
    let title = nl.title.clone();
    with_lists(|l| {
        if l.iter().any(|n| n.title == title) {
            return Err(format!("NameList with the name \"{title}\" already exists"));
        }
        l.push(nl);
        Ok(())
    })?;
    Ok(title)
}

/// Loads every `.nam` file in a folder (LoadNamelistDir).
pub fn load_dir(dir: &std::path::Path) -> Result<Vec<String>, String> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "nam")).collect();
    files.sort();
    // A file that does not load is reported and skipped, as FontForge does.
    Ok(files.iter().filter_map(|f| load(f).map_err(|e| eprintln!("{e}")).ok()).collect())
}

/// Renames the font's encoded glyphs to a list's names (RenameGlyphs),
/// following its `Rename:` lines for unencoded glyphs.
pub fn rename(font: &mut crate::Font, list: &str) -> Result<usize, String> {
    let renames = with_lists(|l| l.iter().find(|n| n.title == list).map(|n| n.renames.clone())).ok_or_else(|| format!("No NameList named {list}"))?;
    let plan: Vec<(String, String)> = font
        .glyphs
        .iter()
        .filter_map(|g| match g.unicode() {
            Some(c) => Some((g.name.clone(), name(list, c as u32))),
            None => renames.iter().find(|(a, _)| *a == g.name).map(|(a, b)| (a.clone(), b.clone())),
        })
        .filter(|(a, b)| a != b)
        .collect();
    let mut n = 0;
    for (a, b) in plan {
        if font.index_of(&b).is_none() && font.rename_glyph(&a, &b).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    #[test]
    fn name_lists_name_characters() {
        assert_eq!(super::name("AGL For New Fonts", 0xC1), "Aacute");
        assert_eq!(super::name("AGL For New Fonts", 0x10400), "u10400");
        assert_eq!(super::name("Adobe Glyph List", 0x394), super::name("AGL without afii", 0x394));
        assert!(super::titles().contains(&"AMS Names".to_string()));
        let dir = std::env::temp_dir().join(format!("fontworks-nam-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("t.nam"), "Based: AGL For New Fonts\nName: Test Names\n0x0041 Alpha\n").unwrap();
        assert_eq!(super::load(&dir.join("t.nam")).unwrap(), "Test Names");
        assert_eq!((super::name("Test Names", 0x41), super::name("Test Names", 0xC1)), ("Alpha".to_string(), "Aacute".to_string()));
        assert!(super::load(&dir.join("t.nam")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The name tables UniFromName searches (psinitnames): the alternate
/// names first, then each built-in list's own names; a later entry for a
/// name replaces an earlier one, as FontForge's buckets put the newest
/// first.
fn uni_table() -> &'static HashMap<String, u32> {
    static TABLE: std::sync::OnceLock<HashMap<String, u32>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = HashMap::new();
        let mut text = String::new();
        flate2::read::ZlibDecoder::new(&include_bytes!("../data/psaltnames.txt.z")[..]).read_to_string(&mut text).expect("psaltnames data");
        text.lines().filter_map(|l| l.split_once('\t')).for_each(|(n, c)| {
            if let Ok(c) = u32::from_str_radix(c, 16) {
                t.insert(n.to_string(), c);
            }
        });
        with_lists(|l| {
            ["Adobe Glyph List", "AGL For New Fonts", "AGL without afii", "AGL with PUA", "Greek small caps", "ΤεΧ Names", "AMS Names"].iter().filter_map(|title| l.iter().find(|n| n.title == *title)).for_each(|nl| {
                let mut codes: Vec<(&u32, &String)> = nl.names.iter().collect();
                codes.sort();
                codes.into_iter().for_each(|(c, n)| drop(t.insert(n.clone(), *c)));
            })
        });
        t
    })
}

/// UniFromName's table part: the code point FontForge's name tables give
/// `name`, private use code points left out (recognizePUA is off).
pub fn uni_from_table(name: &str) -> Option<u32> {
    uni_table().get(name).copied().filter(|c| !(0xe000..=0xf8ff).contains(c))
}
