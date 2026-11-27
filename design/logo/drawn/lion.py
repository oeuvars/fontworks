from kit import *
from wreath import crown, ribbon
import math

C, CY = 240, 250
# Mane: two rings of flame locks that curl clockwise on the right and mirror on the left
def lock(a, r0, r1, w, swirl):
    t = math.radians(a)
    ux, uy = math.cos(t), math.sin(t)
    nx, ny = -uy, ux
    x0, y0 = C + ux * r0, CY + uy * r0
    x1, y1 = C + ux * r1 + nx * swirl, CY + uy * r1 + ny * swirl
    mx, my = C + ux * (r0 + r1) / 2, CY + uy * (r0 + r1) / 2
    return P(f"M{x0 - nx * w} {y0 - ny * w}Q{mx - nx * w * 1.2} {my - ny * w * 1.2} {x1} {y1}"
             f"Q{mx + nx * w * 0.9 + nx * swirl * 0.6} {my + ny * w * 0.9 + ny * swirl * 0.6} {x0 + nx * w} {y0 + ny * w}Z")

outer = U(*[lock(a, 96, 176, 17, 34) for a in range(-70, 100, 17)])
inner = U(*[lock(a, 80, 142, 15, 26) for a in range(-62, 101, 17)])
outer, inner = sym(outer), sym(inner)
mane = U(cut(outer, outline(inner, 8)), inner)
face = P(f"M{C} 178C{C+40} 178 {C+62} 196 {C+66} 232C{C+72} 268 {C+60} 300 {C+40} 322"
         f"Q{C} 350 {C-40} 322C{C-60} 300 {C-72} 268 {C-66} 232C{C-62} 196 {C-40} 178 {C} 178Z")
ears = sym(U(cut(circle(C - 64, 186, 20), circle(C - 64, 188, 9))))
lion = U(cut(mane, outline(face, 12), outline(ears, 8)), ears, face)
# features cut from the face
eyes = sym(P(f"M{C-50} 238Q{C-34} 236 {C-18} 248Q{C-36} 252 {C-50} 238Z"))
brows = sym(line(f"M{C-58} 226Q{C-36} 222 {C-12} 238", 5))
bridge = sym(line(f"M{C-12} 232Q{C-10} 262 {C-18} 284", 3.5))
nose = P(f"M{C-22} 282Q{C} 276 {C+22} 282Q{C+14} 300 {C} 304Q{C-14} 300 {C-22} 282Z")
muzzle = sym(line(f"M{C} 304Q{C-6} 318 {C-26} 314Q{C-44} 310 {C-46} 294", 4))
whisk = sym(U(*[circle(C - x, y, 2.6) for x, y in ((24, 296), (34, 300), (30, 290))]))
mouth = U(line(f"M{C} 318L{C} 332", 3.5), sym(line(f"M{C-8} 340L{C-12} 350", 3)), line(f"M{C} 342L{C} 352", 3))
forehead = U(line(f"M{C} 190L{C} 214", 3.5), sym(line(f"M{C-14} 192L{C-10} 210", 3)))
lion = cut(lion, eyes, brows, bridge, outline(nose, 7), muzzle, whisk, mouth, forehead)
lion = U(lion, nose, sym(circle(C - 32, 244, 4.5)))
# Crossed quills behind, nibs down
def quill():
    q = U(P(f"M{C} 40C{C+16} 80 {C+18} 200 {C+8} 330L{C-8} 330C{C-18} 200 {C-16} 80 {C} 40Z"),
          P(f"M{C-9} 326L{C+9} 326L{C+9} 352Q{C+6} 380 {C} 400Q{C-6} 380 {C-9} 352Z"))
    q = cut(q, line(f"M{C} 50L{C} 320", 2.6), line(f"M{C} 360L{C} 400", 2.4), circle(C, 356, 3.2))
    return cut(q, U(*[line(f"M{C} {y}L{C+s*16} {y-26}", 2.6) for y in range(80, 300, 13) for s in (-1, 1)]))
quills = move(U(rot(quill(), 140, C, 240), rot(quill(), -140, C, 240)), -C * 0.3, -240 * 0.3 + 30, 1.3)
top = crown(C, 168, 128, 80)
lion = U(cut(lion, outline(top, 10)), top)
band = ribbon(C, 404, 300, 50, "FONTWORKS")
lion = U(cut(lion, outline(band, 10)), band)
save(lion, "lion")
