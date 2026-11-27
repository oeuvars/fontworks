from kit import *
from wreath import crown
import math

body = P("M148 318C150 292 196 284 250 292C300 298 350 288 384 252C394 292 372 340 318 356C270 370 210 370 176 356C158 348 148 334 148 318Z")
neck = line("M206 300C166 286 150 242 166 204C180 170 196 140 184 112", 26)
head = U(ellipse(174, 104, 26, 18, -12), P("M156 96C144 100 132 110 124 124C138 124 150 120 160 116Z"))
knob = circle(156, 96, 8)
swan = U(body, neck, head, knob)
swan = cut(swan, circle(172, 98, 4.2), line("M130 120L152 112", 2.6))
# raised wing: a fan of primaries over a row of coverts
import math
def feathers(cx, cy, a0, a1, n, L0, L1, B):
    out = pathops.Path()
    for i in range(n):
        a = math.radians(a0 + (a1 - a0) * i / (n - 1))
        L = L0 + (L1 - L0) * math.sin(math.pi * i / (n - 1)) if n > 1 else L0
        x1, y1 = cx + L * math.cos(a), cy + L * math.sin(a)
        f = leaf(cx, cy, x1, y1, B)
        f = cut(f, line(f"M{cx + 0.35 * L * math.cos(a)} {cy + 0.35 * L * math.sin(a)}L{cx + 0.85 * L * math.cos(a)} {cy + 0.85 * L * math.sin(a)}", 2.4))
        out = U(cut(out, outline(f, 5)), f)
    return out
prim = feathers(252, 304, -132, -16, 8, 140, 168, 34)
cov = feathers(252, 304, -124, -26, 6, 84, 96, 34)
wing = U(cut(prim, outline(cov, 6)), cov)
swan = U(cut(swan, outline(wing, 10)), wing)
# a crown gorged round the neck
collar = rot(crown(176, 238, 58, 40, jewels=False), -14, 176, 226)
swan = U(cut(swan, outline(collar, 6)), collar)
water = U(*[line(f"M{110 + dx} {y}q20 -10 40 0t40 0t40 0t40 0t40 0t40 0", 6) for dx, y in ((10, 384), (40, 408), (70, 432))])
water = cut(water, rect(0, 0, 480, 0))
art = U(swan, keep(water, rect(100, 370, 300, 80)))
# heater shield border
shield = P("M60 30L420 30L420 220C420 330 340 420 240 462C140 420 60 330 60 220Z")
inner = P("M74 44L406 44L406 220C406 320 332 404 240 446C148 404 74 320 74 220Z")
x0, y0, x1, y1 = art.bounds
s = 300 / max(x1 - x0, y1 - y0)
art = tf(art, (s, 0, 0, s, 240 - (x0 + x1) / 2 * s, 232 - (y0 + y1) / 2 * s))
art = U(cut(shield, inner), keep(art, inner))
save(art, "swan")
