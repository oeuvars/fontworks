"""Lion parts shared by the walking lion and the library lion."""
from kit import *
import math

def flames(cx, cy, rx, ry, a0, a1, n, reach=1.32, sweep=16):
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

FACE = P("M152 138C128 128 98 132 80 148C70 156 66 166 60 174L34 192Q26 198 28 210L30 220Q34 228 44 228"
         "L52 232Q52 244 64 248L84 252C106 262 134 262 154 248C172 218 174 164 152 138Z")
