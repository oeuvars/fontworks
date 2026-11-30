//! The command palette: every glyph command by name, filtered as you type.
//! Enter runs it on the current glyph, Option-Enter on every glyph; each run
//! is one undo step.

use fontworks_core::ops;
use fontworks_core::{Font, Glyph};
use gpui::{AnyElement, Context, div, prelude::*, px};

use super::{Editing, Screen, Workbench};
use fontworks_core::encoding;
use crate::textedit::TextEdit;
use crate::theme;

type GlyphOp = fn(&Font, &mut Glyph, bool);

#[derive(Clone, Copy)]
enum Run {
    /// Changes glyphs; gets the font as it was, the glyph, and whether the
    /// font draws quadratic curves.
    Glyph(GlyphOp),
    CopyGlyph,
    CutGlyph,
    PasteGlyph,
    PasteInto,
    CopyReference,
    CopyBearings,
    PasteBearings,
    CopyWidth,
    PasteWidth,
    Go(Screen),
    Export,
    DeleteGlyph,
    Merge,
    Compare,
    /// Kerns A–Z (`true`) or a–z against HH or nn.
    AutoKern(bool),
    /// Respaces A–Z (`true`) or a–z against H or n.
    AutoWidth(bool),
    MeasureHints,
    Autohint,
    ToggleBackground,
    EditForeground,
    /// Font-wide encoding work; returns how many glyphs changed.
    Encoding(fn(&mut Font) -> usize),
    /// Adds small capitals, superiors or inferiors as new glyphs.
    Scaled(ops::ScaledSet),
}

/// What a command that needs a font file does with it.
#[derive(Clone, Copy)]
pub(super) enum FileAction {
    Merge,
    Compare,
    /// Toward the other font by this fraction.
    Interpolate(f64),
}

/// Commands that take a value typed after their keyword: `scale 120`,
/// `rename a.ss01`. The palette shows them once the keyword matches.
#[derive(Clone, Copy)]
enum ArgKind {
    Scale,
    Rotate,
    Slant,
    Stroke,
    Weight,
    Height,
    Anchor,
    Interpolate,
    Thin,
    Outline,
    Inline,
    Shadow,
    Rename,
    Add,
    Color,
    Reencode,
    Face,
    Layer,
    Italic,
    HStem,
    VStem,
    Print,
    Image,
}

const ARG_COMMANDS: [(&str, ArgKind); 23] = [
    ("scale", ArgKind::Scale),
    ("rotate", ArgKind::Rotate),
    ("slant", ArgKind::Slant),
    ("stroke", ArgKind::Stroke),
    ("weight", ArgKind::Weight),
    ("height", ArgKind::Height),
    ("anchor", ArgKind::Anchor),
    ("interpolate", ArgKind::Interpolate),
    ("thin", ArgKind::Thin),
    ("outline", ArgKind::Outline),
    ("inline", ArgKind::Inline),
    ("shadow", ArgKind::Shadow),
    ("rename", ArgKind::Rename),
    ("add", ArgKind::Add),
    ("color", ArgKind::Color),
    ("reencode", ArgKind::Reencode),
    ("face", ArgKind::Face),
    ("layer", ArgKind::Layer),
    ("italic", ArgKind::Italic),
    ("hstem", ArgKind::HStem),
    ("vstem", ArgKind::VStem),
    ("print", ArgKind::Print),
    ("image", ArgKind::Image),
];

const COLORS: [(&str, &str); 7] =
    [("red", "1,0.3,0.3,1"), ("orange", "1,0.6,0.2,1"), ("yellow", "1,0.9,0.2,1"), ("green", "0.3,0.8,0.4,1"), ("blue", "0.3,0.6,1,1"), ("purple", "0.6,0.4,0.9,1"), ("none", "")];

/// The value command a query names, with its argument, if any.
fn arg_command(query: &str) -> Option<(ArgKind, String, String)> {
    let mut parts = query.trim().splitn(2, ' ');
    let word = parts.next()?.to_lowercase();
    let arg = parts.next().unwrap_or("").trim().to_string();
    if word.len() < 2 {
        return None;
    }
    let (name, kind) = ARG_COMMANDS.iter().find(|(n, _)| n.starts_with(&word))?;
    let label = match kind {
        ArgKind::Scale => format!("Scale to {}%", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Rotate => format!("Rotate by {}°", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Slant => format!("Slant by {}°", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Stroke => format!("Expand stroke, {} units", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Weight => format!("Add weight, {} units", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Height => format!("Set vertical advance to {}", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Anchor => format!("Add anchor {}", if arg.is_empty() { "top, bottom, _top…" } else { &arg }),
        ArgKind::Interpolate => format!("Interpolate {}% toward a font…", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Thin => format!("Remove weight, {} units", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Outline => format!("Outline, {} units thick", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Inline => format!("Inline, {} units inside the edge", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Shadow => format!("Shadow, {} units down and right", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Rename => format!("Rename glyph to {}", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Add => format!("Add glyph {}", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Reencode => match encoding::code_page(&arg) {
            Some((page, _)) => format!("Reencode to {page}"),
            None => format!("Reencode to {}", if arg.is_empty() { "Mac Roman, 1250, 8859-5, KOI8-R…" } else { &arg }),
        },
        ArgKind::Face => format!("Open face {} of the collection", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Image => format!("Import background image {}", if arg.is_empty() { "PATH…" } else { &arg }),
        ArgKind::Print => match arg.split_whitespace().next().unwrap_or("") {
            "glyph" => "Print the glyph, one page".to_string(),
            "sizes" => "Print the glyph at 24 sizes".to_string(),
            "sample" => format!("Print sample text: {}", arg.split_once(' ').map_or("…", |s| s.1)),
            _ => "Print every glyph (print display, glyph, sizes or sample TEXT)".to_string(),
        },
        ArgKind::HStem => format!("Add horizontal stem hint {}", if arg.is_empty() { "bottom height…" } else { &arg }),
        ArgKind::VStem => format!("Add vertical stem hint {}", if arg.is_empty() { "left width…" } else { &arg }),
        ArgKind::Italic => format!("Make the font italic at {}°", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Layer => format!("Edit layer {}", if arg.is_empty() { "…" } else { &arg }),
        ArgKind::Color => format!("Color glyph {}", if arg.is_empty() { COLORS.iter().map(|c| c.0).collect::<Vec<_>>().join(", ") } else { arg.clone() }),
    };
    let _ = name;
    Some((*kind, arg, label))
}

struct Command {
    group: &'static str,
    name: &'static str,
    keys: &'static str,
    run: Run,
}

const COMMANDS: [Command; 58] = [
    Command { group: "Outline", name: "Remove overlap", keys: "", run: Run::Glyph(|_, g, q| drop(ops::remove_overlap(g, q))) },
    Command { group: "Outline", name: "Intersect", keys: "", run: Run::Glyph(|_, g, q| drop(ops::intersect(g, q))) },
    Command { group: "Outline", name: "Find intersections", keys: "", run: Run::Glyph(|_, g, _| { fontworks_core::edit::find_intersections(g); }) },
    Command { group: "Outline", name: "Correct direction", keys: "", run: Run::Glyph(|_, g, q| ops::correct_direction(g, q)) },
    Command { group: "Outline", name: "Add extrema", keys: "", run: Run::Glyph(|_, g, _| { ops::add_extrema(g); }) },
    Command { group: "Outline", name: "Simplify", keys: "", run: Run::Glyph(|_, g, _| { ops::simplify(g); }) },
    Command { group: "Outline", name: "Round to integers", keys: "", run: Run::Glyph(|_, g, _| ops::round(g)) },
    Command { group: "Outline", name: "Canonical start points", keys: "", run: Run::Glyph(|_, g, _| ops::canonical_start(g)) },
    Command { group: "Outline", name: "Expand stroke, 40 units", keys: "", run: Run::Glyph(|_, g, q| drop(ops::expand_stroke(g, 40.0, q))) },
    Command { group: "Transform", name: "Flip horizontally", keys: "", run: Run::Glyph(|_, g, _| ops::flip_horizontal(g)) },
    Command { group: "Transform", name: "Flip vertically", keys: "", run: Run::Glyph(|f, g, _| ops::flip_vertical(g, f.metrics.x_height / 2.0)) },
    Command { group: "Transform", name: "Rotate 90°", keys: "", run: Run::Glyph(|_, g, _| ops::transform(g, [0.0, 1.0, -1.0, 0.0, 0.0, 0.0])) },
    Command { group: "Transform", name: "Scale 110%", keys: "", run: Run::Glyph(|_, g, _| ops::transform(g, [1.1, 0.0, 0.0, 1.1, 0.0, 0.0])) },
    Command { group: "Transform", name: "Scale 90%", keys: "", run: Run::Glyph(|_, g, _| ops::transform(g, [0.9, 0.0, 0.0, 0.9, 0.0, 0.0])) },
    Command { group: "Style", name: "Oblique, 12°", keys: "", run: Run::Glyph(|_, g, _| ops::slant(g, 12.0)) },
    Command { group: "Style", name: "Condense to 90%", keys: "", run: Run::Glyph(|_, g, _| {
        ops::transform(g, [0.9, 0.0, 0.0, 1.0, 0.0, 0.0]);
        g.advance = (g.advance * 0.9).round();
    }) },
    Command { group: "Style", name: "Build small capitals", keys: "", run: Run::Scaled(ops::ScaledSet::SmallCaps) },
    Command { group: "Style", name: "Build superiors", keys: "", run: Run::Scaled(ops::ScaledSet::Superiors) },
    Command { group: "Style", name: "Build inferiors", keys: "", run: Run::Scaled(ops::ScaledSet::Inferiors) },
    Command { group: "Build", name: "Build accented glyph", keys: "", run: Run::Glyph(|f, g, _| {
        if let Some(b) = ops::build_composite(f, &g.name) {
            *g = Glyph { unicodes: if g.unicodes.is_empty() { b.unicodes.clone() } else { g.unicodes.clone() }, anchors: g.anchors.clone(), ..b };
        }
    }) },
    Command { group: "Build", name: "Correct references", keys: "", run: Run::Glyph(|f, g, _| ops::correct_references(f, g)) },
    Command { group: "Build", name: "Clear anchors", keys: "", run: Run::Glyph(|_, g, _| g.anchors.clear()) },
    Command { group: "Build", name: "Unlink references", keys: "", run: Run::Glyph(|f, g, _| ops::decompose(f, g)) },
    Command { group: "Spacing", name: "Center in width", keys: "", run: Run::Glyph(|f, g, _| center(f, g)) },
    Command { group: "Spacing", name: "Auto width capitals", keys: "", run: Run::AutoWidth(true) },
    Command { group: "Spacing", name: "Auto width lowercase", keys: "", run: Run::AutoWidth(false) },
    Command { group: "Spacing", name: "Auto kern capitals", keys: "", run: Run::AutoKern(true) },
    Command { group: "Spacing", name: "Auto kern lowercase", keys: "", run: Run::AutoKern(false) },
    Command { group: "Hints", name: "Measure PostScript hints", keys: "", run: Run::MeasureHints },
    Command { group: "Hints", name: "Autohint TrueType", keys: "", run: Run::Autohint },
    Command { group: "Hints", name: "Autohint PostScript stems", keys: "", run: Run::Glyph(|f, g, _| {
        let outline: Vec<_> = g.contours.iter().flat_map(|c| c.path()).collect();
        g.stems = fontworks_core::pshints::autohint(&outline, f.info.units_per_em);
    }) },
    Command { group: "Hints", name: "Clear PostScript stems", keys: "", run: Run::Glyph(|_, g, _| g.stems = Default::default()) },
    Command { group: "Layers", name: "Edit background layer", keys: "", run: Run::ToggleBackground },
    Command { group: "Layers", name: "Edit foreground", keys: "", run: Run::EditForeground },
    Command { group: "Layers", name: "Copy foreground to background", keys: "", run: Run::Glyph(|_, g, _| g.background = g.contours.clone()) },
    Command { group: "Layers", name: "Swap foreground and background", keys: "", run: Run::Glyph(|_, g, _| std::mem::swap(&mut g.contours, &mut g.background)) },
    Command { group: "Layers", name: "Clear background", keys: "", run: Run::Glyph(|_, g, _| g.background.clear()) },
    Command { group: "Layers", name: "Clear background image", keys: "", run: Run::Glyph(|_, g, _| g.image = None) },
    Command { group: "Outline", name: "Autotrace background image", keys: "", run: Run::Glyph(|_, g, q| {
        if let Some(img) = &g.image
            && let Ok(contours) = fontworks_core::autotrace::trace(img, q)
        {
            g.contours.extend(contours);
        }
    }) },
    Command { group: "Encoding", name: "Rename glyphs to AGL names", keys: "", run: Run::Encoding(|f| encoding::rename_all(f, encoding::Names::Friendly)) },
    Command { group: "Encoding", name: "Rename glyphs to uniXXXX names", keys: "", run: Run::Encoding(|f| encoding::rename_all(f, encoding::Names::Production)) },
    Command { group: "Encoding", name: "Sort glyphs by Unicode", keys: "", run: Run::Encoding(|f| {
        encoding::sort_by_unicode(f);
        f.glyphs.len()
    }) },
    Command { group: "Glyphs", name: "Delete glyph", keys: "", run: Run::DeleteGlyph },
    Command { group: "Glyphs", name: "Merge glyphs from a font…", keys: "", run: Run::Merge },
    Command { group: "Glyphs", name: "Compare with a font…", keys: "", run: Run::Compare },
    Command { group: "Edit", name: "Copy glyph", keys: "⌘C", run: Run::CopyGlyph },
    Command { group: "Edit", name: "Cut glyph", keys: "⌘X", run: Run::CutGlyph },
    Command { group: "Edit", name: "Paste glyph", keys: "⌘V", run: Run::PasteGlyph },
    Command { group: "Edit", name: "Paste into glyph", keys: "", run: Run::PasteInto },
    Command { group: "Edit", name: "Copy as reference", keys: "", run: Run::CopyReference },
    Command { group: "Edit", name: "Copy sidebearings", keys: "", run: Run::CopyBearings },
    Command { group: "Edit", name: "Paste sidebearings", keys: "", run: Run::PasteBearings },
    Command { group: "Edit", name: "Copy width", keys: "", run: Run::CopyWidth },
    Command { group: "Edit", name: "Paste width", keys: "", run: Run::PasteWidth },
    Command { group: "Go to", name: "Problems", keys: "", run: Run::Go(Screen::Problems) },
    Command { group: "Go to", name: "Spacing", keys: "", run: Run::Go(Screen::Spacing) },
    Command { group: "Go to", name: "Features", keys: "", run: Run::Go(Screen::Features) },
    Command { group: "File", name: "Export…", keys: "⌘E", run: Run::Export },
];

/// Moves the outline so both sidebearings are equal.
fn center(_: &Font, g: &mut Glyph) {
    let xs: Vec<f64> = g.contours.iter().flat_map(|c| c.points.iter().map(|p| p.x)).collect();
    let (Some(lo), Some(hi)) = (xs.iter().copied().reduce(f64::min), xs.iter().copied().reduce(f64::max)) else { return };
    let dx = ((g.advance - (hi - lo)) / 2.0 - lo).round();
    ops::transform(g, [1.0, 0.0, 0.0, 1.0, dx, 0.0]);
}

/// Case-insensitive match of every word of the query, in order of words.
fn matches(c: &Command, query: &str) -> bool {
    let hay = format!("{} {}", c.group, c.name).to_lowercase();
    query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

pub(crate) struct Palette {
    pub selected: usize,
}

impl Workbench {
    pub(super) fn open_palette(&mut self, cx: &mut Context<Self>) {
        if !self.commit_editing(cx) {
            return;
        }
        self.palette = Some(Palette { selected: 0 });
        self.editing = Some(Editing::Palette(TextEdit::new(String::new(), false)));
        cx.notify();
    }

    fn visible_commands(&self) -> Vec<usize> {
        let q = match &self.editing {
            Some(Editing::Palette(t)) => t.text.clone(),
            _ => String::new(),
        };
        (0..COMMANDS.len()).filter(|&i| matches(&COMMANDS[i], &q)).collect()
    }

    /// Up, down, Enter and Option-Enter while the palette is open.
    pub(super) fn palette_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(p) = &mut self.palette else { return false };
        let query = match &self.editing {
            Some(Editing::Palette(t)) => t.text.clone(),
            _ => String::new(),
        };
        let count = (0..COMMANDS.len()).filter(|&i| matches(&COMMANDS[i], &query)).count() + usize::from(arg_command(&query).is_some_and(|(_, a, _)| !a.is_empty()));
        match e.keystroke.key.as_str() {
            "down" => p.selected = (p.selected + 1).min(count.saturating_sub(1)),
            "up" => p.selected = p.selected.saturating_sub(1),
            "enter" => {
                let all = e.keystroke.modifiers.alt;
                let query = match &self.editing {
                    Some(Editing::Palette(t)) => t.text.clone(),
                    _ => String::new(),
                };
                if let Some((kind, arg, _)) = arg_command(&query).filter(|(_, a, _)| !a.is_empty())
                    && self.palette.as_ref().is_some_and(|p| p.selected == 0)
                {
                    self.close_palette();
                    self.run_arg(kind, &arg, all, cx);
                    cx.notify();
                    return true;
                }
                // With a value command on top, row 0 is that command.
                let offset = usize::from(arg_command(&query).is_some_and(|(_, a, _)| !a.is_empty()));
                let chosen = self.visible_commands().get(self.palette.as_ref().map_or(0, |p| p.selected).saturating_sub(offset)).copied();
                self.close_palette();
                if let Some(i) = chosen {
                    self.run_command(i, all, cx);
                }
            }
            "escape" => self.close_palette(),
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn close_palette(&mut self) {
        self.palette = None;
        if matches!(self.editing, Some(Editing::Palette(_))) {
            self.editing = None;
        }
    }

    /// The glyph commands act on: the one in Drawing, else the selection.
    fn current_glyph(&self, cx: &Context<Self>) -> usize {
        if self.screen == Screen::Drawing { self.editor.read(cx).index } else { self.selected }
    }

    /// Points every Drawing tool at `layer` (None: the foreground). A named
    /// layer that does not exist yet is created by the first edit on it.
    fn edit_layer(&mut self, layer: Option<String>, cx: &mut Context<Self>) {
        let message = match layer.as_deref() {
            None => "Editing the foreground".to_string(),
            Some(fontworks_core::BACKGROUND) => "Editing the background layer".to_string(),
            Some(name) if self.doc.read(cx).font.layer_names().iter().any(|n| n == name) => format!("Editing layer {name}"),
            Some(name) => format!("Editing new layer {name}"),
        };
        self.editor.update(cx, |e, cx| {
            e.layer = layer;
            e.selection.clear();
            cx.notify();
        });
        self.message = Some((message, false));
    }

    fn run_command(&mut self, i: usize, all: bool, cx: &mut Context<Self>) {
        let command = &COMMANDS[i];
        let current = self.current_glyph(cx);
        match command.run {
            Run::Glyph(op) => {
                let name = command.name;
                let changed = self.doc.update(cx, |doc, cx| {
                    let before = doc.font.clone();
                    let quadratic = before.format == fontworks_core::Format::TrueType || before.glyphs.iter().any(fontworks_core::edit::is_quadratic);
                    let (_, n) = doc.edit_many(|font| {
                        font.glyphs.iter_mut().enumerate().filter(|(j, _)| all || *j == current).for_each(|(_, g)| op(&before, g, quadratic));
                    });
                    cx.notify();
                    n
                });
                self.editor.update(cx, |e, _| e.reset());
                self.message = Some((format!("{name}: {changed} glyph{}", if changed == 1 { "" } else { "s" }), false));
            }
            Run::CopyGlyph => self.copy_glyph(cx),
            Run::PasteGlyph => self.paste_glyph(false, cx),
            Run::CutGlyph => self.cut_glyph(cx),
            Run::PasteInto => self.paste_glyph(true, cx),
            Run::CopyReference => {
                let g = &self.doc.read(cx).font.glyphs[current];
                let reference = Glyph { name: g.name.clone(), advance: g.advance, components: vec![fontworks_core::Component { base: g.name.clone(), transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }], ..Default::default() };
                self.message = Some((format!("Copied a reference to {}", g.name), false));
                self.put_on_clipboard(reference, cx);
            }
            Run::CopyBearings => {
                let font = &self.doc.read(cx).font;
                if let Some((x0, _, x1, _)) = font.bounds(current) {
                    self.clipboard_bearings = Some((x0, font.glyphs[current].advance - x1));
                    self.message = Some((format!("Copied sidebearings {} and {}", x0.round(), (font.glyphs[current].advance - x1).round()), false));
                }
            }
            Run::PasteBearings => {
                let Some((left, right)) = self.clipboard_bearings else { return };
                let Some((x0, _, x1, _)) = self.doc.read(cx).font.bounds(current) else { return };
                let dx = left - x0;
                self.doc.update(cx, |doc, cx| {
                    doc.edit(current, |g| {
                        ops::transform(g, [1.0, 0.0, 0.0, 1.0, dx, 0.0]);
                        g.components.iter_mut().for_each(|c| c.transform[4] += dx);
                        g.advance = (x1 + dx + right).round();
                    });
                    cx.notify();
                });
            }
            Run::CopyWidth => {
                self.clipboard_width = Some(self.doc.read(cx).font.glyphs[current].advance);
            }
            Run::PasteWidth => {
                if let Some(w) = self.clipboard_width {
                    self.doc.update(cx, |doc, cx| {
                        doc.edit(current, |g| g.advance = w);
                        cx.notify();
                    });
                }
            }
            Run::Go(screen) => self.go(screen, cx),
            Run::Export => self.open_export(cx),
            Run::DeleteGlyph => self.delete_glyph(cx),
            Run::AutoKern(caps) => {
                let n = self.doc.update(cx, |doc, cx| {
                    let f = &doc.font;
                    let letters: Vec<usize> = if caps { ('A'..='Z').filter_map(|c| f.index_of_char(c)).collect() } else { ('a'..='z').filter_map(|c| f.index_of_char(c)).collect() };
                    let r = if caps { 'H' } else { 'n' };
                    let Some(reference) = f.index_of_char(r) else { return 0 };
                    let pairs = fontworks_core::kerning::auto::kern(f, &letters, (reference, reference));
                    let n = pairs.len();
                    doc.edit_many(|font| pairs.iter().for_each(|(l, r, v)| {
                        if font.kerning.lookup(l, r).is_none() {
                            font.kerning.set(l, r, Some(*v));
                        }
                    }));
                    cx.notify();
                    n
                });
                self.message = Some((format!("Auto kern: {n} pairs; pairs already kerned were kept"), false));
            }
            Run::Merge => self.pending_file = Some(FileAction::Merge),
            Run::Compare => self.pending_file = Some(FileAction::Compare),
            Run::AutoWidth(caps) => {
                let n = self.doc.update(cx, |doc, cx| {
                    let f = &doc.font;
                    let letters: Vec<usize> = if caps { ('A'..='Z').filter_map(|c| f.index_of_char(c)).collect() } else { ('a'..='z').filter_map(|c| f.index_of_char(c)).collect() };
                    let (r, top) = if caps { ('H', f.info.cap_height) } else { ('n', f.info.x_height) };
                    let Some(reference) = f.index_of_char(r) else { return 0 };
                    let widths = fontworks_core::kerning::auto::width(f, &letters, reference, top);
                    let bounds: Vec<Option<(f64, f64, f64, f64)>> = widths.iter().map(|(i, _, _)| f.bounds(*i)).collect();
                    let n = widths.len();
                    doc.edit_many(|font| {
                        widths.iter().zip(&bounds).for_each(|((i, l, r), b)| {
                            let Some((x0, _, x1, _)) = *b else { return };
                            let g = &mut font.glyphs[*i];
                            let dx = l - x0;
                            ops::transform(g, [1.0, 0.0, 0.0, 1.0, dx, 0.0]);
                            g.components.iter_mut().for_each(|c| c.transform[4] += dx);
                            g.advance = (x1 + dx + r).round();
                        })
                    });
                    cx.notify();
                    n
                });
                self.message = Some((format!("Auto width: {n} glyphs respaced against {}", if caps { "H" } else { "n" }), false));
            }
            Run::Encoding(op) => {
                let n = self.doc.update(cx, |doc, cx| {
                    cx.notify();
                    doc.restructure(|f| Ok::<_, String>(op(f))).unwrap_or(0)
                });
                self.message = Some((format!("{}: {n} glyphs", command.name), false));
            }
            Run::Scaled(set) => {
                let r = self.doc.update(cx, |doc, cx| {
                    cx.notify();
                    let quadratic = doc.font.format == fontworks_core::Format::TrueType || doc.font.glyphs.iter().any(fontworks_core::edit::is_quadratic);
                    let made = ops::build_scaled(&doc.font, set, quadratic);
                    if made.is_empty() {
                        return Err("Nothing to build: the glyphs exist already or their sources are missing".to_string());
                    }
                    doc.restructure(|f| {
                        made.iter().try_for_each(|g| {
                            let i = f.add_glyph(&g.name, None, g.advance)?;
                            f.glyphs[i] = g.clone();
                            Ok::<_, String>(())
                        })?;
                        Ok(made.len())
                    })
                });
                self.message = Some(match r {
                    Ok(n) => (format!("Added {n} glyphs"), false),
                    Err(e) => (e, true),
                });
            }
            Run::EditForeground => self.edit_layer(None, cx),
            Run::ToggleBackground => {
                let on = self.editor.read(cx).layer.as_deref() != Some(fontworks_core::BACKGROUND);
                self.edit_layer(on.then(|| fontworks_core::BACKGROUND.to_string()), cx);
            }
            Run::MeasureHints => {
                let ps = self.doc.update(cx, |doc, cx| {
                    let ps = fontworks_core::pshints::measure(&doc.font);
                    doc.set_info(fontworks_core::info::Info { ps: ps.clone(), ..doc.font.info.clone() });
                    cx.notify();
                    ps
                });
                let list = fontworks_core::pshints::list_text;
                self.message = Some((format!("{} blue zones, horizontal stems {}, vertical stems {}", ps.blue_values.len() / 2, list(&ps.stem_snap_h), list(&ps.stem_snap_v)), false));
                self.go(Screen::Info, cx);
            }
            Run::Autohint => {
                let r = self.doc.update(cx, |doc, cx| {
                    cx.notify();
                    // Instructions address TrueType points, so cubic outlines cannot take them.
                    if doc.font.glyphs.iter().flat_map(|g| g.contours.iter().flat_map(|c| &c.points)).any(|p| p.typ == fontworks_core::PointType::Curve) {
                        return Err("Autohinting needs TrueType (quadratic) outlines".to_string());
                    }
                    let (result, _) = doc.edit_many(fontworks_core::autohint::autohint);
                    result.map(|(programs, count)| {
                        doc.set_programs(programs);
                        count
                    })
                });
                self.message = Some(match r {
                    Ok(n) => (format!("Autohinted {n} glyphs"), false),
                    Err(e) => (e, true),
                });
                if self.message.as_ref().is_some_and(|m| !m.1) {
                    self.go(Screen::Instructions, cx);
                }
            }
        }
        cx.notify();
    }

    fn run_arg(&mut self, kind: ArgKind, arg: &str, all: bool, cx: &mut Context<Self>) {
        let number = arg.replace('−', "-").parse::<f64>();
        let current = self.current_glyph(cx);
        let glyph_op = |this: &mut Self, cx: &mut Context<Self>, f: &dyn Fn(&mut Glyph, bool) -> Result<(), String>| {
            let result = this.doc.update(cx, |doc, cx| {
                let quadratic = doc.font.format == fontworks_core::Format::TrueType || doc.font.glyphs.iter().any(fontworks_core::edit::is_quadratic);
                let mut error = None;
                doc.edit_many(|font| {
                    font.glyphs.iter_mut().enumerate().filter(|(j, _)| all || *j == current).for_each(|(_, g)| {
                        if let Err(e) = f(g, quadratic) {
                            error = Some(e);
                        }
                    });
                });
                cx.notify();
                error
            });
            this.editor.update(cx, |e, _| e.reset());
            this.message = result.map(|e| (e, true));
        };
        let need_number = |this: &mut Self| this.message = Some(("That command needs a number".into(), true));
        match kind {
            ArgKind::Scale => match number {
                Ok(n) => glyph_op(self, cx, &|g, _| {
                    let k = n / 100.0;
                    ops::transform(g, [k, 0.0, 0.0, k, 0.0, 0.0]);
                    g.advance = (g.advance * k).round();
                    Ok(())
                }),
                Err(_) => need_number(self),
            },
            ArgKind::Rotate => match number {
                Ok(n) => glyph_op(self, cx, &|g, _| {
                    let (s, c) = n.to_radians().sin_cos();
                    let (cx_, cy) = (g.advance / 2.0, 0.0);
                    ops::transform(g, [c, s, -s, c, cx_ - c * cx_ + s * cy, cy - s * cx_ - c * cy]);
                    Ok(())
                }),
                Err(_) => need_number(self),
            },
            ArgKind::Slant => match number {
                Ok(n) => glyph_op(self, cx, &|g, _| {
                    ops::slant(g, n);
                    Ok(())
                }),
                Err(_) => need_number(self),
            },
            ArgKind::Stroke => match number {
                Ok(n) => glyph_op(self, cx, &|g, q| ops::expand_stroke(g, n, q)),
                Err(_) => need_number(self),
            },
            ArgKind::Weight => match number {
                Ok(n) => glyph_op(self, cx, &|g, q| ops::embolden(g, n, q)),
                Err(_) => need_number(self),
            },
            ArgKind::Anchor => {
                // Placed over the glyph's middle: `top`/`_top` at its top,
                // `bottom`/`_bottom` at its foot, others at its centre.
                let name = arg.trim().to_string();
                let font = &self.doc.read(cx).font;
                let Some((x0, y0, x1, y1)) = font.bounds(current) else { return };
                let base = name.trim_start_matches('_');
                let y = if base.starts_with("top") || base.starts_with("above") { if name.starts_with('_') { y0 } else { y1 } } else if base.starts_with("bottom") || base.starts_with("below") { if name.starts_with('_') { y1 } else { y0 } } else { (y0 + y1) / 2.0 };
                let anchor = fontworks_core::Anchor { name: name.clone(), x: ((x0 + x1) / 2.0).round(), y: y.round() };
                self.doc.update(cx, |doc, cx| {
                    doc.edit(current, |g| {
                        g.anchors.retain(|a| a.name != anchor.name);
                        g.anchors.push(anchor);
                    });
                    cx.notify();
                });
            }
            ArgKind::Interpolate => match number {
                Ok(n) => self.pending_file = Some(FileAction::Interpolate(n / 100.0)),
                Err(_) => need_number(self),
            },
            ArgKind::Thin => match number {
                Ok(n) => glyph_op(self, cx, &|g, q| ops::thin(g, n, q)),
                Err(_) => need_number(self),
            },
            ArgKind::Outline => match number {
                Ok(n) => glyph_op(self, cx, &|g, q| ops::outline_effect(g, n, q)),
                Err(_) => need_number(self),
            },
            ArgKind::Inline => match number {
                // The cut line is a third of the gap, at least 4 units.
                Ok(n) => glyph_op(self, cx, &|g, q| ops::inline_effect(g, n, (n / 3.0).max(4.0), q)),
                Err(_) => need_number(self),
            },
            ArgKind::Shadow => match number {
                // The Shadow dialog's defaults: light at -45°, outline width 10.
                Ok(n) => glyph_op(self, cx, &|g, q| ops::shadow(g, 45f64.to_radians() - std::f64::consts::FRAC_PI_2, 10.0, n, false, q)),
                Err(_) => need_number(self),
            },
            ArgKind::Height => match number {
                Ok(n) => {
                    // A font gains vertical metrics with its first height:
                    // vhea at half an em each way, origins at the ascender.
                    let info = self.doc.read(cx).font.info.clone();
                    let origin = info.typo_ascender;
                    if info.vhea.is_none() {
                        let upm = info.units_per_em;
                        self.doc.update(cx, |doc, _| doc.set_info(fontworks_core::info::Info { vhea: Some([upm / 2.0, -upm / 2.0, 0.0]), ..info }));
                    }
                    glyph_op(self, cx, &|g, _| {
                        g.height = Some(n.round());
                        g.vertical_origin.get_or_insert(origin);
                        Ok(())
                    })
                }
                Err(_) => need_number(self),
            },
            ArgKind::Color => {
                let value = COLORS.iter().find(|c| c.0.starts_with(&arg.to_lowercase())).map(|c| c.1);
                match value {
                    Some(v) => glyph_op(self, cx, &|g, _| {
                        g.mark = (!v.is_empty()).then(|| v.to_string());
                        Ok(())
                    }),
                    None => self.message = Some((format!("Colors are {}", COLORS.iter().map(|c| c.0).collect::<Vec<_>>().join(", ")), true)),
                }
            }
            ArgKind::Image => {
                let path = std::path::PathBuf::from(arg.trim().replace("~", &std::env::var("HOME").unwrap_or_default()));
                let imported = fontworks_core::autotrace::import(&self.doc.read(cx).font, &path);
                match imported {
                    Ok(img) => {
                        self.doc.update(cx, |doc, cx| {
                            doc.edit(current, |g| g.image = Some(img));
                            cx.notify();
                        });
                        self.message = Some(("Imported the image into the background; Autotrace traces it".into(), false));
                    }
                    Err(e) => self.message = Some((e, true)),
                }
            }
            ArgKind::Print => {
                use fontworks_core::print::Sheet;
                let (font_name, sheet) = {
                    let font = &self.doc.read(cx).font;
                    let name = font.glyphs[current].name.clone();
                    let sheet = match arg.split_whitespace().next().unwrap_or("") {
                        "glyph" => Sheet::Glyphs(vec![name]),
                        "sizes" => Sheet::MultiSize(vec![name]),
                        "sample" => Sheet::Sample { text: arg.split_once(' ').map_or("The quick brown fox jumps over the lazy dog.", |s| s.1).to_string(), sizes: vec![36.0, 24.0, 18.0, 12.0, 9.0] },
                        _ => Sheet::FontDisplay { size: 18.0 },
                    };
                    (format!("{} {}", font.info.family, font.info.style), sheet)
                };
                let pdf = fontworks_core::print::pdf(&self.doc.read(cx).font, &sheet);
                let file = std::env::temp_dir().join(format!("{font_name} proof.pdf"));
                self.message = Some(match std::fs::write(&file, pdf).and_then(|_| std::process::Command::new("open").arg(&file).status().map(|_| ())) {
                    Ok(()) => (format!("Opened {} for printing", file.display()), false),
                    Err(e) => (e.to_string(), true),
                });
            }
            ArgKind::HStem | ArgKind::VStem => {
                let v: Vec<f64> = arg.replace('−', "-").split_whitespace().filter_map(|t| t.parse().ok()).collect();
                let [at, width] = v[..] else {
                    self.message = Some(("Type a position and a width, as in hstem 0 20".into(), true));
                    return;
                };
                let horizontal = matches!(kind, ArgKind::HStem);
                glyph_op(self, cx, &|g, _| {
                    g.stems.add(horizontal, at, width);
                    Ok(())
                });
            }
            ArgKind::Italic => {
                let Ok(angle) = arg.trim().parse::<f64>() else {
                    self.message = Some(("Type an angle, as in italic 12".into(), true));
                    return;
                };
                let n = self.doc.update(cx, |doc, cx| {
                    let (glyphs, info) = fontworks_core::italic::italicize(&doc.font, angle);
                    let n = glyphs.len();
                    let _ = doc.restructure(|f| {
                        f.glyphs = glyphs;
                        Ok::<_, String>(())
                    });
                    doc.set_info(info);
                    cx.notify();
                    n
                });
                self.message = Some((format!("Made {n} glyphs italic at {angle}°"), false));
            }
            ArgKind::Layer => {
                match arg.trim() {
                    "" => self.message = Some(("Type a layer name after layer".into(), true)),
                    // The UFO default layer is the foreground itself.
                    "public.default" => self.edit_layer(None, cx),
                    name => self.edit_layer(Some(name.to_string()), cx),
                }
            }
            ArgKind::Face => {
                let collection = self.doc.read(cx).font.collection.clone();
                self.message = Some(match (collection, arg.trim().parse::<u32>()) {
                    (None, _) => ("This font is not from a collection".to_string(), true),
                    (Some((_, count)), Ok(n)) if n == 0 || n > count => (format!("The collection has faces 1 to {count}"), true),
                    (Some((path, _)), Ok(n)) => match fontworks_core::open_face(&path, n - 1) {
                        Ok(font) => {
                            let name = format!("{} {}", font.info.family, font.info.style);
                            let doc = fontworks_core::Document::new(font);
                            let options = crate::window_options(cx);
                            cx.open_window(options, |window, cx| cx.new(|cx| Workbench::new_family(None, vec![doc], None, window, cx))).ok();
                            (format!("Opened face {n}: {name}"), false)
                        }
                        Err(e) => (e.to_string(), true),
                    },
                    (Some((_, count)), Err(_)) => (format!("The collection has faces 1 to {count}"), true),
                });
            }
            ArgKind::Reencode => match encoding::code_page(&arg) {
                Some((page, enc)) => {
                    let (added, placed) = self.doc.update(cx, |doc, cx| {
                        cx.notify();
                        doc.restructure(|f| Ok::<_, String>(encoding::reencode(f, enc))).unwrap_or((0, 0))
                    });
                    self.message = Some((format!("Reencoded to {page}: {placed} glyphs in slot order, {added} added"), false));
                }
                None => self.message = Some((format!("Code pages are Latin-1, {}", encoding::CODE_PAGES.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")), true)),
            },
            ArgKind::Rename => {
                let old = self.doc.read(cx).font.glyphs[current].name.clone();
                let new = arg.to_string();
                let r = self.doc.update(cx, |doc, cx| {
                    cx.notify();
                    doc.restructure(|f| f.rename_glyph(&old, &new))
                });
                self.message = Some(match r {
                    Ok(()) => (format!("Renamed {old} to {new}"), false),
                    Err(e) => (e, true),
                });
            }
            ArgKind::Add => {
                let name = arg.to_string();
                // A name like uni00C5 or u1F600 carries its Unicode value.
                let unicode = name.strip_prefix("uni").or_else(|| name.strip_prefix('u')).and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32);
                let advance = self.doc.read(cx).font.metrics.units_per_em / 2.0;
                let r = self.doc.update(cx, |doc, cx| {
                    cx.notify();
                    doc.restructure(|f| f.add_glyph(&name, unicode, advance))
                });
                match r {
                    Ok(i) => {
                        self.selected = i;
                        self.message = Some((format!("Added {name}"), false));
                    }
                    Err(e) => self.message = Some((e, true)),
                }
            }
        }
        cx.notify();
    }

    /// After glyphs are added or removed, indices into the font may point
    /// past the end; pull them back in.
    fn clamp_indices(&mut self, cx: &mut Context<Self>) {
        let n = self.doc.read(cx).font.glyphs.len();
        self.selected = self.selected.min(n.saturating_sub(1));
        self.tabs.retain(|&t| t < n);
        self.editor.update(cx, |e, _| {
            let i = e.index.min(n.saturating_sub(1));
            e.reset();
            e.show(i);
        });
        if self.screen == Screen::Drawing && self.tabs.is_empty() {
            self.screen = Screen::Glyphs;
        }
    }

    fn delete_glyph(&mut self, cx: &mut Context<Self>) {
        let current = self.current_glyph(cx);
        let name = self.doc.read(cx).font.glyphs[current].name.clone();
        let r = self.doc.update(cx, |doc, cx| {
            cx.notify();
            doc.restructure(|f| f.remove_glyph(&name))
        });
        self.message = Some(match r {
            Ok(()) => (format!("Deleted {name}"), false),
            Err(e) => (e, true),
        });
        self.clamp_indices(cx);
    }

    /// Asks for a font file, then merges from it, compares against it, or
    /// opens a font interpolated toward it in a new window.
    pub(super) fn with_file(&mut self, action: FileAction, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let prompt = match action {
            FileAction::Merge => "Merge",
            FileAction::Compare => "Compare",
            FileAction::Interpolate(_) => "Interpolate",
        };
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: true, multiple: false, prompt: Some(prompt.into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                let file = path.file_name().map_or(String::new(), |f| f.to_string_lossy().into_owned());
                let other = match fontworks_core::open(&path) {
                    Ok(f) => f,
                    Err(e) => {
                        this.message = Some((e.to_string(), true));
                        return cx.notify();
                    }
                };
                this.message = Some(match action {
                    FileAction::Merge => {
                        let n = this.doc.update(cx, |doc, cx| {
                            cx.notify();
                            doc.restructure(|f| Ok::<_, String>(f.merge_from(&other))).unwrap_or(0)
                        });
                        (format!("Merged {n} glyphs from {file}"), false)
                    }
                    FileAction::Compare => {
                        let n = fontworks_core::compare::compare(&this.doc.read(cx).font, &other).len();
                        this.compared = Some((file.clone(), std::rc::Rc::new(other)));
                        this.problems = None;
                        this.go(Screen::Problems, cx);
                        (format!("{n} differences from {file}, listed under Comparison"), false)
                    }
                    FileAction::Interpolate(t) => {
                        let (font, skipped) = fontworks_core::compare::interpolate(&this.doc.read(cx).font, &other, t);
                        let doc = fontworks_core::Document::new_unsaved(font);
                        let options = crate::window_options(cx);
                        cx.open_window(options, |window, cx| cx.new(|cx| Workbench::new_family(None, vec![doc], None, window, cx))).ok();
                        (format!("Opened a font {}% toward {file}; {} glyphs kept this font's design", (t * 100.0).round(), skipped.len()), false)
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Keeps a glyph for pasting, and puts it on the system clipboard as
    /// GLIF so other UFO editors can paste it too.
    fn put_on_clipboard(&mut self, g: Glyph, cx: &mut Context<Self>) {
        if let Some(text) = fontworks_core::to_glif(&g) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        self.clipboard = Some(g);
        cx.notify();
    }

    pub(super) fn copy_glyph(&mut self, cx: &mut Context<Self>) {
        let i = self.current_glyph(cx);
        let g = self.doc.read(cx).font.glyphs[i].clone();
        self.message = Some((format!("Copied {}", g.name), false));
        self.put_on_clipboard(g, cx);
    }

    /// Copies the glyph, then empties its outline and references.
    pub(super) fn cut_glyph(&mut self, cx: &mut Context<Self>) {
        self.copy_glyph(cx);
        let i = self.current_glyph(cx);
        self.doc.update(cx, |doc, cx| {
            doc.edit(i, |g| {
                g.contours.clear();
                g.components.clear();
            });
            cx.notify();
        });
        self.editor.update(cx, |e, _| e.reset());
        self.message = Some((format!("Cut {}", self.doc.read(cx).font.glyphs[i].name), false));
    }

    /// Pastes outlines, components and width onto the current glyph,
    /// keeping its name and Unicode values. `into` adds to what is there
    /// and keeps the width. A GLIF on the system clipboard wins over the
    /// glyph copied here, so glyphs paste in from other editors.
    pub(super) fn paste_glyph(&mut self, into: bool, cx: &mut Context<Self>) {
        let system = cx.read_from_clipboard().and_then(|c| c.text()).and_then(|t| fontworks_core::from_glif(&t));
        let Some(src) = system.or_else(|| self.clipboard.clone()) else { return };
        let i = self.current_glyph(cx);
        // A glyph cannot reference itself.
        if src.components.iter().any(|c| c.base == self.doc.read(cx).font.glyphs[i].name) {
            self.message = Some(("A glyph cannot hold a reference to itself".into(), true));
            cx.notify();
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.edit(i, |g| {
                if into {
                    g.contours.extend(src.contours.iter().cloned());
                    g.components.extend(src.components.iter().cloned());
                } else {
                    g.contours = src.contours.clone();
                    g.components = src.components.clone();
                    g.advance = src.advance;
                }
            });
            cx.notify();
        });
        self.editor.update(cx, |e, _| e.reset());
        self.message = Some((format!("Pasted {}", src.name), false));
        cx.notify();
    }

    pub(super) fn palette_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let query = match &self.editing {
            Some(Editing::Palette(t)) => t.clone(),
            _ => return None,
        };
        let visible = self.visible_commands();
        let arg_row = arg_command(&query.text).map(|(_, arg, label)| {
            let ready = !arg.is_empty();
            div()
                .flex()
                .justify_between()
                .px(px(16.0))
                .py(px(5.0))
                .when(ready && p.selected == 0, |d| d.bg(theme::faded(theme::blue(), 0.12)))
                .text_color(if ready { theme::ink() } else { theme::lead() })
                .child(label)
                .child(div().text_color(theme::lead()).child(if ready { "↵" } else { "type a value" }))
                .into_any_element()
        });
        let offset = usize::from(arg_command(&query.text).is_some_and(|(_, a, _)| !a.is_empty()));
        let mut last_group = "";
        let rows = visible.iter().enumerate().flat_map(|(k, &i)| {
            let c = &COMMANDS[i];
            let header = (c.group != last_group).then(|| div().px(px(16.0)).pt(px(8.0)).pb(px(2.0)).italic().text_color(theme::lead()).child(c.group).into_any_element());
            last_group = c.group;
            let on = k + offset == p.selected;
            let row = div()
                .id(("command", i))
                .flex()
                .justify_between()
                .px(px(16.0))
                .py(px(5.0))
                .when(on, |d| d.bg(theme::faded(theme::blue(), 0.12)))
                .text_color(theme::ink())
                .child(c.name)
                .child(div().text_color(theme::lead()).child(c.keys))
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                    let all = e.modifiers().alt;
                    this.close_palette();
                    this.run_command(i, all, cx);
                }))
                .into_any_element();
            header.into_iter().chain([row]).collect::<Vec<_>>()
        });
        let scope = if self.screen == Screen::Drawing || self.screen == Screen::Glyphs {
            let font = &self.doc.read(cx).font;
            font.glyphs.get(self.current_glyph(cx)).map_or(String::new(), |g| g.name.clone())
        } else {
            String::new()
        };
        let panel = div()
            .absolute()
            .top(px(60.0))
            .left(px(220.0))
            .w(px(600.0))
            .bg(theme::sheet())
            .border_1()
            .border_color(theme::graphite())
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme::rule())
                    .text_size(px(18.0))
                    .text_color(theme::ink())
                    .child(div().flex_1().child(super::info::caret_text(&query)))
                    .child(div().text_size(px(13.0)).text_color(theme::lead()).child(scope)),
            )
            .child(div().id("commands").max_h(px(460.0)).overflow_y_scroll().pb(px(6.0)).children(arg_row).children(rows))
            .child(
                div()
                    .flex()
                    .gap(px(18.0))
                    .px(px(16.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(theme::rule())
                    .text_size(px(12.0))
                    .text_color(theme::lead())
                    .child("↵ run")
                    .child("⌥↵ run on every glyph"),
            );
        Some(div().id("palette-scrim").absolute().size_full().occlude().bg(theme::faded(theme::film(), 0.7)).child(panel).into_any_element())
    }
}
