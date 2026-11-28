import re, sys, io, json, os
import resvg_py
from PIL import Image, ImageDraw, ImageFont
SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "template.svg")
OUT = os.path.dirname(SRC)
# fill order in the template: bg, hand, cuff, line, nib
PALS = json.load(open(sys.argv[1]))
tpl = open(SRC).read()
fills = re.findall(r'fill="#[0-9a-f]{6}"', tpl)
assert len(fills) == 5
def lin(c):
    c = c / 255
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
def rgb(h): return [int(h[i:i+2], 16) for i in (1, 3, 5)]
def lum(h):
    r, g, b = map(lin, rgb(h)); return 0.2126*r + 0.7152*g + 0.0722*b
def cr(a, b):
    la, lb = sorted((lum(a), lum(b)), reverse=True); return (la + .05) / (lb + .05)
def lab(h):
    r, g, b = map(lin, rgb(h))
    x = (0.4124*r+0.3576*g+0.1805*b)/0.95047; y = 0.2126*r+0.7152*g+0.0722*b; z = (0.0193*r+0.1192*g+0.9505*b)/1.08883
    f = lambda t: t ** (1/3) if t > 0.008856 else 7.787*t + 16/116
    return 116*f(y)-16, 500*(f(x)-f(y)), 200*(f(y)-f(z))
def de(a, b): return sum((p-q)**2 for p, q in zip(lab(a), lab(b))) ** .5
tiles = []
for p in PALS:
    s = tpl
    parts = s.split('fill="#')
    cols = [p["bg"], p["hand"], p["cuff"], p["line"], p["nib"]]
    s = parts[0] + "".join('fill="' + c + q[6:] for c, q in zip(cols, parts[1:]))
    open(f"{OUT}/fist-{p['key']}.svg", "w").write(s)
    png = bytes(resvg_py.svg_to_bytes(svg_string=s))
    Image.open(io.BytesIO(png)).save(f"{OUT}/fist-{p['key']}.png")
    small = s.replace('width="1000" height="1000"', 'width="32" height="32"', 1)
    sm = Image.open(io.BytesIO(bytes(resvg_py.svg_to_bytes(svg_string=small)))).convert("RGB")
    m = dict(line_bg=round(cr(p["line"], p["bg"]), 1), nib_cuff_dE=round(de(p["nib"], p["cuff"])),
             nib_hand_dE=round(de(p["nib"], p["hand"])), hand_bg_dE=round(de(p["hand"], p["bg"])))
    print(p["key"], m)
    tiles.append((p, Image.open(io.BytesIO(png)).convert("RGB"), sm, m))
W = 560
COLS = 4
H = W + 150
sheet = Image.new("RGB", (W * COLS, H * ((len(tiles) + COLS - 1) // COLS)), "#ffffff")
d = ImageDraw.Draw(sheet)
fnt = ImageFont.truetype("/System/Library/Fonts/Helvetica.ttc", 22)
sml = ImageFont.truetype("/System/Library/Fonts/Helvetica.ttc", 15)
for n, (p, big, sm, m) in enumerate(tiles):
    i, oy = n % COLS, (n // COLS) * H
    sheet.paste(big.resize((W, W), Image.LANCZOS), (i * W, oy))
    sheet.paste(sm.resize((96, 96), Image.NEAREST), (i * W + W - 110, oy + W - 110))
    d.text((i * W + 20, oy + W + 14), p["name"], fill="#111", font=fnt)
    for j, k in enumerate(("bg", "hand", "cuff", "line", "nib")):
        d.rectangle([i * W + 20 + j * 104, oy + W + 50, i * W + 114 + j * 104, oy + W + 90], fill=p[k], outline="#999")
        d.text((i * W + 20 + j * 104, oy + W + 96), f"{k} {p[k]}", fill="#444", font=sml)
    d.text((i * W + 20, oy + W + 120), f"line/bg {m['line_bg']}:1   nib vs cuff dE {m['nib_cuff_dE']}", fill="#444", font=sml)
sheet.save(f"{OUT}/fist-colour-sheet.png")
