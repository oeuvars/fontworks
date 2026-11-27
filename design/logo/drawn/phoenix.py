from kit import *

# The phoenix burns and rises from its own ashes: the old forge's editor, rebuilt. One flame, whose two side
# tongues are wings and whose centre tongue turns into the bird's head.
fire = P("M244 458C200 458 178 424 182 384C186 346 204 322 214 300C150 296 78 240 64 112"
         "C98 170 150 214 212 226C208 184 214 144 234 114C250 90 270 76 296 76L342 98L302 106"
         "C286 112 276 128 274 152C272 180 276 204 288 226C346 214 394 176 424 112"
         "C412 236 340 294 276 300C288 322 304 348 306 384C308 424 288 458 244 458Z")
cuts = U(taper([((244, 444), (214, 410), (222, 360), (250, 318))], lambda s: 2 + 22 * math.sin(math.pi * s) * (1 - s * 0.5)),
         taper([((200, 266), (150, 250), (110, 210), (92, 160))], lambda s: 2 + 16 * math.sin(math.pi * s)),
         taper([((288, 266), (340, 252), (380, 214), (398, 164))], lambda s: 2 + 16 * math.sin(math.pi * s)))
art = cut(fire, cuts, circle(290, 96, 6.5))
save(art, "phoenix")
