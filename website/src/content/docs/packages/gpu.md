---
title: GPU Rendering and Compute
description: Draw a frame, run a WGSL compute shader, and move data safely between Carrot and a GPU.
---

Import `gpu` directly. Desktop programs can use Vulkan, Metal, Direct3D 12
or OpenGL/GLES, depending on the installed provider and driver. On
`wasm32-browser`, use [browser WebGPU](#run-in-a-browser) instead. You don't
need a window or canvas to render an image or dispatch a compute shader.

## Persistent pipeline caches

Persistent driver caches are optional, not part of portable WebGPU. Request
`Features.pipeline_cache` only if the adapter advertises it. Current
wgpu-backed persistence is Vulkan-only where the driver and provider support
it; DX12, Metal, GL, browser WebGPU and older providers without the private
cache extension use normal uncached pipeline construction. DXC availability
does not mean DX12 persistence is implemented.

```carrot
use gpu.{Instance, Features, Device, ShaderModule, GpuError, ComputePipeline}

fn open(): Result<Device, GpuError> {
    let adapter = Instance.new()?.request_adapter()?
    let mut features = Features.none()
    features.pipeline_cache = adapter.features().pipeline_cache
    adapter.request_device(features)
}

fn compile(device: &Device, shader: &ShaderModule): Result<ComputePipeline, GpuError> {
    if let Result.Ok(cache) = device.pipeline_cache() {
        let pipeline = device.compute_pipeline_cached(shader, &cache)?
        let _bytes = cache.export_bytes()?
        // Persist bytes only in app-owned trusted storage, keyed by
        // device.pipeline_cache_identity(). Empty means nothing to store.
        Result.Ok(pipeline)
    } else {
        device.compute_pipeline(shader)
    }
}
```

Retain one cache while constructing multiple pipelines. The explicit
`compute_pipeline_with_layout_cached`, `render_pipeline_cached` and
`render_pipeline_with_layout_cached` methods accept the same shader, layout
and render configuration as ordinary methods. A cache cannot be used with a
different device, even when it has the same compatibility identity.

`Device.pipeline_cache_identity()` returns an optional 32-byte key including
adapter/backend, driver, provider/wgpu version and enabled features. Different
shader source, entry points and descriptors still go through normal provider
pipeline validation. `PipelineCache.export_bytes()` returns an opaque
integrity-checked envelope of at most 16 MiB plus 80 bytes; the empty list
means the provider has nothing to persist. Store this under the identity in
a location that only your application can write (use bounded reads and atomic
replacement). Loading is explicitly **unsafe**:
`device.pipeline_cache_from_trusted(bytes.as_slice())` requires a prior export
from trusted application-controlled storage. Never pass downloaded, mod,
user-supplied, or unauthenticated cache bytes. A checksum detects accidental
corruption, not an attacker able to recompute it. Oversize, stale, truncated
and wrong-identity exports fall back to an empty cache. `import_accepted()`
only reports envelope admission, not a driver cache hit or performance gain.
If provenance is uncertain, create an empty cache instead.

The native correctness gate `tests/check_gpu.py` starts two separate
processes and checks compute and pixel outputs, changed entry points/shaders,
explicit layouts, wrong device and rejected malformed cache envelopes.
Observed cold/warm construction times are not promises of a speedup.

## Pick a desktop adapter

The native provider is Carrot's `carrot_gpu_provider`, built directly on Rust
`wgpu` with a wgpu-native compatible C ABI. Use that provider rather than the
upstream gfx-rs/wgpu-native v29.0.1.1 binary, which lacks required entry points
such as `wgpuInstanceGetLastError`. Set `CARROT_WGPU_LIBRARY` to the absolute
path of the matching provider, or put it on the system library path. From a
Carrot source checkout you can build the release provider through Cargo with:

```sh
export CARROT_WGPU_LIBRARY="$(python3 packages/gpu/tools/provider.py target/wgpu)"
carrot run packages/gpu/examples/headless.ct -- Auto
```

The installer maps each supported host and mobile triple to its library name
(`wgpu_native.dll`, `libwgpu_native.so`, `libwgpu_native.dylib`, or the iOS
static archive), selects cdylib or staticlib as needed, refuses to overwrite a
different library, and reports a missing artifact. Mobile builds use it too;
see [Run on Android and iOS](#run-on-android-and-ios).

Use `Device.open(Backend.Auto)` for normal setup. Auto prefers hardware
and falls back to software. To inspect the available adapters first:

```carrot
use gpu.Instance

fn main() {
    match Instance.new() {
        Result.Ok(instance) => {
            let adapters = instance.enumerate_adapters().unwrap()
            for i in 0..adapters.len() {
                let info = adapters[i].info()
                println("{:?}: {} (software={})", info.backend, info.name, info.software)
            }
        },
        Result.Err(err) => println("GPU unavailable: {}", err),
    }
}
```

Request an adapter from the instance with `request_adapter()`. Pass
`Power.Low` for a lower-power device, or use `request_adapter(Power.High, true)`
to require a software adapter for testing. Inspect `adapter.features()` and
`adapter.limits()` before requesting nondefault capabilities. Unsupported
requirements return an error rather than silently selecting something else.

On Windows, run `python tests/check_gpu_backends.py` from a Visual Studio
Native Tools Command Prompt to include the C presentation shader check.
`cl.exe` on `PATH` alone is not enough: MSVC also needs the SDK/CRT `INCLUDE`
and `LIB` environment. In a plain shell, the backend matrix still runs and
the script explains why the optional C check was skipped.

## Draw a frame

A `QuadBatch` records rectangles, rounded corners and tinted images in
painter's order. Positions are physical pixels, top left first. Colors are
straight-alpha `0xRRGGBBAA`. One batch needs one draw, even when it contains
both solid and textured rectangles.

```carrot
use gpu.{Device, GpuError, QuadBatch}

fn draw(device: &mut Device): Result<(), GpuError> {
    let target = device.render_target(160, 96)?
    let white: [u8; 4] = [255, 255, 255, 255]
    let atlas = device.rgba_texture(1, 1, white[0..4])?
    let mut batch = QuadBatch.new()
    batch.rect(16.0, 16.0, 128.0, 64.0, 12.0, 0x36c98fff)
    batch.clip(24.0, 24.0, 112.0, 48.0)
    batch.rect(8.0, 44.0, 80.0, 8.0, 0.0, 0xffffffc0)
    device.draw_batch(&target, &batch, &atlas, 0x18202bff)?
    let image = device.read_rgba(&target)?
    println("{} RGBA bytes", image.len())
    Result.Ok(())
}

fn main() {
    if let Result.Ok(mut device) = Device.open() {
        draw(&mut device).unwrap()
    }
}
```

Keep the device, target and atlas for the next frame and reuse the batch
with `batch.clear()`. For images, pass normalized atlas edges to `batch.image`.
Update a same-sized atlas with `device.update_rgba` rather than recreating
the texture. To add one glyph, use `device.update_rgba_region` with its
rectangle and the byte stride of the source rows. Use `append_batch` to draw over existing content.

Both packed readback methods require copy-source usage. `read_rgba`
unpremultiplies a texture declared premultiplied, like a `QuadBatch` target.
`read_rgba_raw` ignores the declaration and keeps exact channel values,
including RGB at α = 0. Both strip row padding and reorder BGRA to RGBA.
For native storage order and alignment, use `copy_texture_to_buffer` instead.

Readback intentionally waits for the GPU. For a live window use
`surface.present(&mut device, &target)` instead. Construct a surface from
a real `window.RawWindowHandle`, or a CAMetalLayer on macOS, and keep the
host alive until the surface drops. Only this native handoff requires
`unsafe`. Resize both the target and surface to the drawable's physical
dimensions. A zero-sized surface suspends presentation while minimized.

## Render to a texture, then draw it

A minimap, cached UI layer or post-processing pass can stay on the GPU.
Give the intermediate texture both render-attachment and texture-binding
usage. Draw it first, then sample it into a **different** target.

```carrot
use gpu.{Device, GpuError, QuadBatch, TextureFormat, TextureUsage}

fn draw_map(device: &mut Device): Result<(), GpuError> {
    let uses = TextureUsage.render_attachment().combine(TextureUsage.texture_binding())
    let map = device.texture_with_usage(16, 16, TextureFormat.Rgba8Unorm, uses)?
    let frame = device.render_target(64, 40)?
    let white: [u8; 4] = [255, 255, 255, 255]
    let atlas = device.rgba_texture(1, 1, white[0..4])?
    let mut batch = QuadBatch.new()
    batch.rect(0.0, 0.0, 16.0, 16.0, 0.0, 0x20408080)
    device.draw_batch(&map, &batch, &atlas, 0)?
    batch.clear()
    batch.image(4.0, 4.0, 16.0, 16.0, 0.0, 0.0, 1.0, 1.0, 0xffffffff)
    device.draw_batch(&frame, &batch, &map, 0)?
    // Only the final example result is read back. A live app can present it.
    let pixels = device.read_rgba_raw(&frame)?
    let i: usize = (4 * 64 + 4) * 4
    assert_eq(pixels[i], 16)
    assert_eq(pixels[i + 3], 128)
    Result.Ok(())
}

fn main(): Result<()> {
    let mut device = Device.open()?
    draw_map(&mut device)?
    Result.Ok(())
}
```

`render_target` and color `Device.texture` create premultiplied targets with
both copy usages and sampling enabled. `rgba_texture` creates a straight-alpha
image with sampling and copies, but not rendering. With `texture_with_usage`
you can opt into just the roles you need. Add `TextureUsage.copy_dst()` to use
`update_rgba` or `update_rgba_region` on RGBA8 textures. Upload in the
texture's declared alpha convention; the bytes are not converted.

For a custom pipeline, bind the intermediate texture's `view()` to a
`texture_2d<f32>` shader slot. If your shader writes straight values, declare
`TextureAlpha.Straight` when allocating its destination. Clear colors are
interpreted as straight and converted to the destination convention, but
custom shader writes and samples are not converted automatically. `QuadBatch`
can sample either convention and composites into a premultiplied RGBA8 target.

## Keep light above white between passes

An 8-bit target clamps each channel to one, so bright lights lose their color
before you can tone-map them. Render linear light into
`TextureFormat.Rgba16Float`, then sample it in a second pass that writes the
display colors. In this example `2.0` becomes 170 of 255; through an RGBA8
intermediate it would be 128.

```carrot
use gpu.{Device, GpuError, RenderConfig, TextureFormat}

fn hdr_frame(device: &Device): Result<List<u8>, GpuError> {
    let shader = device.shader(r#"
        @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
            return vec4f(array<vec2f, 3>(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3))[i], 0, 1);
        }
        @fragment fn scene() -> @location(0) vec4f { return vec4f(0.25, 2.0, 4.0, 1.0); }
        @group(0) @binding(0) var hdr: texture_2d<f32>;
        @fragment fn tonemap(@builtin(position) p: vec4f) -> @location(0) vec4f {
            let light = textureLoad(hdr, vec2i(p.xy), 0).rgb;
            return vec4f(light / (vec3f(1.0) + light), 1.0);
        }
    "#)?
    let mut scene = RenderConfig.new()
    scene.fragment_entry = "scene".to_string()
    scene.color = TextureFormat.Rgba16Float
    let mut tonemap = RenderConfig.new()
    tonemap.fragment_entry = "tonemap".to_string()
    let scene_pipeline = device.render_pipeline(&shader, &scene)?
    let tonemap_pipeline = device.render_pipeline(&shader, &tonemap)?

    let light = device.texture(64, 64, TextureFormat.Rgba16Float)?
    let display = device.render_target(64, 64)?
    let mut bindings = tonemap_pipeline.bind_group_layout(0)?.bindings()?
    bindings.texture(0, &light.view()?)?
    let source = bindings.finish()?

    let mut first = device.command_encoder()?.begin_render(&light, 0)?
    first.set_pipeline(&scene_pipeline)?
    first.draw(3)?
    let mut second = first.end()?.begin_render(&display, 0)?
    second.set_pipeline(&tonemap_pipeline)?
    second.set_bind_group(0, &source)?
    second.draw(3)?
    device.queue()?.submit(second.end()?.finish()?)?
    device.read_rgba_raw(&display)
}

fn main(): Result<()> {
    let device = Device.open()?
    let pixels = hdr_frame(&device)?
    println("{pixels[0]} {pixels[1]} {pixels[2]}")
    Result.Ok(())
}
```

The format has one mip and supports only those two usages. It can also be a
four-sample color attachment resolved into a single-sample `Rgba16Float`
texture, with optional multisampled depth. Copies, uploads, readback, storage,
surfaces and `QuadBatch` refuse it, so tone-map into an 8-bit target before you
present or read a frame.

## Store exact integers and unfilterable floats

`TextureFormat.R32Uint` holds one exact 32-bit unsigned integer per texel and
`TextureFormat.R32Float` one 32-bit float, useful for tile ids, region ids or
lookup values that must never be filtered. They support sampling, copying and optional compute writes on single-level, single-sample textures.

For a rectangular edit use `Queue.write_texture_region(texture, x, y, width, height, bytes)`.
Rows default to tight packing. An explicit `row_pitch` is a multiple of four bytes, with no trailing
padding after the final row. For an existing copy-source buffer, use
`CommandEncoder.copy_buffer_to_texture_region` with a four-byte aligned offset and a pitch
aligned to 256 bytes. Both paths check mip bounds and preserve surrounding texels.
A single R32 texel requests four source bytes instead of 780 for a 65 by 3 level.

For sparse compute writes combine `TextureUsage.storage_binding()` and `texture_binding()`.
Declare one compute slot as `BindingType.WriteOnlyR32UintStorageTexture` or
`BindingType.WriteOnlyR32FloatStorageTexture` and bind a matching view with `storage_texture`.
Sample it in a separate pass. This uses one texture without a second full-size storage buffer.
If the adapter has no storage slots or rejects the usage, create a sampled copy destination
and upload rectangles instead. On WASI, `Instance.new` and `Device.open` return a GPU error.
CPU-only image decoding works without a native provider.

Create one with `texture` or `texture_with_usage`, upload a complete level with
`Queue.write_texture` (four little-endian bytes per texel, top row first), and
bind it with an explicit layout kind: `BindingType.UintTexture` for
`texture_2d<u32>` or `BindingType.UnfilterableFloatTexture` for
`texture_2d<f32>`. The filtering `BindingType.Texture` accepts ordinary float
textures, not `R32Float`.

```carrot
use gpu.{
    Backend,
    Binding,
    BindingType,
    Device,
    GpuError,
    RenderConfig,
    ShaderStage,
    TextureFormat,
    TextureUsage,
}

fn sample_ids(device: &Device): Result<List<u8>, GpuError> {
    let usage = TextureUsage.texture_binding().combine(TextureUsage.copy_dst())
    let ids = device.texture_with_usage(2, 1, TextureFormat.R32Uint, usage)?
    let values: [u32; 2] = [42, 7]
    let first = values[0].to_le_bytes()
    let second = values[1].to_le_bytes()
    let bytes: [u8; 8] = [first[0], first[1], first[2], first[3], second[0], second[1], second[2], second[3]]
    device.queue()?.write_texture(&ids, bytes[0..8])?

    let shader = device.shader(r#"
        @group(0) @binding(0) var ids: texture_2d<u32>;
        @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
            return vec4f(array<vec2f, 3>(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3))[i], 0, 1);
        }
        @fragment fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f {
            let id = textureLoad(ids, vec2i(p.xy), 0);
            return vec4f(f32(id) / 255.0, 0.0, 0.0, 1.0);
        }
    "#)?
    let slots = [Binding.new(0, BindingType.UintTexture, ShaderStage.Fragment)]
    let layouts = [device.bind_group_layout(slots[0..1])?]
    let layout = device.pipeline_layout(layouts[0..1])?
    let pipeline = device.render_pipeline_with_layout(&shader, &RenderConfig.new(), &layout)?
    let mut bindings = pipeline.bind_group_layout(0)?.bindings()?
    bindings.texture(0, &ids.view()?)?
    let group = bindings.finish()?
    let target = device.render_target(2, 1)?
    let mut pass = device.command_encoder()?.begin_render(&target)?
    pass.set_pipeline(&pipeline)?
    pass.set_bind_group(0, &group)?
    pass.draw(3)?
    device.queue()?.submit(pass.end()?.finish()?)?
    device.read_rgba_raw(&target)
}

fn main() {
    if let Result.Ok(device) = Device.open(Backend.Auto) {
        let _ = sample_ids(&device)
    }
}
```

## Multisampled rendering and memory readiness

`Device.multisampled_color` accepts `Rgba8Unorm`, `Bgra8Unorm` and
`Rgba16Float`; `Device.multisampled_depth` creates a matching four-sample
`Depth24Plus` or `Depth24PlusStencil8` attachment. `render_pipeline_multisampled`
and `render_pipeline_alpha_to_coverage` accept depth/stencil state and
`Rgba16Float`, and `encoder.begin_render_resolve_depth(&color, &depth, &target, clear)`
resolves the color attachment into a matching single-sample target while
discarding the multisample contents.

To avoid allocator stalls while streaming large textures and buffers, call
`device.prepare_memory(bytes)?` in a loading phase. It prepares the native
provider's video memory in small chunks while retaining only tiny anchors;
`reserve_memory`, `preallocate_memory` and `prefetch_memory` are aliases,
along with `warm_memory`, `prepare_video_memory`, `reserve_video_memory` and
`make_memory_ready`. Browser WebGPU manages its own allocation and reports
that instead.

Choose the native device's runtime allocation policy with
`adapter.request_device_with_memory_hints(hints, required, max_buffer_size)`.
`MemoryHints.performance()` is the default, `MemoryHints.memory_usage()` favors
a smaller footprint, and `MemoryHints.manual(start, end)` selects the
suballocated device-memory block-size range with
`1 <= start <= end`. `device.memory_hints()` reports the hint and
`device.recreate()` preserves it.

## Hardware ray queries and acceleration structures

Check `adapter.supports_ray_query()` before requesting
`Features.ray_query`; `device.supports_ray_query()` reports whether it is
enabled. Create a bottom-level structure with
`device.create_blas_triangles(geometries)` (from `TriangleGeometry.new` or
`TriangleGeometry.indexed`) or `device.create_blas_aabbs(geometries)` (from
`AabbGeometry.new`). `blas.geometry()` returns a builder with
`triangle`, `triangle_indexed` and `aabb` methods for buffers carrying
`BufferUsage.blas_input()`.

Create a top-level structure with `device.create_tlas(max_instances)`, call
`tlas.set_instance(index, &blas, transform, custom_data, mask)` with a
row-major 3x4 affine transform, then record `encoder.build_blas(&geometry)`
before `encoder.build_tlas(&tlas)`. Builds are always recorded on the command
encoder; wgpu has no separate direct device build entry point. The additive
`tlas.set_instance_with_flags(index, &blas, transform, custom_data, mask,
intersection_index, flags)` adds a 24-bit shader binding table intersection
group index and `AccelerationStructureInstanceFlags` (`front_face_ccw`,
`force_opaque`, `force_no_opaque`; the two opaque flags are mutually
exclusive). `AccelerationStructureOptions` also carries `use_transform` and
`allow_ray_hit_vertex_return`. An explicit layout declares
`BindingType.AccelerationStructure` and
`builder.acceleration_structure(binding, &tlas)` binds the built TLAS. Shaders
use the provider's `enable wgpu_ray_query;` WGSL extension with the
`ray_query` type. The browser target does not expose this native extension.

BLASes created with `AccelerationStructureOptions.allow_compaction` can be
compacted after their build. Call `blas.request_compaction()`, poll the device
and queue with `device.poll()` and `queue.on_submitted_work_done()`, then check
`blas.is_ready_for_compaction()` before calling `queue.compact_blas(&blas)`.
The resulting compacted `Blas` can be bound to a TLAS; it clears
`allow_compaction` and cannot be rebuilt or compacted again. Requesting
compaction without the option or before readiness returns an error. With
`allow_update` and `AccelerationStructureUpdate.PreferUpdate`, an update-capable
BLAS can be rebuilt after its first build.

### Ray tracing pipelines

`Features.ray_tracing_pipelines` enables experimental ray tracing pipelines
with a shader binding table; `ray_tracing_pipelines_indirect`,
`ray_tracing_invocation_reorder` and `ray_hit_vertex_return` expose the
optional capabilities. A pipeline takes a ray-generation `RayTracingStage`, a
miss `RayTracingStage`, a slice of `RayTracingIntersection` groups
(`new` for closest-hit only, `with_any_hit` for closest-hit plus any-hit) and a
positive `max_recursion_depth`:

```carrot
use gpu.{Adapter, Device, Features, RayTracingIntersection, RayTracingStage, ShaderModule}

fn request(adapter: &Adapter) {
    if adapter.supports_ray_tracing_pipelines() {
        let mut required = Features.none()
        required.ray_tracing_pipelines = true
        let _ = adapter.request_device(required)
    }
}

fn build(device: &Device, shader: &ShaderModule) {
    let intersections = [RayTracingIntersection.new(shader, "closest")]
    let _ = device.ray_tracing_pipeline(
        RayTracingStage.new(shader, "raygen"),
        RayTracingStage.new(shader, "miss"),
        intersections[0..1],
        1,
    )
}
```

`Device.ray_tracing_pipeline_with_layout` uses a shared `PipelineLayout`, and
`pipeline.bind_group_layout(0)` retrieves a layout for `BindGroup`. Record a
pass with `encoder.begin_ray_tracing()`, then `set_pipeline`,
`set_bind_group`/`set_bind_group_offsets`, `trace_rays(x, y, z)` or
`trace_rays_indirect(buffer, offset)` (using a `BufferUsage.indirect()` buffer
and the indirect feature), and finally `end()` to get the encoder back. WGSL
ray tracing shaders enable `wgpu_ray_tracing_pipeline`.

On Windows, DX12 ray queries and pipelines need DXC (`dxcompiler.dll`) and
Shader Model 6.5 or newer. Place a trusted matching `dxcompiler.dll` and
`dxil.dll` pair next to the executable for application-local discovery. The
provider first checks explicit compiler paths (`WGPUInstanceExtras.dxcPath`,
`WGPU_DXC_PATH`, `CARROT_DXC_PATH`), then the executable directory, absolute
PATH directories, same-architecture Windows SDK versions in numeric descending
order, and System32. A pair must have the process's PE machine type and share
a resolved directory; automatic discovery excludes the working directory and
relative PATH entries. The initial DXC load uses a restricted dependency
search; failed candidates fall back to another tested pair and then FXC.
`CARROT_GPU_LOG_DXC=1` reports the actual initialized compiler and reasons for
failed candidates. Discovery neither downloads DXC nor grants redistribution
rights, and PE validation is not publisher-signature validation. Without a
working DXC and SM6.5 the ordinary renderer may still use FXC, while ray
queries report their unavailability.


### Read depth texels on OpenGL as well as native WebGPU backends

`AdapterInfo.supports_depth_texture_load()`, `Adapter.supports_depth_texture_load()`
and `Device.supports_depth_texture_load()` expose the conservative backend
capability for WGSL `textureLoad` of `texture_depth_2d`. The current OpenGL
GLSL translation rejects that operation even on adapters supporting depth
attachments and comparison sampling. Vulkan, Metal, DX12 and browser WebGPU
retain the ordinary direct-depth shader path; unknown identities fail closed.
Choose the shader once when setting up the renderer.

On GL, render a depth-tested prepass into an ordinary linear `Rgba8Unorm`
color attachment alongside the real depth attachment. Write fragment depth
using the following packing function (the same culling, masking/discards,
viewport and depth test as the main pass). Clear to white for depth 1, use
replace blending, and sample the color texture with `textureLoad`, not
filtered sampling or sRGB conversion.

```wgsl
fn pack_depth(z: f32) -> vec4f {
    let bits = min(16777215u, u32(round(clamp(z, 0.0, 1.0) * 16777215.0)));
    let rgb = vec3u((bits >> 16u) & 255u, (bits >> 8u) & 255u, bits & 255u);
    return vec4f(vec3f(rgb) / 255.0, 1.0);
}
fn unpack_depth(rgba: vec4f) -> f32 {
    let rgb = vec3u(round(rgba.rgb * 255.0));
    return f32((rgb.x << 16u) | (rgb.y << 8u) | rgb.z) / 16777215.0;
}
```

This explicit fallback preserves the same normalized depth to 24-bit
precision and avoids an invalid GL depth texture load. It is not a copy of an
already rendered depth buffer: applications must emit matching geometry to
produce it (or use an additional matching color target). Hardware depth tests
still decide visibility. Comparison samplers remain an independent feature;
this capability does not disable them. The real `depth-tested packed color
fallback matches direct depth loads when available` package test checks
near/far overlap and four readback texels, plus direct depth load where
supported. On GL it requires the packed path and checks that an unsupported
direct pipeline is rejected rather than rendering silently wrong depth.

`Features` maps the applicable WebGPU and `WGPUNativeFeature_*` bits, including
subgroups, texture and buffer binding arrays, pipeline statistics queries,
polygon line/point modes, conservative rasterization, clear texture, multiview,
shader f64/i64, timestamp queries inside encoders and passes,
acceleration-structure binding arrays and coherent/volatile memory decoration.
Query the bits you need on the adapter before requesting a device. The provider
also answers instance and WGSL language-feature queries through the C ABI.

```carrot
use gpu.{BufferUsage, Features, Instance, MemoryHints, TriangleGeometry}

fn probe() {
    if let Result.Ok(instance) = Instance.new() {
        if let Result.Ok(adapter) = instance.request_adapter() {
            if let Result.Ok(device) = adapter.request_device_with_memory_hints(MemoryHints.memory_usage()) {
                let _ = device.memory_hints()
            }
            if adapter.supports_ray_query() {
                let mut required = Features.none()
                required.ray_query = true
                if let Result.Ok(device) = adapter.request_device(required) {
                    if let Result.Ok(_loaded) = device.buffer(36, BufferUsage.blas_input()) {
                        let geometries = [TriangleGeometry.new(3)]
                        if let Result.Ok(blas) = device.create_blas_triangles(geometries[0..1]) {
                            let _ = blas.geometry()
                        }
                    }
                }
            }
        }
    }
}

fn main() {
    probe()
}
```

## Swizzle texture views and declare binding dimensions

A texture reports `binding_view_dimension()`; pass an explicit
`TextureViewDimension` to `Device.texture_with_binding_view_dimension` when a
shader binding should see a different dimension. Request
`Features.texture_component_swizzle` to make a view that remaps or replaces
channels with `ComponentSwizzle.Zero`, `One`, `R`, `G`, `B` or `A` through
`TextureSwizzle` and `Texture.view_with_swizzle`. Existing `Texture.view()`
remains the identity view.

```carrot
use gpu.{ComponentSwizzle, Device, TextureFormat, TextureSwizzle, TextureUsage, TextureViewDimension}

fn swizzled(device: &Device) {
    let usage = TextureUsage.texture_binding().combine(TextureUsage.copy_dst())
    if let Result.Ok(texture) = device.texture_with_binding_view_dimension(
        8, 8, TextureFormat.Rgba8Unorm, usage, TextureViewDimension.D2) {
        let swizzle = TextureSwizzle.from_components(
            ComponentSwizzle.B, ComponentSwizzle.G, ComponentSwizzle.R, ComponentSwizzle.One)
        if let Result.Ok(_view) = texture.view_with_swizzle(swizzle) {
            assert_eq(texture.binding_view_dimension(), TextureViewDimension.D2)
        }
    }
}
```

## Run a compute shader

Use the default entry point `main` and let the pipeline infer its group
layout. This shader doubles each of four input values. The doubled braces
are literal WGSL braces in a Carrot string.

```carrot
use gpu.{BufferUsage, Device, GpuError, MapMode}

fn double(device: &Device): Result<(), GpuError> {
    let shader = device.shader("
        @group(0) @binding(0) var<storage, read_write> data: array<u32>;
        @compute @workgroup_size(1)
        fn main(@builtin(global_invocation_id) id: vec3u) {{
            data[id.x] *= 2u;
        }}")?
    let pipeline = device.compute_pipeline(&shader)?
    let queue = device.queue()?
    let numbers: [u32; 4] = [1, 2, 3, 4]
    let data = device.buffer(16, BufferUsage.storage())?
    queue.write_u32(&data, 0, numbers[0..4])?
    let mut builder = pipeline.bind_group_layout(0)?.bindings()?
    builder.buffer(0, &data)?
    let group = builder.finish()?
    let mut pass = device.command_encoder()?.begin_compute()?
    pass.set_pipeline(&pipeline)?
    pass.set_bind_group(0, &group)?
    pass.dispatch(4)?
    let mut commands = pass.end()?
    let mut result = device.buffer(16, BufferUsage.readback())?
    commands.copy_buffer(&data, 0, &result, 0, 16)?
    queue.submit(commands.finish()?)?
    result.map_async(MapMode.Read)?
    println("last value: {}", result.mapped_u32()[3])
    result.unmap()?
    Result.Ok(())
}

fn main() {
    if let Result.Ok(device) = Device.open() {
        double(&device).unwrap()
    }
}
```

A pass temporarily owns its encoder. Calling `end()` gives it back for
copies or more passes. Submission consumes the finished commands but
doesn't wait. Mapping parks only the calling task until the result is
ready. Views from `mapped_range()`, `mapped_u32()` and `mapped_f32()` borrow
the buffer, so Carrot rejects unmapping or dropping it while a view is live.

## Handle failures

If setup fails, `Instance.new` and `Device.open` include the location where
your Carrot code called them. `Device.open` names that operation and preserves
the failing stage (runtime, adapter or device) in the message. A missing
provider or ABI mismatch names Carrot's provider (`carrot_gpu_provider`) and
points to `packages/gpu/tools/provider.py` or a matching prebuilt library in
`CARROT_WGPU_LIBRARY`. Check that `CARROT_WGPU_LIBRARY` names the provider
library itself, not its directory. A surface failure includes the provider's
`CreateSurfaceError` text, such as a missing display or window handle, instead
of an empty message.

Invalid WGSL reports a shader source position alongside the Carrot call
site. To inspect provider validation errors across several calls, pair
`device.push_error_scope()` with `device.pop_error_scope()`. Individual
operations still return their errors.

On device loss, inspect `device.lost_message()`. On desktop, try `device.recreate()`
to repeat the original selection and feature requests. If it succeeds,
rebuild the surface, targets, pipelines and bindings. Their old device
identity no longer matches the replacement.

## Run on Android and iOS

Build the provider for each target you ship:

```sh
python3 packages/gpu/tools/provider.py --target aarch64-linux-android vendor/wgpu/aarch64-linux-android
python3 packages/gpu/tools/provider.py --target aarch64-apple-ios vendor/wgpu/aarch64-apple-ios
```

A Radish project then sets `wgpu = "vendor/wgpu"` under `[mobile]` in
`radish.toml`. In your own project, put the Android library under `lib/<abi>/`
in the APK, and link the iOS archive with `-force_load` and
`-Wl,-export_dynamic`.

| | Android | iOS |
| --- | --- | --- |
| Surface | `device.android_surface(window, w, h)` | `device.metal_surface(layer, w, h)` |
| Object to pass | `ANativeWindow` | `CAMetalLayer` |
| Backends | Vulkan, then OpenGL ES | Metal |
| Going to the background | Drop the surface before the window-destroyed callback returns | Resize to zero |
| Coming back | Create a surface for the new window | Resize to the drawable size |

Both calls are `unsafe`: you promise that the handle is real and that you are
on the thread the platform asks for. The surface keeps its own reference to the
object while it is alive. Native surfaces now also supply the Win32 or Android
display handle wgpu 31 requires, and `tests/mobile_native/test_smoke.py` checks
the provider tool's artifact mapping, failed builds and refused overwrites for
every supported mobile target.

## Run in a browser

Build your app with `carrot build --target wasm32-browser`. Serve its
`.wasm` and generated `.mjs` together over HTTPS, or over HTTP on loopback
for development. Browser builds use `Backend.WebGPU` (also selected by
`Backend.Auto`) and do not load the native provider. A browser may expose
`navigator.gpu` but offer no adapter for your request. Report that case to
the user; there is no automatic WebGL or CPU canvas fallback.

For presentation, give the generated loader a canvas under an explicit
name. For offscreen computation or rendering, omit the `webgpu` option.
To run a GPU-capable module without granting it GPU access, set
`webgpu: false`. This example assumes an HTML page with
`<canvas id="output"></canvas>` and the generated files for an app named
`app`:

```javascript
import { instantiate } from "./app.mjs";

const app = await instantiate(undefined, {
  webgpu: { canvases: { main: document.querySelector("#output") } },
});
if (app.run() !== 0) throw new Error("Carrot startup failed");
```

Keep the instance alive while you drive the app. Call `app.dispose()`
when the app is done. From Carrot, use `device.canvas_surface("main", width,
height)` and present a render target to the returned surface. A canvas's
backing size is in pixels, not CSS units; reconfigure it for your drawable
size. Browser-owned canvas textures belong to the current frame. Keep
reusable rendering resources and intermediate textures outside the frame
instead.

Keep WGSL shaders, resource descriptions, and command recording in Carrot.
The main change from desktop is **when you get a result**:

1. Select the backend with `Instance.new(Backend.WebGPU)`. Start with
   `instance.request_adapter_browser()` rather than the blocking
   `Device.open()` shortcut.
2. Keep the request alive until it completes. If `poll()` returns
   `Ok(None)`, let the guest return to JavaScript. The embedder can wait
   with `await app.waitTask(ticketId)` using the request's `ticket_id()`,
   then call your next guest export to poll it. A completed ticket can
   still hold a GPU error. The loader never re-enters Carrot automatically.
3. Use the ready adapter's `request_device_browser()` and the same pattern
   to get a device. Buffer mapping and queue completion also need to let
   the browser run its event loop. Don't spin inside a guest export.

Rebuild device-owned resources after device loss. The
[browser WebGPU rules](https://github.com/RicardoMilos7/carrot/blob/main/spec/gpu-webgpu.md)
describe target limits, ownership, and how to verify the backend.
