"""Builds Ductelle.icon, the Liquid Glass app icon for Icon Composer, from ../fist-colour/template.svg.

    python -I glass.py

Follows Apple's app icon guidance (HIG, "App icons"): glass goes on a few large filled shapes, never on
thin lines, and shapes overlap. Three groups, back to front:
  hand   the hand as one filled shape, grown to the outer edge of its outline, plus the nib
  cuff   the pink cuff as separate glass feathers (the fills between the woodcut lines), translucent,
         lit one by one, with no ink over them: the cuff is the glass centrepiece
  under  the cuff's own woodcut outline, glass off, set behind the feathers so it shows through them
  ink    the woodcut line drawing of the hand, glass off: flat ink printed on the glass
"""
import json, os, re, shutil

import pathops
from fontTools.pens.transformPen import TransformPen
from fontTools.svgLib.path import parse_path
from fontTools.pens.svgPathPen import SVGPathPen

HERE = os.path.dirname(os.path.abspath(__file__))
ICON = os.path.join(HERE, "Ductelle.icon")
PAL = json.load(open(os.path.join(HERE, "palette.json")))
tpl = open(os.path.join(HERE, "../fist-colour/template.svg")).read()

# Drawing box on the template's 1000 px canvas (measured by brand.py); the art spans 80% of the icon.
cx, cy, side = 500.0, 509.0, 766.0
k = 1024 * 0.80 / side
# template: outer translate(99.2,93.3) scale(0.334) around the 2400 px layer canvas
OUT = (0.334 * k, 0, 0, 0.334 * k, 512 - cx * k + 99.2 * k, 512 - cy * k + 93.3 * k)


def mul(a, b):  # affine a after b
    return (a[0] * b[0] + a[2] * b[1], a[1] * b[0] + a[3] * b[1], a[0] * b[2] + a[2] * b[3], a[1] * b[2] + a[3] * b[3],
            a[0] * b[4] + a[2] * b[5] + a[4], a[1] * b[4] + a[3] * b[5] + a[5])


def paths(key):
    """All paths of the template groups filled with {key}, as one pathops path on the 1024 icon canvas."""
    acc = pathops.Path()
    for attrs, body in re.findall(r'<g ([^>]*fill="\{' + key + r'\}"[^>]*)>(.*?)</g>', tpl, flags=re.S):
        m = re.search(r'translate\(([-\d.]+),([-\d.]+)\) scale\(([-\d.]+),([-\d.]+)\)', attrs)
        inner = (float(m[3]), 0, 0, float(m[4]), float(m[1]), float(m[2])) if m else (1, 0, 0, 1, 0, 0)
        for d in re.findall(r' d="([^"]+)"', body):
            p = pathops.Path()
            parse_path(d, TransformPen(p.getPen(), mul(OUT, inner)))
            acc = pathops.op(acc, p, pathops.PathOp.UNION, fix_winding=True)
    return acc


def grow(p, r):
    q = pathops.Path()
    p.draw(q.getPen())
    q.stroke(2 * r, pathops.LineCap.ROUND_CAP, pathops.LineJoin.ROUND_JOIN, 4)
    q.convertConicsToQuads()
    return pathops.op(p, q, pathops.PathOp.UNION)


def svg(p, colour):
    pen = SVGPathPen(None, ntos=lambda v: f"{v:.2f}".rstrip("0").rstrip("."))
    pathops.simplify(p).draw(pen)
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">'
            f'<path fill="{colour}" fill-rule="nonzero" d="{pen.getCommands()}"/></svg>\n')


def screen(h, a):
    """Ink h printed as an a-coverage screen on the paper, the way the nib's blue is made."""
    c, p = [int(h[i:i + 2], 16) for i in (1, 3, 5)], [int(PAL["paper"][i:i + 2], 16) for i in (1, 3, 5)]
    return "#" + "".join(f"{round(p[i] + (c[i] - p[i]) * a):02x}" for i in range(3))


def srgb(h):
    r, g, b = (int(h[i:i + 2], 16) / 255 for i in (1, 3, 5))
    return f"srgb:{r:.5f},{g:.5f},{b:.5f},1.00000"


line = paths("line")
line_all = line
# The line is ~10 px wide here; growing a fill by 4.5 px carries it to the line's outer edge.
edge = 4.5
hand = grow(paths("hand"), edge)
# The feathers stay as the separate fill pieces between the lines, so each one is its own piece of glass.
# The fills were dilated under the line when traced; shrinking them back opens a clear gap between feathers.
feathers = paths("cuff")
q = pathops.Path()
feathers.draw(q.getPen())
q.stroke(2 * 1.5, pathops.LineCap.ROUND_CAP, pathops.LineJoin.ROUND_JOIN, 4)
q.convertConicsToQuads()
cuff = pathops.op(feathers, q, pathops.PathOp.DIFFERENCE)
# No ink over the cuff: drop the line work inside the cuff's outer edge.
# Close the gaps between feathers (grow 40, shrink 26) so the cuff's outline and top bar fall inside too.
def shrink(p, r):
    q = pathops.Path()
    p.draw(q.getPen())
    q.stroke(2 * r, pathops.LineCap.ROUND_CAP, pathops.LineJoin.ROUND_JOIN, 4)
    q.convertConicsToQuads()
    return pathops.op(p, q, pathops.PathOp.DIFFERENCE)


line = pathops.op(line, shrink(grow(feathers, 40.0), 26.0), pathops.PathOp.DIFFERENCE)
# The cuff's top bar runs above the feathers; nothing of the hand reaches that high.
fx0, fy0, fx1, fy1 = feathers.bounds
band = pathops.Path()
pen = band.getPen()
pen.moveTo((0, 0)); pen.lineTo((1024, 0)); pen.lineTo((1024, fy0 + 20)); pen.lineTo((0, fy0 + 20)); pen.closePath()
line = pathops.op(line, band, pathops.PathOp.DIFFERENCE)
# Drop specks the masking leaves behind (contours under ~6 px across).
kept = pathops.Path()
for c in line.contours:
    x0, y0, x1, y1 = c.bounds
    if max(x1 - x0, y1 - y0) > 6:
        c.draw(kept.getPen())
line = pathops.op(kept, pathops.Path(), pathops.PathOp.UNION, fix_winding=True)
# The cuff's outline is everything the masking took out of the line; it goes behind the glass feathers.
cuff_ink = pathops.op(line_all, line, pathops.PathOp.DIFFERENCE)
nib = grow(paths("nib"), edge)
hand = pathops.op(hand, nib, pathops.PathOp.DIFFERENCE)

DEEP = "srgb:0.04314,0.20784,0.32549,1.00000"     # deep Riso blue; the HIG advises against black
PALE = srgb(screen(PAL["line"], 0.15))              # Riso blue at a 15% screen
# Ductelle.icon is the deep-blue icon in every appearance; Ductelle-light.icon keeps the pale-blue
# icon for light appearance, with the deep blue for dark.
VARIANTS = {
    # The dark entry is needed: without it macOS swaps in its own black and dims the hand.
    "Ductelle": ("glass", [{"value": {"automatic-gradient": DEEP}},
                           {"appearance": "dark", "value": {"automatic-gradient": DEEP}}]),
    "Ductelle-light": ("glass-light", [{"value": {"automatic-gradient": PALE}},
                                       {"appearance": "dark", "value": {"automatic-gradient": DEEP}}]),
}
lay = lambda n, glass=True: {"image-name": n, "name": n.split("-", 1)[1][:-4], "glass": glass}
GROUPS = [   # first group is frontmost
    {"name": "ink", "layers": [lay("4-ink.svg", False)], "specular": False, "shadow": {"kind": "none", "opacity": 0}},
    {"name": "cuff", "layers": [lay("3-cuff.svg")], "lighting": "individual", "specular": True,
     "shadow": {"kind": "layer-color", "opacity": 0.6}, "translucency": {"enabled": True, "value": 0.5}, "blur-material": 0.5},
    {"name": "under", "layers": [lay("2b-cuff-ink.svg", False)], "specular": False, "shadow": {"kind": "none", "opacity": 0}},
    {"name": "hand", "layers": [lay("2-nib.svg"), lay("1-hand.svg")], "lighting": "individual", "specular": True,
     "shadow": {"kind": "neutral", "opacity": 0.5}, "translucency": {"enabled": True, "value": 0.1}},
]

# Previews come from Apple's own renderer.
import subprocess, tempfile
from PIL import Image

IC = "/Applications/Xcode.app/Contents/Applications/Icon Composer.app/Contents/Executables/ictool"
RENDITIONS = ("Default", "Dark", "ClearLight", "ClearDark", "TintedLight", "TintedDark")
os.makedirs(os.path.join(HERE, "png"), exist_ok=True)

for stem, (prefix, fills) in VARIANTS.items():
    icon = os.path.join(HERE, f"{stem}.icon")
    if os.path.exists(icon):
        shutil.rmtree(icon)
    os.makedirs(os.path.join(icon, "Assets"))
    for name, p, colour in (("1-hand.svg", hand, PAL["hand"]), ("2-nib.svg", nib, PAL["nib"]),
                            ("3-cuff.svg", cuff, PAL["cuff"]), ("4-ink.svg", line, PAL["line"]),
                            ("2b-cuff-ink.svg", cuff_ink, PAL["line"])):
        open(os.path.join(icon, "Assets", name), "w").write(svg(p, colour))
    doc = {"fill-specializations": fills, "groups": GROUPS, "supported-platforms": {"squares": ["macOS"]}}
    json.dump(doc, open(os.path.join(icon, "icon.json"), "w"), indent=2)
    tiles = []
    for r in RENDITIONS:
        out = os.path.join(HERE, "png", f"{prefix}-{r.lower()}.png")
        subprocess.run([IC, icon, "--export-image", "--output-file", out, "--platform", "macOS", "--rendition", r,
                        "--width", "512", "--height", "512", "--scale", "2"], check=True, capture_output=True)
        tiles.append(Image.open(out).convert("RGBA"))
    sheet = Image.new("RGB", (len(tiles) * 420, 420))
    for i, im in enumerate(tiles):
        t = Image.new("RGBA", (420, 420), "#e9e9ec" if i % 2 == 0 else "#1e1e22")
        t.alpha_composite(im.resize((400, 400), Image.LANCZOS), (10, 10))
        sheet.paste(t.convert("RGB"), (i * 420, 0))
    sheet.save(os.path.join(HERE, f"{prefix}-sheet.png"))
    print(icon)

ICON = os.path.join(HERE, "Ductelle.icon")
# The compiled icon a bundled .app carries (Assets.car with CFBundleIconName "Ductelle", plus a flat
# Ductelle.icns for macOS before 26), and the Dock icon the app sets at launch: the default render
# on Apple's 824 px tile grid.
APP_GLASS = os.path.normpath(os.path.join(HERE, "../../../rust/crates/fontworks-app/assets/icon/glass"))
with tempfile.TemporaryDirectory() as t:
    subprocess.run(["xcrun", "actool", ICON, "--compile", t, "--platform", "macosx", "--minimum-deployment-target", "26.0",
                    "--app-icon", "Ductelle", "--output-partial-info-plist", os.path.join(t, "partial.plist")],
                   check=True, capture_output=True)
    os.makedirs(APP_GLASS, exist_ok=True)
    for f in ("Assets.car", "Ductelle.icns"):
        shutil.copy(os.path.join(t, f), APP_GLASS)

dock = Image.open(os.path.join(HERE, "png", "glass-default.png")).convert("RGBA")
box = dock.getbbox()
dock = dock.crop(box).resize((824, 824), Image.LANCZOS)
canvas = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
canvas.alpha_composite(dock, (100, 100))
canvas.save(os.path.join(APP_GLASS, "dock.png"))
