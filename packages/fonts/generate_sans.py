"""Regenerate Carrot Sans (src/sans_*.bin) from the static Inter 4.1 TrueType fonts.

Carrot Sans is the embedded proportional UI face: its outlines are rasterized by
`src/sans.ct` in pure Carrot, so it needs no HarfBuzz or FreeType at run time.
This maintainer tool needs FontTools 4.61+ and uharfbuzz (for the pair kerning
table). Pass the folder that holds Inter-Regular.ttf, Inter-Medium.ttf and
Inter-SemiBold.ttf (`extras/ttf` in the Inter-4.1.zip release, SHA-256
9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e):

    python3 packages/fonts/generate_sans.py /path/to/Inter-4.1/extras/ttf
    python3 packages/fonts/generate_sans.py --check /path/to/Inter-4.1/extras/ttf
    carrot test packages/fonts

See LICENSE-INTER.txt for the font license (SIL OFL 1.1). The format is
documented in src/sans.ct.
"""
import hashlib
from pathlib import Path
import struct
import sys

from fontTools.ttLib import TTFont
import uharfbuzz as hb

WEIGHTS = (
    ("regular", "Inter-Regular.ttf"),
    ("medium", "Inter-Medium.ttf"),
    ("semibold", "Inter-SemiBold.ttf"),
)

# Latin, Latin-1, Latin Extended-A, Greek, Cyrillic, and the punctuation,
# currency, arrow, math, technical and shape blocks a UI needs. Anything the
# face lacks is drawn by Carrot Mono.
RANGES = (
    (0x20, 0x7E),
    (0xA0, 0x17F),
    (0x218, 0x21B),
    (0x2C6, 0x2DD),
    (0x370, 0x3FF),
    (0x400, 0x45F),
    (0x490, 0x491),
    (0x2010, 0x205E),
    (0x20A0, 0x20C0),
    (0x2100, 0x215F),
    (0x2190, 0x21FF),
    (0x2200, 0x22FF),
    (0x2300, 0x23FF),
    (0x2460, 0x24FF),
    (0x25A0, 0x25FF),
    (0x2600, 0x26FF),
    (0x2700, 0x27BF),
    (0xFFFD, 0xFFFD),
)

# Pair kerning is measured for these code points only, which keeps the table small.
KERNED = [*range(0x20, 0x7F), *range(0xA0, 0x100), 0x2018, 0x2019, 0x201C, 0x201D, 0x2013, 0x2014, 0x2026]


def wanted(cmap):
    out = []
    for lo, hi in RANGES:
        for cp in range(lo, hi + 1):
            if cp in cmap:
                out.append(cp)
    return out


def outline(font, name):
    glyf = font["glyf"]
    coords, ends, flags = glyf[name].getCoordinates(glyf)
    data = bytearray(struct.pack("<H", len(ends)))
    for end in ends:
        data += struct.pack("<H", end)
    data += bytes((f & 1) for f in flags)
    for x, y in coords:
        data += struct.pack("<hh", int(round(x)), int(round(y)))
    return bytes(data)


def kerning(path, font, cmap, units):
    blob = hb.Blob.from_file_path(str(path))
    face = hb.Face(blob)
    shaper = hb.Font(face)
    shaper.scale = (units, units)
    hmtx = font["hmtx"]
    order = {name: i for i, name in enumerate(font.getGlyphOrder())}
    cps = [cp for cp in KERNED if cp in cmap]
    pairs = {}
    features = {"kern": True, "liga": False, "calt": False, "clig": False, "dlig": False}
    for a in cps:
        for b in cps:
            buf = hb.Buffer()
            buf.add_str(chr(a) + chr(b))
            buf.guess_segment_properties()
            hb.shape(shaper, buf, features)
            infos = buf.glyph_infos
            if len(infos) != 2:
                continue
            first = buf.glyph_positions[0]
            if infos[0].codepoint != order[cmap[a]] or infos[1].codepoint != order[cmap[b]]:
                continue
            delta = first.x_advance - hmtx[cmap[a]][0]
            if delta != 0:
                pairs[(a, b)] = delta
    return pairs


def build(path):
    font = TTFont(str(path))
    cmap = font.getBestCmap()
    units = font["head"].unitsPerEm
    os2 = font["OS/2"]
    hhea = font["hhea"]
    post = font["post"]
    cps = wanted(cmap)
    # Glyph 0 is .notdef. Each code point owns one glyph id, in code point order,
    # so the Carrot side can binary search the sorted map.
    names = [".notdef"] + [cmap[cp] for cp in cps]
    gids = {cp: i + 1 for i, cp in enumerate(cps)}
    hmtx = font["hmtx"]
    pairs = kerning(path, font, cmap, units)
    kern = sorted((gids[a], gids[b], v) for (a, b), v in pairs.items())

    header = b"CSF1" + struct.pack(
        "<HhhhhhhhHHI",
        units,
        hhea.ascent,
        -hhea.descent,
        hhea.lineGap,
        os2.sCapHeight,
        os2.sxHeight,
        -post.underlinePosition,
        post.underlineThickness,
        len(names),
        len(cps),
        len(kern),
    )
    # Directory: code points, then (advance, outline offset) per glyph plus an end offset.
    cmap_bytes = b"".join(struct.pack("<I", cp) for cp in cps)
    pool = bytearray()
    offsets = []
    for name in names:
        offsets.append(len(pool))
        pool += outline(font, name)
    offsets.append(len(pool))
    glyph_bytes = b"".join(struct.pack("<H", hmtx[n][0]) for n in names)
    offset_bytes = b"".join(struct.pack("<I", o) for o in offsets)
    kern_bytes = b"".join(struct.pack("<HHh", a, b, v) for a, b, v in kern)
    return header + cmap_bytes + glyph_bytes + offset_bytes + kern_bytes + bytes(pool)


def main(argv):
    check = len(argv) == 3 and argv[1] == "--check"
    if len(argv) != (3 if check else 2):
        raise SystemExit("usage: generate_sans.py [--check] /path/to/Inter-4.1/extras/ttf")
    folder = Path(argv[-1])
    out = Path(__file__).with_name("src")
    stale = []
    for weight, file in WEIGHTS:
        data = build(folder / file)
        target = out / f"sans_{weight}.bin"
        if check:
            if not target.exists() or target.read_bytes() != data:
                stale.append(target.name)
        else:
            target.write_bytes(data)
            print(f"{target.name}: {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()[:16]}")
    if stale:
        raise SystemExit("stale: " + ", ".join(stale))


if __name__ == "__main__":
    main(sys.argv)
