from kit import *

# Font, from fonte, a pouring of metal. A founder's ladle tips, and the stream it pours is a single drawn curve
# ending in a drop: casting and drawing in one line.
ladle = P("M80 150C80 210 130 250 190 250C250 250 290 210 296 160Z")
handle = line("M290 166L440 96", 18, ROUND)
stream = taper([((250, 182), (230, 260), (310, 300), (290, 380))], lambda s: 18 - 8 * s)
drop = P("M290 372C304 396 316 414 316 430C316 446 304 458 290 458C276 458 264 446 264 430C264 414 276 396 290 372Z")
save(U(ladle, handle, stream, drop), "pour")
