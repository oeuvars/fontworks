# Printer's fist colourways

Each palette is the ink set of one real stage of making or printing type, so every colour has a source.
`pal.py palettes.json` re-renders the SVGs, PNGs and the sheet from `template.svg` (fill order: bg, hand, cuff, line, nib).

| Palette | Source | line/bg contrast |
|-|-|-|
| Rubric | The Mainz Psalter (Fust and Schöffer, 1457) has the first printer's device. It is printed in red, beside black text: iron-gall black and vermilion on vellum. | 14.2:1 |
| Lapis and gold | Manuscript illumination, which printed books imitated: ultramarine from lapis lazuli, with gold leaf. | 9.3:1 |
| Tempered punch | A steel punch is tempered until the steel shows straw (the hard cutting tip), with blue further down the shank. | 9.8:1 |
| Copper matrix | The punch is struck into a copper matrix: copper against the dark of the foundry. | 10.5:1 |
| Risograph | Riso's published ink colours: Blue and Fluorescent Pink, a two-drum print with the nib in the blue at a 35% screen. This is the chosen logo (see ../brand). These are the stencil-duplicator inks of small-press zines. Fails the 7:1 line bar. | 4.2:1 |
| Oxblood binding | A leather book binding with gold tooling: oxblood hide, gilt line and cuff, and a cream nib. | 8.8:1 |
| Cyanotype | Herschel's 1842 blueprint process, Prussian blue and paper white, with a pale blue cuff and nib: the drafting print, for an app that draws curves. | 9.7:1 |
| Galley proof | An editor's galley sheet: graphite, newsprint, non-photo blue pencil (which the camera did not pick up) and a yellow marker. | 10.7:1 |

The nib is drawn by `nib.py` (outline with tapering width, curved shoulders, slit and breather hole in the line colour), so it matches the woodcut hand rather than reading as a flat geometric shape.
