from kit import *

# A horse-head statue on a plinth, facing left, with a crown of mane.
head = P("M300 340C300 300 306 262 316 232C330 196 330 160 312 128C298 104 274 88 246 84"
         "L234 56L218 86C190 94 168 116 150 146L110 214Q98 236 112 250Q128 262 152 248L186 232"
         "C200 226 214 226 222 236C210 270 190 300 172 340Z")
mane = P("M246 84C280 84 318 104 336 140C350 168 352 204 340 236C332 260 330 300 334 340L300 340"
         "C300 300 306 262 316 232C330 196 330 160 312 128C298 104 274 88 246 84Z")
locks = U(*[leaf(x, y, x + 58, y + 30, 34) for x, y in ((290, 96), (318, 132), (330, 176), (330, 222), (324, 268))])
horse = U(head, mane, locks)
horse = cut(horse, line("M246 88C282 96 312 124 320 170C324 210 312 246 306 290L304 344", 15))  # mane edge
horse = cut(horse, P("M196 140Q212 130 226 140Q212 148 196 140Z"))                                # eye
horse = cut(horse, ellipse(126, 222, 9, 12, 30))                                                    # nostril
horse = cut(horse, line("M150 248Q170 236 188 238", 7))                                             # mouth
plinth = U(rect(150, 352, 210, 20), rect(176, 372, 158, 32), rect(136, 404, 238, 24))
art = U(cut(horse, outline(plinth, 14)), plinth)
save(art, "horse")
