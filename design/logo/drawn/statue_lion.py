from kit import *
import math
import runpy

# A library lion: lying couchant on a plinth, head up, facing left.
ns = runpy.run_path("bold_lion.py", run_name="parts") if False else None
from bold_lion_parts import flames, FACE

body = P("M170 250C230 232 330 232 390 244C430 252 446 280 440 306L436 330L120 330"
         "C110 316 116 300 140 296L172 296Z")
paws = U(P("M100 304L190 300L190 330L92 330Q84 316 100 304Z"))
haunch = ellipse(372, 290, 70, 46)
tail = line("M436 318C452 322 466 314 470 300", 18)
mane = flames(196, 226, 74, 84, -125, 110, 9, reach=1.28, sweep=14)
face = move(FACE, 62, 88, 0.8)
lion = U(body, paws, haunch, tail, mane)
lion = cut(lion, line("M330 260C310 280 306 300 312 320", 16))
lion = U(cut(lion, outline(face, 20)), face)
lion = cut(lion, move(P("M82 166Q98 156 114 164Q98 174 82 166Z"), 62, 88, 0.8), move(line("M44 228Q60 226 76 234", 7), 62, 88, 0.8))
plinth = U(rect(70, 344, 400, 22), rect(96, 366, 348, 50), rect(60, 416, 420, 24))
plinth = cut(plinth, rect(126, 380, 288, 22))
art = U(cut(lion, outline(plinth, 14)), plinth)
save(art, "statue_lion")
