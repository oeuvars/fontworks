"""Draws the nib in the hand's woodcut manner: an outline with varying width, curved shoulders, the slit and
breather hole as drawn marks. Writes nib-fill.svg and nib-line.svg on the 2400 px canvas of the traced layers."""
import math, os, random
import pathops

HERE = os.path.dirname(os.path.abspath(__file__))
random.seed(7)


def bez(p, t):
    u = 1 - t
    return tuple(u**3 * p[0][i] + 3 * u * u * t * p[1][i] + 3 * u * t * t * p[2][i] + t**3 * p[3][i] for i in (0, 1))


def wob():
    """A slow hand tremor: a sum of two sines with random phase."""
    a, b = random.uniform(0, 6.3), random.uniform(0, 6.3)
    return lambda s: math.sin(s * 9 + a) * 0.6 + math.sin(s * 23 + b) * 0.4


def poly(pts):
    p = pathops.Path()
    pen = p.getPen()
    pen.moveTo(pts[0])
    for q in pts[1:]:
        pen.lineTo(q)
    pen.closePath()
    return p


def stroke(ctrl, wfun, n=120):
    """A filled stroke along one cubic whose width at s in [0, 1] is wfun(s), with a little tremor."""
    w_ = wob()
    pts = [bez(ctrl, i / n) for i in range(n + 1)]
    left, right = [], []
    for i, (x, y) in enumerate(pts):
        a, b = pts[max(i - 1, 0)], pts[min(i + 1, n)]
        dx, dy = b[0] - a[0], b[1] - a[1]
        m = math.hypot(dx, dy) or 1
        nx, ny = -dy / m, dx / m
        h = max(0.5, wfun(i / n) + w_(i / n) * 1.6) / 2
        left.append((x + nx * h, y + ny * h))
        right.append((x - nx * h, y - ny * h))
    return poly(left + right[::-1])


def disc(cx, cy, r, n=48):
    return poly([(cx + r * math.cos(2 * math.pi * k / n), cy + r * math.sin(2 * math.pi * k / n)) for k in range(n)])


def U(*ps):
    acc = pathops.Path()
    for p in ps:
        acc = pathops.op(acc, p, pathops.PathOp.UNION)
    return acc


TIP = (1454, 2382)
L = [(1358, 2094), (1350, 2172), (1384, 2292), TIP]   # left side, shoulder swelling out then in to the tip
R = [(1552, 2094), (1559, 2178), (1522, 2294), TIP]   # right side, drawn a little differently, as by hand
side = lambda s: 23 - 8 * s**1.6                        # full weight at the grip, thinning to the point

line = U(
    stroke(L, side), stroke(R, side),
    stroke([(1352, 2098), (1410, 2108), (1500, 2106), (1558, 2097)], lambda s: 19 + 3 * math.sin(math.pi * s)),
    stroke([(1454, 2372), (1454, 2330), (1453, 2290), (1453, 2252)], lambda s: 5 + 8 * s),   # slit, opening up
    disc(1453, 2238, 17),                                                                  # breather hole
    disc(*TIP, 9),
)
fill = poly([bez(L, i / 80) for i in range(81)] + [bez(R, 1 - i / 80) for i in range(81)])
fill = pathops.op(fill, poly([(1340, 2080), (1570, 2080), (1570, 2400), (1340, 2400)]), pathops.PathOp.INTERSECTION)


def d(p):
    from fontTools.pens.svgPathPen import SVGPathPen
    pen = SVGPathPen(None, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
    pathops.simplify(p).draw(pen)
    return pen.getCommands()


for name, p in (("nib-fill", fill), ("nib-line", line)):
    open(os.path.join(HERE, f"{name}.svg"), "w").write(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2400 2400"><path d="{d(p)}"/></svg>\n')
print("ok")
