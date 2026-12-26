# glTF static scenes

Load a bounded, local subset of [glTF 2.0](https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html)
or its binary GLB container. The loader consumes caller-provided bytes and
returns static triangles with world-space positions and base colors. It does
not open files, make network requests, or create GPU resources. Supply an
explicit asset list for external relative buffers and images; the embedded GLB
BIN chunk needs no separate asset. This is not a full glTF implementation:
animation, skinning, morph targets, vertex colors, sparse accessors, `data:`
URIs, extensions and `extras` are errors.

There are two loaders with the same input and limits:

- `load` flattens the scene into world-space triangles with one color each. It
  refuses a file with normals, texture coordinates or textures, because its
  result cannot hold them.
- `load_model` keeps the file's structure: meshes with indices, normals,
  tangents and texture coordinates, node transforms, metallic-roughness
  materials, samplers, and the encoded images.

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
file lacks is `None` (or an empty `texcoords` list): the loader never invents
one. Vertex `i` is element `i` of the file's accessors, and `indices` always has
three entries per triangle.

Decode an image with the `images` package: `images.decode(image.bytes.as_slice())`.
Base color and emissive images are sRGB; the others are linear. A texture without
a sampler repeats, which is `Sampler.new()`. A material index of `None` means
`Material.new()`.

The limits are 1 MiB of JSON, 32 MiB of buffers, 4,096 nodes, 100,000 triangles,
300,000 vertices, 128 images and 32 MiB of image bytes. They count each mesh
once, so check `model.instances` before copying a mesh for every placement.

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
