from kit import *

# Cadmus carried the alphabet to Greece and first slew the serpent that guarded the spring of Ares. The serpent
# coils into the letter it guarded: an S with a Didone's stress that narrows to a tail.
segs = [((300, 96), (256, 66), (150, 74), (150, 152)),
        ((150, 152), (150, 222), (330, 222), (330, 320)),
        ((330, 320), (330, 420), (176, 428), (112, 366))]
def w(s):
    core = 22 + 60 * math.sin(math.pi * (0.1 + 0.85 * s)) ** 1.6
    tail = 1 if s < 0.6 else max(0.02, 1 - ((s - 0.6) / 0.4) ** 1.6)
    return core * tail
body = taper(segs, w, n=120)
head = P("M286 80C300 60 336 50 368 58C392 64 404 78 398 92C392 106 360 116 330 116C308 116 292 108 284 98Z")
tongue = U(line("M398 88L420 92", 4.5, CAP), line("M419 92L431 84", 3.6, CAP), line("M419 92L431 100", 3.6, CAP))
snake = U(body, head, tongue)
snake = cut(snake, rect(344, 70, 14, 14))
save(snake, "cadmus")
