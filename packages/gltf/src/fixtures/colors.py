"""Original CC0 glTF 2.0 vertex-color fixtures. No external dependencies."""
import json
from pathlib import Path
import struct

ROOT = Path(__file__).parent


def make(skinned: bool) -> bytes:
    binary = bytearray()
    views, accessors = [], []

    def stream(kind, count, layout, values, component=5126, stride=None, **extra):
        data = struct.pack("<" + layout, *values)
        view = dict(buffer=0, byteOffset=len(binary), byteLength=len(data))
        if stride is not None:
            view["byteStride"] = stride
        views.append(view)
        binary.extend(data + bytes(-len(data) % 4))
        accessors.append(dict(bufferView=len(views)-1, componentType=component,
                              count=count, type=kind, **extra))
        return len(accessors)-1

    attrs = {
        "POSITION": stream("VEC3", 4, "12f", [0,0,0, 1,0,0, 0,1,0, 1,1,0], min=[0,0,0], max=[1,1,0]),
        "NORMAL": stream("VEC3", 4, "12f", [0,0,1]*4),
        "TEXCOORD_0": stream("VEC2", 4, "8f", [0,0, 1,0, 0,1, 1,1]),
        "COLOR_0": stream("VEC3", 4, "12f", [1,0,.5, 0,1,0, .25,.5,.75, 0,0,1]),
        "COLOR_1": stream("VEC4", 4, "16B", [255,128,0,0, 0,255,128,127, 0,0,255,255, 1,2,3,4], 5121, normalized=True),
        # VEC3 byte/short vertex elements are padded to four-byte alignment.
        "COLOR_2": stream("VEC3", 4, "3H2x"*4, [65535,32768,0, 0,65535,0, 1,2,3, 0,0,65535], 5123, 8, normalized=True),
        "COLOR_3": stream("VEC4", 4, "16f", [.25,.5,.75,0, 1,0,0,.25, 0,1,0,.5, 0,0,1,1]),
        "COLOR_4": stream("VEC3", 4, "3Bx"*4, [255,128,0, 0,255,0, 1,2,3, 0,0,255], 5121, 4, normalized=True),
        "COLOR_5": stream("VEC4", 4, "16H", [65535,32768,0,0, 0,65535,32768,32767, 0,0,65535,65535, 1,2,3,4], 5123, normalized=True),
    }
    indices = stream("SCALAR", 6, "6H", [0,1,2,2,1,3], 5123)
    nodes = [dict(mesh=0)]
    roots = [0]
    extra = {}
    if skinned:
        attrs["JOINTS_0"] = stream("VEC4", 4, "16B", [0]*16, 5121)
        attrs["WEIGHTS_0"] = stream("VEC4", 4, "16f", [1,0,0,0]*4)
        nodes[0]["skin"] = 0
        nodes.append(dict(name="joint"))
        roots.append(1)
        extra["skins"] = [dict(joints=[1], skeleton=1)]
    doc = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=roots)], nodes=nodes,
               meshes=[dict(primitives=[dict(attributes=attrs, indices=indices, material=0)])],
               materials=[dict(alphaMode="MASK", alphaCutoff=.5)], buffers=[dict(byteLength=len(binary))],
               bufferViews=views, accessors=accessors, **extra)
    meta = json.dumps(doc, separators=(",", ":"), allow_nan=False).encode()
    meta += b" " * (-len(meta) % 4)
    return (struct.pack("<4sII", b"glTF", 2, 28+len(meta)+len(binary)) +
            struct.pack("<I4s",len(meta),b"JSON") + meta + struct.pack("<I4s",len(binary),b"BIN\0") + binary)


if __name__ == "__main__":
    for name, skinned in (("colors.glb", False), ("colors-skinned.glb", True)):
        (ROOT / name).write_bytes(make(skinned))
