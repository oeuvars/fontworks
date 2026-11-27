from kit import *
from wreath import laurel, crown, ribbon

C = 240
# Body
head = circle(C, 178, 25)
thorax = ellipse(C, 226, 36, 31)
abdomen = P(f"M{C-40} 268C{C-46} 300 {C-30} 345 {C} 378C{C+30} 345 {C+46} 300 {C+40} 268C{C+30} 248 {C-30} 248 {C-40} 268Z")
body = U(head, thorax, abdomen)
stripes = U(*[line(f"M{C-50} {y}Q{C} {y+16} {C+50} {y}", 6, CAP) for y in (283, 308, 333)])
body = cut(body, stripes)
# fur on the thorax: small ticks
fur = U(*[line(f"M{C+dx} {222+dy}l{dx*0.08} 7", 2.6) for dx in (-22, -11, 0, 11, 22) for dy in (-10, 6)])
body = cut(body, fur)
# eyes and the neck gap
eyes = sym(ellipse(C - 13, 176, 6.5, 10, 20))
body = cut(body, eyes, line(f"M{C-26} 201Q{C} 210 {C+26} 201", 3.5, CAP), line(f"M{C-40} 256Q{C} 266 {C+40} 256", 3.5, CAP))
# Antennae with curled tips
ant = line(f"M{C-8} 156C{C-14} 130 {C-30} 112 {C-46} 110C{C-58} 109 {C-62} 122 {C-52} 127", 5)
# Wings (upper and lower) with veins, set apart from the body
wing_u = P(f"M{C+20} 212C{C+70} 150 {C+150} 118 {C+168} 140C{C+184} 162 {C+120} 214 {C+28} 232Z")
wing_l = P(f"M{C+26} 238C{C+80} 236 {C+140} 248 {C+138} 274C{C+134} 296 {C+80} 282 {C+30} 252Z")
veins_u = U(line(f"M{C+30} 220C{C+80} 180 {C+120} 156 {C+158} 146", 2.6),
            line(f"M{C+70} 200C{C+90} 176 {C+108} 168 {C+124} 172", 2.2),
            line(f"M{C+60} 214C{C+100} 204 {C+130} 190 {C+150} 168", 2.2))
veins_l = U(line(f"M{C+36} 248C{C+70} 256 {C+104} 262 {C+128} 272", 2.2))
wings = U(cut(wing_u, veins_u), cut(wing_l, veins_l))
wings = cut(wings, line(f"M{C+20} 230L{C+44} 230", 0.1))
legs = U(line(f"M{C+30} 238L{C+58} 262L{C+52} 292", 7), line(f"M{C+34} 270L{C+64} 300L{C+58} 330", 7),
         line(f"M{C+28} 300L{C+50} 334L{C+40} 362", 7))
right = U(wings, legs)
right = cut(right, outline(body, 16))
bee = U(body, sym(ant), sym(right))
bee = tf(bee, (0.78, 0, 0, 0.78, 240 * 0.22, 262 - 250 * 0.78))

wreath = sym(laurel(240, 252, 190, a0=112, a1=242, n=11, L=46, B=17, stem=7))
top = crown(240, 92, 132, 84)
band = ribbon(240, 404, 290, 50, "LITTERA MANET")
art = U(bee, wreath, top, band)
art = move(art, 0, 0)
save(art, "bee")
