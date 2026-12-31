# Fixtures

`plain.glb` (524 bytes) and `rich.glb` (1,144 bytes) are original CC0-1.0 files, copied unchanged from
[Sprout's gltf-materials spike](https://github.com/RicardoMilos7/Sprout/tree/5710d543f3161666e33b8e203ca189d38c5c1358/spikes/gltf-materials/src/fixtures),
where `make.py` writes them. Both hold the same triangle and material factors. `rich.glb` adds three +Y
normals, three texture coordinates, and an embedded 2x2 PNG with a nearest, clamped sampler.

`animated-translation.glb` (976 bytes) and `animated-skin-morph.glb` (1,792 bytes) are original CC0-1.0
files written by `animated.py` and copied unchanged from
[Sprout's asset import fixtures](https://github.com/RicardoMilos7/Sprout/tree/20ebf6b694680462bfc48ed985dad2dfddf827cf/packages/asset_import/src/fixtures).
The first animates one node's translation from x=0 to x=2 and samples x=1 at t=0.5. The second
adds one skin joint, identity inverse bind, and one morph target; at t=0.5 its top vertex is
(1, 1.25, 0) in world space.

`colors.glb` and `colors-skinned.glb` are original CC0 fixtures generated
by `colors.py`. Two indexed triangles share four vertices with normals, UVs,
all six core RGB/RGBA float/normalized integer encodings (including padded
byte/short RGB strides), and a masked material. The second includes a joint
and weights. The test decoder independently asserts their exact channel
values, including zero alpha.
