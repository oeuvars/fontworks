from kit import *
from wreath import laurel
import math

C = 240
head = P(f"M{C-40} 206C{C-58} 236 {C-50} 268 {C-36} 300C{C-28} 322 {C-30} 346 {C-22} 360"
         f"Q{C} 376 {C+22} 360C{C+30} 346 {C+28} 322 {C+36} 300C{C+50} 268 {C+58} 236 {C+40} 206"
         f"Q{C} 190 {C-40} 206Z")
ears = sym(P(f"M{C-40} 222C{C-74} 196 {C-112} 194 {C-128} 204C{C-112} 230 {C-78} 248 {C-44} 246Z"))
ear_in = sym(line(f"M{C-58} 230C{C-80} 220 {C-98} 214 {C-110} 210", 4))
neck = P(f"M{C-34} 296C{C-70} 322 {C-92} 364 {C-100} 410L{C+100} 410C{C+92} 364 {C+70} 322 {C+34} 296Z")
neck = cut(neck, U(*[poly([(C - 100 + 25 * i, 412), (C - 75 + 25 * i, 412), (C - 87.5 + 25 * i, 394)]) for i in range(8)]))
neck = cut(neck, sym(U(*[line(f"M{C-44-15*i} {336+10*i}Q{C-52-15*i} {358+8*i} {C-50-15*i} {384}", 3.5) for i in range(3)])))
stag = U(cut(neck, outline(head, 10)), cut(ears, ear_in), head)
stag = cut(stag, sym(P(f"M{C-38} 256Q{C-27} 246 {C-16} 258Q{C-27} 264 {C-38} 256Z")))
stag = cut(stag, sym(line(f"M{C-14} 222Q{C-8} 260 {C-10} 300", 3.5)))           # brow lines
stag = cut(stag, line(f"M{C-16} 336Q{C} 328 {C+16} 336", 3.2), line(f"M{C} 340L{C} 356", 3))  # nose
stag = cut(stag, sym(line(f"M{C-30} 304Q{C-22} 324 {C-20} 344", 3)))
beam = f"M{C-24} 204C{C-58} 186 {C-92} 166 {C-104} 128C{C-112} 100 {C-106} 78 {C-92} 56"
tines = [f"M{C-46} 196C{C-58} 180 {C-60} 166 {C-54} 150",
         f"M{C-80} 176C{C-94} 158 {C-96} 138 {C-88} 118",
         f"M{C-104} 130C{C-124} 118 {C-136} 100 {C-140} 78",
         f"M{C-100} 160C{C-124} 158 {C-144} 146 {C-156} 126",
         f"M{C-104} 86C{C-118} 76 {C-124} 62 {C-124} 46"]
ant = U(line(beam, 15), *[line(t, 10) for t in tines])
stag = U(stag, sym(ant))
star = poly([(C + 22 * math.cos(math.radians(-90 + 36 * i)) * (1 if i % 2 == 0 else 0.42),
              128 + 22 * math.sin(math.radians(-90 + 36 * i)) * (1 if i % 2 == 0 else 0.42)) for i in range(10)])
stag = U(stag, star)
x0, y0, x1, y1 = stag.bounds
s = 300 / (y1 - y0)
stag = tf(stag, (s, 0, 0, s, C - (x0 + x1) / 2 * s, 258 - (y0 + y1) / 2 * s))

seal = U(ring(C, 240, 226, 9), ring(C, 240, 172, 4))
seal = U(seal, arc_text("FONTWORKS", "Cinzel", 700, C, 240, 186, 32, mid_deg=-90, tracking=12))
seal = U(seal, sym(laurel(C, 240, 199, a0=96, a1=146, n=4, L=24, B=9, stem=4)))
for a in (-158, -22):
    seal = U(seal, circle(C + 199 * math.cos(math.radians(a)), 240 + 199 * math.sin(math.radians(a)), 5.5))
art = U(cut(seal, outline(stag, 14)), stag)
save(art, "stag")
