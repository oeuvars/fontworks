//! Export: sources compiled to binaries with fontc.
//!
//! fontc reads UFOs and designspaces from disk, so exports run on saved
//! sources. Static fonts compile one master UFO each; the variable font
//! compiles the designspace. WOFF2 is a TrueType build compressed with
//! ttf2woff2. fontc writes TrueType outlines only, so there is no CFF export.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Ttf,
    /// CFF outlines, CID-keyed for CID fonts (`cff_write`).
    Otf,
    /// TrueType with a (3,0) Symbol cmap at U+F000 plus the code.
    SymbolTtf,
    /// The bare CFF table as a file.
    Cff,
    /// Every master's TrueType in one collection.
    Ttc,
    Woff,
    Woff2,
    VariableTtf,
    Ufo,
    Ufo2,
    SvgFont,
    Pfa,
    Pfb,
    Type3,
    Type0,
    CidPs,
    Type42,
    Type42Cid,
    MmPfa,
    MmPfb,
    TtfDfont,
    OtfDfont,
    TtfMacBinary,
    PfbMacBinary,
    NfntMacBinary,
    NfntDfont,
    Fnt,
    Fon,
    Pcf,
    Palm,
    TtfStrikes,
    Otb,
    StrikesDfont,
    Bdf,
}

impl Format {
    pub const ALL: [Format; 34] = [Format::Ttf, Format::Otf, Format::SymbolTtf, Format::Cff, Format::Ttc, Format::Woff, Format::Woff2, Format::VariableTtf, Format::Ufo, Format::Ufo2, Format::SvgFont, Format::Pfa, Format::Pfb, Format::Type3, Format::Type0, Format::CidPs, Format::Type42, Format::Type42Cid, Format::MmPfa, Format::MmPfb, Format::TtfDfont, Format::OtfDfont, Format::TtfMacBinary, Format::PfbMacBinary, Format::NfntMacBinary, Format::NfntDfont, Format::Fnt, Format::Fon, Format::Pcf, Format::Palm, Format::TtfStrikes, Format::Otb, Format::StrikesDfont, Format::Bdf];

    pub fn label(self) -> &'static str {
        match self {
            Format::Ttf => "TrueType (.ttf)",
            Format::Otf => "OpenType CFF (.otf)",
            Format::SymbolTtf => "TrueType, Symbol encoding",
            Format::Cff => "Bare CFF (.cff)",
            Format::Ttc => "TrueType collection (.ttc)",
            Format::Woff => "WOFF",
            Format::Woff2 => "WOFF2",
            Format::VariableTtf => "Variable TrueType",
            Format::Ufo => "UFO 3",
            Format::Ufo2 => "UFO 2",
            Format::SvgFont => "SVG font",
            Format::Pfa => "PostScript Type 1 (.pfa)",
            Format::Pfb => "PostScript Type 1 (.pfb)",
            Format::Type3 => "PostScript Type 3",
            Format::Type0 => "PostScript Type 0",
            Format::CidPs => "PostScript CID-keyed",
            Format::Type42 => "PostScript Type 42",
            Format::Type42Cid => "PostScript Type 42, CID",
            Format::MmPfa => "Multiple Master (.pfa)",
            Format::MmPfb => "Multiple Master (.pfb)",
            Format::TtfDfont => "Mac TrueType (.dfont)",
            Format::OtfDfont => "Mac OpenType CFF (.dfont)",
            Format::TtfMacBinary => "Mac TrueType suitcase (MacBinary)",
            Format::PfbMacBinary => "Mac PostScript (MacBinary LWFN)",
            Format::NfntMacBinary => "Mac bitmaps, NFNT (MacBinary)",
            Format::NfntDfont => "Mac bitmaps, NFNT (.dfont)",
            Format::Fnt => "Windows bitmaps (.fnt)",
            Format::Fon => "Windows bitmap font (.fon)",
            Format::Pcf => "X11 bitmaps (.pcf)",
            Format::Palm => "Palm OS bitmaps (.pdb)",
            Format::TtfStrikes => "TrueType with bitmap strikes",
            Format::Otb => "OpenType bitmaps only (.otb)",
            Format::StrikesDfont => "Mac bitmap sfnt (.dfont)",
            Format::Bdf => "Bitmap strikes (.bdf)",
        }
    }
}

/// One saved master: its style name and UFO on disk.
#[derive(Clone, Debug)]
pub struct Source {
    pub style: String,
    pub ufo: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub family: String,
    pub masters: Vec<Source>,
    /// The designspace, for the variable font.
    pub designspace: Option<PathBuf>,
    /// Axis tags for the variable font's file name.
    pub axes: Vec<String>,
    pub formats: Vec<Format>,
    pub folder: PathBuf,
}

/// One file written, or why it was not.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub file: PathBuf,
    pub result: Result<usize, String>,
}

fn file_name(family: &str, style: &str, ext: &str) -> String {
    let clean = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>();
    format!("{}-{}.{ext}", clean(family), clean(style))
}

fn bitmap_extension(f: Format) -> &'static str {
    match f {
        Format::Fon => "fon",
        Format::Palm => "pdb",
        Format::TtfStrikes => "strikes.ttf",
        Format::Otb => "otb",
        _ => "bitmaps.dfont",
    }
}

/// File names for the Mac outputs (each a distinct name so they can sit
/// in one folder).
fn mac_extension(f: Format) -> &'static str {
    match f {
        Format::TtfDfont => "dfont",
        Format::OtfDfont => "otf.dfont",
        Format::TtfMacBinary => "ttf.bin",
        Format::PfbMacBinary => "pfb.bin",
        Format::NfntMacBinary => "nfnt.bin",
        _ => "nfnt.dfont",
    }
}

/// The file extension FontForge gives each PostScript output.
fn ps_extension(f: Format) -> &'static str {
    match f {
        Format::Pfa => "pfa",
        Format::Pfb => "pfb",
        Format::Type3 => "pt3",
        Format::Type0 => "ps",
        Format::CidPs => "cid",
        Format::Type42 => "t42",
        _ => "t42cid",
    }
}

/// `Family-Style-24.bdf` for one strike.
fn strike_name(family: &str, style: &str, ppem: u16) -> String {
    file_name(family, style, "bdf").replace(".bdf", &format!("-{ppem}.bdf"))
}

/// Compiles a UFO or designspace with fontc and returns the font's bytes.
pub fn compile(source: &Path) -> Result<Vec<u8>, String> {
    compile_with(source, false)
}

/// `compile`, optionally keeping contour direction as drawn (FontForge's
/// TrueType output does not reverse contours; fontc's default does).
pub fn compile_with(source: &Path, keep_direction: bool) -> Result<Vec<u8>, String> {
    let input = fontc::Input::new(source).map_err(|e| e.to_string())?;
    let src = input.create_source(&Default::default()).map_err(|e| e.to_string())?;
    let mut options = fontc::Options::default();
    if keep_direction {
        options.flags |= fontc::Flags::KEEP_DIRECTION;
    }
    fontc::generate_font(src, options).map_err(|e| e.to_string())
}

/// FontForge's TrueType outlines (tottf.c `dumpglyph`): each simple glyph
/// fontc wrote is replaced by the points FontForge writes for the font's
/// glyph ([`crate::order2::tt_contours`]: its own approximation of cubic
/// outlines, quadratic points kept as they are numbered), with the
/// bounding boxes, side bearings and maxima that follow from them.
pub fn fontforge_glyf(bytes: &[u8], font: &crate::Font) -> Result<Vec<u8>, String> {
    use read_fonts::{types::GlyphId, TableProvider};
    use read_fonts::tables::glyf::CurvePoint;
    use write_fonts::from_obj::{FromTableRef, ToOwnedTable};
    use write_fonts::tables::glyf::{Bbox, GlyfLocaBuilder, SimpleGlyph};
    let src = read_fonts::FontRef::new(bytes).map_err(|e| e.to_string())?;
    let (glyf, loca) = (src.glyf().map_err(|e| e.to_string())?, src.loca(None).map_err(|e| e.to_string())?);
    let post = src.post().ok();
    let count = src.maxp().map_err(|e| e.to_string())?.num_glyphs() as u32;
    let mut hmtx: write_fonts::tables::hmtx::Hmtx = src.hmtx().map_err(|e| e.to_string())?.to_owned_table();
    let advance = |h: &write_fonts::tables::hmtx::Hmtx, gid: usize| h.h_metrics.get(gid).or(h.h_metrics.last()).map_or(0, |m| m.advance);
    let mut builder = GlyfLocaBuilder::new();
    let (mut max_points, mut max_contours) = (0u16, 0u16);
    let mut bounds: Option<Bbox> = None;
    let (mut min_lsb, mut min_rsb, mut max_extent) = (i16::MAX, i16::MAX, i16::MIN);
    for gid in 0..count {
        let id = GlyphId::new(gid);
        let name = post.as_ref().and_then(|p| p.glyph_name(read_fonts::types::GlyphId16::new(gid as u16))).map(str::to_string);
        let model = name.as_deref().and_then(|n| font.index_of(n)).map(|i| &font.glyphs[i]);
        let old = loca.get_glyf(id, &glyf).map_err(|e| e.to_string())?;
        let ours = match (&old, model) {
            (Some(read_fonts::tables::glyf::Glyph::Simple(_)), Some(g)) if g.components.is_empty() => {
                let cs: Vec<Vec<(f64, f64, bool)>> = crate::order2::tt_contours(font, g).into_iter().filter(|c| !c.is_empty()).collect();
                (!cs.is_empty()).then(|| {
                    let all = cs.iter().flatten();
                    let (x0, y0, x1, y1) = all.fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)));
                    let contours = cs.iter().map(|c| write_fonts::tables::glyf::Contour::from(c.iter().map(|&(x, y, on)| CurvePoint::new(x.round_ties_even() as i16, y.round_ties_even() as i16, on)).collect::<Vec<_>>())).collect();
                    let bbox = Bbox { x_min: x0.floor() as i16, y_min: y0.floor() as i16, x_max: x1.ceil() as i16, y_max: y1.ceil() as i16 };
                    // hmtx takes the unrounded left edge as C converts it to an int.
                    (SimpleGlyph { bbox, contours, instructions: Vec::new(), overlaps: false }, x0.trunc() as i16)
                })
            }
            _ => None,
        };
        let glyph = match (ours, &old) {
            (Some((simple, lsb)), _) => {
                let gi = gid as usize;
                if gi < hmtx.h_metrics.len() {
                    hmtx.h_metrics[gi].side_bearing = lsb;
                } else if let Some(v) = hmtx.left_side_bearings.get_mut(gi - hmtx.h_metrics.len()) {
                    *v = lsb;
                }
                write_fonts::tables::glyf::Glyph::Simple(simple)
            }
            (None, None) => write_fonts::tables::glyf::Glyph::Empty,
            (None, Some(g)) => write_fonts::tables::glyf::Glyph::from_table_ref(g),
        };
        if let write_fonts::tables::glyf::Glyph::Simple(s) = &glyph {
            max_points = max_points.max(s.contours.iter().map(|c| c.len() as u16).sum());
            max_contours = max_contours.max(s.contours.len() as u16);
        }
        if let Some(b) = glyph.bbox() {
            bounds = Some(bounds.map_or(b, |a| a.union(b)));
            let lsb = if (gid as usize) < hmtx.h_metrics.len() { hmtx.h_metrics[gid as usize].side_bearing } else { hmtx.left_side_bearings.get(gid as usize - hmtx.h_metrics.len()).copied().unwrap_or(0) };
            let width = b.x_max - b.x_min;
            min_lsb = min_lsb.min(lsb);
            min_rsb = min_rsb.min((advance(&hmtx, gid as usize) as i32 - lsb as i32 - width as i32) as i16);
            max_extent = max_extent.max(lsb.saturating_add(width));
        }
        builder.add_glyph(&glyph).map_err(|e| e.to_string())?;
    }
    let (new_glyf, new_loca, format) = builder.build();
    let mut head: write_fonts::tables::head::Head = src.head().map_err(|e| e.to_string())?.to_owned_table();
    head.index_to_loc_format = format as i16;
    if let Some(b) = bounds {
        (head.x_min, head.y_min, head.x_max, head.y_max) = (b.x_min, b.y_min, b.x_max, b.y_max);
    }
    let mut maxp: write_fonts::tables::maxp::Maxp = src.maxp().map_err(|e| e.to_string())?.to_owned_table();
    maxp.max_points = Some(max_points.max(maxp.max_points.unwrap_or(0)));
    maxp.max_contours = Some(max_contours.max(maxp.max_contours.unwrap_or(0)));
    let mut hhea: write_fonts::tables::hhea::Hhea = src.hhea().map_err(|e| e.to_string())?.to_owned_table();
    if bounds.is_some() {
        hhea.min_left_side_bearing = min_lsb.into();
        hhea.min_right_side_bearing = min_rsb.into();
        hhea.x_max_extent = max_extent.into();
    }
    let out = write_fonts::FontBuilder::new()
        .add_table(&new_glyf)
        .and_then(|b| b.add_table(&new_loca))
        .and_then(|b| b.add_table(&head))
        .and_then(|b| b.add_table(&maxp))
        .and_then(|b| b.add_table(&hhea))
        .and_then(|b| b.add_table(&hmtx))
        .map_err(|e| e.to_string())?
        .copy_missing_tables(src)
        .build();
    Ok(out)
}

/// fontc's TrueType for `font` (saved as the UFO `ufo`) with FontForge's
/// outlines, then the font's TrueType programs, glyph instructions and
/// MATH table, which fontc leaves out.
pub fn compile_fontforge_ttf(font: &crate::Font, ufo: &Path) -> Result<Vec<u8>, String> {
    let bytes = fontforge_glyf(&compile_with(ufo, true)?, font)?;
    let hinted = crate::hinting::apply(&bytes, font).map(|(b, _)| b)?;
    crate::tables::add_math(&hinted, font)
}

/// `compile`, then the source's TrueType programs, glyph instructions and
/// MATH table put in, which fontc leaves out.
pub fn compile_hinted(ufo: &Path) -> Result<Vec<u8>, String> {
    compile_hinted_with(ufo, false)
}

pub fn compile_hinted_with(ufo: &Path, keep_direction: bool) -> Result<Vec<u8>, String> {
    let bytes = compile_with(ufo, keep_direction)?;
    let font = crate::open(ufo).map_err(|e| e.to_string())?;
    let hinted = crate::hinting::apply(&bytes, &font).map(|(b, _)| b)?;
    crate::tables::add_math(&hinted, &font)
}

/// The files a job will write, for the sheet's count before running.
pub fn planned_files(job: &Job) -> Vec<PathBuf> {
    job.formats
        .iter()
        .flat_map(|f| match f {
            Format::Ttf => job.masters.iter().map(|m| file_name(&job.family, &m.style, "ttf")).collect::<Vec<_>>(),
            Format::Otf => job.masters.iter().map(|m| file_name(&job.family, &m.style, "otf")).collect(),
            Format::SymbolTtf => job.masters.iter().map(|m| file_name(&job.family, &m.style, "ttf").replace(".ttf", "-Symbol.ttf")).collect(),
            Format::Cff => job.masters.iter().map(|m| file_name(&job.family, &m.style, "cff")).collect(),
            Format::SvgFont => job.masters.iter().map(|m| file_name(&job.family, &m.style, "svg")).collect(),
            Format::Pfa | Format::Pfb | Format::Type3 | Format::Type0 | Format::CidPs | Format::Type42 | Format::Type42Cid => {
                job.masters.iter().map(|m| file_name(&job.family, &m.style, ps_extension(*f))).collect()
            }
            Format::MmPfa | Format::MmPfb if job.designspace.is_some() => {
                vec![format!("{}MM.{}", job.family.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>(), if *f == Format::MmPfa { "pfa" } else { "pfb" })]
            }
            Format::MmPfa | Format::MmPfb => Vec::new(),
            Format::Fnt | Format::Pcf => job.masters.iter().flat_map(|m| crate::bitmaps::STRIKES.map(|p| strike_name(&job.family, &m.style, p).replace(".bdf", if *f == Format::Fnt { ".fnt" } else { ".pcf" }))).collect(),
            Format::Fon | Format::Palm | Format::TtfStrikes | Format::Otb | Format::StrikesDfont => job.masters.iter().map(|m| file_name(&job.family, &m.style, bitmap_extension(*f))).collect(),
            Format::TtfDfont | Format::OtfDfont | Format::TtfMacBinary | Format::PfbMacBinary | Format::NfntMacBinary | Format::NfntDfont => {
                job.masters.iter().map(|m| file_name(&job.family, &m.style, mac_extension(*f))).collect()
            }
            Format::Woff => job.masters.iter().map(|m| file_name(&job.family, &m.style, "woff")).collect(),
            Format::Ufo2 => job.masters.iter().map(|m| file_name(&job.family, &m.style, "ufo").replace(".ufo", "-UFO2.ufo")).collect(),
            Format::Ttc => vec![format!("{}.ttc", job.family.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>())],
            Format::Woff2 => job.masters.iter().map(|m| file_name(&job.family, &m.style, "woff2")).collect(),
            Format::Ufo => job.masters.iter().map(|m| file_name(&job.family, &m.style, "ufo")).collect(),
            Format::Bdf => job
                .masters
                .iter()
                .flat_map(|m| crate::bitmaps::STRIKES.map(|p| strike_name(&job.family, &m.style, p)))
                .collect(),
            Format::VariableTtf if job.designspace.is_some() => {
                let clean: String = job.family.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                vec![format!("{clean}[{}].ttf", job.axes.join(","))]
            }
            Format::VariableTtf => Vec::new(),
        })
        .map(|n| job.folder.join(n))
        .collect()
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    std::fs::read_dir(from)?.try_for_each(|entry| {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() { copy_dir(&entry.path(), &target) } else { std::fs::copy(entry.path(), target).map(|_| ()) }
    })
}

/// Runs every format for every master. Each file succeeds or fails on its
/// own; a static TrueType build is reused for WOFF2.
pub fn run(job: &Job) -> Vec<Outcome> {
    if let Err(e) = std::fs::create_dir_all(&job.folder) {
        return vec![Outcome { file: job.folder.clone(), result: Err(e.to_string()) }];
    }
    let write = |file: PathBuf, bytes: Result<Vec<u8>, String>| -> Outcome {
        let result = bytes.and_then(|b| std::fs::write(&file, &b).map(|_| b.len()).map_err(|e| e.to_string()));
        Outcome { file, result }
    };
    let wants = |f: Format| job.formats.contains(&f);
    let mut out: Vec<Outcome> = job
        .masters
        .iter()
        .flat_map(|m| {
            let mut v = Vec::new();
            if wants(Format::Ttf) || wants(Format::Woff2) || wants(Format::Woff) || wants(Format::SymbolTtf) {
                let ttf = compile_hinted(&m.ufo);
                if wants(Format::Woff) {
                    v.push(write(job.folder.join(file_name(&job.family, &m.style, "woff")), ttf.clone().and_then(|b| crate::sfnt::woff(&b))));
                }
                if wants(Format::SymbolTtf) {
                    let sym = ttf.clone().and_then(|b| crate::sfnt::symbol(&b, &crate::open(&m.ufo).map_err(|e| e.to_string())?));
                    v.push(write(job.folder.join(file_name(&job.family, &m.style, "ttf").replace(".ttf", "-Symbol.ttf")), sym));
                }
                if wants(Format::Ttf) {
                    v.push(write(job.folder.join(file_name(&job.family, &m.style, "ttf")), ttf.clone()));
                }
                if wants(Format::Woff2) {
                    let woff = ttf.and_then(|b| ttf2woff2::encode(&b, ttf2woff2::BrotliQuality::default()).map_err(|e| e.to_string()));
                    v.push(write(job.folder.join(file_name(&job.family, &m.style, "woff2")), woff));
                }
            }
            [Format::Pfa, Format::Pfb, Format::Type3, Format::Type0, Format::CidPs].into_iter().filter(|f| wants(*f)).for_each(|f| {
                let bytes = crate::open(&m.ufo).map_err(|e| e.to_string()).map(|font| match f {
                    Format::Pfa => crate::ps_write::type1(&font, false),
                    Format::Pfb => crate::ps_write::type1(&font, true),
                    Format::Type3 => crate::ps_write::type3(&font),
                    Format::Type0 => crate::ps_write::type0(&font),
                    _ => crate::ps_write::cid(&font),
                });
                v.push(write(job.folder.join(file_name(&job.family, &m.style, ps_extension(f))), bytes));
            });
            [Format::Type42, Format::Type42Cid].into_iter().filter(|f| wants(*f)).for_each(|f| {
                let bytes = compile_hinted(&m.ufo).and_then(|ttf| crate::open(&m.ufo).map_err(|e| e.to_string()).and_then(|font| crate::ps_write::type42(&font, &ttf, f == Format::Type42Cid)));
                v.push(write(job.folder.join(file_name(&job.family, &m.style, ps_extension(f))), bytes));
            });
            [Format::TtfDfont, Format::OtfDfont, Format::TtfMacBinary, Format::PfbMacBinary, Format::NfntMacBinary, Format::NfntDfont].into_iter().filter(|f| wants(*f)).for_each(|f| {
                use crate::mac::MacOutput;
                let bytes = crate::open(&m.ufo).map_err(|e| e.to_string()).and_then(|font| match f {
                    Format::TtfDfont => crate::mac::write(&font, MacOutput::SfntDfont, Some(&compile_hinted(&m.ufo)?), &[]),
                    Format::OtfDfont => crate::mac::write(&font, MacOutput::SfntDfont, Some(&crate::cff_write::otf(&m.ufo)?), &[]),
                    Format::TtfMacBinary => crate::mac::write(&font, MacOutput::SfntMacBinary, Some(&compile_hinted(&m.ufo)?), &[]),
                    Format::PfbMacBinary => crate::mac::write(&font, MacOutput::PostScriptMacBinary, None, &[]),
                    Format::NfntMacBinary => crate::mac::write(&font, MacOutput::NfntMacBinary, None, &crate::bitmaps::STRIKES),
                    _ => crate::mac::write(&font, MacOutput::NfntDfont, None, &crate::bitmaps::STRIKES),
                });
                v.push(write(job.folder.join(file_name(&job.family, &m.style, mac_extension(f))), bytes));
            });
            if [Format::Fnt, Format::Fon, Format::Pcf, Format::Palm, Format::TtfStrikes, Format::Otb, Format::StrikesDfont].iter().any(|f| wants(*f)) {
                use crate::bitfonts::Strike;
                match crate::open(&m.ufo) {
                    Ok(font) => {
                        let strikes: Vec<Strike> = crate::bitmaps::STRIKES.iter().map(|&p| Strike::from_font(&font, p)).collect();
                        let ps = if font.info.postscript_name.is_empty() { font.info.family.replace(' ', "") } else { font.info.postscript_name.clone() };
                        let italic = font.info.italic_angle != 0.0;
                        let fnts: Vec<Vec<u8>> = strikes.iter().map(|s| crate::winfonts::fnt(s, &font.info.copyright, font.info.weight_class as u16, italic, None)).collect();
                        if wants(Format::Fnt) {
                            strikes.iter().zip(&fnts).for_each(|(s, f)| v.push(write(job.folder.join(strike_name(&job.family, &m.style, s.ppem).replace(".bdf", ".fnt")), Ok(f.clone()))));
                        }
                        if wants(Format::Fon) {
                            v.push(write(job.folder.join(file_name(&job.family, &m.style, "fon")), Ok(crate::winfonts::fon(&fnts))));
                        }
                        if wants(Format::Pcf) {
                            strikes.iter().for_each(|s| {
                                let xlfd = format!("-fontworks-{}-medium-r-normal--{}-{}-75-75-p-0-iso10646-1", font.info.family.replace(' ', ""), s.ppem, s.ppem as u32 * 10);
                                v.push(write(job.folder.join(strike_name(&job.family, &m.style, s.ppem).replace(".bdf", ".pcf")), Ok(crate::pcf::write(s, &xlfd))));
                            });
                        }
                        if wants(Format::Palm) {
                            // All strikes when their widths scale exactly, else the smallest alone.
                            let palm = crate::palm::write(&ps, &strikes).or_else(|_| crate::palm::write(&ps, &strikes[..1]));
                            v.push(write(job.folder.join(file_name(&job.family, &m.style, "pdb")), palm));
                        }
                        let embedded = |apple: bool, only: bool| compile_hinted(&m.ufo).and_then(|ttf| crate::ebdt::embed(&ttf, &strikes, apple, only));
                        if wants(Format::TtfStrikes) {
                            v.push(write(job.folder.join(file_name(&job.family, &m.style, bitmap_extension(Format::TtfStrikes))), embedded(false, false)));
                        }
                        if wants(Format::Otb) {
                            v.push(write(job.folder.join(file_name(&job.family, &m.style, "otb")), embedded(false, true)));
                        }
                        if wants(Format::StrikesDfont) {
                            let d = embedded(true, true).and_then(|sfnt| crate::mac::write(&font, crate::mac::MacOutput::SfntDfont, Some(&sfnt), &[]));
                            v.push(write(job.folder.join(file_name(&job.family, &m.style, bitmap_extension(Format::StrikesDfont))), d));
                        }
                    }
                    Err(e) => v.push(Outcome { file: m.ufo.clone(), result: Err(e.to_string()) }),
                }
            }
            if wants(Format::SvgFont) {
                let svg = crate::open(&m.ufo).map(|f| crate::svgfont::save(&f).into_bytes()).map_err(|e| e.to_string());
                v.push(write(job.folder.join(file_name(&job.family, &m.style, "svg")), svg));
            }
            if wants(Format::Cff) {
                v.push(write(job.folder.join(file_name(&job.family, &m.style, "cff")), crate::cff_write::bare(&m.ufo)));
            }
            if wants(Format::Ufo2) {
                let file = job.folder.join(file_name(&job.family, &m.style, "ufo").replace(".ufo", "-UFO2.ufo"));
                let result = crate::open(&m.ufo).map_err(|e| e.to_string()).and_then(|f| crate::save_ufo2(&f, &file).map(|_| 0).map_err(|e| e.to_string()));
                v.push(Outcome { file, result });
            }
            if wants(Format::Otf) {
                v.push(write(job.folder.join(file_name(&job.family, &m.style, "otf")), crate::cff_write::otf(&m.ufo)));
            }
            if wants(Format::Bdf) {
                match crate::open(&m.ufo) {
                    Ok(font) => crate::bitmaps::STRIKES.iter().for_each(|&p| {
                        let file = job.folder.join(strike_name(&job.family, &m.style, p));
                        v.push(write(file, Ok(crate::bitmaps::bdf(&font, p).into_bytes())));
                    }),
                    Err(e) => v.push(Outcome { file: m.ufo.clone(), result: Err(e.to_string()) }),
                }
            }
            if wants(Format::Ufo) {
                let file = job.folder.join(file_name(&job.family, &m.style, "ufo"));
                let _ = std::fs::remove_dir_all(&file);
                let result = copy_dir(&m.ufo, &file).map(|_| 0).map_err(|e| e.to_string());
                v.push(Outcome { file, result });
            }
            v
        })
        .collect();
    [Format::MmPfa, Format::MmPfb].into_iter().filter(|f| wants(*f)).for_each(|f| {
        let Some(ds) = &job.designspace else { return };
        let file = planned_files(&Job { formats: vec![f], ..job.clone() }).remove(0);
        let bytes = crate::family::open_family(ds).map_err(|e| e.to_string()).and_then(|(family, fonts)| {
            let mm = crate::ps_write::MultipleMaster::from_family(&family, &fonts)?;
            crate::ps_write::multiple_master(&mm, f == Format::MmPfb)
        });
        out.push(write(file, bytes));
    });
    if wants(Format::Ttc) {
        let file = planned_files(&Job { formats: vec![Format::Ttc], ..job.clone() }).remove(0);
        let fonts = job.masters.iter().map(|m| compile_hinted(&m.ufo)).collect::<Result<Vec<_>, _>>();
        out.push(write(file, fonts.and_then(|f| crate::sfnt::collection(&f))));
    }
    if wants(Format::VariableTtf)
        && let Some(ds) = &job.designspace
    {
        let file = planned_files(&Job { formats: vec![Format::VariableTtf], ..job.clone() }).remove(0);
        out.push(write(file, compile(ds)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use read_fonts::{FontRef, TableProvider};

    #[test]
    fn compiles_a_ufo_with_features_and_kerning_to_ttf_and_woff2() {
        let dir = std::env::temp_dir().join(format!("fontworks-test-{}-export", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ufo = dir.join("G.ufo");
        crate::save_ufo(&crate::open("/System/Library/Fonts/Supplemental/Georgia.ttf").unwrap(), &ufo).unwrap();
        let mut doc = crate::Document::new(crate::open(&ufo).unwrap());
        doc.set_features("languagesystem DFLT dflt;\nfeature liga {\n    sub f i by fi;\n} liga;\n".into());
        doc.set_kerning("T", "o", Some(-120.0));
        let a = doc.font.index_of("A").unwrap();
        doc.edit(a, |g| g.anchors.push(crate::Anchor { name: "top".into(), x: 700.0, y: 1500.0 }));
        doc.save().unwrap();

        let job = Job {
            family: "Georgia".into(),
            masters: vec![Source { style: "Regular".into(), ufo: ufo.clone() }],
            designspace: None,
            axes: vec![],
            formats: Format::ALL.to_vec(),
            folder: dir.join("out"),
        };
        let outcomes = run(&job);
        assert!(outcomes.iter().all(|o| o.result.is_ok()), "{outcomes:?}");
        let ttf = std::fs::read(dir.join("out/Georgia-Regular.ttf")).unwrap();
        let font = FontRef::new(&ttf).unwrap();
        assert_eq!(font.maxp().unwrap().num_glyphs() as usize, doc.font.glyphs.len());
        // The compiled font carries the liga feature and the T/o kern.
        let back = crate::open_bytes(&ttf).unwrap();
        assert_eq!(back.kerning.value("T", "o"), -120.0);
        let tags = crate::layout::summarize(&font);
        assert!(tags.iter().any(|t| t.tag == "liga") && tags.iter().any(|t| t.tag == "kern"));
        let woff = std::fs::read(dir.join("out/Georgia-Regular.woff2")).unwrap();
        assert_eq!(&woff[..4], b"wOF2");
        assert!(woff.len() < ttf.len());
        // Every other format opens again with the same glyphs.
        let count = doc.font.glyphs.len();
        ["Georgia-Regular.woff", "Georgia-Regular.otf", "Georgia-Regular-Symbol.ttf", "Georgia-Regular-UFO2.ufo", "Georgia-Regular.svg", "Georgia-Regular.pfa", "Georgia-Regular.pfb", "Georgia-Regular.dfont", "Georgia-Regular.otf.dfont", "Georgia-Regular.ttf.bin", "Georgia-Regular.pfb.bin", "Georgia-Regular.strikes.ttf"].iter().for_each(|f| {
            let back = crate::open(dir.join("out").join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert_eq!(back.glyphs.len(), count, "{f}");
        });
        // A collection face reads back with fewer glyphs in FontForge too
        // (1134 from Georgia's .ttf, 1107 from its .ttc, oracle and port).
        let ttc = crate::open(dir.join("out/Georgia.ttc")).unwrap();
        assert!(ttc.index_of_char('a').is_some() && ttc.glyphs.len() <= count);
        // Bitmap outputs reopen with the 16 px strike.
        ["Georgia-Regular.fon", "Georgia-Regular.otb", "Georgia-Regular.pdb", "Georgia-Regular-16.fnt", "Georgia-Regular-16.pcf", "Georgia-Regular.bitmaps.dfont"].iter().for_each(|f| {
            let back = crate::open(dir.join("out").join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert!(back.index_of_char('a').is_some() && !back.strikes.is_empty(), "{f}");
        });
        // .cff is a FontSet resource around the CFF, as FontForge writes it.
        let cff = std::fs::read(dir.join("out/Georgia-Regular.cff")).unwrap();
        assert!(cff.starts_with(b"%!PS-Adobe-3.0 Resource-FontSet"));
        assert_eq!(crate::open(dir.join("out/Georgia-Regular.cff")).unwrap().glyphs.len(), count);
        // UFO 2: format 1 glyphs with anchors as move points, UFO 2 groups.
        let ufo2 = dir.join("out/Georgia-Regular-UFO2.ufo");
        assert!(std::fs::read_to_string(ufo2.join("metainfo.plist")).unwrap().contains("<integer>2</integer>"));
        let aacute = std::fs::read_to_string(ufo2.join("glyphs/A_acute.glif")).unwrap_or_default();
        let a = std::fs::read_to_string(ufo2.join("glyphs/A_.glif")).unwrap();
        assert!(a.contains("format=\"1\"") && !a.contains("<anchor") && !aacute.contains("<anchor"), "{a}");
        assert!(!ufo2.join("layercontents.plist").exists());
        let (before, after) = (doc.font.glyph("A").unwrap(), crate::open(&ufo2).unwrap());
        assert!(!before.anchors.is_empty());
        assert_eq!(after.glyph("A").unwrap().anchors, before.anchors);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
