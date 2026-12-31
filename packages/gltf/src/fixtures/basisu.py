#!/usr/bin/env python3
"""Build original CC0 core + KHR_texture_basisu fixtures.
Khronos KTX Software encoded the reference pixels in the images package.
Run again from any directory after regenerating that package's tiny fixtures.
"""
import json
from pathlib import Path
import shutil
import struct
from copy import deepcopy

HERE = Path(__file__).resolve().parent
KTX = HERE.parents[2] / "images" / "src" / "fixtures" / "ktx2"
# In a split worktree point this to the images package's fixture directory.
import sys
if len(sys.argv) > 1:
    KTX = Path(sys.argv[1])
names = ["etc1s-color", "uastc-data"]
for name in names:
    for suffix in [".ktx2", ".rgba"]:
        shutil.copyfile(KTX / (name + suffix), HERE / (name + suffix))
shutil.copyfile(KTX / "rgba-mips.ktx2", HERE / "rgba-mips.ktx2")

old = (HERE / "rich.glb").read_bytes()
length, = struct.unpack_from("<I", old, 12)
doc = json.loads(old[20:20+length])
buf = bytearray(old[28+length:])
assert len(buf) == 172
doc["extensionsUsed"] = ["KHR_texture_basisu"]
doc["materials"][0]["pbrMetallicRoughness"]["metallicRoughnessTexture"] = {"index": 1}
doc["textures"] = [
    {"source": 0, "sampler": 0, "extensions": {"KHR_texture_basisu": {"source": i+1}}}
    for i in range(2)
]
optional = deepcopy(doc)
optional["buffers"][0]["uri"] = "mesh.bin"
optional["images"] += [{"uri": name + ".ktx2", "mimeType": "image/ktx2"} for name in names]
(HERE / "basis-optional.gltf").write_text(json.dumps(optional, separators=(",", ":")))
doc["extensionsRequired"] = ["KHR_texture_basisu"]
for tex in doc["textures"]:
    del tex["source"]
for name in names:
    asset = (HERE / (name + ".ktx2")).read_bytes()
    doc["images"].append({"bufferView": len(doc["bufferViews"]), "mimeType": "image/ktx2"})
    doc["bufferViews"].append({"buffer": 0, "byteOffset": len(buf), "byteLength": len(asset)})
    buf.extend(asset)
    buf.extend(b"\0" * (-len(buf) % 4))
doc["buffers"][0]["byteLength"] = len(buf)
header = json.dumps(doc, separators=(",", ":")).encode()
header += b" " * (-len(header) % 4)
data = struct.pack("<III", 0x46546C67, 2, 28 + len(header) + len(buf))
data += struct.pack("<II", len(header), 0x4E4F534A) + header
data += struct.pack("<II", len(buf), 0x004E4942) + buf
(HERE / "basis-required.glb").write_bytes(data)
