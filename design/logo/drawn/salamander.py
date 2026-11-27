from kit import *
from wreath import crown

# Francis I took the crowned salamander as his emblem, the creature believed to live unburned in fire; his
# royal Greek types were cut by Garamond. The salamander of the type founder's furnace, seen from above,
# its tail curled into a spiral.
spine = [((240, 110), (240, 150), (226, 190), (232, 236)),
         ((232, 236), (238, 284), (262, 318), (258, 360)),
         ((258, 360), (254, 410), (190, 430), (170, 396)),
         ((170, 396), (154, 368), (186, 344), (206, 360))]
def w(s):
    if s < 0.08: return 40 + 120 * s       # neck widening from the head
    if s < 0.42: return 50 - 4 * math.sin(math.pi * (s - 0.08) / 0.34)
    return max(2, 50 * max(0.0, 1 - (s - 0.42) / 0.58) ** 1.1)
body = taper(spine, w, n=90)
head = P("M240 60C268 60 282 84 278 108C274 128 258 138 240 138C222 138 206 128 202 108C198 84 212 60 240 60Z")
def leg(x0, y0, x1, y1, side):
    lg = line(f"M{x0} {y0}Q{(x0 + x1) / 2} {y0 - 6} {x1} {y1}", 15, ROUND)
    toes = U(*[line(f"M{x1} {y1}l{side * 14 * math.cos(math.radians(a))} {14 * math.sin(math.radians(a))}", 7, ROUND) for a in (-50, 0, 50)])
    return U(lg, toes)
legs = U(leg(226, 176, 176, 150, -1), leg(240, 180, 292, 160, 1), leg(242, 300, 196, 330, -1), leg(256, 300, 308, 322, 1))
sal = U(body, head, legs)
sal = cut(sal, circle(224, 88, 6.5), circle(256, 88, 6.5))
top = crown(240, 50, 70, 40, jewels=False)
sal = U(cut(sal, outline(top, 12)), top)
save(sal, "salamander")
