---
title: Graphics, audio, and windows
description: Decode and process images and audio, render two-dimensional graphics, run GPU workloads, and control native windows.
---

Choose the layer that matches the job. `images` and `graphics` can make pixels without a window or GPU.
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

## Decode and draw

- [`images`](/api/images/index.html) — decode, resize, and encode images. Check the package's format matrix for
  encoder, decoder, and animation coverage.
- [`graphics`](/api/graphics/index.html) — rasterize paths, shapes, fills, and strokes with a CPU renderer.
  See the [graphics guide](/packages/graphics/) for coordinate conventions and examples.
- [`fonts`](/api/fonts/index.html) — inspect fonts and work with glyphs, shaping, and text rasterization.
  See the [fonts guide](/packages/fonts/) for the available providers and supported fonts.
- [`gltf`](/api/gltf/index.html) — load a bounded subset of static glTF and GLB geometry into triangles.
  It is not a complete 3D scene runtime or renderer.
- [`audio`](/api/audio/index.html) — decode, encode, resample, and process audio; use supported native devices for
  playback and capture. The [audio guide](/packages/audio/) separates file processing from device I/O.

## Render and present

- [`gpu`](/api/gpu/index.html) — work with devices, buffers, textures, and render or compute pipelines.
  Start with the [GPU guide](/packages/gpu/) for provider setup and target requirements.
- [`window`](/api/window/index.html) — create native windows and receive input, clipboard, or file-drop events.
  See [native windows](/packages/native-windows/) for event-loop and backend choices.
- [`window_handles`](/api/window_handles/index.html) — pass platform window descriptors between libraries.
  Use `window` if you actually need to create a window, route its events, or obtain a live handle.

For a text interface in a terminal, use [`tui`](/packages/tui/), not the windowing stack.
