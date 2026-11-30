//! One entry point for writing a font in any format, chosen from the file
//! extension, as FontForge's `Generate()` and `font.generate()` do. Formats
//! compiled by fontc go through a scratch UFO; the rest are written from
//! the font directly. Bitmap formats use `bitmap_sizes` (pixels).

use std::path::{Path, PathBuf};

use crate::bitfonts::Strike;
use crate::font::Font;

/// Writes `font` to `path` in the format its extension names.
/// What FontForge does to the font before generating `path`: CFF and
/// PostScript output (dumpcffprivate, _WritePSFont) autohint the glyphs
/// changed since they were last hinted, and the font keeps those hints.
pub fn prepare(font: &mut Font, path: &Path) {
    let ext = path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    if matches!(ext.as_str(), "otf" | "cff" | "pfa" | "pfb" | "pt3" | "pf3" | "ps" | "cid" | "t42") {
        crate::splinesave::autohint_before_output(font);
    }
}

pub fn generate(font: &Font, path: &Path, bitmap_sizes: &[u16]) -> Result<(), String> {
    generate_with(font, path, bitmap_sizes, &crate::pfed::Flags::default())
}

/// [`generate`], adding FontForge's `PfEd` table to TrueType and OpenType
/// output with the parts `pfed` selects.
pub fn generate_with(font: &Font, path: &Path, bitmap_sizes: &[u16], pfed: &crate::pfed::Flags) -> Result<(), String> {
    let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().to_lowercase());
    let ext = path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    // FontForge's Balance can leave NaN control points (it does on
    // Ambrosia's bar). Its writers then stop with "NaN value in spline
    // creation"; cu2qu and the charstring writers would recurse without end.
    let source = matches!(ext.as_str(), "sfd" | "sfdir" | "ufo" | "ufo2" | "ufo3");
    if !source && font.glyphs.iter().any(|g| g.contours.iter().flat_map(|c| &c.points).any(|p| !p.x.is_finite() || !p.y.is_finite())) {
        return Err("Internal Error: NaN value in spline creation".into());
    }
    let sizes = if bitmap_sizes.is_empty() { crate::bitmaps::STRIKES.to_vec() } else { bitmap_sizes.to_vec() };
    let strikes = || sizes.iter().map(|&p| Strike::from_font(font, p)).collect::<Vec<_>>();
    // A scratch UFO for the formats fontc compiles.
    let ufo = || -> Result<(PathBuf, tempdir::Guard), String> {
        // Unique per call: two generations in one process must not share it.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fontworks-generate-{}-{n}-{}", std::process::id(), name.replace('.', "_")));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let ufo = dir.join("font.ufo");
        crate::save_ufo(font, &ufo).map_err(|e| e.to_string())?;
        Ok((ufo, tempdir::Guard(dir)))
    };
    // OS/2, hhea and post as tottf.c fills them from the font's pfminfo.
    let ttf = || ufo().and_then(|(u, _g)| crate::export::compile_fontforge_ttf(font, &u)).and_then(|b| crate::pfminfo::patch_sfnt(font, &b));
    let bytes: Vec<u8> = match ext.as_str() {
        "sfd" => crate::sfd::write(font).into_bytes(),
        "sfdir" => return crate::sfd::write_dir(font, path).map_err(|e| e.to_string()),
        "ufo" | "ufo3" => return crate::save_ufo(font, path).map_err(|e| e.to_string()),
        "ufo2" => return crate::save_ufo2(font, path).map_err(|e| e.to_string()),
        "ttf" if name.ends_with(".strikes.ttf") => crate::ebdt::embed(&ttf()?, &strikes(), false, false)?,
        "ttf" | "gai" => ttf()?,
        "otf" => crate::cff_write::otf_font(font).and_then(|b| crate::pfminfo::patch_sfnt(font, &b))?,
        "ttc" => crate::sfnt::collection(&[ttf()?])?,
        "woff" => {
            let mut w = crate::sfnt::woff(&finish_sfnt(font, ttf()?, "ttf", &name, pfed)?)?;
            let (major, minor) = crate::fontinfo::woff_version(font);
            w[20..22].copy_from_slice(&major.to_be_bytes());
            w[22..24].copy_from_slice(&minor.to_be_bytes());
            w
        }
        "woff2" => ttf2woff2::encode(&finish_sfnt(font, ttf()?, "ttf", &name, pfed)?, ttf2woff2::BrotliQuality::default()).map_err(|e| e.to_string())?,
        "cff" => crate::cff_write::bare_font(font),
        "svg" => crate::svgfont::save(font).into_bytes(),
        // A Multiple Master font writes its masters.
        "pfa" | "pfb" if font.mm.is_some() => {
            let mm = font.mm.as_ref().unwrap();
            let mut set = crate::ps_write::MultipleMaster::from_family(&mm.family, &mm.masters)?;
            set.weights = mm.weights(&mm.blend);
            crate::ps_write::multiple_master(&set, ext == "pfb")?
        }
        "pfa" => crate::ps_write::type1(font, false),
        "pfb" => crate::ps_write::type1(font, true),
        "pt3" | "pf3" => crate::ps_write::type3(font),
        "ps" => crate::ps_write::type0(font),
        "cid" => crate::ps_write::cid(font),
        "t42" => crate::ps_write::type42(font, &ttf()?, false)?,
        "dfont" => crate::mac::write(font, crate::mac::MacOutput::SfntDfont, Some(&ttf()?), &[])?,
        "bin" => crate::mac::write(font, crate::mac::MacOutput::SfntMacBinary, Some(&ttf()?), &[])?,
        "otb" => crate::ebdt::embed(&ttf()?, &strikes(), false, true)?,
        "bdf" => crate::bitfonts::to_bdf(&strikes()[0]).into_bytes(),
        "pcf" => crate::pcf::write(&strikes()[0], &font.info.family),
        "fnt" => crate::winfonts::fnt(&strikes()[0], &font.info.copyright, font.info.weight_class as u16, font.info.italic_angle != 0.0, None),
        "fon" => crate::winfonts::fon(&strikes().iter().map(|s| crate::winfonts::fnt(s, &font.info.copyright, font.info.weight_class as u16, font.info.italic_angle != 0.0, None)).collect::<Vec<_>>()),
        "pdb" => {
            let ps = if font.info.postscript_name.is_empty() { font.info.family.clone() } else { font.info.postscript_name.clone() };
            let s = strikes();
            crate::palm::write(&ps, &s).or_else(|_| crate::palm::write(&ps, &s[..1]))?
        }
        "pdf" => crate::print::pdf(font, &crate::print::Sheet::FontDisplay { size: 18.0 }),
        other => return Err(format!("no output format for .{other}")),
    };
    let bytes = if ["ttf", "otf", "gai", "otb"].contains(&ext.as_str()) { finish_sfnt(font, bytes, &ext, &name, pfed)? } else { bytes };
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

/// [`generate_with`], then the metrics files `metrics` asks for beside
/// the output (`<stem>.afm`, `.pfm`, `.tfm`, `.ofm`, `.amfm`, `.g2n`), as
/// FontForge's GenerateScript does.
pub fn generate_all(font: &Font, path: &Path, bitmap_sizes: &[u16], pfed: &crate::pfed::Flags, metrics: &crate::metricsfiles::MetricsFlags) -> Result<(), String> {
    generate_with(font, path, bitmap_sizes, pfed)?;
    crate::metricsfiles::write_beside(font, path, metrics)
}

mod tempdir {
    /// Removes a scratch folder when dropped.
    pub struct Guard(pub std::path::PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_extension_writes_and_reopens() {
        let font = crate::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/Ambrosia.sfd")).unwrap();
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-gen", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        ["sfd", "ufo", "ttf", "otf", "woff", "woff2", "svg", "pfa", "pfb", "pt3", "t42", "dfont", "cff"].iter().for_each(|ext| {
            let file = dir.join(format!("A.{ext}"));
            super::generate(&font, &file, &[]).unwrap_or_else(|e| panic!("{ext}: {e}"));
            let back = crate::open(&file).unwrap_or_else(|e| panic!("{ext}: {e}"));
            assert!(back.index_of_char('a').is_some(), "{ext}");
        });
        assert!(super::generate(&font, &dir.join("A.xyz"), &[]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// What FontForge puts into every sfnt it writes, after the tables are
/// compiled: head.fontRevision, preserved tables, PfEd and FFTM.
fn finish_sfnt(font: &Font, bytes: Vec<u8>, ext: &str, name: &str, pfed: &crate::pfed::Flags) -> Result<Vec<u8>, String> {
    // head.fontRevision follows FontForge's reading of the version.
    let bytes = if !name.ends_with(".strikes.ttf") { crate::sfnt::with_revision(&bytes, crate::fontinfo::head_revision(font))? } else { bytes };
    // Preserved tables go into every sfnt FontForge would put them in.
    let bytes = if font.extra.tables.is_empty() { bytes } else { crate::sfnt::with_tables(&bytes, &font.extra.tables)? };
    // GX variations (`ttf_dumpvariations`): only a glyf-outline sfnt can
    // carry `gvar`, so not an `otf` CFF font.
    let bytes = match (ext, font.mm.as_deref()) {
        ("ttf" | "gai", Some(mm)) if mm.apple => crate::sfnt::with_tables(&bytes, &crate::ttfvar::tables(font, mm, &bytes))?,
        _ => bytes,
    };
    let bytes = match ["ttf", "otf"].contains(&ext).then(|| crate::pfed::table_for_sfnt(font, &bytes, pfed)).flatten() {
        Some(t) => crate::sfnt::with_tables(&bytes, &std::collections::BTreeMap::from([("PfEd".to_string(), t)]))?,
        None => bytes,
    };
    // FontForge's FFTM table (ttf_fftm_dump): its own build time, then the
    // font's creation and modification times, each as a 1904 date.
    let bytes = if ["ttf", "otf"].contains(&ext) && !pfed.no_fftm {
        let date = |k: &str| crate::fontinfo::get(font, k).and_then(|v| v.as_string().and_then(crate::fontinfo::date_secs));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let built = option_env!("SOURCE_DATE_EPOCH").and_then(|s| s.parse().ok()).unwrap_or(now);
        let created = date("openTypeHeadCreated").unwrap_or(now);
        let to1904 = |t: i64| (t + 2_082_844_800).to_be_bytes();
        let mut fftm = 1u32.to_be_bytes().to_vec();
        [built, created, now].iter().for_each(|t| fftm.extend_from_slice(&to1904(*t)));
        crate::sfnt::with_tables(&bytes, &std::collections::BTreeMap::from([("FFTM".to_string(), fftm)]))?
    } else {
        bytes
    };
    Ok(bytes)
}
