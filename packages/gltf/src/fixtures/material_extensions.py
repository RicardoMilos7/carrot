"""Original extension metadata on the CC0 rich.glb fixture; no dependencies."""
import json
from pathlib import Path
import struct

ROOT = Path(__file__).parent
old = (ROOT / 'rich.glb').read_bytes()
length = struct.unpack_from('<I', old, 12)[0]
doc = json.loads(old[20:20+length])
binary = old[28+length:]
transform = 'KHR_texture_transform'
unlit = 'KHR_materials_unlit'
strength = 'KHR_materials_emissive_strength'
other = 'EXAMPLE_vendor_note'
doc['extensionsUsed'] = [transform, unlit, strength, other]
doc['extensionsRequired'] = [transform, unlit, strength]
doc['nodes'][0]['extensions'] = {other: {'text': 'ignore optional metadata', 'list': [1, {'nested': True}]}}
doc['meshes'][0]['primitives'][0]['attributes']['TEXCOORD_1'] = 2
mat = doc['materials'][0]
pbr = mat['pbrMetallicRoughness']
pbr['baseColorTexture']['extensions'] = {transform: {'offset': [0.25, 0.5], 'scale': [2, -1],
                                                     'rotation': 1.5707963267948966, 'texCoord': 1},
                                        other: {'ignored': 'ok'}}
pbr['metallicRoughnessTexture'] = {'index': 0, 'extensions': {transform: {'offset': [1, 2]}}}
mat['normalTexture'] = {'index': 0, 'scale': .75, 'extensions': {transform: {'rotation': -1.5707963267948966}}}
mat['occlusionTexture'] = {'index': 0, 'strength': .25, 'extensions': {transform: {'scale': [-2, 3]}}}
mat['emissiveTexture'] = {'index': 0, 'extensions': {transform: {}}}
mat['emissiveFactor'] = [.25, .5, 1]
mat['alphaMode'] = 'MASK'
mat['alphaCutoff'] = .4
mat['extensions'] = {strength: {'emissiveStrength': 8}}
doc['materials'].append({'name': 'Independent unlit material', 'alphaMode': 'MASK', 'alphaCutoff': .6,
                         'pbrMetallicRoughness': {'baseColorTexture': {'index': 0}},
                         'extensions': {unlit: {}}})
doc['materials'].append({'name': 'Independent plain material'})
meta = json.dumps(doc, separators=(',', ':'), allow_nan=False).encode()
meta += b' ' * (-len(meta) % 4)
(ROOT / 'material-extensions.glb').write_bytes(
    struct.pack('<4sII', b'glTF', 2, 28+len(meta)+len(binary)) +
    struct.pack('<I4s', len(meta), b'JSON') + meta + struct.pack('<I4s', len(binary), b'BIN\0') + binary)
