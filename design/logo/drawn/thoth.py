from kit import *

# Thoth, scribe of the gods, was drawn as a sacred ibis. The bird keeps the hieroglyph's calm profile; its eye is a
# square, the on-curve point a font editor draws on every outline.
body = P("M204 252C244 214 332 212 372 248C396 270 412 302 424 346C394 334 364 332 334 338"
         "C284 348 226 332 204 302C194 286 194 266 204 252Z")
neck = taper([((214, 262), (190, 220), (168, 190), (176, 150)), ((176, 150), (182, 118), (178, 96), (160, 84))],
             lambda s: 30 - 12 * s)
head = circle(152, 84, 22)
beak = P("M140 72C100 82 66 120 48 186C74 136 104 106 146 98Z")
legs = U(line("M268 338L258 444", 9, CAP), line("M300 340L314 444", 9, CAP),
         line("M232 444L262 444", 9, ROUND), line("M290 444L318 444", 9, ROUND))
wing = line("M250 256C296 240 346 252 388 300", 9)
ibis = U(body, neck, head, beak, legs)
ibis = cut(ibis, wing, rect(144, 76, 13, 13))
save(ibis, "thoth")
