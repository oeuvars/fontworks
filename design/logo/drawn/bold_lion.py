from kit import *
import math

def flames(cx, cy, rx, ry, a0, a1, n, reach=1.32, sweep=16):
    """A shaggy outline: valleys on an ellipse, flame tips past it swept by `sweep` degrees (y down)."""
    pts = []
    for i in range(n + 1):
        a = math.radians(a0 + (a1 - a0) * i / n)
        pts.append((cx + rx * math.cos(a), cy + ry * math.sin(a)))
    d = f"M{cx} {cy}L{pts[0][0]} {pts[0][1]}"
    for i in range(n):
        am = math.radians(a0 + (a1 - a0) * (i + 0.5) / n + sweep)
        tx, ty = cx + rx * reach * math.cos(am), cy + ry * reach * math.sin(am)
        x1, y1 = pts[i + 1]
        d += f"Q{(pts[i][0] + tx) / 2 + (ty - pts[i][1]) * 0.15} {(pts[i][1] + ty) / 2 - (tx - pts[i][0]) * 0.15} {tx} {ty}"
        d += f"Q{(tx + x1) / 2} {(ty + y1) / 2} {x1} {y1}"
    return P(d + "Z")

body = P("M170 220C220 204 300 204 372 212C410 216 428 244 424 276C420 304 404 320 380 326"
         "C340 330 300 320 260 320C220 320 196 328 170 322Z")
legs = U(P("M168 290L212 290L208 400Q210 414 196 418L150 418Q148 404 164 398Z"),
         P("M222 300L256 300L252 404L218 404Z"),
         P("M344 262C380 266 404 294 396 332L380 400Q384 418 366 418L322 418Q320 404 340 398L348 334Z"),
         P("M298 304L330 304L324 404L292 404Z"))
tail = U(line("M418 252C458 240 466 194 448 150", 22), leaf(450, 160, 432, 104, 32))
mane = flames(180, 206, 94, 106, -125, 110, 9, reach=1.3, sweep=14)
face = P("M152 138C128 128 98 132 80 148C70 156 66 166 60 174L34 192Q26 198 28 210L30 220Q34 228 44 228"
         "L52 232Q52 244 64 248L84 252C106 262 134 262 154 248C172 218 174 164 152 138Z")
lion = U(body, legs, tail, mane)
lion = U(cut(lion, outline(face, 20)), face)
lion = cut(lion, ellipse(98, 166, 15, 10, -10))
crown = P("M86 112L86 66L110 88L128 50L146 88L170 66L170 112Z")
lion = U(cut(lion, outline(crown, 22)), crown)
save(lion, "bold_lion")
