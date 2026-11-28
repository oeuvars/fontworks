# Ductelle logo: the printer's fist

A pointing hand with a winged cuff whose finger is a pen. It draws on the printer's manicule, the hand that marks a passage, and its finger ends in the nib that draws the curve.

Colours are the Risograph colourway: two inks on paper. The nib is the blue printed at a 35% screen, so the logo prints from two drums.

| Role | Colour | Source |
|-|-|-|
| Line | `#0078bf` | Riso Blue |
| Cuff | `#ff48b0` | Riso Fluorescent Pink |
| Nib | `#9fc7db` | Riso Blue at a 35% screen on the paper |
| Hand | `#fbf9f4` | Paper, lightest |
| Paper | `#f4f1ea` | Background |

## Files

| File | Use |
|-|-|
| `svg/mark.svg`, `png/mark-<size>.png` | The logo in colour on a transparent background. Works on light and dark backgrounds, since the hand is filled. |
| `svg/mark-paper.svg` | The logo on its paper square, for avatars and social images. |
| `svg/mark-blue.svg`, `mark-black.svg`, `mark-white.svg` | The line drawing alone in one colour, for stamps, embossing, single-colour print, and white on photos or on the blue. |
| `svg/app-icon.svg`, `png/app-icon-<size>.png`, `AppIcon.icns` | The macOS app icon on Apple's 824 px tile grid. |
| `Ductelle.icon` | The default Liquid Glass app icon for macOS 26 and later, editable in Icon Composer: deep Riso blue background in every appearance. Each feather of the pink cuff is its own translucent glass piece, set in the cuff's woodcut outline, which sits behind the glass with glass off, like lead around stained glass. The hand and nib are glass shapes under the hand's woodcut line, which is flat ink. |
| `Ductelle-light.icon` | The same icon on the blue at a 15% screen in light appearance, deep blue in dark. |
| `png/glass-<appearance>.png`, `glass-sheet.png`, `png/glass-light-*.png`, `glass-light-sheet.png` | Apple's own renders of each (ictool) in Default, Dark, Clear and Tinted, light and dark. |
| `favicon.ico` | 16, 32 and 48 px, from the logo on paper. |
| `svg/wordmark-<ink>.svg`, `png/wordmark-blue.png` | "ductelle" in Fraunces 600. Ink is `blue`, `black` or `white`. |
| `svg/lockup-<ink>.svg`, `svg/lockup-stacked-<ink>.svg` | The mark with the word beside it, or below it. The blue lockups use the colour mark; black and white use the line drawing. |
| `palette.json` | The five colours above. |
| `LICENSES/Fraunces-OFL.txt` | Fraunces is under the SIL Open Font License; the wordmark outlines may ship in any product. |

The app's own copies are in `rust/crates/fontworks-app/assets/icon/`: the Dock icon set at launch, the Start screen logo and the bundle's `AppIcon.icns`.

## Rules

- Keep clear space around the logo of at least the width of the nib.
- Below 32 px the cuff's feathers and the bow close up. The logo still reads as a hand, so use it as is; there is no simplified small version.
- The blue line on the paper is 4.2:1 contrast. Do not set the logo smaller than 24 px on the paper colour, and do not place the colour logo on mid-blue or pink backgrounds. Use `mark-white.svg` on the blue.
- Do not recolour single parts. Each palette is a set of real inks, and a third hue breaks it.

## Rebuild

`python -I glass.py` rebuilds both `.icon` files, their previews, and in `rust/crates/fontworks-app/assets/icon/glass/` the compiled `Assets.car` and `Ductelle.icns` (from the default icon) and `dock.png`, the default render the app sets as its Dock icon at launch. A bundled .app puts both in `Contents/Resources` and sets `CFBundleIconName` and `CFBundleIconFile` to `Ductelle`. It needs Xcode 26 or later.

`python -I brand.py` regenerates everything here and the app's copies from `../fist-colour/template.svg`. The nib drawing is in `../fist-colour/nib.py`.

## Name

Ductelle, from *ductus*: the order, direction and speed of the strokes that make a letter. The wordmark is set in Fraunces, a soft serif with broad-pen stress, in lowercase so its strokes read as written.
ductelle.com was unregistered on 2026-11-28 (Porkbun, $11.81 a year) and has not been bought. No trademark search has been run.
