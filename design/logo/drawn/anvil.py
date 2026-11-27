from kit import *

# FontForge's successor keeps the forge: an anvil whose horn is a drawn curve. At the horn's tip a handle runs
# out to its control point, the way every curve in the editor is pulled into shape.
anvil = P("M150 176L406 176L406 196C406 216 392 228 372 230L330 232C310 236 300 252 300 272L300 300"
          "C300 316 316 326 336 330L396 340L396 372L144 372L144 340L204 330C224 326 240 316 240 300L240 272"
          "C240 252 230 236 210 232L170 230C120 226 80 214 40 192C80 186 118 180 150 176Z")
anvil = cut(anvil, rect(350, 176, 18, 18))
handle = U(line("M40 192L-28 202", 6, CAP), circle(-34, 203, 11))
save(U(anvil, handle), "anvil")
