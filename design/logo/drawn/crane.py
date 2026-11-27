from kit import *

# Hyginus (Fabulae 277): Mercury made the letters after watching cranes, whose flight draws letters across the
# sky. A crane in flight, neck straight, legs trailing, its raised wing fanning into fingered primaries.
body = P("M170 256C206 228 296 226 348 252C326 276 252 286 190 274Z")
neck = taper([((190, 256), (150, 252), (110, 244), (72, 236))], lambda s: 22 - 10 * s)
head = ellipse(66, 234, 17, 13, -8)
beak = P("M56 226L4 240L56 244Z")
legs = U(line("M320 258L470 286", 7, ROUND), line("M314 262L462 300", 7, ROUND))
# near wing: one swept blade whose trailing edge splits into four fingered primaries
wing = P("M212 252C222 190 262 110 330 30C318 66 314 82 318 94C340 70 362 54 394 44C372 70 356 90 346 108"
         "C372 96 398 90 426 88C398 106 374 124 358 140C382 136 406 138 430 144C396 162 340 200 300 252Z")
far = P("M236 244C222 196 196 160 156 136C184 180 196 214 204 248Z")
crane = U(body, neck, head, beak, legs, far)
crane = U(cut(crane, outline(wing, 12)), wing)
crane = cut(crane, circle(68, 230, 4.5))
save(crane, "crane")
