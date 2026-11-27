"""Hand-traced outline of Francis I's salamander, from the relief at Azay-le-Rideau
(Wikimedia Commons, "Nutrisco et extinguo Salamandre de François I Azay.jpg"). Points are read off the photo on a
970 x 440 crop; a Catmull-Rom spline through them gives the outline."""
from kit import *

PTS = [  # clockwise from the snout
    (288, 58), (262, 46), (226, 44), (196, 52), (168, 60), (146, 76), (124, 98), (108, 126), (96, 160),
    (86, 200), (84, 240), (92, 272), (110, 296), (138, 318), (176, 334), (214, 344), (244, 354), (276, 368),
    (300, 376), (262, 372), (232, 364), (206, 362), (300, 362), (360, 352), (404, 340), (420, 352), (390, 372),
    (350, 380), (420, 378), (452, 360), (470, 336), (540, 330), (600, 320), (640, 330), (680, 352), (700, 372),
    (740, 380), (780, 374), (760, 356), (744, 338), (790, 330), (830, 346), (866, 350), (896, 334), (906, 300),
    (896, 262), (870, 230), (836, 204), (790, 176), (740, 156), (680, 146), (620, 140), (560, 142), (500, 148),
    (440, 158), (380, 170), (340, 188), (300, 214), (262, 240), (236, 250), (214, 220), (206, 180), (210, 140),
    (222, 122), (248, 108), (278, 84),
]


def spline(pts):
    n = len(pts)
    d = f"M{pts[0][0]} {pts[0][1]}"
    for i in range(n):
        p0, p1, p2, p3 = pts[i - 1], pts[i], pts[(i + 1) % n], pts[(i + 2) % n]
        c1 = (p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6)
        c2 = (p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6)
        d += f"C{c1[0]:.1f} {c1[1]:.1f} {c2[0]:.1f} {c2[1]:.1f} {p2[0]} {p2[1]}"
    return P(d + "Z")


body = spline(PTS)
if __name__ == "__main__":
    import resvg_py, io
    from PIL import Image
    svg = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 970 440" width="970" height="440">'
           f'<path fill="rgba(255,0,0,0.45)" d="{d_of(body)}"/></svg>')
    ov = Image.open(io.BytesIO(bytes(resvg_py.svg_to_bytes(svg_string=svg)))).convert("RGBA")
    base = Image.open("/tmp/sal-grid.png").convert("RGBA")
    base.alpha_composite(ov)
    base.save("/tmp/sal-overlay.png")
