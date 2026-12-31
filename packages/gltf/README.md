# glTF scenes

Load a bounded, local subset of [glTF 2.0](https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html)
or its binary GLB container. The loaders consume caller-provided bytes and own
every returned list and string, so the input bytes and asset list may be
dropped after loading. They do not open asset paths, make network requests, or
create GPU resources. Native Draco geometry may load a preinstalled decoder library. Supply an explicit asset list for external relative buffers and
images; the embedded GLB BIN chunk needs no separate asset. This is not a full
glTF implementation: sparse accessors, `data:` URIs, `extras`, and unknown
required extensions are errors. Optional unknown extension objects are ignored
so a core representation remains usable.

There are three loaders with the same input and limits:

- `load` flattens the scene into world-space triangles with one color each. It
  refuses a file with normals, texture coordinates, vertex colors, textures or any animated
  field, because its result cannot hold them.
- `load_model` keeps the static file's structure: meshes with indices, normals,
  tangents, texture coordinates and vertex colors, node transforms, metallic-roughness
  materials, samplers, and the encoded images. Animations, skins and morph
  targets are explicitly refused with a `load_animated` hint rather than
  dropped.
- `load_animated` (also `load_animated_model` and `load_scene`) returns typed
  nodes, animation channels and samplers, skins, joint weights and morph
  targets. It accepts static files too, with empty animation and skin lists.

## Load normals, texture coordinates and textures

```carrot
use gltf.{Asset, load_model}

fn show(glb: [u8]): Result<()> {
    let model = load_model(glb, &List<Asset>.new())?
    for instance in model.instances.iter() {
        for primitive in model.meshes[instance.mesh].primitives.iter() {
            for i in primitive.indices.iter() {
                let position = instance.position(primitive.positions[i as usize])
                if let Option.Some(normals) = primitive.normals {
                    let normal = instance.normal(normals[i as usize])
                    println("{position[0]} {normal[1]}")
                }
            }
        }
    }
    for image in model.images.iter() {
        println("{image.format:?}: {image.bytes.len()} bytes")
    }
    Result.Ok(())
}
```

Mesh data is in local coordinates and is stored once; an `Instance` holds the
transform. `Instance.normal` stays correct under a non-uniform scale, and
`Instance.mirrored` says when front faces turn clockwise. An attribute that the
file lacks is `None` (or an empty `texcoords` or `colors` list): the loader never invents
one. Vertex `i` is element `i` of the file's accessors, and `indices` always has
three entries per triangle.

`Primitive.colors` preserves consecutive `COLOR_0` through `COLOR_7` sets as
linear RGBA values, one per local vertex. Core glTF float and normalized
unsigned-byte/short RGB or RGBA accessors are supported; RGB has alpha 1.
Color set zero multiplies the linear material base factor and decoded base
texture componentwise, including alpha for a masked or blended material.
Other sets are returned for applications that use them. Gaps, mismatched
counts, invalid normalization/stride and nonfinite or out-of-range values are
rejected; the flattened loader refuses per-vertex color.

### Material extensions

`KHR_texture_transform` is preserved on each individual material texture
reference, including base color, metallic-roughness, normal, occlusion and
emissive. `TextureRef.texcoord` is the effective UV set, `base_texcoord` the
core fallback, `override_texcoord` the optional extension override, and
`transform.apply(uv)` applies scale, then rotation in radians, then offset in
glTF's top-left image UV coordinates. Negative scales are allowed. The loader
checks the transform and the effective referenced UV set, including overrides.

`KHR_materials_unlit` sets `Material.unlit`: use the material's base color,
base texture and vertex color without illumination, retaining alpha coverage.
`KHR_materials_emissive_strength` supplies `Material.emissive_strength` (1 by
default), and `Material.emission()` multiplies the core linear emissive factor
without clipping to an LDR range. A renderer multiplies the result by the
emissive texture. These extensions are mutually exclusive on a material as
required by the Khronos specification. Both rich loaders accept each supported
extension as optional or required; the flattened loader refuses material
extensions it cannot represent. This is model metadata, not an automatic
shader implementation.

Decode an image with the `images` package: `images.decode(image.bytes.as_slice())`.
Base color and emissive images are sRGB; the others are linear. A texture without
a sampler repeats, which is `Sampler.new()`. A material index of `None` means
`Material.new()`.

### KTX2 / Basis Universal material textures

The rich loaders recognize `KHR_texture_basisu` on textures with external URI
or embedded `image/ktx2` buffer views. Each `Image` holds the original encoded
bytes. For KTX2, its `ktx2` field also holds validated dimensions, data format
and color-space descriptors, compression encoding and all mip-level ranges.
The loader checks the Khronos Basis profile (2D, block-aligned base dimensions,
straight alpha, orientation, channel layouts and color primaries). Base-color
and emissive maps require sRGB/BT.709 descriptors; non-color maps require
linear/unspecified primaries. These checks also apply when using a fallback.

```carrot
use gltf.{Asset, load_model}
use images

fn texture_pixels(data: [u8], assets: &List<Asset>, index: usize): Result<images.Image> {
    let model = load_model(data, assets)?
    assert(index < model.textures.len())
    let tex = &model.textures[index]
    let source = &model.images[tex.image]
    Result.Ok(images.decode(source.bytes.as_slice())?)
}
```

`Texture.image` is the effective image index. `basisu_image` preserves the
compressed alternative, and `fallback_image` preserves the optional core
PNG/JPEG index. With the native KTX Software decoder installed or the browser
Basis adapter registered (see the images package's KTX2 documentation), the
effective index selects Basis. Without a decoder, an optional extension selects its valid core
fallback; a required extension or an optional extension without its mandatory
fallback is an explicit error. The loader never silently selects a fallback
for malformed extension metadata or file ranges. Pixel bitstreams are
transcoded only when the app calls `images.decode` or `images.decode_ktx2`;
decoding returns its own error if the bitstream is invalid. The latter also
accepts a `mip:` index for prefiltered mip levels. No GPU objects are created.

The portable KTX2 metadata checks and raw/Zlib/Zstandard raster paths need no
provider. Basis transcoding requires the native KTX Software library
(`CARROT_KTX_LIBRARY`) or an initialized local Khronos `libktx_read` browser
module. Register the images adapter (`packages/images/browser/basis.mjs`) before the
guest first loads a model, using the same host registry as the rest of the app:

```js
import { instantiate } from "./app.mjs";
import { ktxBasisFunctions } from "./basis.mjs";

// Load bundled libktx_read.js as a classic script before this module.
// Supply the bundled local .wasm bytes; no runtime downloader is needed.
const ktx = await globalThis.createKtxReadModule({
    wasmBinary: bundledKtxReadWasmBytes,
});
const app = await instantiate(undefined, {
    functions: ktxBasisFunctions(ktx),
});
app.run();
```

With this provider, `load_model` and `load_animated` select Basis even for a
required compressed-only GLB on `wasm32-browser`; the byte-based images APIs
decode its ETC1S/UASTC mip levels through bounded host transfers. Without it,
use optional Basis textures with a valid core PNG/JPEG fallback; required
Basis remains an explicit error. The loader chooses the image per model load,
so register before loading, not after. This library supplies RGBA pixels, not
automatic device-specific BC/ETC/ASTC transcodes or texture streaming.

The browser smoke checker uses the official local `libktx_read` module,
original embedded and external glTF assets, and the same host adapter. It checks
all three mips of both original ETC1S/UASTC textures (exact reference bytes),
including static and animated loader paths, and repeats without the provider
to verify PNG fallback and required-extension refusal.

```sh
carrot build packages/gltf/browser/check --target wasm32-browser --release
node packages/gltf/browser/check/verify.mjs /path/libktx_read.js /path/libktx_read.wasm gltf_basis_browser_check.mjs
```


Merge other app host functions into the same `functions` registry if needed.

The rich loaders probe the optional decoder lazily, once per model, rather
than once per texture reference. The `basis_load` example exercises 1,024
texture objects referencing just three encoded images, with no pixel
transcoding. Run from the repository root with a working native provider:

```sh
CARROT_KTX_LIBRARY=/absolute/path/to/libktx.so.4 carrot run packages/gltf \
  --example basis_load --release -- "$PWD/packages/gltf/src/fixtures"
```

On Linux x86-64, before process-wide native provider caching was added, a
Release build with Khronos libktx 4.4.2 (three ABBA groups,
six new processes per implementation, seven loads per process) reduced
median first-load time from 3.886 to 2.438 ms and median subsequent load
time from 2.091 to 0.836 ms (36 warm loads per implementation, 60% lower).
These timings cover parsing and image-reference resolution, not pixel decoding
or GPU upload. Every run checked the effective texture indices and image count.

### Meshopt-compressed views

Both rich loaders and the flattened loader recognize the ratified
`EXT_meshopt_compression` bufferView extension. The pure scalar Carrot decoder
handles all three EXT bitstream modes (attribute v0, triangle/index-sequence
v1) and the standard octahedral, quaternion and exponential postfilters.
Required URI-less virtual fallback buffers are validated but never allocated;
optional files can retain the original core data. Each compressed view is
expanded into a checked owned buffer; its compressed source range and exact
output size must match, and resolved plus expanded bytes share the caller's
`buffer_bytes` budget. Repeated decoded views are charged separately. Invalid
bitstreams are rejected, not silently replaced by unrelated geometry.

The pure scalar meshopt decoder itself has no C/C++/JavaScript dependency.
The separate experimental `KHR_meshopt_compression` extension and signed
quantized attributes requiring `KHR_mesh_quantization` remain unsupported.

### Draco-compressed primitives

Native releases include a locked, versioned Draco decode provider built from
Apache-2.0 licensed `draco-core` 2.7.0 (see the provider's license and source
notice in `crates/carrot_draco_provider/NOTICE.md`). There is no runtime
downloader. Required and optional `KHR_draco_mesh_compression` primitives in
the loader's supported TRIANGLES mode preserve positions, normals, tangents,
UV/color sets, index order and skin correspondence. All three loaders share the
same materialization path. Unindexed primitives expand to face draw order; an
indexed primitive keeps its decoded point/index correspondence.

The declared accessor shapes, unique attribute IDs, vertex/triangle counts,
compressed view range, and output byte budget are checked before decoding.
Malformed streams are refused rather than silently accepting a different
fallback when an installed decoder reports failure. The decoder owns its
work buffers; it cannot access asset paths or the network. Expanded accessor
bytes share the resolved buffer cap, with cumulative decoded output also
subject to the geometry limit. Existing typed-reader checks still apply.

`gltf.draco_available()` reports if a compatible native provider can be
opened or a compatible browser provider is registered. For an application distributed outside the Carrot installation,
place the matching provider beside the executable or in its `lib/` directory.
From a Carrot source checkout, run:

```sh
cargo build --locked --release -p carrot_draco_provider
# Linux example; macOS uses libcarrot_draco.dylib, Windows carrot_draco.dll.
export CARROT_GLTF_DRACO_LIBRARY="$PWD/target/release/libcarrot_draco.so"
carrot test packages/gltf --filter Draco
```

For browser applications, build the same locked provider as a separate,
freestanding Wasm module once, and serve it with your own application assets.
The pinned decoder retains its point, face and decoded-byte ceilings; the
Wasm linear memory is independently limited to 512 MiB by the build flag.

```sh
rustup target add wasm32-unknown-unknown
RUSTFLAGS="-C link-arg=--max-memory=536870912" cargo build --locked --release \
  -p carrot_draco_provider --target wasm32-unknown-unknown
# Output: target/wasm32-unknown-unknown/release/carrot_draco.wasm
```

Copy that local module and `gltf/browser/draco.mjs` into the app's assets.
Initialize the provider **before** the Carrot guest starts, and register it
alongside the app's own host functions. There is no runtime downloader:

```javascript
import { instantiate } from "./app.mjs";
import { dracoFunctions } from "./draco.mjs";
const { instance } = await WebAssembly.instantiateStreaming(
    fetch("./carrot_draco.wasm"), {}
);
const app = await instantiate(undefined, {
    functions: { ...dracoFunctions(instance) },
});
app.run();
```

For a local/offline bundle, use `WebAssembly.instantiate(bytes, {})` instead
of fetch. Each registry bounds input and output independently (32 MiB by
default, configurable to 128 MiB), permits one active decode, and copies
chunks smaller than the browser host's 1 MiB message limit. No decoder or
registry is initialized implicitly. On WASI or an unconfigured browser, an
optional Draco file with genuine uncompressed core geometry still works, while
a compressed-only file returns an explicit unavailable-decoder error. The
fixture generator uses Google's independent Draco decoder; the native and
configured browser tests compare sequential and edge-breaker geometry,
normalized colors, skin correspondence and index order to that oracle.

### Set a caller's finite load budget

`LoadLimits.new()` preserves the original 1 MiB JSON, 32 MiB resolved buffer,
4,096 node, 100,000 triangle, 300,000 vertex, 128 image and 32 MiB image-copy
limits by default. It also bounds cumulative owned decoded payload to 256 MiB,
counts metadata resources, and caps per-primitive and cumulative morphs,
animation channels/samplers/keyframes and skin joints. The animated budgets
count separate copies of shared input views; the rich loaders count each mesh
once, while `load` counts its expanded triangles. Depth remains capped at 64
nodes regardless of the total node budget.

```carrot
use gltf.{Asset, LoadLimits, load_model}
fn load_landscape(data: [u8], assets: &List<Asset>): Result<gltf.Model> {
    let mut limits = LoadLimits.new()
    limits.triangles = 1000000
    limits.vertices = 500000
    limits.buffer_bytes = 128 * 1024 * 1024
    limits.glb_bytes = 130 * 1024 * 1024
    Result.Ok(load_model(data, assets, limits)?)
}
```

All three loaders (and animated aliases) receive a copy of the `LoadLimits`.
`GltfError.Limit` distinguishes an exhausted caller budget or invalid options
from `GltfError.Invalid` malformed/unsupported data. Hard ceilings reject
unlimited settings (up to 16 MiB JSON, 530 MiB container, 512 MiB each of
resolved buffers/encoded image copies/decoded numeric payload, 65,536 nodes,
and 4 million vertices and triangles). Count limits are checked before the
corresponding output allocations; the typed JSON metadata itself is bounded
by the input byte and hard DOM limits. The decoded budget counts owned
position, normal, tangent, UV, color, index, morph, skin and animation arrays,
with conservative node/channel/joint charges. It is not a process peak or a
promise of RAM availability: list capacity, parser metadata, transient input,
and image-pixel decoding by `images` require their own memory budgeting.

The runnable `large_load` example (`carrot run packages/gltf --example large_load
--release`) exercises 100,001 triangles stored with only three POSITION
vertices and a 300,039-byte source buffer. The explicit decoded-payload limit
is 1,200,128 bytes. On the pinned Linux x86-64 Release build, three independent
processes loaded it in 2.571, 4.009 and 3.835 ms with observed whole-process
peak RSS of 3,596–3,636 KiB (`wait4`); three `empty` process controls peaked at
3,240–3,432 KiB. These are small cloud-process observations, not a hard memory
bound or target-hardware benchmark; the exact budget tests independently
check allocation refusal before decoding output arrays.

## Sample animations, skinning and morph targets

```carrot
use gltf.{Asset, Interpolation, TargetPath, load_animated}

fn show(glb: [u8]): Result<()> {
    let scene = load_animated(glb, &List<Asset>.new())?
    assert(scene.skins.len() <= scene.nodes.len())
    for animation in scene.animations.iter() {
        for channel in animation.channels.iter() {
            let sampler = &animation.samplers[channel.sampler]
            let target = channel.target.path
            if target == TargetPath.Weights && sampler.interpolation == Interpolation.CubicSpline {
                println("{} keys for node {}", sampler.times.len(), channel.target.node)
            }
        }
    }
    if scene.animations.is_empty() {
        return Result.Ok(())
    }
    // A pose owns its node snapshots; sample again without mutating the scene.
    let half = scene.sample(0, 0.5)?
    let top = scene.world_vertex(&half, 0, 0, 2)?
    println("top vertex: {top[0]} {top[1]} {top[2]}")
    Result.Ok(())
}
```

`load_animated` returns `AnimatedModel` (alias `AnimatedScene`):

- `nodes` holds every file node in order with its local translation, unit
  rotation quaternion, scale, optional matrix, children, mesh, skin and morph
  weight overrides. The selected scene's roots are in `roots`.
- `animations` holds instances of `Animation`, with `AnimationChannel` entries
  carrying an `AnimationTarget { node, path }` and `AnimationSampler` entries
  whose `path` is `TargetPath.Translation`, `Rotation`, `Scale` or `Weights`.
  Each sampler owns its strictly increasing `times` and flat row-major `values`
  (`width` floats per row: 3, 4, or the target mesh's morph target count).
  `Interpolation` is `Step`, `Linear` or `CubicSpline`; cubic samplers store
  three rows per keyframe in glTF's in-tangent, value, out-tangent order.
- `skins` holds each `Skin`'s `joints` node indices, optional `skeleton` node,
  and one `inverse_bind` 4x4 matrix per joint (identity when the file omits
  them). `Primitive.joints` and `Primitive.joint_weights` carry JOINTS_0 and
  WEIGHTS_0.
- `meshes` reuses `Mesh` and `Primitive`, adding per-mesh default `weights` and
  per-primitive `targets`. Each `MorphTarget` exposes optional position, normal
  and tangent delta lists.

`AnimatedModel.sample(animation, time)` samples into an owned `Pose`: missing
channels keep the file's base values, channels replace the target property,
times before the first key clamp to the first key and times after the last
clamp to the last. STEP holds the earlier key, LINEAR interpolates vectors and
weights and uses shortest-path slerp for rotations, and CUBICSPLINE applies
glTF's Hermite formula with the tangent rows and normalizes rotations.
`sample_static()` returns the base pose with no channels applied.
`world_vertex(pose, node, primitive, vertex)` applies morph position deltas and,
for a skinned node, the glTF skinning sum
`pose.world[joint] * inverse_bind[joint]` with the vertex's four weights; an
unskinned node uses `pose.world[node]`. Poses borrow nothing from the scene, so
callers can keep them and sample other times independently.

The loader rejects malformed or oversize input with a diagnostic: accessor
ranges and types, vertex and output counts, non-finite times or values,
non-increasing times, non-unit rotation keys, unsupported interpolation or
paths, duplicate channels, matrix-node animation, cyclic or multiply-parented
node graphs, invalid joint indices, unnormalized skin weights and unsupported
morph target attributes. It also limits animations to 1,024 per file, samplers
and channels to 16,384 per animation, keys to 1,000,000 per sampler, skins to
1,024, and morph targets to 64 per mesh.

The package includes portable tests for the browser target (as well as native provider tests): `carrot
test --offline --target wasm32-browser --release packages/gltf`.

## Run the offline example

From the repository root:

```sh
carrot test --offline packages/gltf/examples/offscreen
carrot run --offline packages/gltf/examples/offscreen -- preview.png
```

The example embeds an authored triangle in both formats and uses the existing
`graphics.Canvas` path rasterizer. It consumes the loader's geometry and base
color after node translation; it doesn't parse the mesh twice or substitute
hard-coded render coordinates. Tests compare all pixels across the two
containers, check foreground and background pixels, and round-trip the image
through PNG. This is an orthographic XY preview, not a 3D renderer.

![Software-rendered glTF fixture: a cyan triangle on a navy background](https://raw.githubusercontent.com/RicardoMilos7/carrot/main/packages/gltf/examples/offscreen/preview.png)
