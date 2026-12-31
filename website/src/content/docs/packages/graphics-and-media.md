---
title: Graphics, audio, and windows
description: Decode and process images, video, and audio, render two-dimensional graphics, run GPU workloads, and control native windows.
---

Choose the layer that matches the job. `images` and `graphics` can make pixels without a window or GPU, and use a GPU
by themselves where it is faster.
`gpu` is for device-backed drawing and compute. `window` is the native shell that reports input and provides
surface handles, not a layout system. If you need application widgets and state management, start with
[Radish](/radish/) and its [separate handbook](/radish/docs/).

## Create a PNG in memory

Paint a small image, encode it as PNG bytes, and decode it again. The example doesn't write a file or open a window.

```carrot
use images
use images.{Format, Image, Rgba}

fn main(): Result<()> {
    let mut image = Image.filled(16, 16, Rgba.rgb(30, 60, 120))?
    images.fill_rect(&mut image, 4, 4, 8, 8, Rgba.rgb(240, 180, 40))
    let png = images.encode(&image, Format.Png)?
    let decoded = images.decode(png.as_slice())?
    println("{}x{} ({} PNG bytes)", decoded.width(), decoded.height(), png.len())
    Result.Ok(())
}
```

## Apply effects

A `Pipeline` chains some 60 operations — blurs, sharpening, color, blending, warps, and more — and runs them together:

```carrot
use images.{Accelerator, Image, Pipeline, Rgba}

fn main(): Result<()> {
    let photo = Image.filled(640, 480, Rgba.rgb(90, 120, 200))?
    let look = Pipeline.new().fit(320, 320).blur(1.5).sharpen(0.8).saturation(1.2).vignette()
    let automatic = look.clone().run(&photo)?
    let on_the_processor = look.on(Accelerator.Cpu).run(&photo)?
    println("{automatic.width()}x{automatic.height()}, {on_the_processor.width()}x{on_the_processor.height()}")
    Result.Ok(())
}
```

By default the package finds the GPU, uses it for work that gains from it, and falls back to the CPU. Choose for the
whole program with `images.set_accelerator(Accelerator.Gpu)` or `Cpu`, or from outside it with the environment variable
`CARROT_ACCELERATOR` (`auto`, `cpu`, `gpu`). The `graphics` canvas follows the same choice. The GPU needs the wgpu library
that the [GPU guide](/packages/gpu/) describes; without it, everything runs on the CPU.

## Convert and make video

[`video`](/api/video/index.html) reads and writes almost every video and audio format through
[FFmpeg](https://ffmpeg.org). It loads FFmpeg 9 or 8 when the program runs, so install its shared libraries or set
`CARROT_FFMPEG_DIR` to their directory; `video.version()` tells what was found.

```carrot
use video.{Hardware, TranscodeOptions, VideoReader, transcode}

fn main() {
    let options = TranscodeOptions {
        max_height: Option.Some(720),
        hardware: Hardware.Auto,
        ..TranscodeOptions.default()
    }
    if let Result.Err(e) = transcode("holiday.mov", "holiday.mp4", options) {
        println("{e}")
    }
    if let Result.Ok(reader) = VideoReader.open("holiday.mp4") {
        for picture in reader {
            println("{picture.unwrap().seconds}")
        }
    }
}
```

Each picture is an `images.Image`, so it goes straight into a `Pipeline`. The package also writes videos of images and
samples (`VideoWriter`), makes thumbnails and GIFs, copies streams between containers, and has decoders, encoders, filter
graphs, subtitles, and FFmpeg's C API (`video.raw`) for the rest. FFmpeg has its own license, the LGPL or the GPL, which
applies if you ship its libraries.

## Play a local file

`PlaybackSession` is a bounded, clock-driven player for the pictures and sound of a local file. It does not require
Radish or an audio device: the caller advances the clock from its audio sink and takes RGBA pictures with millisecond
timestamps, ready for a Radish `VideoSurface`. Open asynchronously with `open_async`, control the clock with
`play`/`pause`/`resume`, seek with `seek` (which flushes both queues and makes earlier frames stale), and poll
`take_event` for end and error notifications. Silent files play too.

```carrot
use video.{PlaybackOptions, PlaybackSession}

fn main() {
    match PlaybackSession.open_with("holiday.mp4", PlaybackOptions.default()) {
        Result.Ok(mut session) => {
            if let Result.Ok(()) = session.play() {
                if let Option.Some(frame) = session.take_due_frame() {
                    println("first picture at {} ms", frame.pts_ms)
                }
                if let Option.Some(block) = session.take_audio() {
                    let _ = session.advance_frames(block.frames())
                }
            }
        }
        Result.Err(e) => println("{e}"),
    }
}
```

Decoded pictures can also feed Radish: `VideoSurface.new()` accepts frames up to
4 MiB each, while `VideoSurface.with_budget(bytes)` sets an explicit total resident budget for full-resolution 1080p or
4K playback; see [present decoded video frames](/radish/docs/rendering/#present-decoded-video-frames).

## Decode and draw

- [`images`](/api/images/index.html) — decode, resize, and encode images, including progressive and multi-scan
  JPEG decoding, lossy WebP (VP8 + `VP8X`/`ALPH`) decoding and encoding (`encode_webp_lossy`), and APNG decoding
  and encoding (`decode_apng`, `encode_apng`, `encode_apng_frames`). Check the package's format matrix for full
  encoder, decoder, and animation coverage.
- [`graphics`](/api/graphics/index.html) — rasterize paths, shapes, fills, and strokes on the CPU or the GPU.
  See the [graphics guide](/packages/graphics/) for coordinate conventions and examples.
- [`fonts`](/api/fonts/index.html) — inspect fonts and work with glyphs, shaping, and text rasterization.
  See the [fonts guide](/packages/fonts/) for the available providers and supported fonts.
- [`gltf`](/api/gltf/index.html) - load bounded static or animated glTF and GLB scenes. `load_model` keeps
  indexed meshes, normals, texture coordinates, vertex colors, metallic-roughness materials and encoded images; `load` flattens a
  plain scene into colored triangles; `load_animated` adds typed nodes, animation channels and samplers with
  STEP/LINEAR/CUBICSPLINE interpolation, skins with joint weights and inverse bind matrices, and morph targets with
  deltas and weights. None is a complete 3D scene runtime or renderer.
- [`audio`](/api/audio/index.html) — decode, encode, resample, and process audio; use supported native devices for
  playback and capture. The [audio guide](/packages/audio/) separates file processing from device I/O.

## Use glTF vertex colors

Both rich glTF loaders return `Primitive.colors`: consecutive `COLOR_0` to
`COLOR_7` sets containing linear `[f32; 4]` RGBA values indexed alongside
`positions`, `normals` and `texcoords`. The loader accepts float and normalized
unsigned-byte/short RGB and RGBA accessors and supplies alpha 1 for RGB.
Multiply `COLOR_0` by the material's linear base color and base texture in your
renderer, including alpha; higher color sets are available for custom shading.
The legacy flattened `gltf.load` refuses per-vertex colors instead of losing them.

```carrot
use gltf.Primitive

fn vertex_tint(mesh: &Primitive, vertex: usize): [f32; 4] {
    if mesh.colors.is_empty() {
        [1.0; 4]
    } else {
        mesh.colors[0][vertex]
    }
}
```

## Use glTF material extensions

`load_model` and `load_animated` support the Khronos texture transform, unlit
and emissive-strength extensions. `TextureRef.texcoord` selects the effective
UV set, including an override, and `TextureRef.transform.apply(uv)` applies
scale, rotation in radians, then offset. Each material's five texture references
have their own transform; coordinates remain top-left-origin glTF UVs.

A renderer uses `Material.unlit` to disable illumination without removing base
color, vertex color or alpha coverage. `Material.emission()` provides linear
HDR emission from the core factor and `emissive_strength` before the emissive
texture. The unlit and emissive-strength extensions cannot coexist on a
material. Supported extensions can be required; unknown required ones still
fail, and optional unknown extension objects are ignored.

```carrot
use gltf.{Material, TextureTransform}

fn example() {
    let t = TextureTransform { offset: [0.25, 0.5], scale: [2.0, -1.0], rotation: 0.0 }
    assert_eq(t.apply([0.25, 0.25]), [0.75, 0.25])
    let mut m = Material.new()
    m.emissive = [0.25, 0.5, 1.0]
    m.emissive_strength = 4.0
    assert_eq(m.emission(), [1.0, 2.0, 4.0])
}
```

## Use compressed KTX2 glTF textures

Both rich loaders preserve `KHR_texture_basisu` encoded bytes, dimensions,
color descriptors and mip ranges. Read `Texture.image` for the effective
image; `basisu_image` and `fallback_image` preserve both authored indices.
Call `images.decode` for level zero or `images.decode_ktx2` with `mip:` for
a stored level as RGBA pixels. Color maps require sRGB descriptors; normal,
occlusion and metallic-roughness textures use linear data descriptors.

Use the isolated native KTX Software worker, or register the [browser Basis
adapter](https://github.com/RicardoMilos7/carrot/blob/main/packages/images/browser/basis.mjs)
with your local initialized Khronos `libktx_read` module before starting the
browser guest. See [the image decoding example](/examples/images/) for the
provider setup. Without a decoder, an optional extension uses its authored
PNG/JPEG fallback; required Basis is rejected. No automatic download, GPU
block-format transcode or streaming is performed.

## Decode meshopt-compressed glTF geometry

The loaders support the ratified `EXT_meshopt_compression` buffer-view
extension with pure Carrot decoding for attributes, triangle lists and index
sequences, including octahedral, quaternion and exponential postfilters. Both
required compressed-only buffers and optional core fallbacks are understood.
Resolved compressed and expanded bytes share the caller's finite buffer
budget, and malformed streams, invalid accessors and unsupported required
extensions fail explicitly. `KHR_mesh_quantization` and the separate
experimental `KHR_meshopt_compression` extension are not yet supported as
required features.

## Decode Draco-compressed glTF geometry

The three glTF loaders support `KHR_draco_mesh_compression` for their
TRIANGLES primitives, including indexed and unindexed geometry, positions,
normals, UV/color attributes and skin joints/weights. The locked Apache-2.0
`draco-core` decoder is bundled as a native provider. It validates declared
geometry and expansion limits; no runtime decoder downloads occur.

Use `gltf.draco_available()` to check whether the provider is installed or
registered. Browser builds can use the same decoder as a separate freestanding
Wasm module, initialized from the app's own offline assets with the
`gltf/browser/draco.mjs` adapter. Build it from a Carrot source checkout:

```sh
rustup target add wasm32-unknown-unknown
RUSTFLAGS="-C link-arg=--max-memory=536870912" cargo build --locked --release \
  -p carrot_draco_provider --target wasm32-unknown-unknown
```

Register the initialized provider before running the guest:

```javascript
import { instantiate } from "./app.mjs";
import { dracoFunctions } from "./draco.mjs";
const { instance } = await WebAssembly.instantiateStreaming(fetch("./carrot_draco.wasm"), {});
const app = await instantiate(undefined, { functions: dracoFunctions(instance) });
app.run();
```

The browser adapter enforces its own byte quotas and uses bounded chunks.
When no provider is registered, or on WASI, an optional file with a valid
uncompressed core representation works; required compressed-only geometry
reports an unavailable-decoder error.

## Set a finite glTF load budget

All glTF loaders accept an optional `LoadLimits` value. The default retains
100,000 triangles, 300,000 vertices and 32 MiB of resolved buffer bytes, with
separate encoded image and cumulative decoded-payload limits. Explicitly
larger finite limits support larger scenes; repeated source views still count
the owned decoded copies. Limits distinguish `GltfError.Limit` from malformed
`GltfError.Invalid` data and reject settings above hard portable ceilings.
The decoded budget is not total process RSS or a substitute for image-pixel
or renderer memory budgeting.

```carrot
use gltf.{Asset, LoadLimits, Model, load_model}

fn load_landscape(data: [u8], assets: &List<Asset>): Result<Model> {
    let mut limits = LoadLimits.new()
    limits.triangles = 1000000
    limits.vertices = 500000
    limits.buffer_bytes = 128 * 1024 * 1024
    limits.glb_bytes = 130 * 1024 * 1024
    Result.Ok(load_model(data, assets, limits)?)
}
```

## Load and sample an animated glTF scene

`gltf.load_animated` returns typed channels (`TargetPath.Translation`, `Rotation`, `Scale` or
`Weights`), sampler times and values with `Interpolation.Step`, `Linear` or `CubicSpline`, skin
joints and inverse bind matrices, and morph target deltas and weights. The returned scene owns its
data, and `sample` returns an owned `Pose` snapshot without mutating the scene. Static files still
load through `load_model`; its static result refuses animated fields rather than dropping them.

```carrot
use gltf.{Asset, load_animated}

fn main(): Result<()> {
    let json = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],"bufferViews":[{"buffer":0,"byteLength":36}],"buffers":[{"byteLength":36,"uri":"mesh.bin"}]}"#
    let mut positions = List<u8>.new()
    positions.resize(36, 0)
    let assets = List<Asset>.from([Asset { uri: "mesh.bin".to_string(), bytes: positions }])
    let scene = load_animated(json.as_bytes(), &assets)?
    let pose = scene.sample_static()?
    assert_eq(scene.nodes.len(), 1)
    assert_eq(pose.world[0][15], 1.0)
    println("loaded {} node", scene.nodes.len())
    Result.Ok(())
}
```

Sampling clamps outside the keyframe range, STEP holds the earlier key, LINEAR interpolates
vectors and weights and slerps shortest-path rotations, and CUBICSPLINE uses glTF's Hermite tangent
rows and normalizes rotations. `world_vertex` applies morph deltas and skinning with the node's
joint weights. Malformed accessor ranges, counts, times, non-finite values, topology, joint indices
or unsupported interpolation are rejected with an error instead of being silently dropped.

## Render and present

- [`gpu`](/api/gpu/index.html) — work with devices, buffers, textures, and render or compute pipelines.
  Start with the [GPU guide](/packages/gpu/) for provider setup and target requirements.
- [`radish`](/api/radish/index.html) — build declarative app interfaces and test them headlessly.
  The [Radish handbook](/radish/docs/) covers desktop, browser, and [native Android and iOS](/radish/docs/mobile/).
- [`window`](/api/window/index.html) — create native windows and receive input, clipboard, or file-drop events.
  See [native windows](/packages/native-windows/) for event-loop and backend choices.
- [`window_handles`](/api/window_handles/index.html) — pass platform window descriptors between libraries.
  Use `window` if you actually need to create a window, route its events, or obtain a live handle.

For OpenGL, [`glfw`](/api/glfw/index.html) can request an explicit version and
profile with `create_gl_window`. Query the actual context with `gl_version` and
use `framebuffer_size` rather than the logical window size for the render target.

For a text interface in a terminal, use [`beet`](/packages/beet/), not the windowing stack.

## Native libraries and SVG charts

- [`charts`](/api/charts/index.html) generates deterministic SVG for line, bar, scatter, histogram, and pie
  charts. It does not need a display or raster backend. Legends fit vertically even in small viewports,
  and histograms return an error if the requested bins cannot be distinguished at the data's precision.
- [`glfw`](/api/glfw/index.html), [`sdl3`](/api/sdl3/index.html), and [`raylib`](/api/raylib/index.html)
  wrap native libraries with explicit resource ownership. Install a supported version, and distinguish a headless
  fixture from testing a real window, input device, or GPU. In GLFW, use
  [`Session.with_vulkan_surface`](/api/glfw/index.html) with a window opened using `ClientApi.None`.
  It keeps the window open and destroys the surface when your callback returns.
  Create the Vulkan instance with GLFW's required extensions and clean up your
  swapchains before leaving the callback. SDL3 applications can start text
  input on a focused field, set its IME candidate area, and consume typed
  text, composition, wheel, focus, and drawable-size events. In raylib,
  poll button transitions and wheel motion after each frame; you can close
  and recreate the window without discarding CPU images or audio. Make an owned
  sound from PCM or a trusted file, use `SoundSettings` for volume, pitch, and
  pan, and pause or resume with its `SoundId`. Closing audio retires its sounds
  but does not close the window. Use `Frame.draw_3d` for several models or cubes
  under one camera, then draw the 2D overlay. The pass restores 2D mode even if
  a scene draw returns an error.

- [`box2d`](/api/box2d/index.html) owns a physics world and validates body,
  shape, and joint handles. Shapes can filter collision categories or report
  sensor overlaps without producing a collision response. Connect bodies with a
  distance joint, a hinged pivot, or a slide along a local axis. Hinges and
  slides can have motors and limits; `joint_motion` returns radians or linear
  distance according to the joint type. Use `QueryFilter` with `World.ray` to
  select visible collision layers without adding native callbacks. For an impact
  sound or effect, enable hit events on a shape and read the last step's
  `contact_hits`: each hit gives both shapes, a world-space point, the contact
  normal, and the approach speed.
- [`miniaudio`](/api/miniaudio/index.html) provides a native bridge for bounded
  audio codecs, PCM resampling and filtering, playback, and input capture.
  Use `Audio.decoder` to decode WAV or FLAC into reusable PCM blocks without
  opening a device or storing the entire decoded track. The decoder owns the
  compressed input, and `rewind` restarts decoding without reopening the file.
  Use `Audio.effect_chain` for persistent filters or delays across PCM blocks,
  or `Audio.effect_graph` to split and mix parallel routes. Add validated
  second-order filter coefficients with `Audio.effect_graph_with_biquads`.
  These graphs run on the caller's thread without opening an audio device.
  For continuous playback, prefill a fixed queue with `Audio.stream_prefilled`
  and refill it with `PlaybackStream.write`. Keep any frames it cannot accept
  yet; if it runs dry, playback fills with silence and counts underruns.
  For generated audio, reuse a scratch list with `PlaybackStream.write_generated`.
  The producer runs on the caller and generates only as many frames as
  the queue accepts; the device callback never runs the closure.
  For selecting a fixed input channel in real time, compile a literal with
  `std.realtime.project_pcm` and pass its validated plan to
  `Audio.stream_projected`. The output is mono, with optional sign inversion.
  Use the Null backend for silent
  tests. Read into a reusable buffer and check the dropped-frame counter
  if your app must detect capture gaps. This package is distinct from
  Carrot's [audio package](/packages/audio/) and requires building the bridge.

For direct upstream C interop, generate an opt-in module with
`packages/miniaudio/bindings/generate_upstream.py` from the exact 0.11.23
header and matching C options. Link separately to the native symbols.
The module contains unsafe declarations for devices, codecs, converters,
and effect nodes. Use the safe bridge unless you need direct control of
native storage and lifetimes.

### Decode into a reusable buffer

This example asks the bridge to convert to stereo at 48 kHz. Each successful
read returns a count of **frames**, not samples. For stereo, process only the
first twice-that-many samples in the buffer. A zero-frame read into a nonempty
buffer means end of input.

```carrot
use miniaudio.{Audio, AudioError}

fn count_frames(audio: &Audio, encoded: [u8]): Result<u64, AudioError> {
    let mut decoder = audio.decoder(encoded, 48000, 2)?
    let mut pcm = List<f32>.new()
    pcm.resize(512 * decoder.channels() as usize, 0.0)
    let mut total: u64 = 0
    loop {
        let frames = decoder.read_into(&mut pcm)?
        if frames == 0 { break }
        total = total + frames as u64
    }
    Result.Ok(total)
}
```
