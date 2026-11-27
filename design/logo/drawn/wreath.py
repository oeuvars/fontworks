"""Shared ornaments: laurel wreath and a crown."""
import math
from kit import *


def laurel(cx, cy, R, a0=100, a1=238, n=11, L=40, B=11, stem=6):
    """The left branch; mirror it for the right. Angles in degrees, y down (90 = bottom, 180 = left)."""
    pts = []
    stem_d = []
    for i in range(41):
        a = math.radians(a0 + (a1 - a0) * i / 40)
        stem_d.append((cx + R * math.cos(a), cy + R * math.sin(a)))
    out = line("M" + "L".join(f"{x} {y}" for x, y in stem_d), stem)
    for i in range(n):
        a = math.radians(a0 + 6 + (a1 - a0 - 10) * i / (n - 1))
        px, py = cx + R * math.cos(a), cy + R * math.sin(a)
        tx, ty = -math.sin(a), math.cos(a)  # tangent, up the branch
        for side in (1, -1):
            tilt = math.radians(38 * side)
            dx = tx * math.cos(tilt) - ty * math.sin(tilt)
            dy = tx * math.sin(tilt) + ty * math.cos(tilt)
            l = L * (0.75 + 0.25 * math.sin(math.pi * i / (n - 1)))
            lf = leaf(px, py, px + dx * l, py + dy * l, B * l / L)
            vein = line(f"M{px + dx * l * 0.18} {py + dy * l * 0.18}L{px + dx * l * 0.8} {py + dy * l * 0.8}", 1.8)
            out = U(out, cut(lf, vein))
    # the top berry-bud
    a = math.radians(a1)
    out = U(out, leaf(cx + R * math.cos(a), cy + R * math.sin(a),
                      cx + R * math.cos(a) + (-math.sin(a)) * L * 0.9, cy + R * math.sin(a) + math.cos(a) * L * 0.9, B * 0.8))
    return out


def crown(cx, base, w, h, jewels=True):
    """A five-point royal crown standing on y=base, w wide, h tall."""
    x0, x1 = cx - w / 2, cx + w / 2
    band_h = h * 0.22
    band = P(f"M{x0} {base}L{x1} {base}L{x1} {base - band_h}L{x0} {base - band_h}Z")
    top = base - band_h
    pk = h - band_h
    body = P(f"M{x0} {top}L{x0 - w*0.04} {top - pk*0.72}"
             f"Q{x0 + w*0.12} {top - pk*0.38} {cx - w*0.25} {top - pk*0.62}"
             f"Q{cx - w*0.16} {top - pk*0.30} {cx} {top - pk*0.88}"
             f"Q{cx + w*0.16} {top - pk*0.30} {cx + w*0.25} {top - pk*0.62}"
             f"Q{x1 - w*0.12} {top - pk*0.38} {x1 + w*0.04} {top - pk*0.72}"
             f"L{x1} {top}Z")
    r = w * 0.045
    orbs = U(circle(x0 - w*0.04, top - pk*0.72 - r*0.8, r), circle(x1 + w*0.04, top - pk*0.72 - r*0.8, r),
             circle(cx - w*0.25, top - pk*0.62 - r*0.8, r), circle(cx + w*0.25, top - pk*0.62 - r*0.8, r))
    # a cross on the centre point
    cr = U(rect(cx - r*0.55, top - pk - r*2.2, r*1.1, r*3.2), rect(cx - r*1.4, top - pk - r*1.4, r*2.8, r*1.0))
    out = U(band, body, orbs, cr)
    gap = line(f"M{x0 + 2} {top - 2.5}L{x1 - 2} {top - 2.5}", 3, CAP)
    out = cut(out, gap)
    if jewels:
        jw = band_h * 0.28
        js = U(*[ellipse(cx + w * f, base - band_h / 2, jw * (1.4 if f == 0 else 1), jw) for f in (-0.33, -0.165, 0, 0.165, 0.33)])
        out = cut(out, js)
        # pearls along the arches
        out = cut(out, circle(cx, top - pk*0.45, w*0.035), circle(cx - w*0.25, top - pk*0.3, w*0.028), circle(cx + w*0.25, top - pk*0.3, w*0.028))
    return out


def ribbon(cx, y, w, h, words=None, family="Cinzel", weight=700):
    """A banner with folded tails, centred on cx, its top edge at y, optional lettering cut out."""
    sag = h * 0.45
    x0, x1 = cx - w / 2, cx + w / 2
    main = P(f"M{x0} {y}Q{cx} {y + sag} {x1} {y}L{x1} {y + h}Q{cx} {y + h + sag} {x0} {y + h}Z")
    tl = P(f"M{x0 + 6} {y + h*0.35}L{x0 - h*1.05} {y + h*0.15}L{x0 - h*0.6} {y + h*0.75}L{x0 - h*1.05} {y + h*1.35}L{x0 + 6} {y + h*1.25}Z")
    out = U(main, tl, mirror(tl, cx))
    fold = line(f"M{x0 + 1} {y + 3}L{x0 + 1} {y + h - 3}", 3.5, CAP)
    out = cut(out, fold, mirror(fold, cx))
    if words:
        cap = h * 0.45
        t = text(words, family, weight, cx, 0, cap, tracking=60)
        if t.bounds[2] - t.bounds[0] > w * 0.68:
            cap *= w * 0.68 / (t.bounds[2] - t.bounds[0])
        t = text(words, family, weight, cx, y + h * 0.5 + sag * 0.5 + cap / 2, cap, tracking=60)
        out = cut(out, t)
    return out
