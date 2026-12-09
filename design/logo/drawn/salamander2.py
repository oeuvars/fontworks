from kit import *
from salamander_trace import body

# Francis I's salamander, traced by hand from the Azay-le-Rideau relief. One change: its eye is a square, the
# on-curve point, and its tongue runs out as a handle to the control point. The creature of the furnace draws.
sal = body
sal = cut(sal, line("M286 66C262 80 236 96 214 116", 7))                       # mouth
sal = cut(sal, rect(156, 86, 14, 14))                                           # square eye
sal = cut(sal, line("M600 228C630 214 660 222 672 246C684 276 676 320 690 360", 10))   # haunch over the hind leg
sal = cut(sal, line("M300 300C330 312 350 330 360 352", 9))                     # front shoulder
sal = cut(sal, line("M860 300C846 312 840 330 846 344", 8))                     # tail curl
tongue = U(line("M288 62L372 26", 6, ROUND), circle(380, 22, 12))
save(U(sal, tongue), "salamander2")
