from kit import *
from wreath import ribbon
import math

C, BY = 240, 330

def at(a, r):
    t = math.radians(a)
    return C + r * math.cos(t), BY + r * math.sin(t)

def turn(p, a, r):
    x, y = at(a, r)
    d = math.radians(a + 90)
    c, s = math.cos(d), math.sin(d)
    return tf(p, (c, s, -s, c, x, y))

def feather(a, r, size):
    """A vane from the base to an oval eye; a pen nib is knocked out of the eye, point outward."""
    x0, y0 = at(a, 30)
    x1, y1 = at(a, r - size * 0.6)
    vane = leaf(x0, y0, x1, y1, size * 0.42)
    eye = turn(ellipse(0, 0, size * 0.78, size * 1.15), a, r)
    nib = P(f"M0 {-size*0.95}C{size*0.4} {-size*0.5} {size*0.5} {size*0.1} {size*0.34} {size*0.62}"
            f"L{-size*0.34} {size*0.62}C{-size*0.5} {size*0.1} {-size*0.4} {-size*0.5} 0 {-size*0.95}Z")
    nib = cut(nib, line(f"M0 {-size}L0 {-size*0.05}", size * 0.11, CAP), circle(0, 0, size * 0.14))
    eye = cut(eye, turn(nib, a, r))
    spine = line(f"M{x0} {y0}L{x1} {y1}", 2.4)
    return U(cut(vane, spine, outline(eye, 6)), eye)

tail = U(*[feather(a, 196, 26, ) for a in range(-180, 1, 18)])
tail2 = U(*[feather(a, 138, 20) for a in range(-171, -8, 18)])
tail = U(cut(tail, outline(tail2, 6)), tail2)

body = P(f"M{C-30} 372C{C-44} 340 {C-38} 300 {C-20} 270C{C-8} 248 {C-4} 226 {C-12} 206"
         f"C{C-22} 184 {C-20} 160 {C} 154C{C+20} 150 {C+30} 166 {C+24} 184"
         f"C{C+18} 204 {C+12} 226 {C+22} 254C{C+36} 290 {C+46} 336 {C+28} 372Q{C} 392 {C-30} 372Z")
beak = P(f"M{C-14} 166L{C-38} 172L{C-14} 180Z")
eye = circle(C + 2, 170, 3.6)
crest = U(*[U(line(f"M{C+2} 156L{C+2 + dx} 116", 2.6), circle(C + 2 + dx, 112, 6)) for dx in (-16, 0, 16)])
scales = U(*[line(f"M{x-7} {y}Q{x} {y+9} {x+7} {y}", 2.6) for j, y in enumerate(range(222, 300, 13))
             for x in range(C - 14 + (7 if j % 2 else 0), C + 22, 14)])
wing = line(f"M{C+30} 290C{C+24} 320 {C+8} 350 {C-16} 372", 3.2)
bird = U(cut(U(body, beak), eye, keep(scales, body), wing), crest)
tail = cut(tail, outline(bird, 12))
legs = U(line(f"M{C-8} 386L{C-12} 410", 6), line(f"M{C+10} 386L{C+14} 410", 6))
art = U(tail, bird, legs)
band = ribbon(C, 404, 320, 50, "LITTERA MANET")
art = U(cut(art, outline(band, 10)), band)
save(art, "peacock")
