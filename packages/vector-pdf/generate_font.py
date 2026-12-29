"""Generate the PDF fallback from DejaVu Sans 2.37, using FontTools 4.61+.

python packages/vector-pdf/generate_font.py /usr/share/fonts/truetype/dejavu/DejaVuSans.ttf

Runtime needs neither FontTools nor OS fonts. The Unicode-to-CID table is sorted:
entry i is (uint16 codepoint, uint16 width in PDF units), and CID = i + 1.
"""
import base64
import io
import struct
import sys
import zlib
from pathlib import Path
from fontTools import subset
from fontTools.ttLib import TTFont

here = Path(__file__).resolve().parent
output = here / 'src' / 'font'
font = TTFont(sys.argv[1], recalcTimestamp=False)
options = subset.Options()
options.hinting = False
options.layout_features = []
options.name_IDs = ['*']
# Keep the supported repertoire explicit: Latin, Greek, Cyrillic and common
# punctuation/math/symbols. Shaping-based language support is not implied.
points = set()
for first, last in [(0x20, 0x7e), (0xa0, 0x24f), (0x370, 0x52f), (0x2000, 0x206f),
                    (0x20a0, 0x20cf), (0x2100, 0x215f), (0x2190, 0x22ff), (0x25a0, 0x26ff)]:
    points.update(range(first, last + 1))
sub = subset.Subsetter(options=options)
sub.populate(unicodes=points)
sub.subset(font)
license_text = (here / 'LICENSE-DEJAVU.txt').read_text()
names = {1:'Carrot PDF Sans', 2:'Regular', 3:'CarrotPDFSans-Regular-1', 4:'Carrot PDF Sans Regular',
         6:'CarrotPDFSans-Regular', 13:license_text, 16:'Carrot PDF Sans', 17:'Regular'}
for key, value in names.items():
    font['name'].removeNames(nameID=key)
    font['name'].setName(value,key,3,1,0x409)
raw = io.BytesIO()
font.save(raw)
data = raw.getvalue()
# ASCII85 + Flate keeps render() ASCII-safe instead of reinterpreting arbitrary
# font bytes as UTF-8. Both stream filters are mandatory PDF 1.4 filters.
encoded = base64.a85encode(zlib.compress(data, 9)).decode() + '~>\n'
(output / 'program.a85').write_bytes(encoded.encode('ascii'))
cmap = sorted(font.getBestCmap().items())
table = bytearray()
glyphs = bytearray(b'\0\0') # CID 0 = .notdef
units = font['head'].unitsPerEm
for cp, name in cmap:
    assert cp in points
    advance = round(1000 * font['hmtx'][name][0] / units)
    table += struct.pack('>HH', cp, advance)
    glyphs += struct.pack('>H',font.getGlyphID(name))
(output / 'metrics.bin').write_bytes(table)
(output / 'cidmap.a85').write_bytes(base64.a85encode(zlib.compress(glyphs,9)) + b'~>\n')
def scaled(n): return round(n*1000/units)
head, hhea, os2 = font['head'], font['hhea'], font['OS/2']
bbox = ' '.join(map(str,map(scaled,(head.xMin, head.yMin, head.xMax, head.yMax))))
desc = f'<< /Type /FontDescriptor /FontName /CarrotPDFSans-Regular /Flags 32 /FontBBox [{bbox}] /ItalicAngle 0 /Ascent {scaled(hhea.ascent)} /Descent {scaled(hhea.descent)} /CapHeight {scaled(getattr(os2,"sCapHeight",font["glyf"]["H"].yMax))} /StemV 80 /FontFile2 12 0 R >>'
(output / 'descriptor.txt').write_bytes(desc.encode('ascii'))
(output / 'font_length.txt').write_bytes(str(len(data)).encode('ascii'))
