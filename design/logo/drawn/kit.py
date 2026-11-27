"""Drawing kit for the hand-drawn heraldic marks. Work on a 480 x 480 canvas (y down); save() scales to the 48 grid
the logo builder reads as a `trace` file, and writes a PNG preview."""
from __future__ import annotations

import math
import os
import sys

import pathops
import resvg_py
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.svgLib.path import parse_path

sys.path.insert(0, os.path.expanduser("~/.claude/skills/make-logo/scripts"))
import fonts as F  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.expanduser("~/.cache/make-logo/fonts")
CAP, ROUND, SQUARE = pathops.LineCap.BUTT_CAP, pathops.LineCap.ROUND_CAP, pathops.LineCap.SQUARE_CAP
MITER, RJOIN = pathops.LineJoin.MITER_JOIN, pathops.LineJoin.ROUND_JOIN


def P(d: str) -> pathops.Path:
    p = pathops.Path()
    parse_path(d, p.getPen())
    return p


def tf(p: pathops.Path, m) -> pathops.Path:
    out = pathops.Path()
    p.draw(TransformPen(out.getPen(), m))
    return out


def mirror(p: pathops.Path, cx: float = 240) -> pathops.Path:
    return tf(p, (-1, 0, 0, 1, 2 * cx, 0))


def sym(p: pathops.Path, cx: float = 240) -> pathops.Path:
    return U(p, mirror(p, cx))


def rot(p: pathops.Path, deg: float, cx: float, cy: float) -> pathops.Path:
    a = math.radians(deg)
    c, s = math.cos(a), math.sin(a)
    return tf(p, (c, s, -s, c, cx - c * cx + s * cy, cy - s * cx - c * cy))


def move(p, dx, dy, sc=1.0):
    return tf(p, (sc, 0, 0, sc, dx, dy))


def U(*ps) -> pathops.Path:
    acc = pathops.Path()
    for p in ps:
        p.convertConicsToQuads()
        acc = pathops.op(acc, p, pathops.PathOp.UNION)
    return acc


def cut(a, *bs) -> pathops.Path:
    for b in bs:
        a = pathops.op(a, b, pathops.PathOp.DIFFERENCE)
    return a


def keep(a, b) -> pathops.Path:
    return pathops.op(a, b, pathops.PathOp.INTERSECTION)


def circle(cx, cy, r) -> pathops.Path:
    k = 0.5522847498 * r
    return P(f"M{cx + r} {cy}C{cx + r} {cy + k} {cx + k} {cy + r} {cx} {cy + r}C{cx - k} {cy + r} {cx - r} {cy + k} {cx - r} {cy}"
             f"C{cx - r} {cy - k} {cx - k} {cy - r} {cx} {cy - r}C{cx + k} {cy - r} {cx + r} {cy - k} {cx + r} {cy}Z")


def ring(cx, cy, r, w):
    return cut(circle(cx, cy, r + w / 2), circle(cx, cy, r - w / 2))


def ellipse(cx, cy, rx, ry, deg=0):
    return rot(tf(circle(0, 0, 1), (rx, 0, 0, ry, cx, cy)), deg, cx, cy)


def poly(pts) -> pathops.Path:
    return P("M" + "L".join(f"{x} {y}" for x, y in pts) + "Z")


def rect(x, y, w, h):
    return poly([(x, y), (x + w, y), (x + w, y + h), (x, y + h)])


def line(d: str, w: float, cap=ROUND, join=RJOIN) -> pathops.Path:
    """An open path stroked to an outline."""
    p = P(d) if isinstance(d, str) else d
    p.stroke(w, cap, join, 4)
    p.convertConicsToQuads()
    return U(p)


def leaf(x0, y0, x1, y1, bulge):
    """A pointed leaf from (x0, y0) to (x1, y1), `bulge` wide at the middle."""
    mx, my = (x0 + x1) / 2, (y0 + y1) / 2
    dx, dy = x1 - x0, y1 - y0
    n = math.hypot(dx, dy)
    nx, ny = -dy / n * bulge, dx / n * bulge
    return P(f"M{x0} {y0}Q{mx + nx} {my + ny} {x1} {y1}Q{mx - nx} {my - ny} {x0} {y0}Z")


def text(s, family, weight, x, y, cap, tracking=0, anchor="middle"):
    info = F.fetch(family, FONTS)
    t = F.set_text(F.load(info, weight), s, tracking)
    raw = pathops.Path()
    t["pen"].replay(TransformPen(raw.getPen(), (1, 0, 0, -1, 0, 0)))
    raw = U(raw)
    sc = cap / t["cap"]
    x0, _, x1, _ = raw.bounds
    w = (x1 - x0) * sc
    ox = {"middle": x - w / 2, "start": x, "end": x - w}[anchor] - x0 * sc
    return tf(raw, (sc, 0, 0, sc, ox, y))


def arc_text(s, family, weight, cx, cy, r, cap, mid_deg=-90, tracking=0, inside=False):
    """Letters set on a circle of radius r (their baseline), centred on angle mid_deg (y down, -90 is the top)."""
    info = F.fetch(family, FONTS)
    font = F.load(info, weight)
    scale_src = F.set_text(font, "H", 0)["cap"]
    sc = cap / scale_src
    widths = []
    glyphs = []
    for ch in s:
        t = F.set_text(font, ch, 0)
        g = pathops.Path()
        t["pen"].replay(TransformPen(g.getPen(), (sc, 0, 0, -sc, 0, 0)))
        g = U(g)
        adv = t.get("advance", None)
        b = g.bounds
        w = (b[2] - b[0]) if ch != " " else cap * 0.45
        glyphs.append((g, b))
        widths.append(w + tracking)
    total = sum(widths) - tracking
    ang = math.radians(mid_deg) - (total / 2) / r * (-1 if inside else 1)
    out = pathops.Path()
    for (g, b), w in zip(glyphs, widths):
        gw = w - tracking
        half = (gw / 2) / r * (-1 if inside else 1)
        a = ang + half
        # Centre the glyph on x=0 with its baseline at y=0, then turn it to the tangent.
        if g.bounds != (0, 0, 0, 0):
            gc = tf(g, (1, 0, 0, 1, -(b[0] + b[2]) / 2, 0))
            if inside:
                gc = tf(gc, (1, 0, 0, 1, 0, 0))
                gc = tf(gc, (-1, 0, 0, -1, 0, 0))  # upside down, read from outside at the bottom
                gc = tf(gc, (1, 0, 0, 1, 0, -cap))
            rot_deg = math.degrees(a) + 90
            c, s_ = math.cos(math.radians(rot_deg)), math.sin(math.radians(rot_deg))
            px, py = cx + r * math.cos(a), cy + r * math.sin(a)
            out = U(out, tf(gc, (c, s_, -s_, c, px, py)))
        ang += w / r * (-1 if inside else 1)
    return out


def d_of(p, scale=1.0):
    p = tf(p, (scale, 0, 0, scale, 0, 0))
    pen = SVGPathPen(None, ntos=lambda v: f"{v:.2f}".rstrip("0").rstrip("."))
    p.draw(pen)
    return pen.getCommands()


def save(p: pathops.Path, name: str):
    """Write <name>.svg on the 48 grid (the builder's trace format) and <name>.png at 800 px, the art fitted to
    the box with a small margin."""
    p = pathops.simplify(p)
    x0, y0, x1, y1 = p.bounds
    sc = 464 / max(x1 - x0, y1 - y0)
    p = tf(p, (sc, 0, 0, sc, 240 - (x0 + x1) / 2 * sc, 240 - (y0 + y1) / 2 * sc))
    d48 = d_of(p, 0.1)
    open(os.path.join(HERE, f"{name}.svg"), "w").write(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><path d="{d48}"/></svg>\n')
    prev = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 480" width="800" height="800">'
            f'<rect width="480" height="480" fill="#f3efe4"/><path fill="#1c1c1c" d="{d_of(p)}"/></svg>')
    big = bytes(resvg_py.svg_to_bytes(svg_string=prev))
    # beside it, the mark at 32 and 16 px blown up with hard pixels, to judge it at favicon size
    import io
    from PIL import Image
    sheet = Image.new("RGB", (1300, 800), "#f3efe4")
    sheet.paste(Image.open(io.BytesIO(big)).convert("RGB"), (0, 0))
    for i, px in enumerate((32, 16)):
        small = prev.replace('width="800" height="800"', f'width="{px}" height="{px}"')
        im = Image.open(io.BytesIO(bytes(resvg_py.svg_to_bytes(svg_string=small)))).convert("RGB")
        sheet.paste(im.resize((px * (14 if px == 16 else 7),) * 2, Image.NEAREST), (820, 20 + i * 400))
    sheet.save(f"/tmp/drawn-{name}.png")
    print(name, [round(v) for v in p.bounds])


def outline(p, w):
    """The shape grown by w/2 on every side (for cutting a clear gap around it)."""
    q = pathops.Path()
    p.draw(q.getPen())
    q.stroke(w, ROUND, RJOIN, 4)
    q.convertConicsToQuads()
    return U(q, p)


def bez(p0, p1, p2, p3, t):
    u = 1 - t
    return (u**3 * p0[0] + 3 * u * u * t * p1[0] + 3 * u * t * t * p2[0] + t**3 * p3[0],
            u**3 * p0[1] + 3 * u * u * t * p1[1] + 3 * u * t * t * p2[1] + t**3 * p3[1])


def taper(segs, wfun, n=80):
    """A filled stroke along a chain of cubic segments [(p0, p1, p2, p3), ...] whose width at arc fraction
    s in [0, 1] is wfun(s): for swelling necks, tapering tails and calligraphic strokes."""
    pts = []
    for k, sg in enumerate(segs):
        for i in range(n + (1 if k == len(segs) - 1 else 0)):
            pts.append(bez(*sg, i / n))
    L = [0.0]
    for a, b in zip(pts, pts[1:]):
        L.append(L[-1] + math.hypot(b[0] - a[0], b[1] - a[1]))
    left, right = [], []
    for i, (x, y) in enumerate(pts):
        a, b = pts[max(i - 1, 0)], pts[min(i + 1, len(pts) - 1)]
        dx, dy = b[0] - a[0], b[1] - a[1]
        m = math.hypot(dx, dy) or 1
        nx, ny = -dy / m, dx / m
        w = wfun(L[i] / L[-1]) / 2
        left.append((x + nx * w, y + ny * w))
        right.append((x - nx * w, y - ny * w))
    return poly(left + right[::-1])
