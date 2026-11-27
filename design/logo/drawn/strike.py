from kit import *

# A font is a casting (Middle French fonte, from fondre). Every letter began as a steel punch struck into a
# copper matrix. The punch above, the F it struck below: the first act of a font.
punch = P("M206 40C206 26 274 26 274 40L268 56L268 200L254 252L226 252L212 200L212 56Z")
matrix = rect(130, 290, 220, 150)
F = text("F", "Bodoni Moda", 900, 240, 410, 96)
x0, _, x1, _ = F.bounds
F = move(F, 240 - (x0 + x1) / 2, 0)
mark = U(punch, cut(matrix, F))
save(mark, "strike")
