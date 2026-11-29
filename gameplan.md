# Fontworks gameplan

Fontworks moves FontForge to Rust, with a GPUI interface drawn from the v2 drafting-sheet design. Part 1 is the short version. Part 2 is the working brief for agents.

---

## Part 1: the short version

**Where it stands (27 Nov 2026)**

- The v2 design is finished: 14 mockup screens in `design/v2/`.
- Step 1 is done. The app opens a whole TTF, OTF or UFO, shows every glyph on the Glyphs screen, lets you drag points in Drawing, undo and redo, and saves back to TTF or UFO.
- Step 2 is done. Drawing has a tool strip (select, pen, add point, rectangle, ellipse, measure), marquee selection, arrow-key nudging, delete, smooth/corner toggling and a proof line under the sheet.
- Step 3 is done. Spacing shows proof lines with every kerned pair's value, running text at 24, 16 and 11 px, and a pair table; arrow keys change kerning, Option-arrows the right sidebearing.
- Step 4 is done. Font info edits names and vertical metrics with clipping checks; Features edits `features.fea` with fea-rs errors on their lines; Preview shapes proof texts with harfrust at 72 to 9 px.
- Step 5 is done for sources. The app opens a `.designspace`, switches masters in the title bar, lists glyphs that cannot interpolate with the reason, and shows specimens interpolated at each instance. Building a variable font waits for export (step 6).
- Step 6 is done. Problems lists outline, encoding, metric, feature and master problems with one-click fixes; Export compiles TrueType, WOFF2, a variable TrueType and BDF strikes with fontc; Bitmaps edits pixels per strike; Scripts runs Rhai against the font as one undo step.
- All 14 v2 screens exist, including Start, Prefs and the command palette.
- Step 7 has started. FontForge `.sfd` files open (and save as UFO). The rest of the parity list, agreed with the user, is in Part 2 under M7.
- None of FontForge's C/C++ (about 488,000 lines) has moved yet.

**How we get there**

- Use existing Rust font libraries where they exist. Port FontForge code only where nothing exists.
- Every step ends with something you can open and try.

**The steps, in order**

1. Open a whole font (TTF or UFO), see every glyph, edit one, save it.
2. Drawing tools: pen, add and delete points, undo.
3. Spacing and kerning.
4. Font info, features and the preview text.
5. Masters and variable fonts.
6. Problems, export, bitmaps and scripts.
7. Open old FontForge `.sfd` files and the rest of what FontForge does.

**How to tell a step is done**

- You can do the thing in the app yourself, on a real font.
- A screenshot of it matches the draft for that screen.
- It's committed and pushed.

---

## Part 2: agent brief

### Objective

Replace FontForge (C/C++ in `fontforge/`, `fontforgeexe/`, `gdraw/`, `gutils/`) with a Rust workspace in `rust/`, using GPUI for the interface on macOS, Windows and Linux. The visual spec is the v2 drafting-sheet design at `design/v2/drafts.html` (open with `?s=<screen>`; PNG renders sit beside it). `gpui-app-first-run.png` there is a capture of the app, not a draft.

### Current state

| Area | State |
| --- | --- |
| Mockups | 14 v2 screens rendered: start, overview, editor, kerning, info, features, masters, preview, problems, scripts, bitmaps, export, prefs, palette |
| `rust/crates/fontworks-core` | `Font` with every glyph by name (`font.rs`), UFO point types with cubic and quadratic paths (`outline.rs`), TTF/OTF read through read-fonts 0.47 and skrifa 0.50 and TTF write through write-fonts 0.56 (`binary.rs`), UFO read and write through norad 0.19 (`ufo.rs`), undo/redo and save state (`document.rs`). Composites stay references and resolve for drawing. 3 tests, including the M1 round trip on TTF and UFO |
| `rust/crates/fontworks-app` | GPUI 0.2.2. Glyphs screen with category rows packed to the window and virtualized with `uniform_list`, filters for edited, empty, composite and writing system, and an inspector (`overview.rs`). Drawing screen with glyph tabs; each drag is one undo step (`canvas.rs`). Open, Save, Save as UFO, Undo, Redo, Close glyph in the menu bar and on Cmd keys (`workbench.rs`, `main.rs`). 1 test |
| Verified (M1) | With real mouse and key events on a copy of Georgia: double-click `a`, drag a point, Cmd-Z restores it, drag again, Cmd-S, relaunch, and the point is where it was left. CoreText loads the saved TTF (1,134 glyphs). Cmd-Shift-S wrote `Georgia.ufo` (1,134 glifs); a drag in the UFO saved and survived a relaunch. Overview inspector for `a` reads width 1032, left 80, right 26, the same figures as the draft |
| Verified (M2) | With real mouse and key events on a copy of Georgia: marquee picked 12 points, Shift-→ ×3 moved them 30 units, Delete removed them with the contour still closed, Cmd-Z ×2 restored `a`. Rectangle, ellipse (quadratic in a TTF), a pen contour with one curve closed on its first point, and an add-point split all drew; Cmd-S wrote a TTF CoreText reads with the new contours. Speed, release build, `a` with 2,116 points (`cargo run -p fontworks-core --example dense`), `FONTWORKS_TRACE=1`: 73 frames in 1,216 ms of dragging, interval median 16.66 ms, p95 17.69 ms, one frame over 20 ms; sheet paint 4.4 ms, proof line 2.0 ms. The debug build drags the same glyph at about 53 fps (median 18.7 ms) with dependencies optimized in the dev profile |
| Verified (M3) | With real mouse and key events on a copy of Times New Roman (legacy `kern` table, 867 pairs read): clicked AV in the AVATAR line, ←×3 took it from −264 to −294 in the line, table and title block; Cmd-S on the TTF refused with "kerning changes save to UFO"; Cmd-Shift-S wrote `Times.ufo` (963 kerning keys); ← and Option-→ then Cmd-S; after relaunching from the UFO, AV reads −304 and A's advance is 1489 (was 1479). Unit tests cover GPOS format 1 and 2 import, group lookup order, kerning undo and the UFO round trip of pairs and groups. STIXGeneral.otf (CFF) opens with cubic outlines, CFF glyph names and 1,016 GPOS pairs |
| Verified (M4) | With real mouse and key events: Georgia saved as `G4.ufo` in the app; on Features, typed a four-line `liga` block with a bad glyph, saw "glyph not in font" on line 3 and "1 error"; replaced it with `fi`, the sample shaped "o f fi c e space fi f t y", Cmd-S wrote it to `features.fea`. On Font info, Win ascent 1500 turned red in the field, the note and the diagram; Designer gained " Studio"; both are in `fontinfo.plist` after Cmd-S. Preview showed the Body copy waterfall shaped from the edited font. A unit test shapes `fi` to one glyph with liga on and two with it off, and applies a model kerning pair through the generated `kern` feature |
| Verified (M5) | Test family from `cargo run -p fontworks-core --example family -- Georgia.ttf DIR` (four masters on wght 400–700 and ital 0–1, six instances, `g` and `at` broken on purpose). With real mouse events: Masters listed both broken glyphs with "94 points against 93 in Bold" and "start point moved … in Bold Italic"; selecting SemiBold moved the caption to "wght 568, ital 0" and widened the specimens, with `g` drawn in red from the default master; "Open g in Bold" switched the title bar to Bold and opened its 93-point `g`; a drag and Cmd-S rewrote only `Test-Bold.ufo`. A unit test checks bilinear interpolation over two axes against hand-computed values and the incompatibility reasons |
| Verified (M6) | With real mouse and key events. Problems on Georgia showed only the Win ascent warning set in M4; a pen contour left open in `a` appeared as an error (red count in the nav, ring on the glyph), and "Close contour" cleared it. Scripts ran `set_sidebearings.rhai` with Cmd-R, saved it to `scripts/` beside the font, changed 3 glyphs as one step. Bitmaps toggled a pixel at 24 px (drawn blue, "Edited pixels 1", "Regenerate from outline" offered). Export of `G4.ufo` wrote TTF, WOFF2 and three BDF strikes; CoreText loads the TTF. On the broken test family, export stopped on "2 errors"; with the check off, 8 static files built and the variable font failed with fontc's "'g' has interpolation-incompatible paths". On the clean family (`FAMILY_CLEAN=1`), fontc built `Georgia[wght,ital].ttf` with fvar (wght, ital), gvar, HVAR and STAT, and CoreText loads it. Unit tests cover the export round trip (liga and kerning survive), each problem fix, Rhai undo, error lines and the operation limit, and the rasterizer |
| Not verified | No CFF/OTF export: fontc 2.0 writes TrueType outlines only. Export does not remove overlaps or autohint (fontc has no such options here). The variable font's full name repeats the style ("Georgia Regular Regular"); naming comes from the designspace and fontc defaults. Missing-extremum detection samples curves and may miss shallow bulges. Bitmaps are unhinted renders. Axis maps (`<map>`) and instance locations given as user values are converted but untested on a real designspace. Master sort order is a simplification of fontTools' (default, then axis count, then distance), which matches for corner masters; intermediate masters off the axes are untested. Rules (glyph substitution by location) and per-master features are ignored. Font info and features edits on TrueType files refuse to save (as kerning does) and point to Save as UFO; checked by unit test only. Saving a TTF as UFO does not decompile its GSUB/GPOS into `features.fea`, so the UFO starts without the binary's features. Preview of a binary uses the binary's own layout tables, so its kerning edits show only after Save as UFO. Group editing has a core API (`Kerning::set_group`) and a test but no UI. Class kerning from GPOS format 2 was exercised only through STIX, which uses format 1 pairs, so format 2 import is untested on a real font. Smooth/corner toggle (double-click or `c`) and smooth-handle following were checked by unit tests only. CFF (`.otf`) fonts in the app; only the code path exists, saved as UFO. Variable TTFs: `gvar` is copied unchanged, so editing a variable font's outline is unsafe. `hdmx`/`LTSH` stay stale if an advance changes (no advance editing yet) |
| Legacy C/C++ | Untouched. `fontforge/` 247k lines, `fontforgeexe/` 197k, `gdraw/` 38k, `gutils/` 5k |

Run it:

```sh
cd rust
~/.cargo/bin/cargo run -p fontworks-app -- /System/Library/Fonts/Supplemental/Georgia.ttf a
```

### Strategy

Do not translate FontForge line by line. Most of its file-format and compile work already exists as maintained Rust crates. Build on them and port FontForge code only for behavior with no crate equivalent.

Candidate crates. Check each version and API before adopting, and pin versions that agree with each other (read-fonts must match the version skrifa pulls in):

| Need | Candidate | Replaces in FontForge |
| --- | --- | --- |
| Read OpenType | `read-fonts`, `skrifa` (fontations) | `parsettf.c` |
| Write OpenType | `write-fonts` (fontations) | `tottf.c` |
| UFO and designspace | `norad` | `ufo.c` |
| Compile sources to fonts | `fontc` | `tottf.c`, `splinesave.c` for export |
| Feature files | `fea-rs` | `featurefile.c` |
| Curve math | `kurbo` | `splineutil.c`, `splineutil2.c` |
| Shaping for preview | `harfrust` or `rustybuzz` | none (FontForge uses its own) |
| Boolean ops (remove overlap) | `linesweeper` or a port | `splineoverlap.c` |

Port by hand: `sfd.cpp` (the SFD reader, so existing FontForge projects open), validation checks behind the Problems screen, and any autohint or stem logic still wanted after looking at `ttfautohint`.

### Milestones

Each milestone ends in a state the user can test in the app on a real font. Do not start the next one until the current one meets its criteria.

**M1: open, browse, edit, save** (done 27 Nov 2026)

- Core model: replace `FontFile` + single `Glyph` with a `Font` holding every glyph by name, its Unicode values, advance, contours and components. Use UFO point types (`move`, `line`, `curve`, `qcurve`, `offcurve`) so cubic (CFF, UFO) and quadratic (glyf) outlines share one model. `Contour::path` must emit `CubicTo` as well as `QuadTo`.
- Load TTF/OTF through read-fonts, including composites (resolve components for drawing, keep them as references for editing). Load UFO through norad.
- Overview screen per `?s=overview`: virtualized glyph grid, selection, opening a glyph into Drawing.
- Save UFO through norad. Save TTF through write-fonts or by compiling with fontc; pick one and record why in this file.
  - Decision: write-fonts. Saving rebuilds only `glyf`, `loca`, `hmtx`, `hhea`, `head` and `maxp` and copies every other table byte for byte; unedited glyphs keep their instructions, and edited glyphs keep theirs while the point count is unchanged. fontc compiles from sources, so it would drop hinting, `GPOS`, `GSUB` and any table it doesn't generate from a binary. fontc stays the plan for M6 export from UFO sources. CFF fonts save as a UFO beside the original.
- Undo and redo for point moves.
- Done when: open a UFO and a TTF, browse every glyph, drag a point, undo it, drag again, save, reopen, and the change is there.

**M2: drawing tools** (done 27 Nov 2026)

- Tool strip and text strip from the editor draft. Pen, add point, delete point, toggle smooth/corner, select by marquee, nudge with arrow keys.
- Performance: dragging on a 2,000-point glyph holds 60 fps. Measure it; don't estimate.
- Shipped: tools on `v` `p` `a` `r` `e` `m`; arrows nudge 1, Shift 10, Cmd 100; Delete; `c` or double-click toggles smooth; Esc ends a pen contour. Knife and ruler from the draft's strip are left out until they exist. Pen and shapes draw quadratic curves in TrueType glyphs and cubic otherwise.

**M3: spacing and kerning** per `?s=kerning`. Sidebearing edits, kerning pairs and groups, written back to UFO `kerning.plist` and `groups.plist`. (done 27 Nov 2026)

- Binary kerning is read from the `kern` feature's GPOS pair lookups, or the legacy `kern` table when GPOS has none. TrueType saving does not rewrite GPOS, so a TTF with kerning edits refuses to save and points to Save as UFO; compiled kerning arrives with fontc export in M6.
- Keys on Spacing: ←/→ kerning ±10, Shift ±1; Option-←/→ the left glyph's right sidebearing; Delete removes the pair. An edit goes to the pair already supplying the value, else the class pair, else the glyph pair. Collision rings wait for Problems (M6).

**M4: font info, features, preview** per `?s=info`, `?s=features`, `?s=preview`. Features parsed and checked with fea-rs. Preview shapes text with the font being edited. (done 27 Nov 2026)

- fea-rs 2.0.0, the newest release, pins read-fonts 0.46 and write-fonts 0.55. Its compiled GSUB/GPOS/GDEF cross into Fontworks as raw bytes only, so that older copy stays inside fea-rs and our pins stay at 0.47/0.56; harfrust 0.16 agrees with 0.47.
- Kerning is written as a generated `kern` feature for compiling, the way fontc's feature writer does; a hand-written `feature kern` replaces it.
- The preview font is built in memory from the model: outlines with components flattened and cubics converted to quadratics (kurbo, 1 unit accuracy), cmap, metrics, and compiled layout tables.
- GPUI 0.2.2 has no text field; `textedit.rs` is a small editor (caret, typing, delete, arrows, paste) used by the form and the code view. Key bindings win over key-down listeners in GPUI, so Enter-to-open-glyph is bound only in the `Glyphs` key context.

**M5: masters** per `?s=masters`. Designspace via norad, master switching in the title bar, compatibility checks, interpolated preview. (done 27 Nov 2026, sources only)

- Interpolation is fontTools' `VariationModel` support algorithm, ported in `family.rs`: normalized locations, per-master support boxes, deltas. Each glyph's advance, point coordinates and component offsets interpolate together; a structural difference makes the glyph incompatible instead.
- Each master is its own `Document`; Save writes every master with changes. The designspace file itself is not edited yet.
- The draft's "Match start points" action and the Export column on instances are left out until they do something.

**M6: problems, export, bitmaps, scripts** per their drafts. Export compiles with fontc. Scripts needs a decision on the scripting language (Python compatibility with FontForge's API vs. something embedded); record the decision here before building.

(done 27 Nov 2026)

- Export runs fontc 2.0.1 as a library on saved sources (UFO per master, designspace for the variable font) on a background thread, WOFF2 through ttf2woff2, BDF from the bitmap strikes. fontc pins read-fonts 0.46/write-fonts 0.55, the same copy fea-rs already brings.
- Problems are FontForge-style checks ported in `problems.rs`; contour direction follows the font's curve type (TrueType clockwise, PostScript counter-clockwise).
- Bitmap edits are overrides kept in the UFO lib under `com.fontworks.bitmaps`; unedited glyphs render from outlines.
- Decision (27 Nov 2026, the user's call): scripts are Rhai, embedded. No external runtime, sandboxed, with a new API shaped like the Fontworks model. Existing FontForge `.py` scripts do not run and would need rewriting; the draft's `.py` file names become `.rhai`.

**M7: FontForge parity.** SFD import, legacy formats, the remaining FontForge menu commands the user still wants. Make the list from FontForge's menus first, then cut it with the user.

The list was built from the font view's menus in `fontforgeexe/fontview.c` (File, Edit, Element, Tools, Hints, Encoding, View, Metrics, CID, MM; about 300 commands), grouped into 16 areas, and put to the user on 27 Nov 2026. The user kept all 16. Order below is by value per effort; check items off as they ship (`[~]` is partly shipped, with what is missing).

- [x] SFD import (`sfd.rs`): header names and metrics, glyphs with foreground splines (old `Fore` and new `SplineSet` forms, cubic and `Order2`), references (`Refer`/`Ref`), unicode values (`Encoding`, `AltUni2`), glyph kerning (`Kerns`, `KernsSLI[F[O]]`, `Kerns2`). Saves as a UFO beside the file. Not read yet: kerning classes, lookups and features, anchors, background layers, hints, instructions, `BDFChar` bitmaps.
- [x] Start screen (no file given: New font, Open, drop a file, recent fonts with specimens set in each font) and Prefs (Cmd-,: Film, Vellum and Night film sheets, arrow and Shift steps, dimension lines), saved under `~/Library/Application Support/Fontworks/prefs.txt`
- [x] Command palette (Cmd-K): commands filtered as you type, Enter runs on the current glyph, Option-Enter on every glyph, one undo step per run
- [x] Clipboard: cut, copy and paste glyphs (Cmd-X/C/V on Glyphs and Drawing) through the system clipboard as GLIF, so glyphs paste between Fontworks windows and other UFO editors; paste into (adds to the glyph), copy as reference (pastes a component), copy and paste width, copy and paste sidebearings
- [x] Remove overlap through `linesweeper` 0.5 (agrees with kurbo 0.13); Intersect keeps the area covered by two or more contours; Find intersections puts an on-curve point on both segments at every crossing
- [x] Cleanup: simplify (collinear and stacked points), add extrema, round to integers, correct direction (by nesting depth), canonical start points
- [x] Transforms: flips, and typed values in the palette (`scale 120`, `rotate 15`, `slant 10`, `stroke 30`), on the current glyph or every glyph
- [x] Build composites: anchors read from UFO, SFD `AnchorPoint` and GPOS mark-to-base lookups (STIX Two Text: 1,947 glyphs), saved to UFO, drawn in Drawing and added with `anchor top`; Build accented glyph takes base and marks from the character's Unicode decomposition (Latin, Greek, Cyrillic: й, ά, í on dotless i, stacked ǖ), lands each mark's `_name` anchor on the base's or the previous mark's `name` anchor, and falls back to centring by bounds; Correct references unlinks references from glyphs that mix outlines and references or hold flipped or skewed ones; unlink references
- [x] Auto spacing: center in width; auto width for capitals or lowercase against H or n (each side gets the reference's optical space, half-damped; on Georgia a–z lands within 18 units of the designer's sidebearings on average, A–Z within 24.5, at 2048 per em); auto kern capitals or lowercase from glyph profiles against HH or nn, tightening only, existing pairs kept, and by class when the glyphs sit in kerning groups (Georgia: AV −160, LT −165, TO −50; some pairs such as HA come out heavier than a designer would set, so treat both as a first pass)
- [x] Layers: a background layer per glyph (UFO `public.background`), drawn grey in Drawing; copy foreground to background, swap, clear, and `Edit background layer`, which points every Drawing tool at the background while the foreground shows grey behind it (marquee and nudge verified on Georgia `a`). Named layers: every other UFO layer loads into the glyph and saves back in source order; `layer NAME` edits one (created by its first edit) and `Edit foreground` returns (Georgia `a`: a rectangle drawn on `sketch` saved to `glyphs.sketch/a.glif`, reopened and shown on `layer sketch` only)
- [x] Encoding: rename glyph (components and kerning follow), add glyph (`add uni00C5` takes its Unicode value from the name), delete glyph (composites keep its outline), glyph colours (`public.markColor`, tinted on Glyphs), namelists (rename every encoded glyph to AGL names or `uniXXXX`/`uXXXXX`, components and kerning following: 1,097 Georgia glyphs renamed and saved), sort glyphs by Unicode, and `reencode NAME` to Latin-1 or 16 code pages (Mac Roman, Mac Cyrillic, Windows-1250 to 1258, ISO 8859-2/4/5/7/13/15, KOI8-R) through encoding_rs: missing slots are added as empty glyphs and the encoding's glyphs move to the front in slot order (Georgia: Mac Roman placed 223 glyphs and added none; KOI8-R placed 222 and added its 45 box-drawing characters)
- [x] Style effects: oblique, condense, add weight (`weight 40`), remove weight (`thin 30`), outline, inline and shadow (`outline 20`, `inline 30`, `shadow 40`), and small capitals, superiors and inferiors built as new glyphs from A–Z and the figures with stems thickened back to the font's commonest stem (Georgia `h.sc` tops out within 20 units of the x-height). Italic conversion (`italic 12`, after FontForge's Italic dialog): lowercase condensed to 91% with stems kept, flat bottom serifs on the baseline and descender cut back to the stem, single-storey `a` from U+0251 or from `d` cut at the round-letter height, `f` with a tail through the descender, everything slanted about half the x-height, italic angle and style set (Georgia: `n` ink just above the baseline drops below 70% of the roman's, `a` two contours)
- [x] Merge glyphs from another font (scaled to this em, kerning between known glyphs); compare with another font (glyphs only in one font, outline structure, point positions, widths, Unicode values, kerning pairs; listed under Comparison on Problems, rechecked as you edit); interpolate toward another font by a percentage (`interpolate 50`), opened in a new window as an unsaved UFO, with incompatible glyphs keeping this font's design
- [x] Legacy imports: BDF (pixels become merged outlines plus a strike that renders back to the same pixels), Glyphs (`.glyphs`/`.glyphspackage` compiled with fontc's reader and opened; Glyphs-only structure such as smart components is lost), Type 1 `.pfb`/`.pfa` (eexec and charstrings run into cubics, flex as curves, `seac` as base and accent components, names mapped to Unicode; hints dropped)
- [x] Vertical metrics and vertical kerning: per-glyph vertical advance and origin read from `vmtx`/`VORG`, UFO `height`/`public.verticalOrigin` and SFD `VWidth`/`VerticalOrigin`, saved to UFO and rebuilt into `vmtx`/`vhea` on TrueType save; vhea ascender, descender and line gap on Font info; `height N` in the palette; vertical kerning read from SFD `VKerns` and GPOS `vkrn`, kept in the UFO lib and compiled as a generated `vkrn` feature; Spacing has a Horizontal/Vertical switch on fonts with vertical metrics, which sets the proof words and every vertical pair top to bottom by vertical advance and origin, and edits the pairs with the arrow keys as undoable steps (VKern.sfd: A.vert/V.vert taken from −246 to −266, a new A/V pair of 10 made from the AVATAR column)
- [x] TrueType hinting: an Instructions screen for TrueType fonts shows each glyph program, `fpgm`, `prep` and `cvt` as text (FreeType opcode names, byte-exact round trip on every Georgia program), assembles edits back with line-marked errors, undoes them, and writes them on TrueType save with `maxp` kept current. UFO sources keep glyph programs as text in the glyph lib (`com.fontworks.truetype.instructions`, with the point count each was written for, so a program for an outline changed elsewhere is dropped) and `fpgm`, `prep`, `cvt` and the `maxp` limits in the font lib; TrueType export puts them back into the fontc build where the compiled outline has the same points (Georgia through UFO: more than 500 glyph programs placed, skrifa's interpreter hints the result, CoreText loads the app's export). `Autohint TrueType` (ttfautohint is not installed, so it is ours, vertical only, as FontForge's instructor mostly is): control values from the blue zones and horizontal stems, points on zones rounded with MIAP, the far stem edge linked with MIRP at one pixel minimum, IUP for the rest, written as text and assembled, replacing the old fpgm, prep and cvt (Georgia: 781 glyphs; skrifa's interpreter puts the x-height of `x` on a whole pixel at 11, 13 and 17 ppem where the unhinted outline is fractional; the saved file has no fpgm, a 7-byte prep and 12 control values, and CoreText loads it). Not done: horizontal (x) stem hints, hints in variable exports
- [x] PostScript hints: blue values, other blues and stem snaps on Font info (UFO `postscript*`, read from Type 1, SFD and OpenType CFF private dictionaries, the first font dict for CID-keyed fonts; STIXGeneral.otf: blues −14 0 450 460 662 676 and ten stems each way); `Measure PostScript hints` measures zones from flat and round letters and stems from ink runs (Georgia: zones −34/0, 986/1015, 1419/1453; Nimbus Sans measures within 5 units of its own BlueValues); vertical and horizontal stem-width histograms with the kept stems in ink. Per-glyph stems read from CFF charstrings (STIXGeneral `n`: hstems 0/20, 405/55, vstems 80/84, 340/84), Type 1 charstrings (`hstem`, `vstem`, `hstem3`, `vstem3`), SFD `HStem`/`VStem` with masks and ghost hints, and the UFO glyph lib `public.postscript.hints` (saved back there); drawn as red bands in Drawing; `Autohint PostScript stems` finds them from flat edges (Georgia `H`: two vertical stems and the crossbar), `Clear PostScript stems`, and typed `hstem Y W` / `vstem X W`; scales and moves carry them, slants clear them. Also: CFF `.otf` fonts now open in the app (STIXGeneral, 3,302 glyphs)
- [x] MATH, BASE and JSTF tables: a Tables screen (which also holds the TrueType programs) edits MATH's 56 constants and BASE baselines as text with line-marked errors and undo, and lists JSTF scripts. MATH constants read from binaries (STIX Two Math: AxisHeight 258, 889 italic corrections and 2,652 accent attachments counted) and kept in the UFO lib under `com.nagwa.MathTable`; BASE read from binaries, kept in the UFO lib and compiled through a generated `table BASE` block (round trip through fontc verified by test). MATH glyph data in full (italic corrections, accent attachments, extended shapes, math kerns per corner, vertical and horizontal variants and assemblies, MinConnectorOverlap) reads from binaries, edits as text on the Tables screen (`italic`, `accent`, `extended`, `kern`, `vvariants`, `vassembly`… lines, unknown glyphs rejected by line), and is kept in a UFO in ufo2ft's form (`com.nagwa.MATHPlugin.constants`/`extendedShape` in the font lib, `.variants` in glyph libs, `math.ic`/`math.ta`/`math.tr…` anchors; older `com.nagwa.MathTable` files still open). fontc does not build MATH, so the export adds it with write-fonts after compiling (STIX Two Math through UFO and fontc: constants, 889 italic corrections, 166 kerns and the `parenleft` construction come back equal), and a TrueType save rebuilds MATH when it was edited. A font without MATH shows blank constants; editing them adds the table. A TrueType save also writes edited baselines into BASE (format 1 coordinates; removing them drops the table). JSTF (`src/jstf.rs`, read and written by hand since read-fonts and write-fonts lack it) edits as text: `script TAG extenders …` and `SCRIPT LANG N: shrink enable GSUB 3 4; extend disable GPOS 2` per priority, with JstfMax lookups kept as self-contained GPOS lookup bytes; a TrueType save writes it back (Times New Roman: its Arabic extenders round-trip; a new `latn` script with two priorities saves and reads back equal). Its lookup indices name the font's own GSUB/GPOS lookups, so a UFO keeps JSTF in its lib (`com.fontworks.jstf`) but a fontc export leaves it out
- [x] CID-keyed fonts and Multiple Master: FontForge Multiple Master `.sfd` files open as a family (masters, axis and map from `MMAxis`/`MMAxisMap`, the blended default as an instance; CaslonMM's blend at MMWeights matches the file's own blended glyphs within 1 unit), and the first save writes every master as a UFO plus a designspace that fontc compiles to a variable font CoreText loads. CID-keyed CFF fonts read their registry-ordering-supplement (Hiragino: Adobe-Japan1-7) and name glyphs `cidNNNNN` from the charset; `.ttc`/`.otc` collections open their first face as a standalone font saved beside the collection, and `face N` opens any other face in its own window (Courier.ttc face 3: Courier Oblique). FontForge CID `.sfd` files merge their subfonts in CID order (CID 0 as `.notdef`), each glyph keeping its font dict; CID-keyed CFF fonts read FDArray names and FDSelect the same way; the Glyphs sidebar lists font dicts as filters (`tests/fonts/CidSample.sfd`: Alphabetic 3, Ideographs 2). A CFF writer (`src/cff_write.rs`; write-fonts has none, fontc writes TrueType only) exports OpenType CFF (`.otf` on the Export sheet): Type 2 charstrings from the source's cubic outlines with their stem hints, name-keyed for ordinary fonts (Georgia loads in CoreText with `a` at 80,−25,926,1039) and CID-keyed with ROS, CID charset, FDArray and FDSelect for CID fonts (the sample loads in CoreText; 一 and 二 map to their outlines and font dicts). Multiple Master families write as a variable TrueType through the designspace plus one `.otf` per master. Not written: CFF2 variable fonts and Type 1 Multiple Master `.pfb` (no current system renders Type 1 MM)

**M8: the rest of FontForge, 1:1** (branch `m8-format-scripting-parity`, stacked on M7). Asked for on 28 Nov 2026 so the C/C++ tree can be deleted. The list comes from `fontforge/splinefont_enums.h` (`ff_*` outline and `bf_*` bitmap formats), the file openers, `python.cpp`, `scripting.cpp`, `print.cpp` and `autotrace.c`.

- [x] WOFF 1 read and write, WOFF 2 read (`src/sfnt.rs`: glyf, loca and hmtx transforms undone; Georgia through ttf2woff2 and back matches outline for outline); TrueType collection (`.ttc`) of every master; bare CFF (`.cff`); symbol-encoded TrueType (cmap 3,0 at U+F000 plus the code, and 1,0); UFO 2 (format 1 GLIFs with anchors as `move` points, `@MMK_L_`/`@MMK_R_` groups, default layer only). All on the Export sheet; each output reopens with every glyph (export test)
- [x] SVG fonts read and write (`src/svgfont.rs`): font-face metrics, `<glyph>` path data in font units with arcs converted, `<missing-glyph>` as `.notdef`, ligatures named from their characters, `<hkern>` by `u1`/`u2` (ranges too) and `g1`/`g2`. Times New Roman written and read back: every glyph, `Aacute` segment for segment with components resolved, A/V kerning equal
- [x] PostScript output (`src/ps_write.rs`, after `dumppfa.c`; Adobe's procedures copied into `src/ps_procs.rs`): Type 1 `.pfa`/`.pfb` (eexec and charstring encryption, Subrs 0-4, stem hints), Type 3 (CharProcs and BuildGlyph), Type 0 (a `…Base` Type 1, ReEncode blocks per used Unicode row, FMapType 2), CIDFontType 0 (CIDMap, SubrMaps, one font dict per subfont), Type 42 and CIDFontType 2 (`/sfnts` strings, CIDMap by Unicode), Multiple Master `.pfa`/`.pfb` from a designspace whose masters sit on the corners (Blend dict, WeightVector, $Blend, makeblendedfont, generated NormalizeDesignVector, standard ConvertDesignVector, OtherSubrs 14-18). Checked with read-fonts' Type 1 interpreter: Ambrosia `a` draws through the same points from `.pfa` and `.pfb`; the CID sample parses as CID-keyed; CaslonMM at weights (1,0) is the first master and at (0.5,0.5) the masters' average; Georgia `.pfa`/`.pfb` reopen with every glyph
- [x] Mac (`src/mac.rs`, after `macbinary.c`): resource forks read and written, as `.dfont` or MacBinary II (CRC checked); `sfnt` + `FOND` suitcases (TrueType or OpenType CFF), Type 1 as `POST` resources in an LWFN, `NFNT` bitmap strikes with a `FOND` (sizes and MacRoman kerning); a file's real resource fork is read on macOS. CoreText opens the written `.dfont` (Georgia, 1,134 glyphs, `a` bounds exact); the 16 px NFNT `a` comes back pixel for pixel
- [x] Bitmaps, read and write, all through one strike model (`src/bitfonts.rs`): Windows FNT and FON (`src/winfonts.rs`; FON as an NE executable with FONTDIR and FONT resources), PCF (`src/pcf.rs`; any byte/bit order, padding and compressed metrics on read; `.pcf.gz` too), Palm PDB single and multi-density (`src/palm.rs`, with FontForge's width check), Mac NFNT (in `mac.rs`), EBDT/EBLC and Apple bdat/bloc (`src/ebdt.rs`, read through skrifa), OTB (bitmaps, no outlines). Each round-trips Georgia's strikes pixel for pixel within what the format keeps (FNT and Palm clip to the advance); every bitmap export reopens
- [x] Printing (`src/print.rs`, after `print.cpp`): font display, one glyph per page, 24 sizes, sample text with kerning; PDF or PostScript; `lpr`/`lp`; palette `print display|glyph|sizes|sample TEXT` opens the PDF (checked rendered through Quick Look)
- [x] Background images and autotrace (`src/autotrace.rs`, after `autotrace.c`): PNG/JPEG/BMP/GIF/TIFF into the glyph background (UFO `images/`), drawn faintly in Drawing; Autotrace runs `potrace` or `autotrace` when installed, else a built-in boundary tracer with curve fitting (a ring traces to two contours either way)
- [x] Every other format FontForge reads (after `splinefont.c`'s opener): files sniffed by content when the extension says nothing; PostScript Type 3 (a small PostScript interpreter), Type 42, Type 0, CIDFontType 0 (`src/ps_read.rs`); bare CFF; fonts embedded in PDFs, FontFile/FontFile2/FontFile3 and Type 3, through Flate/ASCIIHex/ASCII85/RunLength and object streams (`src/pdf.rs`; CoreText-made PDFs with TrueType and CFF subsets open); URW Ikarus with FontForge's default handles (`src/ikarus.rs`); TeX PK and GF, and METAFONT through `mf` + GF + tracing (`src/texfonts.rs`; `mf` is not installed here, so the `.mf` path is untested); BinHex `.hqx`; aliases `.pmf`, `.gai`, `.ufo2`/`.ufo3`, `.sfd~`, `.pf3`, `.gsf`, `.pt3`, `.t42`, `.cid`
- [x] Native FontForge scripting (`src/ffscript/`, after `scripting.cpp`): the whole language and all 323 builtin names, on open fonts with selections and a clipboard; settings with no model field (gasp, maxp, TeX parameters, counter masks, preserved tables) live for the session only. Command line as `fontforge` takes it: `-script FILE ARGS`, `-c CODE`, `-lang=ff|py`, a `.pe` file first; `Quit(n)` exits n. Also an SFD writer (`sfd::write`) and `generate::generate` choosing any output format from the extension. Checked: a batch script opens Ambrosia, edits, generates TTF and saves SFD; `fontworks-app -c 'Open($1); Print($fontname, CharCnt()); SelectAll(); Generate("/tmp/fw/cli.woff")' Georgia.ttf` prints `Georgia 1134`
- [~] Python `fontforge` and `psMat` (`rust/crates/fontworks-python`, pyo3 0.30, abi3 for Python 3.9+; `-lang=py` installs it beside the executable and runs the system `python3`): font, glyph, layer, contour, point, selection, glyphPen, psMat; `tests/api.py` passes. Not yet: 199 of the 284 method and attribute names in `python.cpp` (listed in handoff.md), among them kerning classes, lookups and subtables in detail, the CID attributes, most `os2_*`, `maxp_*` and `hhea_*` fields, `math`, `cvt` setting, `layers` by name, undo, spiro, and clipboard methods on glyphs
- [ ] Delete the C/C++ tree

### Working rules

- Cargo is at `~/.cargo/bin/cargo` (1.100.0); call it by full path. rustfmt is not installed.
- Keep the `runtime_shaders` feature on gpui for dev builds; the Metal Toolchain is not installed. Release builds need `xcodebuild -downloadComponent MetalToolchain` first.
- `fontworks-core` has no UI dependency. All font logic and tests live there; the app crate only draws and handles input.
- Tests: run one crate's test at a time in a single process (`cargo test -p fontworks-core <name>`). Never run the whole workspace suite locally.
- Driving the app: synthetic CGEvents work once the window is frontmost (`osascript` with System Events, `set frontmost of (first process whose unix id is PID)`). Window bounds come from `CGWindowListCopyWindowInfo`; one point is one CG unit.
- Visual check: build, launch the app, find its window number with a `CGWindowListCopyWindowInfo` Swift script (owner `fontworks-app`), capture it with `screencapture -x -o -l<ID> out.png`, and compare against the draft PNG. Synara's computer tools have failed in this setup with `caller_turn_inactive`.
- Render drafts headless with `chrome-headless-shell` (from `npx -y playwright@1.57.0 install chromium-headless-shell`): `--headless --disable-gpu --hide-scrollbars --force-device-scale-factor=2 --window-size=1440,900 --virtual-time-budget=3000 --screenshot=OUT "file://.../drafts.html?s=NAME"`.
- Git: branch from `main` for each milestone (stack on the previous milestone), Conventional Commits, stage only intended files, no AI attribution or `Co-Authored-By` lines. No worktrees.
- Leave the C/C++ tree alone until a milestone needs to read it as a reference. Delete it only after M7 and with the user's approval.
- Report each milestone with what was verified (and how) separately from what was not.

---

## Part 3: M8, the 1:1 engine port, step by step

Started 30 Nov 2026. Done one step at a time in the main session, no sub-agents. Each step ends verified against the oracle, committed and pushed, and ticked here before the next starts.

**Scope.** 1:1 means the engine in `fontforge/` (247,385 lines of C/C++): every scripting builtin, Python attribute and file format behaves as FontForge's does, checked against the oracle. The interface in `fontforgeexe/` and `gdraw/` is replaced by the GPUI app (Parts 1 and 2), not ported line by line.

**Oracle and harnesses** (all under `/tmp/fw`, rebuilt from this repo's C tree if `/tmp` is wiped):

- Oracle: `/tmp/fw/ffbuild/bin/fontforge -lang=py -script x.py` (cmake -G Ninja, `ENABLE_GUI=OFF`, WOFF2 off, Python on; clang/arm64 fuses multiply-adds, so ports use `f64::mul_add` where the C expression fuses).
- Port: `rust/target/debug/fontworks-app -lang py|ff -script x ARGS`.
- `python3 /tmp/fw/suite.py [names]`: FontForge's `tests/CMakeLists.txt` suite through the port. Baseline 88 pass, 0 fail, 14 skip.
- `/tmp/fw/diff/adiff.py FONT…` (font and glyph attributes), `/tmp/fw/diff/diff.py FONT "op"` (outlines after an op), `/tmp/fw/outdiff.py` (stdout of test scripts), `/tmp/fw/sv.py` (SVG export).

**Rules for each step.** Build with `~/.cargo/bin/cargo build -p fontworks-python -p fontworks-app`; one cargo process at a time; run the step's oracle comparison and `suite.py`; commit (Conventional Commits, no AI attribution), push, tick the box.

### Steps

1. [x] Make the interrupted work build. `splinesave.rs` borrow fix, pyo3 `cast`, and the Type 1 reader's `seac` accent offset now adds the glyph's left sidebearing as `psread.c` does (test118 failed once the writer started emitting `seac`). Suite 88/0/14.
2. [~] Remove overlap (`splineoverlap.c` → `splineoverlap.rs`, wired to `RemoveOverlap`, `OverlapIntersect`, `FindIntersections`, `glyph/layer/font.removeOverlap`, `intersect`, `exclude`).
   - Verified: remove overlap and intersect identical to the oracle on every glyph without references in Ambrosia, DejaVuSerif, ItalicHand and Caliban (removeOverlap 1,245/1,245, intersect 924/924). Exclude with a fixed excluder: Ambrosia `O` and ItalicHand `B` cut from Caliban and ItalicHand, 665/665 the same.
   - Fixed on the way: an SFD's saved point selection (flag 4) is read (`POINT_SELECTED`) and seen by exclude and `point.selected`; `fontforge.open` of a file already open returns that font, and fonts stay open until `close()`, as `FontOfFilename` and `fv_list` do.
   - Open: exclude with Ambrosia `H` gives 14 of 525 glyphs a contour in the reverse direction (Caliban `E`, ItalicHand `lslash`): the order of monotonics at an intersection differs; needs the oracle instrumented in `JoinAllNeeded`. A cubic excluder in a quadratic glyph: FontForge keeps per-spline order, the port's spline model has one order per glyph. `fontforge.open` twice gives the same font but a new Python object (`a is b` is True in FontForge).
   - Not copied: `glyph.unlinkRef()` with no name unlinks only the first reference in FontForge because the loop reads `ref->next` after `SCRefToSplines` freed it (use after free).
3. [x] AAT reading (`parsettfatt.c` morx/mort/feat/prop/lcar/opbd/kern/bsln → `aat.rs`) and the TrueType reading it touches.
   - Verified with `/tmp/fw/aat/cmp.py` (glyph names, GSUB/GPOS lookup info and subtables, every glyph's `getPosSub`, `generateFeatureFile`, out-of-range placeholders) on the 28 Apple fonts in `/tmp/fw/aat/fonts.txt` plus Arial, Verdana and Georgia: 29 of the 30 the oracle opens are identical (Ayuthaya fails to open in the oracle).
   - Fixed on the way: `bsln` becomes the horizontal BASE axis (readttfbsln, with its glyph-counter reuse); post names follow readttfpostnames; UniFromName's full tables (psaltnames and every built-in list) resolve names AGL lacks (`slong`); a collection face reads only the glyphs it uses (cmap, GSUB, MATH, morx ligature and non-contextual outputs, references), and the AAT reader passes over the others; placeholders keep the automatic glyph class; `getPosSub` orders entries by FontForge's reading phases (prop/lcar, GPOS, kern/opbd, GSUB, morx) newest first; a `prop` lookup GSUB replaces leaves its rules on the glyphs; duplicate `kern` pairs keep both values; FLOrder sorts features, scripts and languages; shadowed GSUB rules are kept; state machine subtables count as used for the feature file.
   - Known differences: Trattatello has two glyphs named `Delta`; the port's model needs unique names and calls the second `Delta.1731`. Not ported: GuessNamesFromGSUB/MATH and variation-sequence naming; `nounicode.P.S.X` names; `bsln` formats 2 and 3 (FontForge reads unset positions).
4. [~] CFF and Type 1 writers (`splinesave.c`, `dumppfa.c` → `splinesave.rs`, `cff_write.rs`, `ps_write.rs`, `dumppfa.rs`) and the Type 1 reader they are checked through.
   - Harness: `python3 /tmp/fw/gen4/cmp4.py SRC otf|pfb` (generates with both, compares the CFF table or the PFB bytes without CreationDate, reads both outputs back with the oracle); `t1dump.py A.pfb B.pfb` (PFB clear text, private dict, charstrings); `cffcmp.py A.otf B.otf` (CFF top dict and strings).
   - Verified byte for byte: CFF of Ambrosia, AmbrosiaBold, Hinting, NimbusLGCUni, DejaVuSerif, CidSample, test1012, n019003l, cmbsy10; PFB of Ambrosia, AmbrosiaBold, Hinting, NimbusLGCUni, DejaVuSerif, feta20, n019003l, cmbsy10. Read-back identical for every glyph of n019003l, feta20, cmbsy10, ItalicHand, test1012.
   - Ported for it: psread.c charstring reading (doubles, 1/1024 current point, int16 width and lsb, HintCleanup, closepath, flat curves, one-point paths, open paths closed at the end, start kept by place, hint numbering and point hint masks kept as FontForge keeps them); parsepfa.c dictionaries (`parsepfa.rs`), SplineFontMetaData and the encoding map with duplicate slots; SFD Private values by byte length; old `Comments:`; CFF top DICT weight and underline; zero-length splines dropped where FontForge guesses an old SFD's hint zones.
   - Open: feta20.otf differs in the last bit of 16.16 values (f32 storage, step 6); Caliban and FormalScript hints (FontForge autohints unhinted glyphs when generating, step 7).
   - Open: a CID-keyed font generated as Type 1 is its current subfont in FontForge (CidSample.pfb: `FontworksCIDSample-Regular-Alphabetic` and its glyphs); the port writes the merged font. TransByFontMatrix for skewed Type 1 FontMatrix is not ported.
5. [x] Rasterizer and image export (`splinefill.c`, `freetype.c`, `bvedit.c`, `cvexport.c`, `bitmapcontrol.c`, `gimage` → same names).
   - Verified with `python3 /tmp/fw/ras/cmp.py FONT` (`glyph.export` XBM, BMP and PNG at 24/1, 40/8 and 17/2 for the first twelve glyphs, bytes compared): Ambrosia 42/42, Caliban, DejaVuSerif, ItalicHand, NimbusLGCUni and feta20 84/84 each.
   - Fixed on the way: a Type 1 font read through the SFD header parse was marked bitmap-only; old SFD glyphs whose orig_pos is taken go after BeginChars' count (FormalScript's glyph order).
   - Left with step 7: n019003l (77/84) and FormalScript (61/84). FreeType renders a temporary CFF the port's writer builds for the glyph, and these glyphs have conflicting hints, so the output depends on the hint masks that step 7 ports.
6. [ ] Coordinates from f32 to f64 across the model, so values match FontForge's doubles. Verify the ~1e-4 diffs vanish in `adiff.py` and `diff.py` (Caliban SVG 60/60).
7. [ ] PostScript hinting (`stemdb.c`, `autohint.c`, and the hint masks psread.c and splinesave.c keep): stems, ghosts, diagonals, hint masks and counter masks, kept from Type 1/CFF input and written to SFD; hint replacement subrs for conflicting hints; autohinting of unhinted glyphs at generate time. Unblocks step 4's and step 5's open items and `addExtrema`'s `only_good_rm`.
8. [ ] TrueType autoinstructor (`nowakowskittfinstr.c`): `glyph.autoInstr`, `AutoInstr`; instruction bytes identical.
9. [ ] GX variations (`parsettfvar.c`, `tottfvar.c`, `mm.c`): fvar, gvar, avar, cvar read and write, the MM model and its builtins and SFD records.
10. [ ] Styles (`scstyles.c`, `effects.c`, `nonlineartrans.c`): embolden, condense/extend, italic, small caps, outline/inline/shadow, nonlinear transforms.
11. [ ] Clipboard and undo (`cvundoes.c`): copy, cut, paste, paste into, reference copies, width, anchor and feature copies as FontForge keeps them.
12. [ ] SFD writer parity (`sfd.cpp` SFDDumpSplineSet, SFDDumpChar and the rest): point types and flags (selection, ttf indices, round, interpolate), hint masks and every header field FontForge writes; verify by byte-diffing `font.save()` against the oracle on the test fonts.
13. [ ] TrueType and OpenType writer parity (`tottf.c`, `tottfgpos.c`, `tottfaat.c`, `ttfspecial.c`): every table FontForge writes, byte for byte on the test fonts; WOFF table bytes (test926).
14. [ ] Audit every remaining file in `fontforge/` against the port (file, builtin and Python name lists from `scripting.cpp` and `python.cpp`); add a step for each gap found.
15. [ ] Delete the C/C++ tree once every step above is ticked.
