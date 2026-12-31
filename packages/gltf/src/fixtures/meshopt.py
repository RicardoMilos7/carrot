"""Original CC0 fixtures generated with official meshoptimizer v0.24 (MIT).

Pass a development-only reference shared library containing vertexcodec.cpp,
indexcodec.cpp and vertexfilter.cpp. No meshoptimizer code/library is shipped
or required by the Carrot decoder. Reference decode results are retained.
"""
import ctypes as C
import json
from pathlib import Path
import random
import math
import struct
import sys

ROOT = Path(__file__).parent
lib = C.CDLL(str(Path(sys.argv[1]).resolve()))
P, Z, U, I = C.c_void_p, C.c_size_t, C.c_uint, C.c_int


def api(name, args, restype):
    f = getattr(lib, 'meshopt_' + name)
    f.argtypes, f.restype = args, restype
    return f


api('encodeVertexVersion', [I], None)(0)
api('encodeIndexVersion', [I], None)(1)
enc_v = api('encodeVertexBuffer', [P, Z, P, Z, Z], Z)
bound_v = api('encodeVertexBufferBound', [Z, Z], Z)
dec_v = api('decodeVertexBuffer', [P, Z, Z, P, Z], I)
enc_i = api('encodeIndexBuffer', [P, Z, P, Z], Z)
bound_i = api('encodeIndexBufferBound', [Z, Z], Z)
dec_i = api('decodeIndexBuffer', [P, Z, Z, P, Z], I)
enc_s = api('encodeIndexSequence', [P, Z, P, Z], Z)
bound_s = api('encodeIndexSequenceBound', [Z, Z], Z)
dec_s = api('decodeIndexSequence', [P, Z, Z, P, Z], I)


def vertex(raw, count, stride):
    encoded = C.create_string_buffer(bound_v(count, stride))
    size = enc_v(encoded, len(encoded), raw, count, stride)
    assert size > 0
    compressed = encoded.raw[:size]
    assert compressed[0] == 0xa0
    decoded = C.create_string_buffer(len(raw))
    assert dec_v(decoded, count, stride, compressed, size) == 0
    assert decoded.raw == raw
    return compressed, decoded.raw


def index(values, stride, triangles):
    bound, encode, decode = (bound_i, enc_i, dec_i) if triangles else (bound_s, enc_s, dec_s)
    seq = (U * len(values))(*values)
    encoded = C.create_string_buffer(bound(len(values), max(values) + 1))
    size = encode(encoded, len(encoded), seq, len(values))
    assert size > 0
    compressed = encoded.raw[:size]
    assert compressed[0] == (0xe1 if triangles else 0xd1)
    decoded = C.create_string_buffer(len(values)*stride)
    assert decode(decoded, len(values), stride, compressed, size) == 0
    return compressed, decoded.raw


def save(name, pair):
    for suffix, data in zip(('encoded', 'decoded'), pair):
        (ROOT / f'meshopt-{name}.{suffix}').write_bytes(data)


def filtered(name, floats, count, stride, bits, extra=()):
    filtered = C.create_string_buffer(count*stride)
    args = [P,Z,Z,I,P] + ([I] if extra else [])
    values = (C.c_float * len(floats))(*floats)
    api('encodeFilter'+name,args,None)(filtered, count, stride, bits, values, *extra)
    compressed, raw = vertex(filtered.raw, count, stride)
    decoded = C.create_string_buffer(raw, len(raw))
    api('decodeFilter'+name,[P,Z,Z],None)(decoded,count,stride)
    return compressed, decoded.raw


rng = random.Random(2269)
# Mixed zero/small/large byte deltas in multiple vertex blocks/partial groups.
raw = bytearray()
for i in range(619):
    raw.extend([0, (i//7)&255, i&255, (255-i)&255, (i*3)&255, (i//16*17)&255, rng.randrange(256), rng.randrange(256)])
    raw.extend(bytes((j * 17 + (i // 5 if j % 3 == 0 else i*j)) & 255 for j in range(16)))
save('attributes', vertex(bytes(raw), 619, 24))
# Local grid triangles stress edge/vertex FIFO reuse; append free indices and
# restarts. The reference decoder gives canonical triangle cyclic ordering.
values = []
for j in range(16):
    for i in range(16):
        a = j*17+i
        values.extend([a,a+1,a+17,a+17,a+1,a+18])
values.extend([900,42,899, 0,1,2, 1,3,2])
save('triangles', index(values, 2, True))
values = [x for i in range(300) for x in (i, 200000-i)] + [7, 0, 10000000, 3, 10, 0]
save('indices', index(values, 4, False))
normal = []
quat = []
for _ in range(67):
    v = [rng.uniform(-1,1) for _ in range(3)]
    n = math.sqrt(sum(x*x for x in v)); normal.extend([x/n for x in v] + [1])
    v = [rng.uniform(-1,1) for _ in range(4)]
    n = math.sqrt(sum(x*x for x in v)); quat.extend([x/n for x in v])
save('oct8', filtered('Oct',normal,67,4,8))
save('oct16', filtered('Oct',normal,67,8,12))
save('quat', filtered('Quat',quat,67,8,12))
save('exp', filtered('Exp',[rng.uniform(-100,100) for _ in range(67*3)],67,12,24,(0,)))


def make_glb(mode, fallback=False):
    old = (ROOT / 'colors-skinned.glb').read_bytes()
    n = struct.unpack_from('<I',old,12)[0]
    doc = json.loads(old[20:20+n]); raw = old[28+n:]
    compressed = bytearray()
    for i, view in enumerate(doc['bufferViews']):
        accessor = doc['accessors'][i]
        stride = view['byteLength']//accessor['count']
        data = raw[view['byteOffset']:view['byteOffset']+view['byteLength']]
        if accessor['type'] == 'SCALAR':
            width = 2 if accessor['componentType']==5123 else 4
            values = list(struct.unpack('<' + ('H' if width == 2 else 'I')*accessor['count'], data))
            packed, expected = index(values,width,mode == 'TRIANGLES')
            assert expected == data  # this tiny fixture has canonical order
            codec = mode
        else:
            packed, expected = vertex(data,accessor['count'],stride)
            codec = 'ATTRIBUTES'
        view['buffer'] = 1
        view['extensions'] = {'EXT_meshopt_compression': dict(buffer=0,byteOffset=len(compressed),byteLength=len(packed),byteStride=stride,count=accessor['count'],mode=codec)}
        compressed.extend(packed)
        compressed.extend(bytes(-len(compressed)%4))
    doc['buffers'] = [dict(byteLength=len(compressed)), dict(byteLength=len(raw))]
    doc['extensionsUsed'] = ['EXT_meshopt_compression']
    if fallback:
        doc['buffers'][1]['uri'] = 'meshopt-fallback.bin'
        (ROOT/'meshopt-fallback.bin').write_bytes(raw)
    else:
        doc['buffers'][1]['extensions'] = {'EXT_meshopt_compression': {'fallback': True}}
        doc['extensionsRequired'] = ['EXT_meshopt_compression']
    meta = json.dumps(doc,separators=(',',':'),allow_nan=False).encode()
    meta += b' '*(-len(meta)%4)
    name = 'meshopt-optional.glb' if fallback else 'meshopt-'+mode.lower()+'.glb'
    (ROOT/name).write_bytes(struct.pack('<4sII',b'glTF',2,28+len(meta)+len(compressed)) + struct.pack('<I4s',len(meta),b'JSON')+meta + struct.pack('<I4s',len(compressed),b'BIN\0')+compressed)

make_glb('TRIANGLES')
make_glb('INDICES')
make_glb('TRIANGLES',True)
