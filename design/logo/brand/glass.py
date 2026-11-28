"""Builds Ductelle.icon, the Liquid Glass app icon for Icon Composer, from ../fist-colour/template.svg.

    python -I glass.py

The drawing is split into four layers on the 1024 px icon canvas, in two glass groups:
back (the hand and the pink cuff) and front (the blue line work and the nib), so the glass
gives the line a raised, refracting edge over the filled hand.
"""
import json, os, re, shutil

HERE = os.path.dirname(os.path.abspath(__file__))
ICON = os.path.join(HERE, "Ductelle.icon")
PAL = json.load(open(os.path.join(HERE, "palette.json")))

tpl = open(os.path.join(HERE, "../fist-colour/template.svg")).read()
outer = re.search(r'<g transform="translate\(99\.2,93\.3\) scale\(0\.3340\)">', tpl).group(0)
groups = re.findall(r'(<g [^>]*fill="\{(\w+)\}"[^>]*>.*?</g>)', tpl, flags=re.S)
# The drawing's box on the template's 1000 px canvas (measured by brand.py), centred and scaled to 82% of the icon.
cx, cy, side = 500.0, 509.0, 766.0
k = 1024 * 0.82 / side


def layer(keys, colour):
    body = "".join(g for g, key in groups if key in keys).replace("{" + keys[0] + "}", colour)
    for key in keys:
        body = body.replace("{" + key + "}", colour)
    return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">'
            f'<g transform="translate({512 - cx * k:.2f},{512 - cy * k:.2f}) scale({k:.5f})">{outer}{body}</g></g></svg>\n')


def screen(h, a):
    """Ink h printed as an a-coverage screen on the paper, the way the nib's blue is made."""
    c, p = [int(h[i:i + 2], 16) for i in (1, 3, 5)], [int(PAL["paper"][i:i + 2], 16) for i in (1, 3, 5)]
    return "#" + "".join(f"{round(p[i] + (c[i] - p[i]) * a):02x}" for i in range(3))


def srgb(h):
    r, g, b = (int(h[i:i + 2], 16) / 255 for i in (1, 3, 5))
    return f"srgb:{r:.5f},{g:.5f},{b:.5f},1.00000"


if os.path.exists(ICON):
    shutil.rmtree(ICON)
os.makedirs(os.path.join(ICON, "Assets"))
assets = {"hand.svg": (["hand"], PAL["hand"]), "cuff.svg": (["cuff"], PAL["cuff"]),
          "nib.svg": (["nib"], PAL["nib"]), "line.svg": (["line"], PAL["line"])}
for name, (keys, colour) in assets.items():
    open(os.path.join(ICON, "Assets", name), "w").write(layer(keys, colour))

lay = lambda n: {"image-name": n, "name": n[:-4], "glass": True}
doc = {
    # The background is the blue at a 15% screen, so the paper-white hand stands off it; still two inks.
    "fill": {"automatic-gradient": srgb(screen(PAL["line"], 0.15))},
    "groups": [   # first group is frontmost
        {"name": "front", "layers": [lay("line.svg"), lay("nib.svg")],
         "shadow": {"kind": "neutral", "opacity": 0.5}, "translucency": {"enabled": False, "value": 0.0},
         "specular": True, "lighting": "individual"},
        {"name": "back", "layers": [lay("cuff.svg"), lay("hand.svg")],
         "shadow": {"kind": "layer-color", "opacity": 0.4}, "translucency": {"enabled": True, "value": 0.1},
         "specular": True, "blur-material": 0.4, "lighting": "combined"},
    ],
    "supported-platforms": {"squares": ["macOS"]},
}
json.dump(doc, open(os.path.join(ICON, "icon.json"), "w"), indent=2)
print(ICON)

# Previews from Apple's own renderer, and the compiled icon a bundled .app carries (Assets.car with
# CFBundleIconName "Ductelle", plus a flat Ductelle.icns for macOS before 26).
import subprocess, tempfile
from PIL import Image

IC = "/Applications/Xcode.app/Contents/Applications/Icon Composer.app/Contents/Executables/ictool"
RENDITIONS = ("Default", "Dark", "ClearLight", "ClearDark", "TintedLight", "TintedDark")
os.makedirs(os.path.join(HERE, "png"), exist_ok=True)
tiles = []
for r in RENDITIONS:
    out = os.path.join(HERE, "png", f"glass-{r.lower()}.png")
    subprocess.run([IC, ICON, "--export-image", "--output-file", out, "--platform", "macOS", "--rendition", r,
                    "--width", "512", "--height", "512", "--scale", "2"], check=True, capture_output=True)
    tiles.append(Image.open(out).convert("RGBA"))
sheet = Image.new("RGB", (len(tiles) * 420, 420))
for i, im in enumerate(tiles):
    t = Image.new("RGBA", (420, 420), "#e9e9ec" if i % 2 == 0 else "#1e1e22")
    t.alpha_composite(im.resize((400, 400), Image.LANCZOS), (10, 10))
    sheet.paste(t.convert("RGB"), (i * 420, 0))
sheet.save(os.path.join(HERE, "glass-sheet.png"))

APP_GLASS = os.path.normpath(os.path.join(HERE, "../../../rust/crates/fontworks-app/assets/icon/glass"))
with tempfile.TemporaryDirectory() as t:
    subprocess.run(["xcrun", "actool", ICON, "--compile", t, "--platform", "macosx", "--minimum-deployment-target", "26.0",
                    "--app-icon", "Ductelle", "--output-partial-info-plist", os.path.join(t, "partial.plist")],
                   check=True, capture_output=True)
    os.makedirs(APP_GLASS, exist_ok=True)
    for f in ("Assets.car", "Ductelle.icns"):
        shutil.copy(os.path.join(t, f), APP_GLASS)
