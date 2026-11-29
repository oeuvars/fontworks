//! Random sample text in a script and language, from FontForge's letter
//! and bigram frequency tables (langfreq.c): words of a realistic length
//! built from letters likely at each position and after the letter
//! before, with vowel and consonant runs kept plausible. Scripts with no
//! table get words of the font's own letters in that script.

use std::io::Read;
use std::sync::OnceLock;

use crate::font::Font;

const ISOL: usize = 0;
const INIT: usize = 1;
const MEDI: usize = 2;
const FINA: usize = 3;

struct Letter {
    text: String,
    frequency: [f64; 4],
    afters: Option<Vec<f64>>,
}

pub struct Language {
    pub script: String,
    pub lang: String,
    pub note: String,
    vowels: Option<Vec<char>>,
    word_lengths: Option<Vec<f64>>,
    consonant_run: Vec<f64>,
    all_consonants: Vec<f64>,
    vowel_run: Vec<f64>,
    letters: Vec<Letter>,
}

struct Tables {
    word_lengths: Vec<f64>,
    languages: Vec<Language>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut text = String::new();
        flate2::read::ZlibDecoder::new(&include_bytes!("../data/langfreq.txt.z")[..]).read_to_string(&mut text).expect("language frequency data");
        let nums = |s: &str| -> Option<Vec<f64>> { (s != "-").then(|| s.split(',').filter_map(|x| x.trim().parse().ok()).collect()) };
        let mut t = Tables { word_lengths: Vec::new(), languages: Vec::new() };
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.first() {
                Some(&"W") => t.word_lengths = nums(f[1]).unwrap_or_default(),
                Some(&"L") => t.languages.push(Language {
                    script: f[1].to_string(),
                    lang: f[2].to_string(),
                    note: f[3].to_string(),
                    vowels: (f[4] != "-").then(|| f[4].chars().collect()),
                    word_lengths: nums(f[5]),
                    consonant_run: nums(f[6]).unwrap_or_default(),
                    all_consonants: nums(f[7]).unwrap_or_default(),
                    vowel_run: nums(f[8]).unwrap_or_default(),
                    letters: Vec::new(),
                }),
                Some(&"C") => {
                    if let Some(l) = t.languages.last_mut() {
                        let fr = nums(f[2]).unwrap_or_default();
                        l.letters.push(Letter { text: f[1].to_string(), frequency: [0, 1, 2, 3].map(|k| fr.get(k).copied().unwrap_or(0.0)), afters: nums(f[3]) });
                    }
                }
                _ => {}
            }
        }
        t
    })
}

/// The languages FontForge has frequencies for: (script, language, name).
pub fn languages() -> Vec<(String, String, String)> {
    tables().languages.iter().map(|l| (l.script.clone(), l.lang.clone(), l.note.clone())).collect()
}

/// A small xorshift generator seeded from the clock (FontForge uses
/// g_random_double).
struct Rng(u64);

impl Rng {
    fn new() -> Rng {
        Rng(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x9e37_79b9, |d| d.as_nanos() as u64) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn double(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
}

fn word_length(rng: &mut Rng, wl: &[f64]) -> usize {
    if wl.iter().take(30).sum::<f64>() <= 0.0 {
        return 1;
    }
    loop {
        let mut cum = rng.double();
        for (i, w) in wl.iter().take(30).enumerate() {
            if cum < *w {
                return i;
            }
            cum -= w;
        }
    }
}

/// Whether the font draws the letter's one or two characters.
fn font_has(font: Option<&Font>, text: &str) -> bool {
    let Some(f) = font else { return true };
    text.chars().all(|c| f.index_of_char(c).is_some_and(|i| !f.glyphs[i].contours.is_empty() || !f.glyphs[i].components.is_empty()))
}

fn is_vowel(l: &Language, i: Option<usize>) -> Option<bool> {
    let (v, i) = (l.vowels.as_ref()?, i?);
    let c = l.letters[i].text.chars().next()?;
    Some(v.contains(&c))
}

fn random_char(rng: &mut Rng, letters: &[Letter], pos: usize, last: Option<usize>, font: Option<&Font>) -> Option<usize> {
    let mut last = last;
    if let Some(l) = last {
        if letters[l].frequency[MEDI] == 0.0 && letters[l].frequency[INIT] == 0.0 {
            return None;
        }
        if letters[l].afters.is_none() {
            last = None;
        }
    }
    if let Some(l) = last {
        let afters = letters[l].afters.as_ref().unwrap();
        let mut percent: Vec<f64> = (0..letters.len()).map(|i| afters.get(i).copied().unwrap_or(0.0)).collect();
        if pos == FINA {
            // Being after `last` and being at the end of a word, merged.
            percent.iter_mut().zip(letters).for_each(|(p, l)| *p *= l.frequency[FINA]);
            let tot: f64 = percent.iter().sum();
            if tot == 0.0 {
                return None;
            }
            percent.iter_mut().for_each(|p| *p /= tot);
        }
        for _ in 0..5 {
            let mut cum = rng.double();
            for (i, p) in percent.iter().enumerate() {
                if cum <= *p && *p != 0.0 {
                    if font_has(font, &letters[i].text) {
                        return Some(i);
                    }
                    break;
                }
                cum -= p;
            }
        }
    }
    for _ in 0..10 {
        let mut cum = rng.double();
        for (i, l) in letters.iter().enumerate() {
            if cum < l.frequency[pos] {
                if font_has(font, &l.text) {
                    return Some(i);
                }
                break;
            }
            cum -= l.frequency[pos];
        }
    }
    if letters.is_empty() {
        return None;
    }
    for _ in 0..10 {
        let i = rng.below(letters.len());
        if font_has(font, &letters[i].text) {
            return Some(i);
        }
    }
    letters.iter().position(|l| font_has(font, &l.text))
}

fn random_word(rng: &mut Rng, lf: &Language, font: Option<&Font>) -> String {
    let t = tables();
    let letters = &lf.letters;
    let len = word_length(rng, lf.word_lengths.as_deref().unwrap_or(&t.word_lengths));
    let mut word: Vec<usize> = Vec::new();
    let (mut last, mut laster) = (None, None);
    let (mut vlen, mut clen, mut all_consonant_count) = (0usize, 0usize, 0);
    let mut i = 0;
    while i < len {
        let pos = if len == 1 { ISOL } else if i == 0 { INIT } else if i == len - 1 { FINA } else { MEDI };
        let mut cur = random_char(rng, letters, pos, last, font);
        if cur == last && laster == cur {
            // The same letter three times in a row is not a good idea.
            cur = random_char(rng, letters, pos, last, font);
        }
        if cur.is_some() && lf.vowels.is_some() {
            let mut isv = is_vowel(lf, cur).unwrap_or(false);
            if !isv && i == len - 1 && i == clen {
                // A word with no vowel so far: try hard for one, though
                // some words ("Mrs", "PhD") have none.
                if len > 1 && all_consonant_count < 4 && rng.double() >= lf.all_consonants.get(len).copied().unwrap_or(0.0) {
                    all_consonant_count += 1;
                    word.truncate(1);
                    clen = 1;
                    last = word.first().copied();
                    laster = None;
                    i = 1;
                    continue;
                }
                all_consonant_count += 1;
            }
            if (vlen > 1 && isv) || (clen > 1 && !isv) {
                let run = if isv { &lf.vowel_run } else { &lf.consonant_run };
                let ratio = run.get(vlen + 1).copied().unwrap_or(0.0) / run.get(2).copied().filter(|v| *v != 0.0).unwrap_or(1.0);
                if rng.double() >= ratio {
                    for _ in 0..10 {
                        cur = random_char(rng, letters, pos, last, font);
                        if is_vowel(lf, cur) != Some(isv) {
                            break;
                        }
                    }
                    if cur == last && laster == cur {
                        cur = random_char(rng, letters, pos, last, font);
                    }
                    isv = is_vowel(lf, cur).unwrap_or(false);
                }
            }
            if isv {
                clen = 0;
                vlen += 1;
            } else {
                vlen = 0;
                clen += 1;
            }
        }
        if let Some(c) = cur {
            word.push(c);
            laster = last;
            last = Some(c);
        }
        i += 1;
    }
    word.iter().map(|&k| letters[k].text.as_str()).collect()
}

/// The OpenType script tag of a character (ISO 15924 in lower case, with
/// OpenType's exceptions).
pub fn script_tag(c: char) -> String {
    use unicode_script::UnicodeScript;
    match c.script().short_name().to_lowercase().as_str() {
        "zyyy" | "zinh" | "zzzz" => "DFLT".into(),
        "hira" | "kana" => "kana".into(),
        "laoo" => "lao ".into(),
        "yiii" => "yi  ".into(),
        "nkoo" => "nko ".into(),
        "vaii" => "vai ".into(),
        other => other.to_string(),
    }
}

/// The font's lowercase letters in a script, for scripts with no table.
fn script_chars(font: &Font, script: &str) -> Vec<char> {
    font.glyphs
        .iter()
        .filter(|g| !g.contours.is_empty() || !g.components.is_empty())
        .filter_map(|g| g.unicode())
        .filter(|c| c.is_alphabetic() && !c.is_uppercase() && script_tag(*c) == script)
        .collect()
}

/// A random paragraph of 20 to 84 words (RandomParaFromScriptLang): the
/// language's table when FontForge has one, else the font's letters.
pub fn paragraph(script: &str, lang: Option<&str>, font: Option<&Font>) -> String {
    let mut rng = Rng::new();
    let t = tables();
    let script = script.trim().to_lowercase();
    let candidates: Vec<&Language> = t.languages.iter().filter(|l| l.script == script).collect();
    let lf = match lang.map(|l| l.trim().to_uppercase()) {
        Some(l) => candidates.iter().find(|c| c.lang.trim() == l).copied(),
        // FontForge picks one of the script's languages, or the default.
        None => {
            let pick = rng.below(candidates.len() + 1);
            candidates.get(pick).copied()
        }
    };
    let chars = if lf.is_none() { font.map_or_else(Vec::new, |f| script_chars(f, &script)) } else { Vec::new() };
    if lf.is_none() && chars.is_empty() {
        return String::new();
    }
    let len = 20 + rng.below(65);
    let words: Vec<String> = (0..len)
        .map(|_| match lf {
            Some(l) => random_word(&mut rng, l, font),
            None => (0..word_length(&mut rng, &t.word_lengths)).map(|_| chars[rng.below(chars.len())]).collect(),
        })
        .collect();
    words.join(" ") + "\n"
}

#[cfg(test)]
mod tests {
    #[test]
    fn sample_text_comes_from_the_tables() {
        assert_eq!(super::languages().len(), 20);
        let p = super::paragraph("latn", Some("ENG"), None);
        let words = p.split_whitespace().count();
        assert!((20..=84).contains(&words) && p.chars().all(|c| c.is_alphabetic() || c.is_whitespace() || c == '\''), "{p}");
    }
}
