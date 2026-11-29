//! Preferences and recent fonts, kept in a small key=value file under the
//! user's Application Support folder.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub theme: usize,
    pub step: f64,
    pub shift_step: f64,
    pub dimensions: bool,
    pub recent: Vec<PathBuf>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { theme: 0, step: 1.0, shift_step: 10.0, dimensions: true, recent: Vec::new() }
    }
}

const MAX_RECENT: usize = 6;

fn support() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Library/Application Support")
}

fn file() -> PathBuf {
    support().join("Ductelle/prefs.txt")
}

fn parse(text: &str) -> Prefs {
    text.lines().filter_map(|l| l.split_once('=')).fold(Prefs::default(), |mut p, (k, v)| {
        match k {
            "theme" => p.theme = v.parse().unwrap_or(0),
            "step" => p.step = v.parse().unwrap_or(1.0),
            "shift_step" => p.shift_step = v.parse().unwrap_or(10.0),
            "dimensions" => p.dimensions = v != "off",
            "recent" if !v.is_empty() => p.recent.push(PathBuf::from(v)),
            _ => {}
        }
        p
    })
}

fn format(p: &Prefs) -> String {
    let mut out = format!("theme={}\nstep={}\nshift_step={}\ndimensions={}\n", p.theme, p.step, p.shift_step, if p.dimensions { "on" } else { "off" });
    p.recent.iter().for_each(|r| out.push_str(&format!("recent={}\n", r.display())));
    out
}

fn store() -> &'static Mutex<Prefs> {
    static PREFS: OnceLock<Mutex<Prefs>> = OnceLock::new();
    PREFS.get_or_init(|| {
        // The app was called Fontworks before; its prefs are read until the first save writes the new file.
        let text = std::fs::read_to_string(file()).or_else(|_| std::fs::read_to_string(support().join("Fontworks/prefs.txt")));
        Mutex::new(text.map(|t| parse(&t)).unwrap_or_default())
    })
}

pub fn get() -> Prefs {
    store().lock().map(|p| p.clone()).unwrap_or_default()
}

/// Changes preferences and writes them out.
pub fn update(f: impl FnOnce(&mut Prefs)) {
    if let Ok(mut p) = store().lock() {
        f(&mut p);
        crate::theme::set(p.theme);
        let path = file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, format(&p));
    }
}

/// Puts a font at the top of the recent list.
pub fn opened(path: &std::path::Path) {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    update(|p| {
        p.recent.retain(|r| *r != path);
        p.recent.insert(0, path);
        p.recent.truncate(MAX_RECENT);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_text() {
        let p = Prefs { theme: 2, step: 2.0, shift_step: 20.0, dimensions: false, recent: vec![PathBuf::from("/a b/c.ufo")] };
        assert_eq!(parse(&format(&p)), p);
        assert_eq!(parse("junk\nstep=x"), Prefs::default());
    }
}
