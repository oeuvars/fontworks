# The rest of python.cpp's API: attributes that reach the output, lookups,
# helper objects, clipboard, geometry, pickling and module functions.
import fontforge, psMat, pickle, sys, os
src, out = sys.argv[1], sys.argv[2]
f = fontforge.open(src)

# OS/2, head, post and gasp values are written into compiled fonts.
f.os2_vendor = "FWRK"
f.os2_panose = (2, 11, 5, 2, 4, 5, 4, 2, 2, 4)
f.os2_fstype = 4
f.upos = -120
f.gasp = ((8, ("antialias",)), (65535, ("gridfit", "antialias")))
f.os2_subxsize = 600
f.setTableData("TEST", b"hello")
f.appendSFNTName("English (US)", "Trademark", "Fontworks test")
assert ("English (US)", "Trademark", "Fontworks test") in f.sfnt_names
assert f.os2_vendor == "FWRK" and f.os2_panose[1] == 11 and f.os2_fstype == 4

# Lookups: a ligature, a single substitution, a kerning class, a context.
f.addLookup("ligs", "gsub_ligature", (), (("liga", (("latn", ("dflt",)),)),))
f.addLookupSubtable("ligs", "ligs-1")
fi = f.createChar(-1, "f_i")
fi.addPosSub("ligs-1", ("f", "i"))
f.addLookup("smcp", "gsub_single", None, (("smcp", (("latn", ("dflt",)),)),))
f.addLookupSubtable("smcp", "smcp-1")
f["a"].addPosSub("smcp-1", "A")
assert f["a"].getPosSub("*") == (("smcp-1", "Substitution", "A"),), f["a"].getPosSub("*")
f.addLookup("kern", "gpos_pair", None, (("kern", (("latn", ("dflt",)),)),))
f.addKerningClass("kern", "kern-1", (None, ("A",)), (None, ("V", "W")), (0, 0, 0, -80))
assert f.getKerningClass("kern-1")[2] == (0, 0, 0, -80) and f.isKerningClass("kern-1")
f.alterKerningClass("kern-1", (None, ("A",)), (None, ("V", "W")), (0, 0, 0, -90))
f.addLookup("calt", "gsub_contextchain", None, (("calt", (("latn", ("dflt",)),)),))
f.addContextualSubtable("calt", "calt-1", "glyph", "b | a @<smcp> | c")
assert set(f.gsub_lookups) >= {"ligs", "smcp", "calt"} and "kern" in f.gpos_lookups
assert f.getLookupInfo("ligs")[0] == "gsub_ligature" and f.getLookupSubtables("kern") == ("kern-1",)
assert f.getLookupOfSubtable("kern-1") == "kern"
f.addLookup("marks", "gpos_mark2base", None, (("mark", (("latn", ("dflt",)),)),))
f.addLookupSubtable("marks", "marks-1")
f.addAnchorClass("marks-1", "top")
assert f.getSubtableOfAnchor("top") == "marks-1"
f.buildOrReplaceAALTFeatures()
f.size_feature = (10.0, 8.0, 14.0, 1, ((0x409, "Text"),))
assert "aalt" in f.gsub_lookups

f.generate(out + "/full.ttf")
back = fontforge.open(out + "/full.ttf")
assert back.os2_vendor == "FWRK", back.os2_vendor
assert back.os2_panose == (2, 11, 5, 2, 4, 5, 4, 2, 2, 4), back.os2_panose
assert back.os2_fstype == 4 and back.upos == -120 and back.os2_subxsize == 600, (back.os2_fstype, back.upos, back.os2_subxsize)
assert back.gasp == ((8, ("antialias",)), (65535, ("gridfit", "antialias"))), back.gasp
assert back.getTableData("TEST") == b"hello"
gsub, gpos = back.getTableData("GSUB"), back.getTableData("GPOS")
assert gsub is not None and b"liga" in gsub and b"smcp" in gsub and b"calt" in gsub and b"aalt" in gsub and b"size" in gpos
assert gpos is not None and b"kern" in gpos

# Attributes kept through a UFO save: comment, glyph class, persistent.
f["a"].comment = "a note"
f["a"].glyphclass = "baseglyph"
f["a"].texheight = 450
f.persistent = {"k": [1, 2]}
f.comment = "font note"
f.markClasses = (("tops", ("acute", "grave")),)
f.save(out + "/full.ufo")
u = fontforge.open(out + "/full.ufo")
assert u["a"].comment == "a note" and u["a"].glyphclass == "baseglyph" and u["a"].texheight == 450
assert u.persistent == {"k": [1, 2]} and u.comment == "font note" and u.os2_vendor == "FWRK"
assert u.getKerningClass("kern-1")[2] == (0, 0, 0, -90) and u.markClasses[0][0] == "tops"

# Helper objects.
f.cvt = (10, 20, 30)
assert f.cvt.find(20) == 1 and len(f.cvt) == 3
f.private.guess("BlueValues")
assert "BlueValues" in f.private
f.math.AxisHeight = 250
assert f.math.exists() and f.math.AxisHeight == 250
f["a"].italicCorrection = 12
f["a"].mathKern.topRight = ((10, 100), (20, 0))
assert f["a"].mathKern.topRight == ((10, 100), (20, 0)), f["a"].mathKern.topRight
f.layers.add("Sketch")
assert f.layers["Sketch"].name == "Sketch" and len(f.layers) == 3
g = f["b"]
g.layers["Sketch"] = g.foreground
assert len(g.layers["Sketch"]) == len(g.foreground)
g.altuni = ((0xE000, -1, 0),)
assert g.altuni == ((0xE000, -1, 0),)
# An int index is an encoding slot: 0xE000 is past this Mac encoding's 260.
try:
    f[0xE000]
    raise AssertionError("slot 0xE000 exists")
except TypeError as e:
    assert str(e) == "Index out of bounds", e
g.lcarets = (100, 200)
assert g.lcarets == (100, 200)
assert g.codepoint == "U+0062" and g.script == "latn"

# Geometry.
a = f["o"]
lo, hi = a.xBoundsAtY(200)
assert lo < hi
assert not a.selfIntersects() and a.validate() & 1
l = a.foreground
assert l.similar(l) and not l.isEmpty()
c = l[0]
c2 = c.dup(); c2.addInflections(); c2.balance(); c2.harmonize()
assert c.similar(c, 0.1)
x, y = c.getSplineAfterPoint(0)
assert len(x) == 4
sq = fontforge.unitShape(4)
assert len(sq) == 4 and sq.closed
sq.transform(psMat.scale(100))
sp = fontforge.contour()
sp.spiros = ((0, 0, "v"), (100, 50, "o"), (200, 0, "v"))
assert len(sp) > 3
a.nltransform("x+10", "y")
f["c"].exclude(fontforge.layer())

# Clipboard, find and replace.
f.selection.select("o")
f.copy()
f.selection.select("c")
f.paste()
assert len(f["c"].foreground) == len(f["o"].foreground)
pattern = f["o"].foreground
assert any(gl.glyphname == "o" for gl in f.find(pattern))
f.selection.select("c")
assert f.compareGlyphs()

# Pickling of values.
p = pickle.loads(pickle.dumps(fontforge.point(1, 2, True)))
assert (p.x, p.y, p.on_curve) == (1, 2, True)
assert len(pickle.loads(pickle.dumps(f["o"].foreground))) == len(f["o"].foreground)

# Module functions.
assert fontforge.scriptFromUnicode(0x0627) == "arab" and fontforge.hasSpiro() is False
fontforge.setPrefs("DetectDiagonalStems", 1)
assert fontforge.getPrefs("DetectDiagonalStems") == 1
assert any(x.fontname == f.fontname for x in fontforge.fonts())
try:
    fontforge.askString("t", "q")
    raise SystemExit("ask should need a user interface")
except EnvironmentError:
    pass

# Whole-font changes.
assert f.createInterpolatedGlyph(u, "a", 0.5).width == f["a"].width
f.generateTtc(out + "/pair.ttc", back)
assert os.path.getsize(out + "/pair.ttc") > 1000
assert f.compareFonts(back, out + "/diff.txt") >= 0
f.printSample("fontdisplay", 24, None, out + "/sample.pdf")
assert open(out + "/sample.pdf", "rb").read(4) == b"%PDF"
assert len(f.randomText("latn")) > 0
f.selection.select("A", "V")
# autoKern takes pair subtables; a class subtable is refused, as FontForge does.
try:
    f.autoKern("kern-1", 100)
    raise AssertionError("autoKern took a class subtable")
except EnvironmentError as e:
    assert str(e) == "kern-1 is not a kerning pair subtable", e
f.addLookupSubtable("kern", "kern-pairs")
f.autoKern("kern-pairs", 100)
f.selection.select("n")
f.autoWidth(100)
# open() of a file already open returns that font, so a second, separately
# closed font needs its own file.
import shutil
shutil.copy(src, out + "/copy.sfd")
assert fontforge.open(src) is f
with fontforge.open(out + "/copy.sfd") as g2:
    g2.cidConvertTo("Adobe", "Identity", 0)
    assert g2.is_cid and g2.cidregistry == "Adobe" and g2.cidsubfontcnt == 1
    g2.cidFlatten()
    assert not g2.is_cid
svg = out + "/shape.svg"
open(svg, "w").write('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000 1000"><rect x="100" y="100" width="300" height="300"/></svg>')
n = f.createChar(-1, "imported")
n.importOutlines(svg)
assert n.boundingBox() == (100.0, f.ascent - 400, 400.0, f.ascent - 100), (n.boundingBox(), f.ascent)
print("ok")
