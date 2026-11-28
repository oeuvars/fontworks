"""Builds the brand kit for the printer's fist (Risograph colourway, blue-screen nib) from ../fist-colour/template.svg.

    python -I brand.py

svg/  mark (colour, transparent), mark-paper, mark-blue / mark-black / mark-white (the line drawing alone, one colour),
      app-icon (macOS tile), wordmark-<ink>, lockup-<ink>, lockup-stacked-<ink> (ink: blue, black, white)
png/  mark-<n>.png and app-icon-<n>.png at 16 to 1024
AppIcon.icns, favicon.ico, palette.json, and the app's own copies in rust/crates/fontworks-app/assets/icon/.
"""
import io, json, os, re, shutil, subprocess, tempfile
import sys
import numpy as np
import resvg_py
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
APP = os.path.normpath(os.path.join(HERE, "../../../rust/crates/fontworks-app/assets/icon"))
PAL = {"paper": "#f4f1ea", "hand": "#fbf9f4", "cuff": "#ff48b0", "line": "#0078bf", "nib": "#9fc7db"}
SIZES = (16, 32, 48, 64, 128, 256, 512, 1024)

tpl = open(os.path.join(HERE, "../fist-colour/template.svg")).read()
inner = tpl[tpl.index("<g transform=\"translate(99.2"):tpl.rindex("</svg>")]   # the drawing, in the 1000 px canvas


def fill(s, **c):
    for k, v in c.items():
        s = s.replace("{" + k + "}", v)
    return s


def render(svg, w):
    return Image.open(io.BytesIO(bytes(resvg_py.svg_to_bytes(svg_string=svg, width=w)))).convert("RGBA")


colour = fill(inner, hand=PAL["hand"], cuff=PAL["cuff"], line=PAL["line"], nib=PAL["nib"])
# One-colour version: only the line work (hand outline, cuff outline, nib), the fills left out.
def line_only(c):
    g = re.sub(r'<g transform="translate\(0\.000000,2400\.000000\)[^>]*fill="\{(hand|cuff)\}">.*?</g>', "", inner, flags=re.S)
    g = re.sub(r'<g fill="\{nib\}">.*?</g>', "", g, flags=re.S)
    return fill(g, line=c)

# Tight box around the drawing, measured on a render.
probe = render(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000 1000" width="1000" height="1000">{colour}</svg>', 1000)
ys, xs = np.where(np.array(probe)[..., 3] > 8)
x0, y0, x1, y1 = xs.min(), ys.min(), xs.max() + 1, ys.max() + 1
side = max(x1 - x0, y1 - y0) * 1.0
cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
vb = f"{cx - side / 2:.1f} {cy - side / 2:.1f} {side:.1f} {side:.1f}"


def mark_svg(body, bg=None, pad=0.0):
    s = side * (1 + 2 * pad)
    v = f"{cx - s / 2:.1f} {cy - s / 2:.1f} {s:.1f} {s:.1f}"
    rect = f'<rect x="{cx - s / 2:.1f}" y="{cy - s / 2:.1f}" width="{s:.1f}" height="{s:.1f}" fill="{bg}"/>' if bg else ""
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{v}" width="1024" height="1024">{rect}{body}</svg>\n'


def icon_svg():
    # macOS icon grid: a 824 px tile with a ~185 px corner on a 1024 canvas, the drawing at 80% of the tile.
    k = 824 * 0.80 / side
    tx, ty = 512 - cx * k, 512 - cy * k
    return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">'
            f'<rect x="100" y="100" width="824" height="824" rx="185" fill="{PAL["paper"]}"/>'
            f'<g transform="translate({tx:.2f},{ty:.2f}) scale({k:.4f})">{colour}</g></svg>\n')


svgs = {
    "mark": mark_svg(colour),
    "mark-paper": mark_svg(colour, PAL["paper"], 0.12),
    "mark-blue": mark_svg(line_only(PAL["line"])),
    "mark-black": mark_svg(line_only("#000000")),
    "mark-white": mark_svg(line_only("#ffffff")),
    "app-icon": icon_svg(),
}
for d in ("svg", "png"):
    os.makedirs(os.path.join(HERE, d), exist_ok=True)
for k, s in svgs.items():
    open(os.path.join(HERE, "svg", f"{k}.svg"), "w").write(s)
for n in SIZES:
    render(svgs["mark"], n).save(os.path.join(HERE, "png", f"mark-{n}.png"))
    render(svgs["app-icon"], n).save(os.path.join(HERE, "png", f"app-icon-{n}.png"))

with tempfile.TemporaryDirectory() as t:
    iset = os.path.join(t, "AppIcon.iconset")
    os.makedirs(iset)
    for n in (16, 32, 128, 256, 512):
        render(svgs["app-icon"], n).save(os.path.join(iset, f"icon_{n}x{n}.png"))
        render(svgs["app-icon"], n * 2).save(os.path.join(iset, f"icon_{n}x{n}@2x.png"))
    subprocess.run(["iconutil", "-c", "icns", iset, "-o", os.path.join(HERE, "AppIcon.icns")], check=True)
# The favicon uses the plain mark on paper: the macOS tile's margin wastes a third of a 16 px icon.
render(svgs["mark-paper"], 256).save(os.path.join(HERE, "favicon.ico"), sizes=[(16, 16), (32, 32), (48, 48)])
json.dump(PAL, open(os.path.join(HERE, "palette.json"), "w"), indent=1)

# Wordmark: "ductelle" in Fraunces 600, a soft serif with broad-pen stress (ductus is the pen's stroke order).
sys.path.insert(0, os.path.join(HERE, "../drawn"))
from kit import text, d_of  # noqa: E402
word = text("ductelle", "Fraunces", 600, 0, 0, 100, anchor="start")
wx0, wy0, wx1, wy1 = word.bounds
wd = d_of(word)
os.makedirs(os.path.join(HERE, "LICENSES"), exist_ok=True)
shutil.copy(os.path.expanduser("~/.cache/make-logo/fonts/fraunces/OFL.txt"), os.path.join(HERE, "LICENSES", "Fraunces-OFL.txt"))


def mark_g(h, x, y, ink):
    """The mark scaled to height h with its top-left at (x, y); one-colour inks use the line drawing."""
    k = h / side
    body = colour if ink == "colour" else line_only(ink)
    return f'<g transform="translate({x:.1f},{y:.1f}) scale({k:.4f}) translate({-(cx - side / 2):.1f},{-(cy - side / 2):.1f})">{body}</g>'


def word_g(cap, x, base, ink):
    k = cap / 100
    return f'<g transform="translate({x - wx0 * k:.1f},{base:.1f}) scale({k:.4f})"><path fill="{ink}" d="{wd}"/></g>'


wordw, wordh = wx1 - wx0, wy1 - wy0
for name, ink in (("blue", PAL["line"]), ("black", "#000000"), ("white", "#ffffff")):
    mk = "colour" if name == "blue" else ink
    m = 10
    open(os.path.join(HERE, "svg", f"wordmark-{name}.svg"), "w").write(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wordw + 2 * m:.1f} {wordh + 2 * m:.1f}">{word_g(100, m, m - wy0, ink)}</svg>\n')
    # Horizontal lockup: the word's ascender height is 30% of the mark, its baseline at 52%, so it centres on the hand.
    H = 240
    k = 0.30 * H / (-wy0)            # ascender (top of d and l) to baseline = 30% of the mark
    base = 0.52 * H
    gap = 0.08 * H
    W = H + gap + wordw * k
    open(os.path.join(HERE, "svg", f"lockup-{name}.svg"), "w").write(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="-12 -12 {W + 24:.1f} {H + 24:.1f}">{mark_g(H, 0, 0, mk)}{word_g(100 * k, H + gap, base, ink)}</svg>\n')
    # Stacked: the word centred under the mark, 85% of its width.
    ks = 0.85 * H / wordw
    Hs = H + 0.10 * H + wordh * ks
    open(os.path.join(HERE, "svg", f"lockup-stacked-{name}.svg"), "w").write(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="-12 -12 {H + 24:.1f} {Hs + 24:.1f}">{mark_g(H, 0, 0, mk)}{word_g(100 * ks, 0.075 * H, H + 0.10 * H - wy0 * ks, ink)}</svg>\n')
for f in ("wordmark-blue", "lockup-blue", "lockup-stacked-blue"):
    render(open(os.path.join(HERE, "svg", f"{f}.svg")).read(), 1200).save(os.path.join(HERE, "png", f"{f}.png"))

os.makedirs(APP, exist_ok=True)
shutil.copy(os.path.join(HERE, "AppIcon.icns"), APP)
shutil.copy(os.path.join(HERE, "png", "app-icon-1024.png"), os.path.join(APP, "app-icon.png"))
render(svgs["mark"], 192).save(os.path.join(APP, "mark.png"))
print("viewBox", vb)
