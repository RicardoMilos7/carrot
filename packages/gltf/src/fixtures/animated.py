"""Rebuild two original CC0 animated glTF 2.0 models; no external dependencies."""
import json
from pathlib import Path
import struct

root = Path(__file__).parent
def model(rig):
    views, acc, binary = [], [], bytearray()
    def stream(kind, count, layout, values, component=5126, **metadata):
        raw = struct.pack("<" + layout, *values)
        views.append(dict(buffer=0, byteOffset=len(binary), byteLength=len(raw)))
        binary.extend(raw + bytes(-len(raw) % 4))
        acc.append(dict(bufferView=len(views)-1, componentType=component, type=kind, count=count, **metadata))
        return len(acc)-1

    # One original green leaf in the XY plane. At t=.5 its translation.x is 1.
    pos = stream("VEC3", 3, "9f", [-.5, 0, 0, .5, 0, 0, 0, 1, 0], min=[-.5, 0, 0], max=[.5, 1, 0])
    times = stream("SCALAR", 2, "2f", [0, 1], min=[0], max=[1])
    translate = stream("VEC3", 2, "6f", [0, 0, 0, 2, 0, 0])
    primitive = dict(attributes={"POSITION":pos}, material=0)
    mesh = dict(primitives=[primitive])
    moving = dict(name="Leaf", mesh=0)
    nodes = [moving]
    roots = [0]
    samplers = [dict(input=times, output=translate, interpolation="LINEAR")]
    channels = [dict(sampler=0, target=dict(node=0, path="translation"))]
    extra = {}
    if rig:
        # The skin's one joint moves independently of the mesh node. For the
        # skinned fixture route the root translation to the joint, not the mesh.
        nodes.append(dict(name="Stem"))
        roots.append(1)
        moving["skin"] = 0
        channels[0]["target"]["node"] = 1
        primitive["attributes"]["JOINTS_0"] = stream("VEC4", 3, "12B", [0]*12, component=5121)
        primitive["attributes"]["WEIGHTS_0"] = stream("VEC4", 3, "12f", [1,0,0,0]*3)
        delta = stream("VEC3", 3, "9f", [0,0,0, 0,0,0, 0,.5,0], min=[0,0,0], max=[0,.5,0])
        primitive["targets"] = [{"POSITION":delta}]
        mesh["weights"] = [0]
        weights = stream("SCALAR", 2, "2f", [0, 1])
        samplers.append(dict(input=times, output=weights, interpolation="LINEAR"))
        channels.append(dict(sampler=1, target=dict(node=0, path="weights")))
        extra["skins"] = [dict(name="Stem rig", joints=[1], skeleton=1)]
    doc = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=roots)], nodes=nodes,
               meshes=[mesh], materials=[dict(pbrMetallicRoughness=dict(baseColorFactor=[.2,.8,.25,1],
                                                                     metallicFactor=0, roughnessFactor=1))],
               animations=[dict(name="Unfurl", samplers=samplers, channels=channels)],
               buffers=[dict(byteLength=len(binary))], bufferViews=views, accessors=acc, **extra)
    meta = json.dumps(doc, separators=(",", ":"), allow_nan=False).encode()
    meta += b" " * (-len(meta) % 4)
    return (struct.pack("<4sII", b"glTF", 2, 28+len(meta)+len(binary)) +
            struct.pack("<I4s",len(meta),b"JSON") + meta + struct.pack("<I4s",len(binary),b"BIN\0") + binary)

if __name__ == "__main__":
    for name, rig in (("animated-translation.glb", False), ("animated-skin-morph.glb", True)):
        (root / name).write_bytes(model(rig))
