from kit import *
from wreath import crown
import math

C = 240
body = P(f"M{C} 128C{C+30} 128 {C+50} 116 {C+70} 84C{C+78} 108 {C+90} 132 {C+98} 160"
         f"C{C+122} 220 {C+118} 300 {C+84} 350C{C+60} 382 {C-60} 382 {C-84} 350"
         f"C{C-118} 300 {C-122} 220 {C-98} 160C{C-90} 132 {C-78} 108 {C-70} 84C{C-50} 116 {C-30} 128 {C} 128Z")
tuft_split = sym(line(f"M{C-74} 100L{C-62} 128", 3))
disc = sym(circle(C - 40, 196, 44))
eyes_white = sym(circle(C - 40, 196, 31))
pupils = sym(circle(C - 38, 198, 13))
glints = sym(circle(C - 34, 193, 4))
owl = cut(body, outline(disc, 7), tuft_split)
owl = U(owl, cut(disc, eyes_white), cut(pupils, glints))
ticks = U(*[rot(line(f"M{C-40} {196-37}L{C-40} {196-44}", 3), a, C - 40, 196) for a in range(-160, 161, 16)])
owl = cut(owl, sym(ticks))
# stern brows sweeping up to the tufts
brow = sym(P(f"M{C-6} 158C{C-30} 140 {C-60} 136 {C-92} 150C{C-62} 146 {C-34} 152 {C-6} 170Z"))
owl = U(cut(owl, outline(brow, 6)), brow)
beak = P(f"M{C-11} 226Q{C} 220 {C+11} 226L{C} 260Z")
owl = U(cut(owl, outline(beak, 8)), beak)
sc = []
for row, y in enumerate(range(266, 352, 17)):
    off = 9 if row % 2 else 0
    for x in range(C - 72 + off, C + 73, 18):
        sc.append(line(f"M{x-6.5} {y}Q{x} {y+9} {x+6.5} {y}", 2.8, ROUND))
owl = cut(owl, keep(U(*sc), ellipse(C, 305, 60, 50)))
owl = cut(owl, sym(line(f"M{C-96} 196C{C-118} 246 {C-116} 300 {C-90} 352", 4)))
owl = cut(owl, sym(U(*[line(f"M{C-108} {y}L{C-92} {y+26}", 3) for y in (240, 264, 288, 312)])))
# perch: a quill laid flat, nib to the right
quill = U(P(f"M{C-170} 392C{C-120} 366 {C+20} 372 {C+120} 386L{C+120} 398C{C+20} 412 {C-120} 418 {C-170} 392Z"),
          P(f"M{C+116} 380L{C+150} 380C{C+170} 384 {C+190} 388 {C+204} 392C{C+190} 396 {C+170} 400 {C+150} 404L{C+116} 404Z"))
quill = cut(quill, line(f"M{C-160} 392L{C+140} 392", 2.6), line(f"M{C+164} 392L{C+204} 392", 2.6), circle(C + 160, 392, 4.5), line(f"M{C+124} 380L{C+124} 404", 3, CAP))
barbs = U(*[line(f"M{x} 392L{x-22} {y}", 3) for x in range(C - 150, C + 10, 12) for y in (378, 406)])
quill = cut(quill, keep(barbs, rect(C - 170, 370, 170, 40)))
claws = sym(U(*[line(f"M{C-40+dx} 362Q{C-40+dx+2} 382 {C-40+dx+6} 392", 7, ROUND) for dx in (-14, 0, 14)]))
owl = U(cut(owl, outline(quill, 8)), cut(claws, quill), quill)
# beaded double ring frame, broken by the crown at the top
frame = U(ring(C, 250, 214, 9), ring(C, 250, 186, 4))
beads = U(*[circle(C + 200 * math.cos(math.radians(a)), 250 + 200 * math.sin(math.radians(a)), 4.2) for a in range(0, 360, 8)])
frame = U(frame, beads)
top = crown(C, 74, 120, 76)
frame = cut(frame, outline(top, 18), outline(owl, 14))
art = U(owl, frame, top)
save(art, "owl")
