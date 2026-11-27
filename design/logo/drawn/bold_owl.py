from kit import *

C = 240
body = P(f"M{C} 120C{C+40} 120 {C+64} 108 {C+92} 70C{C+100} 110 {C+112} 140 {C+116} 180"
         f"C{C+128} 260 {C+112} 340 {C+70} 380L{C-70} 380C{C-112} 340 {C-128} 260 {C-116} 180"
         f"C{C-112} 140 {C-100} 110 {C-92} 70C{C-64} 108 {C-40} 120 {C} 120Z")
eyes = sym(circle(C - 46, 196, 40))
pupils = sym(circle(C - 40, 200, 15))
beak = P(f"M{C-16} 226L{C+16} 226L{C} 262Z")
owl = cut(body, eyes)
owl = cut(owl, outline(beak, 18))
owl = U(owl, beak)
owl = cut(owl, sym(line(f"M{C-112} 236C{C-96} 290 {C-78} 330 {C-46} 362", 16)))   # folded wings
crown = P(f"M{C-50} 112L{C-50} 62L{C-25} 86L{C} 44L{C+25} 86L{C+50} 62L{C+50} 112Z")
owl = U(cut(owl, outline(crown, 18)), crown)
branch = U(rect(C - 170, 384, 340, 26), leaf(C + 170, 397, C + 220, 370, 22))
owl = cut(owl, outline(branch, 14))
talons = sym(U(*[rect(C - 56 + dx, 370, 12, 26) for dx in (0, 20)]))
save(U(owl, branch, cut(talons, outline(branch, 0.1)) if False else talons), "bold_owl")
