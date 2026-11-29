//! Font data model for Fontworks, independent of any UI.

mod aat;
mod binary;
mod agl;
mod ot_names;
mod sfd_lookups;
pub mod ot_read;
pub mod fvtrans;
pub mod psdict;
pub mod svgexport;
pub mod autohint;
pub mod autowidth;
pub mod autotrace;
pub mod bitfonts;
pub mod bitmapcontrol;
pub mod bitmaps;
pub mod bvedit;
pub mod cvexport;
pub mod freetype;
pub mod gimage;
pub mod splinefill;
mod document;
pub mod compare;
pub mod ebdt;
pub mod edit;
pub mod encoding;
pub mod export;
pub mod family;
pub mod fea_write;
pub mod ffscript;
pub mod generate;
pub mod hinting;
pub mod info;
pub mod cff_write;
pub mod ikarus;
pub mod italic;
pub mod jstf;
pub mod kerning;
pub mod layout;
pub mod legacy;
pub mod lookups;
pub mod prefs;
pub mod uninames;
pub mod namelist;
pub mod langfreq;
pub mod mm;
pub mod metricsfiles;
pub mod geometry;
pub mod fontinfo;
pub mod mac;
pub mod ops;
pub mod order2;
pub mod problems;
pub mod ps_procs;
pub mod ps_read;
pub mod ps_write;
pub mod pshints;
pub mod script;
mod font;
pub mod outline;
pub mod pfed;
pub mod pfminfo;
pub mod palm;
pub mod pcf;
pub mod pdf;
pub mod print;
pub mod sfd;
pub mod sfnt;
pub mod sfntnames;
pub mod splineutil;
pub mod splinesave;
pub mod dumppfa;
pub mod svgfont;
pub mod winfonts;
pub mod tables;
pub mod texfonts;
mod type1;
mod ufo;

use std::fmt;
use std::path::{Path, PathBuf};

pub use document::Document;
pub use font::{anchor_kinds, path_bounds, set_anchor_kinds, Anchor, BACKGROUND, GlyphImage, Category, Cid, Component, Extra, Font, Format, Glyph, Metrics, Source};
pub use outline::{Contour, PathEl, Point, PointType};

#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    Parse(read_fonts::ReadError),
    Ufo(norad::error::FontLoadError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "{e}"),
            LoadError::Parse(e) => write!(f, "could not read font: {e}"),
            LoadError::Ufo(e) => write!(f, "could not read UFO: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<std::io::Error> for LoadError {
    fn from(e: std::io::Error) -> Self {
        LoadError::Io(e)
    }
}
impl From<read_fonts::ReadError> for LoadError {
    fn from(e: read_fonts::ReadError) -> Self {
        LoadError::Parse(e)
    }
}
impl From<norad::error::FontLoadError> for LoadError {
    fn from(e: norad::error::FontLoadError) -> Self {
        LoadError::Ufo(e)
    }
}

#[derive(Debug)]
pub enum SaveError {
    Io(std::io::Error),
    Read(read_fonts::ReadError),
    Write(String),
    NotBinary,
    CffNotWritable,
    Cubic(String),
    MixedGlyph(String),
    MissingBase(String),
    BadName(String),
    UfoOnly,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Io(e) => write!(f, "{e}"),
            SaveError::Read(e) => write!(f, "could not reread the source font: {e}"),
            SaveError::Write(e) => write!(f, "could not write: {e}"),
            SaveError::NotBinary => write!(f, "this font did not come from a binary file"),
            SaveError::CffNotWritable => write!(f, "CFF outlines are saved as UFO"),
            SaveError::Cubic(g) => write!(f, "{g} has cubic curves, which TrueType cannot hold"),
            SaveError::MixedGlyph(g) => write!(f, "{g} mixes contours and components, which TrueType cannot hold"),
            SaveError::MissingBase(g) => write!(f, "component base {g} does not exist"),
            SaveError::BadName(g) => write!(f, "{g:?} is not a valid glyph name"),
            SaveError::UfoOnly => write!(f, "kerning, font info and feature changes save to UFO; use Save as UFO"),
        }
    }
}

impl std::error::Error for SaveError {}

impl From<std::io::Error> for SaveError {
    fn from(e: std::io::Error) -> Self {
        SaveError::Io(e)
    }
}
impl From<read_fonts::ReadError> for SaveError {
    fn from(e: read_fonts::ReadError) -> Self {
        SaveError::Read(e)
    }
}
impl From<norad::error::FontWriteError> for SaveError {
    fn from(e: norad::error::FontWriteError) -> Self {
        SaveError::Write(e.to_string())
    }
}
impl From<write_fonts::BuilderError> for SaveError {
    fn from(e: write_fonts::BuilderError) -> Self {
        SaveError::Write(e.to_string())
    }
}
impl From<write_fonts::error::Error> for SaveError {
    fn from(e: write_fonts::error::Error) -> Self {
        SaveError::Write(e.to_string())
    }
}

/// Opens a UFO directory, a TrueType/OpenType file (bare, WOFF or WOFF 2),
/// or any of the other formats FontForge reads.
pub fn open(path: impl AsRef<Path>) -> Result<Font, LoadError> {
    // file:// URLs name local files, as FontForge accepts them.
    let url = path.as_ref().to_string_lossy().strip_prefix("file://").map(|p| {
        let b = p.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' && i + 2 < b.len() && let Ok(v) = u8::from_str_radix(&p[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        PathBuf::from(String::from_utf8_lossy(&out).into_owned())
    });
    let path = url.as_deref().unwrap_or(path.as_ref());
    // "fonts.ttc(Face Name)" or "fonts.ttc(2)" picks one face of a
    // collection, matched against each face's full name (PickTTFFont).
    if !path.exists() && let Some((base, key)) = path.to_string_lossy().strip_suffix(')').and_then(|p| p.rsplit_once('(')).map(|(b, k)| (PathBuf::from(b), k.to_string())) && base.is_file() {
        let data = sfnt::unwrap(std::fs::read(&base)?).map_err(|e| LoadError::Io(std::io::Error::other(e)))?;
        if !data.starts_with(b"ttcf") {
            return open(&base);
        }
        let file = read_fonts::FileRef::new(&data)?;
        let names: Vec<Option<String>> = file.fonts().map(|f| f.ok().and_then(|f| face_name(&f))).collect();
        let index = names.iter().rposition(|n| n.as_deref() == Some(key.as_str())).or_else(|| key.parse::<usize>().ok().filter(|i| *i < names.len()));
        let index = index.ok_or_else(|| LoadError::Io(std::io::Error::other(format!("{key} is not in font file"))))?;
        return open_collection_face(&base, &data, index as u32);
    }
    // A zip archive: FontForge opens the first font inside it.
    if path.is_file() && std::fs::File::open(path).ok().and_then(|mut f| {
        let mut m = [0u8; 4];
        std::io::Read::read_exact(&mut f, &mut m).ok().map(|_| m == *b"PK\x03\x04")
    }) == Some(true) {
        let dir = std::env::temp_dir().join(format!("fontworks-zip-{}-{}", std::process::id(), path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())));
        let first = sfnt::unzip(&std::fs::read(path)?, &dir).map_err(|e| LoadError::Io(std::io::Error::other(e)))?;
        let mut font = open(&first)?;
        font.path = path.to_path_buf();
        return Ok(font);
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "glyphs" || ext == "glyphspackage" {
        legacy::load_glyphs(path)
    } else if ext == "dfont" || ext == "bin" || ext == "suit" || ext == "hqx" {
        mac::load(path)
    } else if ext == "pdb" {
        palm::load(path)
    } else if ext == "pcf" || path.to_string_lossy().ends_with(".pcf.gz") {
        pcf::load(path)
    } else if ext == "fnt" || ext == "fon" {
        winfonts::load(path)
    } else if ext == "otb" {
        binary::load(path, std::fs::read(path)?)
    } else if ext == "svg" {
        svgfont::load(path)
    } else if ext == "bdf" {
        legacy::load_bdf(path)
    } else if ["pfb", "pfa", "t1", "pf3", "gsf", "pt3", "ps", "t42", "cid"].contains(&ext.as_str()) {
        ps_read::load(path)
    } else if path.is_dir() && path.join("font.props").exists() {
        sfd::load_dir(path)
    } else if path.is_dir() {
        ufo::load(path)
    } else if ext == "sfd" || ext == "sfd~" {
        sfd::load(path)
    } else if ext == "pk" || ext.ends_with("pk") && ext.trim_end_matches("pk").chars().all(|c| c.is_ascii_digit()) {
        texfonts::load_pk(path)
    } else if ext == "gf" || ext.ends_with("gf") && ext.trim_end_matches("gf").chars().all(|c| c.is_ascii_digit()) {
        texfonts::load_gf(path)
    } else if ext == "mf" {
        texfonts::load_mf(path)
    } else if ext == "ik" {
        ikarus::load(path)
    } else if ext == "pdf" {
        pdf::load(path, 0)
    } else if ext == "cff" {
        ps_read::cff(path, &std::fs::read(path)?)
    } else if ext == "pmf" || ext == "gz" && path.to_string_lossy().ends_with(".pmf.gz") {
        pcf::load(path)
    } else if !["ttf", "otf", "ttc", "otc", "gai", "otb", "woff", "woff2"].contains(&ext.as_str()) && let Some(kind) = sniff(path).filter(|k| *k != "sfnt") {
        open_sniffed(path, kind)
    } else {
        let data = sfnt::unwrap(std::fs::read(path)?).map_err(|e| LoadError::Io(std::io::Error::other(e)))?;
        if data.starts_with(b"ttcf") {
            return open_collection_face(path, &data, 0);
        }
        binary::load(path, data)
    }
}

/// What a file holds, from its first bytes, as FontForge guesses when the
/// extension does not say.
fn sniff(path: &Path) -> Option<&'static str> {
    let mut head = [0u8; 100];
    let n = std::io::Read::read(&mut std::fs::File::open(path).ok()?, &mut head).ok()?;
    let b = &head[..n];
    Some(match b {
        [0, 1, 0, 0, ..] | [b'O', b'T', b'T', b'O', ..] | [b't', b'r', b'u', b'e', ..] | [b't', b't', b'c', b'f', ..] | [b'w', b'O', b'F', b'F', ..] | [b'w', b'O', b'F', b'2', ..] => "sfnt",
        [b'%', b'!', ..] | [0x80, 1, ..] => "ps",
        [b'%', b'P', b'D', b'F', ..] => "pdf",
        [1, 0, 4, ..] => "cff",
        [b'<', b'?', b'x' | b'X', ..] | [0xef, 0xbb, 0xbf, b'<', ..] => "svg",
        [b'S', b'p', b'l', b'i', ..] => "sfd",
        [b'S', b'T', b'A', b'R', ..] => "bdf",
        [1, b'f', b'c', b'p', ..] => "pcf",
        _ if b.len() >= 100 && b[98] == b'I' && b[99] == b'K' && b[2] == 0 && b[3] == 55 => "ik",
        _ => return None,
    })
}

fn open_sniffed(path: &Path, kind: &str) -> Result<Font, LoadError> {
    match kind {
        "ps" => ps_read::load(path),
        "pdf" => pdf::load(path, 0),
        "ik" => ikarus::load(path),
        "cff" => ps_read::cff(path, &std::fs::read(path)?),
        "svg" => svgfont::load(path),
        "sfd" => sfd::load(path),
        "bdf" => legacy::load_bdf(path),
        "pcf" => pcf::load(path),
        _ => binary::load(path, sfnt::unwrap(std::fs::read(path)?).map_err(|e| LoadError::Io(std::io::Error::other(e)))?),
    }
}

/// One face of a `.ttc`/`.otc` collection as a standalone font. Its path
/// moves to a sibling `.ttf`/`.otf` named after the face, so saving never
/// overwrites the collection.
fn open_collection_face(path: &Path, data: &[u8], index: u32) -> Result<Font, LoadError> {
    use read_fonts::TableProvider;
    let count = read_fonts::FileRef::new(data).ok().map_or(1, |f| f.fonts().count() as u32);
    let face = read_fonts::FontRef::from_index(data, index)?;
    let cff = face.cff().is_ok();
    let used = (!cff).then(|| ot_read::ttc_glyphs_in_use(&face, face.maxp().map_or(0, |m| m.num_glyphs() as usize)));
    let bytes = write_fonts::FontBuilder::new().copy_missing_tables(face).build();
    let mut font = binary::load(path, bytes)?;
    if let Some(used) = used {
        drop_unused_ttc_glyphs(&mut font, used);
    }
    let stem = path.file_stem().map_or("Font".into(), |s| s.to_string_lossy().into_owned());
    font.path = path.with_file_name(format!("{stem}-{index}.{}", if cff { "otf" } else { "ttf" }));
    font.collection = Some((path.to_path_buf(), count));
    Ok(font)
}

/// A collection face keeps only the glyphs it uses (readttfglyphs): `used`
/// from the tables, plus the outputs of AAT substitutions and, until none
/// is added, the glyphs references point to. The rest are never read, so
/// nothing refers to them; each kept glyph remembers its glyph id.
fn drop_unused_ttc_glyphs(font: &mut Font, mut used: Vec<bool>) {
    let index: std::collections::HashMap<String, usize> = font.glyphs.iter().enumerate().map(|(i, g)| (g.name.clone(), i)).collect();
    let mark = |used: &mut Vec<bool>, n: &str| {
        if let Some(u) = index.get(n).and_then(|&i| used.get_mut(i)) {
            *u = true;
        }
    };
    font.lookups.iter().filter(|l| l.name.starts_with('<')).flat_map(|l| l.subtables.iter()).flat_map(|s| s.rules.iter()).for_each(|r| match r {
        lookups::Rule::Single { by, .. } => mark(&mut used, by),
        lookups::Rule::Ligature { glyph, .. } => mark(&mut used, glyph),
        _ => {}
    });
    // Glyphs past the font's own (Out-Of-Range placeholders) stay.
    used.resize(font.glyphs.len(), true);
    loop {
        let more: Vec<String> = font.glyphs.iter().zip(&used).filter(|(_, u)| **u).flat_map(|(g, _)| g.components.iter().map(|c| c.base.clone())).filter(|b| index.get(b).is_some_and(|&i| !used[i])).collect();
        if more.is_empty() {
            break;
        }
        more.iter().for_each(|b| mark(&mut used, b));
    }
    if used.iter().all(|u| *u) {
        return;
    }
    let key = format!("{}orig", ATTR_PREFIX);
    font.glyphs.iter_mut().enumerate().for_each(|(i, g)| {
        g.lib.entry(key.clone()).or_insert(plist::Value::Integer((i as i64).into()));
    });
    let gone: std::collections::HashSet<String> = font.glyphs.iter().zip(&used).filter(|(_, u)| !**u).map(|(g, _)| g.name.clone()).collect();
    let mut keep = used.iter();
    font.glyphs.retain(|_| *keep.next().unwrap_or(&true));
    gone.iter().for_each(|n| {
        font.kerning.remove_glyph(n);
        font.vkerning.remove_glyph(n);
    });
    font.lookups.iter_mut().flat_map(|l| l.subtables.iter_mut()).for_each(|s| {
        s.rules.retain(|r| match r {
            lookups::Rule::Pair { glyph, other, .. } => !gone.contains(glyph) && !gone.contains(other),
            r => !gone.contains(r.glyph()),
        })
    });
    font.reindex();
}

/// A face's full name, else its family (TTFGetFontName).
fn face_name(face: &read_fonts::FontRef) -> Option<String> {
    use read_fonts::TableProvider;
    let name = face.name().ok()?;
    let find = |id: u16| {
        let records = name.name_record();
        let pick = records.iter().filter(|r| r.name_id().to_u16() == id).max_by_key(|r| (r.platform_id() == 3, r.language_id() == 0x409))?;
        pick.string(name.string_data()).ok().map(|s| s.to_string())
    };
    find(4).or_else(|| find(1))
}

/// Face `index` (from 0) of a `.ttc`/`.otc` collection.
pub fn open_face(path: impl AsRef<Path>, index: u32) -> Result<Font, LoadError> {
    let path = path.as_ref();
    open_collection_face(path, &std::fs::read(path)?, index)
}

/// Reads a TrueType or OpenType font from memory, as exported or downloaded.
pub fn open_bytes(data: &[u8]) -> Result<Font, LoadError> {
    binary::load(Path::new(""), data.to_vec())
}

pub use ufo::{from_glif, to_glif, ATTR_PREFIX};

/// Writes the font as a UFO at `path`.
pub fn save_ufo(font: &Font, path: impl AsRef<Path>) -> Result<(), SaveError> {
    ufo::save(font, path.as_ref())
}

/// Saves a UFO 2 (FontForge's older UFO output).
pub fn save_ufo2(font: &Font, path: impl AsRef<Path>) -> Result<(), SaveError> {
    ufo::save_ufo2(font, path.as_ref())
}

/// Encodes a TrueType font with the edits applied.
pub fn encode_ttf(font: &Font) -> Result<Vec<u8>, SaveError> {
    binary::save(font)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GEORGIA: &str = "/System/Library/Fonts/Supplemental/Georgia.ttf";

    #[test]
    fn cid_keyed_collection_faces_open_named_by_cid() {
        let ttc = "/System/Library/Fonts/ヒラギノ角ゴシック W0.ttc";
        let font = open(ttc).unwrap();
        assert_eq!(font.cid.as_ref().map(|c| c.to_string()).as_deref(), Some("Adobe-Japan1-7"));
        assert!(font.glyphs[0].name == ".notdef" && font.glyphs.iter().skip(1).all(|g| g.name.starts_with("cid")));
        // Every glyph knows its font dict, and the dicts are named.
        let fds = &font.cid.as_ref().unwrap().fds;
        assert!(fds.len() > 1 && font.glyphs.iter().all(|g| g.fd.is_some_and(|fd| (fd as usize) < fds.len())), "{fds:?}");
        assert!(font.glyphs.iter().filter_map(|g| g.fd).collect::<std::collections::BTreeSet<_>>().len() > 1);
        // A CID-keyed font's hint values come from its first font dict.
        assert!(!font.info.ps.blue_values.is_empty(), "{:?}", font.info.ps);
        // Names come from the charset: some CIDs differ from glyph ids.
        assert!(font.glyphs.iter().enumerate().any(|(i, g)| g.name != format!("cid{i:05}")));
        let (from, faces) = font.collection.clone().unwrap();
        assert_eq!(from, Path::new(ttc));
        // Another face opens by index; past the end is an error.
        assert!(open_face(ttc, faces).is_err());
        let courier = open("/System/Library/Fonts/Courier.ttc").unwrap();
        assert!(courier.collection.as_ref().is_some_and(|c| c.1 >= 2));
        let second = open_face("/System/Library/Fonts/Courier.ttc", 1).unwrap();
        assert!(second.path.to_string_lossy().ends_with("Courier-1.ttf"), "{:?}", second.path);
        assert_ne!(second.info.style, courier.info.style);
        // The face saves beside the collection, never over it.
        assert_ne!(font.path, Path::new(ttc));
        assert_eq!(font.path.extension().unwrap(), "otf");
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-cid", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ufo = dir.join("H.ufo");
        save_ufo(&font, &ufo).unwrap();
        assert_eq!(open(&ufo).unwrap().cid, font.cid);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vertical_metrics_survive_ufo_export_and_truetype_save() {
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-vertical", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut font = open(GEORGIA).unwrap();
        font.info.vhea = Some([1024.0, -1024.0, 0.0]);
        font.glyphs.iter_mut().for_each(|g| (g.height, g.vertical_origin) = (Some(1000.0), Some(880.0)));
        let a = font.index_of_char('a').unwrap();
        font.glyphs[a].vertical_origin = Some(900.0);
        let ufo = dir.join("V.ufo");
        save_ufo(&font, &ufo).unwrap();
        let back = open(&ufo).unwrap();
        assert_eq!((back.glyphs[a].height, back.glyphs[a].vertical_origin), (Some(1000.0), Some(900.0)));
        // fontc writes vmtx from them, and the binary reads back the same.
        let mut bin = open_bytes(&export::compile(&ufo).unwrap()).unwrap();
        let a = bin.index_of_char('a').unwrap();
        assert_eq!((bin.glyphs[a].height, bin.glyphs[a].vertical_origin), (Some(1000.0), Some(900.0)));
        assert_eq!(bin.info.vhea, Some([1024.0, -1024.0, 0.0]));
        // A TrueType save rebuilds vmtx from edited heights.
        bin.glyphs[a].height = Some(1100.0);
        bin.glyphs[a].vertical_origin = Some(950.0);
        let again = open_bytes(&encode_ttf(&bin).unwrap()).unwrap();
        assert_eq!((again.glyphs[a].height, again.glyphs[a].vertical_origin), (Some(1100.0), Some(950.0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn glyphs_travel_as_glif_text() {
        let font = open(GEORGIA).unwrap();
        ["a", "aacute"].iter().for_each(|n| {
            let g = font.glyph(n).unwrap();
            let back = from_glif(&to_glif(g).unwrap()).unwrap();
            assert_eq!((&back.name, back.advance, &back.contours, &back.components), (&g.name, g.advance, &g.contours, &g.components));
        });
        assert!(from_glif("not a glyph").is_none());
    }

    #[test]
    fn opens_every_glyph_of_a_truetype_font() {
        let font = open(GEORGIA).expect("Georgia ships with macOS");
        let a = font.glyph("a").unwrap();
        assert_eq!((a.point_count(), a.contours.len(), a.advance), (76, 2, 1032.0));
        assert_eq!(a.unicode(), Some('a'));
        assert!(font.glyphs.len() > 600);
        // Composites keep their component references and resolve for drawing.
        let aacute = font.glyph("aacute").unwrap();
        assert!(aacute.contours.is_empty() && aacute.components.iter().any(|c| c.base == "a"));
        assert!(font.outline(font.index_of("aacute").unwrap()).len() > a.contours.len());
        assert!(font.used_by("a").contains(&font.index_of("aacute").unwrap()));
        assert!(font.kerning.is_empty(), "Georgia has no GPOS");
    }

    #[test]
    fn reads_gpos_kerning_and_cff_outlines() {
        let times = open("/System/Library/Fonts/Supplemental/Times New Roman.ttf").unwrap();
        let av = times.kerning.lookup("A", "V").expect("Times kerns AV");
        assert!(av.value < 0.0, "AV kerns tighter: {av:?}");
        assert!(times.kerning.pairs().len() > 100);

        let stix = open("/System/Library/Fonts/Supplemental/STIXGeneral.otf").unwrap();
        assert_eq!(stix.format, Format::Cff);
        let o = stix.glyph("o").or_else(|| stix.index_of_char('o').map(|i| &stix.glyphs[i])).unwrap();
        assert!(o.contours.len() == 2 && o.contours.iter().flat_map(|c| &c.points).any(|p| p.typ == PointType::Curve));
        assert!(o.contours.iter().all(|c| c.is_closed()));
        // Hint values come from the CFF Private DICT: a baseline zone
        // first, its top edge at 0, and stems.
        let ps = &stix.info.ps;
        assert!(ps.blue_values.len() >= 4 && ps.blue_values[1] == 0.0 && ps.blue_values[0] < 0.0, "{ps:?}");
        assert!(!ps.stem_snap_h.is_empty() && !ps.stem_snap_v.is_empty(), "{ps:?}");
    }
}

/// Runs a Python script for `fontforge -lang=py`: the system `python3`
/// with Fontworks' `fontforge` and `psMat` modules on its path (from
/// `FONTWORKS_PYTHONPATH`, else beside the executable).
pub fn python_cli(file: &str, source: &str, args: &[String]) -> i32 {
    let module_dir = std::env::var_os("FONTWORKS_PYTHONPATH").map(std::path::PathBuf::from).or_else(|| {
        // Beside the executable: `python/fontforge.so` linked to the built
        // `libfontforge.dylib`, and a `psMat.py` that re-exports its psMat.
        let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let dir = exe_dir.join("python");
        let lib = ["libfontforge.dylib", "libfontforge.so"].iter().map(|n| exe_dir.join(n)).find(|p| p.exists());
        if let Some(lib) = lib {
            let _ = std::fs::create_dir_all(&dir);
            let module = dir.join("fontforge.so");
            // Refreshed only when the library changed, through a rename, so
            // scripts running at the same time never load a partial copy.
            let stamp = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()));
            let current = std::fs::metadata(&module).ok().zip(std::fs::metadata(&lib).ok()).is_some_and(|(m, l)| m.len() == l.len() && m.modified().ok() >= l.modified().ok());
            if !current && stamp(&lib).is_some() {
                let tmp = dir.join(format!(".fontforge.so.{}", std::process::id()));
                if std::fs::copy(&lib, &tmp).is_ok() {
                    let _ = std::fs::rename(&tmp, &module);
                }
            }
            let ps = dir.join("psMat.py");
            if !ps.exists() {
                let tmp = dir.join(format!(".psMat.py.{}", std::process::id()));
                if std::fs::write(&tmp, "import sys\nfrom fontforge import psMat as _m\nsys.modules[__name__] = _m\n").is_ok() {
                    let _ = std::fs::rename(&tmp, &ps);
                }
            }
        }
        Some(dir)
    });
    let mut cmd = std::process::Command::new(std::env::var_os("PYTHON").unwrap_or_else(|| "python3".into()));
    if let Some(dir) = module_dir {
        let path = std::env::var_os("PYTHONPATH").map_or(dir.clone().into_os_string(), |p| {
            let mut v = dir.clone().into_os_string();
            v.push(":");
            v.push(p);
            v
        });
        cmd.env("PYTHONPATH", path);
    }
    let status = if file == "-c" { cmd.arg("-c").arg(source).args(args).status() } else { cmd.arg(file).args(args).status() };
    status.map_or(1, |s| s.code().unwrap_or(1))
}

/// A glyph name's character by the Adobe Glyph List (and `uniXXXX`).
pub fn agl_unicode(name: &str) -> Option<char> {
    agl::unicode(name)
}
