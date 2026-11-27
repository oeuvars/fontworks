from kit import *

# A classical bust in profile on a plinth, with a laurel crown. Facing left.
head = P("M268 250C276 226 290 210 306 196C328 176 330 140 312 112C292 80 254 64 218 72"
         "C192 78 176 96 172 118L146 178Q142 186 152 188L164 190Q158 198 164 202Q158 208 164 214"
         "C168 226 176 232 192 232C204 232 210 240 210 262Z")
bun = circle(318, 138, 32)
chest = P("M212 254C186 272 150 296 136 336Q236 366 352 336C340 298 300 272 268 248Z")
plinth = U(rect(160, 350, 168, 18), rect(200, 368, 88, 26), rect(150, 394, 188, 24))
bust = U(head, bun, chest)
bust = cut(bust, line("M214 96C220 120 226 138 238 156", 15))           # hairline to the nape
bust = cut(bust, line("M210 256C238 268 256 266 272 252", 13))           # collar line where the neck meets the chest
bust = cut(bust, P("M180 120Q190 114 200 120Q190 126 180 120Z"))        # eye
laurel = U(leaf(232, 92, 278, 56, 18), leaf(258, 106, 310, 84, 18), leaf(282, 128, 334, 120, 18))
bust = U(cut(bust, outline(laurel, 10)), laurel)
art = U(cut(bust, outline(plinth, 14)), plinth)
save(art, "bust")
