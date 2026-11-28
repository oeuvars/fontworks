import fontforge, psMat, math, sys
f = fontforge.open(sys.argv[1])
print(f.fontname, f.familyname, f.em, len(f), "a" in f)
g = f["a"]
print(g.glyphname, g.unicode, g.width, len(g.foreground), g.boundingBox())
l = g.foreground
c = l[0]
print(len(c), c.closed, c[0].on_curve)
g.transform(psMat.translate(10, 0))
print(g.boundingBox()[0])
g.width = 700
f.selection.select("b", "c")
f.transform(psMat.scale(2))
print(f["b"].width == f["b"].width, f["b"].boundingBox()[2] > 0)
n = f.createChar(0x263A, "smiley")
pen = n.glyphPen()
pen.moveTo((0, 0)); pen.lineTo((500, 0)); pen.lineTo((250, 500)); pen.closePath()
pen = None
print(len(n.foreground), n.foreground.boundingBox())
class Recorder:
    def __init__(self): self.ops = []
    def moveTo(self, p): self.ops.append("m")
    def lineTo(self, p): self.ops.append("l")
    def curveTo(self, *p): self.ops.append("c")
    def qCurveTo(self, *p): self.ops.append("q")
    def closePath(self): self.ops.append("z")
    def endPath(self): self.ops.append("e")
    def addComponent(self, n, m): self.ops.append("r")
r = Recorder(); f["a"].draw(r); print("".join(r.ops)[:12])
f.generate(sys.argv[2] + "/out.ttf")
f.save(sys.argv[2] + "/out.sfd")
back = fontforge.open(sys.argv[2] + "/out.ttf")
print(back["a"].width, "smiley" in back, round(math.degrees(math.atan2(psMat.rotate(math.pi/2)[1], 1))))
print(fontforge.unicodeFromName("Aacute"), fontforge.nameFromUnicode(0x41), psMat.compose(psMat.scale(2), psMat.translate(1, 2)))
