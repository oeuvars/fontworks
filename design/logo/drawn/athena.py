from kit import *

# Athena Ergane, patron of craftsmen, as she stands on the coins of Athens: a profile under a crested helmet.
face = P("M184 196L178 210L150 264Q147 272 156 273L168 274C166 279 163 283 160 287C163 291 167 294 170 296"
         "C166 299 163 303 164 307C166 312 172 314 176 314C174 320 173 328 176 335C180 344 194 348 214 348"
         "C232 348 246 342 256 330C254 360 248 392 232 420C270 434 330 432 372 412C352 390 338 360 330 330"
         "C346 300 350 250 340 200Z")
helmet = P("M150 184L176 162C188 120 230 92 280 92C334 92 368 130 370 180C372 210 360 230 340 236"
           "L320 216L250 210C220 206 196 200 178 196Z")
crest = P("M222 104C230 60 300 34 360 52C420 70 452 130 440 210C434 250 420 290 396 320"
          "C410 270 414 220 404 180C392 136 360 106 318 98C280 92 246 96 222 104Z")
hair = U(*[circle(x, y, 16) for x, y in ((344, 250), (350, 280), (348, 310), (340, 336))])
art = U(face, helmet, crest, hair)
art = cut(art, line("M178 198C220 210 300 216 342 236", 9))                     # helmet rim over the brow
art = cut(art, line("M232 102C252 96 300 92 330 100", 8))                        # crest seated on the dome
art = cut(art, P("M184 228Q196 220 210 226Q196 234 184 228Z"))                   # eye
save(art, "athena")
