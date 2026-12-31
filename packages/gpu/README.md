# gpu

Hardware-accelerated graphics and compute for native Carrot programs. Import
`gpu` directly. The safe front end is Carrot; the private runtime provider is
the workspace's Rust `carrot_gpu_provider` crate built directly on `wgpu`
(31.0.1) with a wgpu-native compatible C ABI and additive extensions.
Vulkan, Metal, Direct3D 12 and OpenGL/GLES share one API where the host
provides them. Software adapters can run the same code without a physical GPU.

## Run it

Build the provider from this checkout with Cargo through the installer, or
install a compatible library on the system. Nothing is downloaded or built
when Carrot compiles a program.

```sh
export CARROT_WGPU_LIBRARY="$(python3 packages/gpu/tools/provider.py target/wgpu)"
carrot run packages/gpu/examples/headless.ct -- Auto
```

On Windows PowerShell, use
`$env:CARROT_WGPU_LIBRARY = python packages/gpu/tools/provider.py target/wgpu`.
The package bridge is pure Carrot over `std.dylib` runtime lookup and
generated bindings; no C compiler or Rust toolchain is needed to build a
Carrot program. The provider and a compatible driver are required at run
time, not link time. Use Carrot's provider (`carrot_gpu_provider`), not the
upstream gfx-rs/wgpu-native v29.0.1.1 binary: the package requires provider
entry points such as `wgpuInstanceGetLastError`. Missing-provider and
ABI-mismatch errors name `carrot_gpu_provider` and point to
`packages/gpu/tools/provider.py` and `CARROT_WGPU_LIBRARY`.
The example prints the actual adapter, compares a WGSL matrix multiply
with `math.Matrix`, reduces eight values and reads back two tiny images.
For a software Vulkan adapter use `-- Vulkan software` with Mesa lavapipe.

## Persistent pipeline caches

Persistent driver caches are optional, not part of portable WebGPU. Request
`Features.pipeline_cache` only if the adapter advertises it. Current
wgpu-backed persistence is Vulkan-only where the driver and provider support
it; DX12, Metal, GL, browser WebGPU and older providers without the private
cache extension use normal uncached pipeline construction. DXC availability
does not mean DX12 persistence is implemented. In the pinned wgpu-hal 31.0.1
DX12 backend, `Device::create_pipeline_cache` returns the empty
`PipelineCache` marker and ignores its descriptor; destruction is a no-op.
Actual D3D12 pipeline-library or PSO blob persistence would require a backend
implementation (with driver/adapter validation), not merely exposing this
marker or changing the feature bit. Carrot therefore reports it unavailable
and uses the regular validated pipeline path.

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

## Draw without a display

```carrot
use gpu.{Backend, Device, QuadBatch}

fn main(): Result<()> {
    let mut device = Device.open(Backend.Auto)?
    let target = device.render_target(320, 200)?
    let white: [u8; 4] = [255, 255, 255, 255]
    let atlas = device.rgba_texture(1, 1, white[0..4])?
    let mut batch = QuadBatch.new()
    batch.rect(24.0, 20.0, 100.0, 40.0, 8.0, 0x36c98fff)
    device.draw_batch(&target, &batch, &atlas, 0x18202bff)?
    let rgba = device.read_rgba(&target)?
    println("{} bytes", rgba.len())
    Result.Ok(())
}
```

Reuse the device, target, atlas and batch between frames. Call `batch.clear()`
to reset the commands without discarding capacity. Use a sampleable image or
previous render target with `batch.image` for tinted images or glyphs. A batch uses
one instanced draw. `append_batch` preserves previous pixels. For a live
window, present the target through a `Surface` instead of reading it back.

For a frame mixing text, photos and icons, keep the atlas textures in a
list. Call `batch.bind(slot)` before images to select their atlas. Submit
once with `device.draw_batches(&target, &batch, textures.as_slice(), background)?`.
The GPU switches bindings in painter's order without another upload or
submission. Adjacent images from one atlas and intervening solid fills
share a draw. Slots are checked before the target is cleared.

To smooth scaled images, call `batch.set_filter(SamplerFilter.Linear)`.
It applies bilinear sampling at mip level zero to every image in that
batch, including damage draws, and survives `clear()`. Nearest remains
the default. Pad the edges of atlas tiles to keep bilinear samples from
bleeding into neighbors. For translucent textures, use a premultiplied
source when you need interpolation across transparent colors; straight
sources are filtered as straight RGBA and then premultiplied as before.

For glowing particles or light overlays, opt in with
`batch.set_blend(QuadBlend.Additive)`. Additive sums premultiplied RGB and
alpha, clamping each channel on the RGBA8 target. It works with either atlas
alpha convention and does not affect filtering, clipping or draw count.
Source-over remains the default. The chosen blend survives `clear()`; put
ordinary overlays in a separate source-over batch. A damage replacement
still clears its region before applying the batch's blend.

For LCD text, store each pixel's red, green and blue coverage in an RGBA atlas
and draw it with `batch.lcd_mask(...)`, which takes the arguments of `image`.
It blends each channel by its own coverage, needs an opaque target, and starts a
new draw when the text color changes.

For partial redraw, `device.draw_region(&target, &batch, textures.as_slice(), background, x, y, w, h)?`
replaces just that rectangle, even for a transparent background. It also
clips the entire batch to the rectangle, preserving everything outside it.

When two changes are far apart, use `device.draw_regions(&target, &batch,
textures.as_slice(), background, regions)?` with up to eight disjoint
`Region` values. For multiple regions, set `batch.clip` per item so each
clip fits a single region. The GPU clears only those areas and paints
the clipped items once without redrawing the gap.

When saving a Radish or `QuadBatch` target, `read_rgba` converts premultiplied
pixels to straight-alpha RGBA8. `read_rgba_raw` ignores the declared alpha
encoding and preserves exact channels, including RGB under zero alpha. Both
remove row padding and reorder BGRA to RGBA. For storage-order bytes and row
padding, use `copy_texture_to_buffer`. Keep packed readback off the frame path.

## Reuse a render target as an image

Enable just rendering and sampling for an intermediate texture. There is no
readback or CPU re-upload between passes.

```carrot
use gpu.{Device, GpuError, QuadBatch, TextureFormat, TextureUsage}

fn composite(device: &mut Device): Result<(), GpuError> {
    let uses = TextureUsage.render_attachment().combine(TextureUsage.texture_binding())
    let layer = device.texture_with_usage(16, 16, TextureFormat.Rgba8Unorm, uses)?
    let frame = device.render_target(64, 40)?
    let white: [u8; 4] = [255, 255, 255, 255]
    let atlas = device.rgba_texture(1, 1, white[0..4])?
    let mut batch = QuadBatch.new()
    batch.rect(0.0, 0.0, 16.0, 16.0, 0.0, 0x36c98f80)
    device.draw_batch(&layer, &batch, &atlas, 0)?
    batch.clear()
    batch.image(4.0, 4.0, 16.0, 16.0, 0.0, 0.0, 1.0, 1.0, 0xffffffff)
    device.draw_batch(&frame, &batch, &layer, 0)
}
```

`QuadBatch` handles straight and premultiplied RGBA8 or BGRA8 sources,
without multiplying a premultiplied source by its alpha twice. The output
must be a separate premultiplied RGBA8 render attachment. A custom shader
can instead sample a texture view directly. Match writes to its destination's
`TextureAlpha`, and add copy-destination usage to allow RGBA8 uploads.
`rgba_texture` is a sampleable straight-alpha image, not a render attachment;
use `texture_with_usage` to combine those roles.

## Keep light above white between passes

An 8-bit target clamps each channel to one. Render linear light into
`TextureFormat.Rgba16Float` instead, then sample it in a second pass that
tone-maps to an ordinary target. Here `2.0` becomes 170 of 255, not 128:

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
```

The format has one mip and supports only those two usages. It also works as a
four-sample color attachment (`Device.multisampled_color`) resolved into a
single-sample half-float texture, optionally with `Device.multisampled_depth`.

## Sample exact integers or unfilterable floats

`TextureFormat.R32Uint` stores one exact 32-bit unsigned integer per texel and
`TextureFormat.R32Float` one 32-bit float. Both allow only texture-binding and
copy usages, with one mip and one sample. Create one with `Device.texture` or
`Device.texture_with_usage`, upload a complete level with
`Queue.write_texture(&texture, bytes)` (four little-endian bytes per texel,
top row first, with an optional level argument), and bind a view using an
explicit layout: `BindingType.UintTexture` matches `texture_2d<u32>` and
`BindingType.UnfilterableFloatTexture` matches unfilterable `texture_2d<f32>`.
`BindingType.Texture` is filterable and rejects `R32Float`. Raw copies use the
same four-byte row pitch and little-endian bytes.
Copies, uploads, readback, storage, surfaces and `QuadBatch` refuse it, so
tone-map into an 8-bit target before you present or read a frame.

## Multisampled passes

`render_pipeline_multisampled` and `render_pipeline_alpha_to_coverage` accept
`Rgba16Float` color and `Depth24Plus` or `Depth24PlusStencil8` depth. Allocate
the attachments with `device.multisampled_color(w, h, format)?` and
`device.multisampled_depth(w, h, format)?`, then clear and resolve them with
`encoder.begin_render_resolve_depth(&color, &depth, &target, clear)?`. The
single-sample target must match the color format, size and alpha encoding; the
depth values are not resolved and the multisample contents are discarded.

## Prepare video memory and choose memory hints

When a game streams large textures and buffers, creating a new allocator block
can briefly stall the frame. Call `device.prepare_memory(bytes)?` during a
loading phase to keep about that much video memory ready for reuse. It requests
the amount in small chunks and retains only tiny anchor buffers; zero or more
than 64 GiB fails, and browser WebGPU reports that it manages its own
allocation. `reserve_memory`, `preallocate_memory`, `prefetch_memory`,
`warm_memory`, `prepare_video_memory`, `reserve_video_memory` and
`make_memory_ready` are aliases.

Choose the allocation policy when opening a device with
`adapter.request_device_with_memory_hints(hints)?`. `MemoryHints.performance()`
is the default, `MemoryHints.memory_usage()` favors a smaller footprint, and
`MemoryHints.manual(start, end)` selects the range of suballocated device
memory block sizes (`1 <= start <= end`). `device.memory_hints()` reports the
hints and `device.recreate()` preserves them. Invalid manual ranges return an
error before scheduling the device request.

## Hardware ray queries, pipelines and acceleration structures

Request `Features.ray_query` after checking `adapter.supports_ray_query()`
(`device.supports_ray_query()` reports whether it is enabled). Create
bottom-level structures with `device.create_blas_triangles(...)` or
`device.create_blas_aabbs(...)` from `TriangleGeometry` or `AabbGeometry`
descriptors, then fill `blas.geometry()?` with
`triangle(...)`/`triangle_indexed(...)`/`aabb(...)` buffers. Geometry buffers
use `BufferUsage.blas_input()`; triangle vertices are `Float32x3` and indexed
triangles use 32-bit indices. Create a top-level structure with
`device.create_tlas(max_instances)?`, install instances with
`tlas.set_instance(index, &blas, transform, custom_data, mask)`, and record
`encoder.build_blas(&geometry)` before `encoder.build_tlas(&tlas)`. The
additive `tlas.set_instance_with_flags(..., intersection_index, flags)` adds a
shader binding table intersection group and
`AccelerationStructureInstanceFlags` (`front_face_ccw`, `force_opaque`,
`force_no_opaque`, with the two opaque flags mutually exclusive). Builds are
always recorded on the command encoder; wgpu has no separate device-level
build entry point. Explicit layouts declare `BindingType.AccelerationStructure`
and `builder.acceleration_structure(slot, &tlas)` binds the built TLAS.
Ray-query WGSL uses the provider's `enable wgpu_ray_query;` extension.

For BLAS compaction, set `AccelerationStructureOptions.allow_compaction` and
optionally `allow_update`/`use_transform`/`allow_ray_hit_vertex_return`. After
building, call `blas.request_compaction()`, poll the device and queue with
`device.poll()`/`queue.on_submitted_work_done()`, then check
`blas.is_ready_for_compaction()` and call `queue.compact_blas(&blas)` to get a
compacted `Blas` for TLAS binding. A compacted BLAS clears `allow_compaction`
and cannot be compacted again or rebuilt; requesting compaction on a BLAS
without the option or before readiness is an error.

Ray tracing pipelines need `Features.ray_tracing_pipelines` and use
`device.ray_tracing_pipeline(RayTracingStage.new(...), RayTracingStage.new(...),
intersections, max_recursion_depth)` (or `ray_tracing_pipeline_with_layout`).
Build triangle groups with `RayTracingIntersection.new(closest_hit, entry)` or
`with_any_hit(...)`, retrieve `pipeline.bind_group_layout(0)?.bindings()?`, and
record `encoder.begin_ray_tracing()?`, `set_pipeline`, `set_bind_group`,
`trace_rays(x, y, z)` or `trace_rays_indirect(buffer, offset)` (requires
`Features.ray_tracing_pipelines_indirect`), then `end()`. The WGSL extension is
`enable wgpu_ray_tracing_pipeline;`. `Features.ray_tracing_invocation_reorder`
and `Features.ray_hit_vertex_return` advertise the other optional pipeline
capabilities. On DX12, ray queries and pipelines require DXC
(`dxcompiler.dll`) and Shader Model 6.5 or newer; the provider discovers DXC at
runtime instead of linking DXC statically. An application can place a
matching `dxcompiler.dll` and `dxil.dll` in the executable directory. The
search order is explicit `WGPUInstanceExtras.dxcPath` / `WGPU_DXC_PATH` /
`CARROT_DXC_PATH`, the executable directory, absolute PATH directories,
Windows Kits (newest numeric version for the process architecture), then
System32. Automatic discovery never searches the current directory or a
relative PATH entry. Both files must have matching PE architecture and be
in the same resolved directory, and the initial Windows load probe restricts
dependency lookup to the chosen DLL directory and System32. This verifies
architecture and proximity, not a publisher signature or exact release version.
A failed DXC load or initialization tries the next validated pair and then
FXC; ordinary DX12 rendering can still work without ray-query support. Set
`CARROT_GPU_LOG_DXC=1` to see skipped candidates and the compiler actually
initialized. Use only a trusted, licensed DXC distribution; no binaries are
fetched or redistributed automatically. Missing ray support still reports DXC
and SM6.5 explicitly.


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

`Features` also maps the applicable WebGPU and `WGPUNativeFeature_*` bits
(subgroups, binding arrays, pipeline statistics, polygon modes, conservative
rasterization, clear texture, multiview, shader f64/i64, timestamp queries in
encoders/passes, cooperative matrix, acceleration-structure binding arrays,
memory decoration and the experimental ray tracing/mesh shader flags). Query
the needed bits on the adapter before requesting them. WGSL language features
are available through the provider's C ABI instance queries.

Textures expose `binding_view_dimension()` and
`Device.texture_with_binding_view_dimension(...)`; `Features.texture_component_swizzle`
enables `Texture.view_with_swizzle(TextureSwizzle)`, with per-channel
`ComponentSwizzle` sources `Zero`, `One`, `R`, `G`, `B` and `A`. Existing
`Texture.view()` keeps the identity swizzle, and requesting the feature where
the adapter lacks it is an error. See `spec/gpu.md` GPU4b/GPU4c and GPU5 for
exact validation rules; browsers do not expose these native extensions.

## Go lower level

1. Create a shader with `device.shader(wgsl)`. Double WGSL braces in Carrot
   string literals, or load a shader file as text.
2. Use `device.compute_pipeline(&shader)` or
   `device.render_pipeline(&shader, &config)`. Reuse the compiled pipeline.
3. Get `pipeline.bind_group_layout(0)`, add resources with `bindings()`,
   and finish the group. Explicit layouts can be shared instead.
4. Start `device.command_encoder()`. Beginning a pass takes the encoder;
   `pass.end()` returns it. Finish the encoder and submit the commands once.
5. For readback, record a copy into `BufferUsage.readback()`, submit it and
   call `map_async(MapMode.Read)`. End all borrowed views before `unmap()`.

For GPU-generated work, combine `BufferUsage.storage()` with
`BufferUsage.indirect()`. A compute pass can write dispatch or draw
arguments for the following pass in the same submission. The
[headless example](https://github.com/RicardoMilos7/carrot/blob/main/packages/gpu/examples/headless.ct) compares a direct triangle with
two GPU-generated draws without a CPU round trip between passes.

See the [guide](https://github.com/RicardoMilos7/carrot/blob/main/website/src/content/docs/packages/gpu.md),
[API rules](https://github.com/RicardoMilos7/carrot/blob/main/spec/gpu.md), [backend matrix](https://github.com/RicardoMilos7/carrot/blob/main/spec/gpu-backends.md),
[provider licenses](https://github.com/RicardoMilos7/carrot/blob/main/packages/gpu/native/README.md) and [full example](https://github.com/RicardoMilos7/carrot/blob/main/packages/gpu/examples/headless.ct).

## Write an image in a compute pass

Create a single-level `Rgba8Unorm` texture with
`TextureUsage.storage_binding()`. Add `TextureUsage.copy_src()` if you
want to copy or read back the result. Add `copy_dst()` if you need to
initialize it from pixels. Do not mix storage with sample or render usage.
The device needs a storage texture slot, and the dimensions must fit its
limits, 16,384 pixels per axis and 16 Mi texels total.

Declare `texture_storage_2d<rgba8unorm, write>` in WGSL and use
`textureStore` with integer texel coordinates. Check coordinates against
`textureDimensions` when rounding the dispatch up to workgroup size.
Use `BindingType.WriteOnlyRgba8StorageTexture` and `ShaderStage.Compute`
for the slot in an explicit group layout, then build the pipeline with
`compute_pipeline_with_layout`. Add the view with
`builder.storage_texture(binding, &texture.view()?)`. There is one writable
image slot per pipeline; this does not add inferred, render, read-only or
read-write storage bindings. The shader must write channels in the
texture's declared alpha convention.

End the compute pass before recording a copy into an ordinary sampleable
RGBA8 copy destination. That copy and dispatch can share one submission,
without reading back to the CPU. Set `CARROT_GPU_STORAGE_TEXTURE_TEST_BACKEND`
to `gl` or `vulkan` when running the GPU tests to require the named
software backend and exact offscreen pixel checks. Supply an existing
provider and software driver; these tests do not install one.

## Upload a BC1 mip chain

On an adapter advertising `texture_compression_bc`, request a device with
that field set in `Features`. The default device does not enable it.
`Device.bc1_mip_chain(width, height, levels)` creates a linear BC1 RGBA
UNORM texture with shader sampling and compressed uploads only. The base
width and height must both be multiples of four, but a lower mip can
contain partial edge blocks. `Bc1Texture.mip_extent` reports its logical
texel size. Its `view()` binds as a floating-point 2D texture; ordinary
RGBA texture operations and `QuadBatch` do not accept this type.

Call `Device.update_bc1_mip` on each level with exactly
`ceil(width/4) * ceil(height/4) * 8` packed bytes for that level, top block
row first, without copy-buffer row padding. No mip generation or color
conversion is performed. Applications importing legacy DDS can use
`images.inspect_dds_bc1_mips` to take those slices from the original byte
buffer. If compression is unavailable or the base size is unaligned, use
`images.decode_dds_bc1_mips` with `Device.rgba_mip_chain` instead.

The package's `native_tests.ct` fixture mocks the descriptor and queue
writes for BC1 mip uploads. To require the offscreen shader oracle on an
already provisioned adapter, set `CARROT_GPU_BC1_ORACLE` to `vulkan`, `gl`, `metal` or
`dx12` when running the GPU tests. It fails rather than skipping when the
selected adapter cannot enable BC1.

## Measure batching and atlas uploads

With the same provider setup as above, choose an available backend:

```sh
carrot run packages/gpu/benchmarks/quad_batch.ct --release -- Vulkan
```

The program prints the actual adapter, warms up each path and checks that
both produce identical readback bytes. It times nine alternating pairs and
reports the median wall time in microseconds, including a queue completion
wait per sample. Drawing compares four 320 × 192 frames of 64 rounded
rectangles submitted individually with the same four frames submitted in
one batch each. Uploading compares 16 full 512 × 512 RGBA8 writes with 16
strided 16 × 16 writes from the same page. This is a headless comparison of
two ways to use the API, not a window frame rate or a GPU-only timestamp.

To measure upload, submission and mapping latency rather than throughput:

```sh
carrot run packages/gpu/benchmarks/readback.ct --release -- Vulkan
```

This reports the median of nine trials after warmup. Each trial performs
128 serial round trips of 64 bytes: upload a changing sequence number,
copy into a readback buffer, wait for mapping, verify it and unmap. Use
`GL`, `Metal`, `Dx12` or `Auto` for other adapters.

To measure a small damage repaint through large overlapping layers:

```sh
carrot run packages/gpu/benchmarks/damage.ct --release -- Vulkan
```

This submits eight adjacent 24 × 32 clips over four layers in a retained
960 × 540 target, including an image and two translucent rounded panels.
It times through queue completion and verifies every pixel against a full
render inside the clips and transparent black everywhere else.


## Configure ordinary texture sampling

`device.sampler(false)` and `device.sampler(true)` retain the nearest and
linear edge-clamping shortcuts. For an explicit sampler, start with
`SamplerConfig.new()` and choose U/V/W address modes, min/mag/mip filters,
and LOD bounds. For example:

```carrot
use gpu.{Device, GpuError, Sampler, SamplerAddress, SamplerConfig, SamplerFilter}

fn tiled(device: &Device): Result<Sampler, GpuError> {
    let mut config = SamplerConfig.new()
    config.address_u = SamplerAddress.Repeat
    config.address_v = SamplerAddress.MirrorRepeat
    config.min_filter = SamplerFilter.Linear
    config.mag_filter = SamplerFilter.Linear
    device.sampler_with(&config)
}
```

The provider may reduce requested anisotropy. A level above 1 requires
all three filters to be linear. Mip filtering does not allocate mip levels.

For shadow comparisons, add texture-binding usage to a Depth24Plus texture
and set `config.compare = Option.Some(Compare.Less)` (or another comparison).
An explicit group layout uses `BindingType.DepthTexture` with
`BindingType.ComparisonSampler`. Ordinary nearest-only layouts can instead
use `BindingType.NonFilteringSampler`. Depth24PlusStencil8 sampling, border
color and LOD bias are not included.


### Sample one-byte masks

Use `device.r8_mask(width, height, bytes)` for shader-owned glyph, coverage
or other scalar masks. Supply exactly `width * height` bytes in tightly
packed top-first rows. This allocates one R8Unorm level and requires no
optional device feature. The package limits each axis to 16,384 texels
and each mask to 16 MiB, also subject to the device's dimension limit.

Bind `mask.view()?` as an ordinary `BindingType.Texture` /
`texture_2d<f32>`. Read `.r` for coverage in [0, 1]; the sample's alpha
channel is 1, not the mask. No sRGB or alpha conversion is performed.
`device.update_r8_mask(&mask, bytes)` replaces the same storage without
rebuilding existing views or bind groups. The separate `R8Mask` type is
not an RGBA image, quad atlas, attachment, or readback/copy source.

### Sample two-byte channels

Use `device.rg8_texture(width, height, bytes)` when a shader needs two
independent linear channels, for example a two-component lookup or two
coverage masks. Each texel is R then G, in tightly packed top-first rows
of `width * 2` bytes (including odd widths). This is one RG8Unorm level,
limited to 16,384 texels per axis, the device's dimension limit, and 16 MiB
of data. It does not require an optional feature or change color encoding.

Bind `texture.view()?` as `BindingType.Texture` / `texture_2d<f32>`.
The shader gets normalized red and green, blue zero, and alpha one. Normal
nearest or linear sampling works with the corresponding sampler.
`device.update_rg8_texture(&texture, bytes)` replaces the entire contents
without recreating a view or bind group. This typed source is not an RGBA
image/atlas, copy or readback source, storage binding, or render target.

### Upload mip chains

Allocate an RGBA8 chain with `device.rgba_mip_chain(width, height, levels)`
and use `texture.mip_extent(level)` for the expected dimensions. Upload
each level with `device.update_rgba_mip(&texture, level, bytes)` before
sampling. Level zero is the full image; later levels halve each axis
(rounding down, but never below one). Select `SamplerFilter.Linear` for
`mip_filter` to interpolate between levels.

Mip chains support texture bindings and copies, not rendering into a mip
level. The ordinary upload, readback, and copy APIs still refer to the
base image. The library does not generate downsampled pixels for you.


## Reuse static or dynamic uniform records

With an explicit `BindingType.Uniform` slot, make one bind group for each
fixed record offset. `builder.buffer` checks the buffer's Uniform usage,
the device's uniform alignment, and the resolved size. Size zero selects
the rest of the buffer, which must also fit the uniform binding limit.
The error names the slot and is returned before the provider validates the
group. This check also applies to explicit layouts retrieved from a pipeline.

Use an explicit layout with `BindingType.DynamicUniform` for per-object
uniform records. Pad each record's stride to
`device.uniform_offset_alignment()`, and bind the size of one record,
not the entire buffer. In a compute or render pass,
`set_bind_group_offsets(index, &group, offsets)` shifts each uniform's
bound range by the supplied byte offset. Pass offsets in ascending binding
number, regardless of descriptor order. This does not resize the range or
rewrite the buffer. A zero binding size selects the remainder, so it leaves
no room for a nonzero offset.

For writable compute output, declare a `BindingType.DynamicStorage` slot with
`ShaderStage.Compute` and use a storage buffer. Align the base and each shift
to `device.resource_limits()?.min_storage_buffer_offset_alignment`. Use a
nonempty multiple-of-four size for one record. When mixing storage and
uniform offsets, supply one list sorted by binding number, not by buffer
kind. The enabled device limits both the binding size and the number of
dynamic storage slots. Read-only and graphics dynamic storage are not exposed.

## Time a GPU pass

Check that the adapter supports `timestamp_query` and request the feature
when creating the device. Allocate `device.timestamp_queries(2)` and pass
two distinct indices to `begin_compute_timed` or `begin_render_timed`.
These record the pass boundaries, not arbitrary points inside a pass.

Resolve those indices into a `BufferUsage.query_resolve()` buffer at a
256-byte-aligned offset, copy the results into a regular readback buffer,
then submit and map. `Buffer.timestamp_ticks` reads each eight-byte result
from mapped memory. `Queue.timestamp_delta_ns` subtracts the integer ticks
before applying the device's period. Coarse timestamps can yield a zero
duration. Neither readback nor window presentation is part of the measured
pass, and a software adapter's timing is not hardware performance.

```sh
carrot run packages/gpu/examples/gpu_timestamps.ct -- GL
```

## Query resource limits

`adapter.resource_limits()` reports the adapter's available bounds;
`device.resource_limits()` reports the bounds actually enabled on its
device. Use the latter to validate allocations and layout choices. Values
cover texture dimensions and array layers, group/texture/sampler counts,
uniform size and offset alignment, vertex layout limits, color attachments,
and compute workgroup dimensions. The original compact `limits()`
and feature flags remain unchanged. A reported limit is not a guarantee
that the package yet exposes every resource type or format up to that limit.

## Split mesh and instance inputs

Use `Device.render_pipeline_streams(shader, config, streams)` for one
or more separately bound vertex buffers. Each `VertexBufferLayout`
has a stride, its own attribute list, and a per-instance flag.
Pass the layouts in slot order and call
`pass.set_vertex_buffer_slot(slot, buffer)` for each one before drawing.
Keep the legacy vertex fields of `RenderConfig` at their defaults.
`render_pipeline_with_layout_streams` is the explicit bind-group variant.
The original one-stream API is unchanged; `set_vertex_buffer` sets slot zero.

A stride is a positive multiple of four. A field starts at an offset
aligned to the smaller of four and its format width and must fit inside
the record. Location numbers must be unique across all slots. Compact
integer, normalized, half-float, BGRA and packed formats use the WebGPU
vertex format rules. Normalized and half-float inputs arrive at the
shader as `f32` scalars or vectors. Consult the device's resource limits
for the maximum number of slots and attributes.

A direct draw validates the accessed record range in each bound stream
using `first_vertex` or `first_instance`. An indexed draw validates the
index buffer and instance streams; it cannot inspect GPU index values.
Indirect commands check that required buffers are bound and leave the
GPU-provided counts to the provider.

## Blend or mask a color attachment

Use `Device.render_pipeline_color` with `ColorTargetConfig` to replace
the default color write mask or supply separate RGB and alpha equations.
For example, build the RGB equation with `BlendComponent.new(BlendFactor.One,
BlendFactor.One)` for additive color, then pair it with
`BlendComponent.replace()` to write the source alpha. Set `color.writes`
to `ColorWrites.rgb()` if the draw must preserve destination alpha.

Leave `RenderConfig.blend` at `BlendMode.Replace` to use the custom
configuration. Min and Max require One for both factors. For Constant or
OneMinusConstant, call `pass.set_blend_constant(r, g, b, a)` with normalized
components before drawing; it stays set when switching pipelines within
the pass. Dedicated methods combine the same color settings with
explicit resource layouts and independent vertex streams. This custom-blend
API still uses one single-sample color attachment.

### Look up a pipeline bind group layout

For a pipeline built with an explicit `PipelineLayout`,
`bind_group_layout(index)` rejects indices outside the declared list,
including index zero on an explicitly empty pipeline layout. An empty
group deliberately included in that list is still valid. For inferred
layouts, group metadata is currently provided by the backend: an empty
returned layout alone does not prove that the shader uses that group.

## Resolve a four-sample color pass

Use `Device.multisampled_color` for a dedicated non-sampleable, non-copyable
RGBA8, BGRA8 or Rgba16Float attachment, and optionally `Device.multisampled_depth`
for a matching four-sample Depth24Plus or Depth24PlusStencil8 attachment.
Build a matching pipeline with `Device.render_pipeline_multisampled`; it may
set `RenderConfig.depth`, `stencil`, `compare` and `depth_write`. The ordinary
resolved target must have render attachment usage and match the source's
device, dimensions, format and alpha convention.

```carrot
let source = device.multisampled_color(640, 480)?
let depth = device.multisampled_depth(640, 480)?
let target = device.render_target(640, 480)?
let config = RenderConfig.new()
let pipeline = device.render_pipeline_multisampled(&shader, &config)?
let mut pass = device.command_encoder()?.begin_render_resolve_depth(&source, &depth, &target, 0x102030ff)?
pass.set_pipeline(&pipeline)?
pass.draw(3)?
device.queue()?.submit(pass.end()?.finish()?)?
```

The pass clears and discards the multisample color and depth sources,
preserving only the resolved color destination. Depth is not resolved. Use the
ordinary `Texture` destination for subsequent sampling, presentation or
readback, according to its usages. Existing passes and `RenderConfig` literals
remain unchanged. Multiple color attachments, custom blend equations on
multisampled pipelines and persistent multisample contents are still not
exposed.

Multi-sample pipelines may use `Rgba8Unorm`, `Bgra8Unorm` or `Rgba16Float`
color with optional `Depth24Plus`/`Depth24PlusStencil8` depth and stencil.
To use the fragment's alpha to select covered samples, replace the pipeline
builder in the example with `device.render_pipeline_alpha_to_coverage(&shader, &config)?`.
For explicitly shared resource layouts, use
`render_pipeline_alpha_to_coverage_with_layout`. The fragment shader must
output RGBA at `@location(0)` and must not output a sample mask. Alpha zero
preserves the multisample attachment's existing samples; the resolve still
writes the target. Alpha one adds no sampling restriction. Intermediate
coverage varies by implementation. This is not
alpha blending or automatic premultiplication. Regular four-sample pipelines
still use all rasterized samples. No desktop or Radish renderer change is
implied.

## Draw without a color attachment

For a depth prepass or shadow-map pass, create a renderable
`Depth24Plus` texture and call `encoder.begin_depth_only(&depth)`.
Build a matching pipeline with `Device.render_depth_pipeline` and
`RenderConfig.depth = Option.Some(TextureFormat.Depth24Plus)`. The
shader needs only its vertex entry point; no fragment stage or
placeholder color texture is required. The pipeline still honors the
configured depth comparison and depth-write switch.

The pass defaults to clearing to 1 and storing the result. Use
`DepthLoad.Load` to preserve a previously written attachment, or
`AttachmentStore.Discard` if no later pass needs it. Don't sample a
discarded attachment before writing it again. To sample a stored depth
texture later, give it both render-attachment and texture-binding usage
and bind it with a comparison sampler.

### Offset triangle depth

Opt in with `Device.render_depth_pipeline_with_bias(&shader, &config, DepthBias.new(2, 1.0))`
for a depth-only pass, or `Device.render_pipeline_with_bias` for a color
pass with depth. Set `config.depth = Option.Some(TextureFormat.Depth24Plus)`
and use triangle-list or triangle-strip topology. The constant is in
adapter-dependent depth units; slope scale multiplies the triangle's depth
slope. Both default to zero, and ordinary pipeline constructors are unchanged.
Tune the sign and size for your depth comparison and projection.

These single-sample constructors use inferred groups and the legacy single
vertex stream. Bias is pipeline state, not a per-draw setting. Depth/stencil
formats other than Depth24Plus and non-finite slopes are rejected. Bias clamp
is not exposed because it is not portable across the current native adapters.

## Select a native presentation policy

`Device.surface_with` and `Device.metal_surface_with` accept a
`SurfaceConfig` with physical extent, format, present mode and
compositor alpha. The old constructors still pick the preferred 8-bit
RGBA/BGRA format, FIFO and opaque when supported. A specific choice
must appear in the surface's advertised capabilities: unsupported
requests fail when configuring rather than silently falling back.

Create a surface with zero extent to query `surface.capabilities()`
before rendering. The capability snapshot owns its lists and exposes
the supported SDR formats and modes in API order. After configuration,
`surface.configuration()` reports the chosen values, or returns
`None` while suspended. Resize and surface recovery retain the
requested choices. `desired_frame_latency` is a native-provider hint:
0 leaves the default, 1 favors latency, and 2 or more may allow greater
overlap. It is not a measurement of compositor latency.

RGBA/BGRA linear and sRGB 8-bit formats are supported, not HDR.
The source is still a premultiplied render target. An unpremultiplied
surface receives converted straight-alpha pixels before any sRGB
transfer. The compositor and window host still determine whether the
window can be translucent.

## Run on Android and iOS

Build the provider for each target you ship:

```sh
python3 packages/gpu/tools/provider.py --target aarch64-linux-android vendor/wgpu/aarch64-linux-android
python3 packages/gpu/tools/provider.py --target aarch64-apple-ios vendor/wgpu/aarch64-apple-ios
```

With Radish, name the directory in `radish.toml`, and `radish build` packages
the file for the target it builds:

```toml
[mobile]
wgpu = "vendor/wgpu"
```

In your own project, put the Android `.so` under `lib/<abi>/` in the APK. Link
the iOS `.a` into the app with `-force_load` and `-Wl,-export_dynamic`: an iOS
app cannot carry a loose dynamic library, and the package finds the provider's
functions by name at run time.

Create the surface with `Device.android_surface` (an `ANativeWindow`) or
`Device.metal_surface` (a `CAMetalLayer`). The surface keeps a reference to
that object. Drop the surface before Android's window-destroyed callback
returns. On iOS, resize to zero when the app enters the background and
back when it returns. Android tries Vulkan and then OpenGL ES; iOS uses Metal.

`tests/mobile_native` is a complete app with both hosts, and its
`test_smoke.py` checks the provider tool's triple mapping, build crate type,
failed/missing artifacts, repeat installs and refused overwrite for every
supported target. See
[GB9](https://github.com/RicardoMilos7/carrot/blob/main/spec/gpu-backends.md)
for what runs in an emulator and what still needs a physical device.

## Draw a textured mesh in a native window

`examples/windowed_cube.ct` keeps camera transforms in a uniform buffer,
samples a 2×2 texture, and draws a depth-tested cube into an ordinary
color target. `Surface.try_present` shows that target in a live window.
Color/depth attachments resize in physical pixels; a hidden or zero-sized
window suspends presentation. The app closes on Escape or after 30 seconds.

```sh
carrot run packages/gpu/examples/windowed_cube.ct -- --capture cube.png
carrot run packages/gpu/examples/windowed_cube.ct -- x11
```

The first command requires an OpenGL adapter, including software OpenGL,
but does not open a window. The second requires a real desktop and an
appropriate GPU provider. Use `wayland`, `win32` or `cocoa` instead
on the matching system. This example reports provider failures rather
than hiding them; device loss requires rebuilding the device's resources.
An offscreen capture does not validate swapchain presentation or recovery.
