"""Regenerate src/shaping_fixture.ttf for the built-in sfnt shaper tests.

The fixture is an original tiny TrueType face made with FontTools; it carries
no third-party outlines. It has Latin kerning and mark positioning, CJK
punctuation with a vertical alternate, an extra non-vertical feature (mset),
and simple Devanagari consonant and vowel glyphs.

    python3 packages/fonts/generate_shaping_fixture.py
"""
from pathlib import Path

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen


def rectangle():
    pen = TTGlyphPen(None)
    pen.moveTo((0, 0))
    pen.lineTo((0, 600))
    pen.lineTo((400, 600))
    pen.lineTo((400, 0))
    pen.closePath()
    return pen.glyph()


glyphs = [
    ".notdef",
    "A",
    "V",
    "acute",
    "circumflex",
    "B",
    "C",
    "zhong",
    "comma",
    "period",
    "comma.vert",
    "period.vert",
    "mset.alt",
    "diaeresis",
    "ka",
    "ii",
    "ta",
    "anusvara",
    "ca",
    "wen",
    "seen",
    "fatha",
]
cmap = {
    0x0041: "A",
    0x0056: "V",
    0x0301: "acute",
    0x0302: "circumflex",
    0x0042: "B",
    0x0043: "C",
    0x4E2D: "zhong",
    0xFF0C: "comma",
    0x3002: "period",
    0x0308: "diaeresis",
    0x0915: "ka",
    0x093F: "ii",
    0x0924: "ta",
    0x0902: "anusvara",
    0x091A: "ca",
    0x6587: "wen",
    0x0633: "seen",
    0x064E: "fatha",
}
zero_advance = {"acute", "circumflex", "diaeresis", "anusvara", "fatha"}

builder = FontBuilder(1000, isTTF=True)
builder.setupGlyphOrder(glyphs)
builder.setupCharacterMap(cmap)
builder.setupHorizontalMetrics({name: (0 if name in zero_advance else 500, 0) for name in glyphs})
builder.setupHorizontalHeader(ascent=800, descent=-200)
builder.setupNameTable(
    {
        "familyName": "Carrot Shaping Test",
        "styleName": "Regular",
        "psName": "CarrotShapingTest",
        "fullName": "Carrot Shaping Test",
    }
)
builder.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200)
builder.setupPost()
builder.setupGlyf({name: rectangle() for name in glyphs})
features = """
languagesystem DFLT dflt;
markClass acute <anchor 0 0> @TOP;
markClass circumflex <anchor 0 0> @TOP;
markClass diaeresis <anchor 0 0> @TOP;
markClass fatha <anchor 0 0> @TOP;
markClass circumflex <anchor 0 0> @TOP2;
feature vert {
  sub comma by comma.vert;
  sub period by period.vert;
} vert;
feature mset {
  sub zhong by mset.alt;
} mset;
feature kern {
  pos A V -100;
} kern;
feature mark {
  pos base A <anchor 250 500> mark @TOP;
  pos base B <anchor 300 500> mark @TOP;
  pos base seen <anchor 300 400> mark @TOP;
} mark;
feature mkmk {
  pos mark acute <anchor 100 600> mark @TOP2;
} mkmk;
"""
addOpenTypeFeaturesFromString(builder.font, features)
builder.font["head"].created = builder.font["head"].modified = 3800000000
builder.font.recalcTimestamp = False
output = Path(__file__).parent / "src" / "shaping_fixture.ttf"
builder.save(output)
print(f"wrote {output}")
