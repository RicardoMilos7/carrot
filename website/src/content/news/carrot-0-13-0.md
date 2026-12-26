---
title: "Carrot 0.13.0: Beet, GPU Images & Video, Mobile GPU & Audio, and One Language"
description: "Carrot 0.13.0 introduces Beet for terminal UIs, GPU-accelerated images and graphics, the video package, native mobile GPU and audio, 10 new official packages, major Windows and compiler improvements, and removes editions."
date: 2026-12-26
author: "Carrot Team"
version: "0.13.0"
---

Carrot **0.13.0** is out. It introduces **Beet** for terminal applications, brings **GPU acceleration** to `images` and `graphics` alongside a new **`video`** package, adds **native GPU and audio** on Android and iOS, ships **10 new official packages**, and simplifies Carrot into **one edition-less language**.

Install or upgrade with the toolchain manager:

```bash
carrot toolchain install 0.13.0
```

---

## Beet: terminal UI framework

The `tui` package has been renamed to **[Beet](/beet/)**, with its own [documentation site](/beet/docs/) and a much faster rendering engine:

- **Faster drawing**: cells store up to four bytes of text inline, colors are packed, and lists, tables, and wrapped text measure only what is visible.
- **Interactive components**: text editing, controls, menus, dialogs, dropdowns, forms, virtual lists and tables, trees, panes, a file browser, Markdown, code and picture views, themes, animation, and focus/mouse routing.
- **Application loop and testing**: an optional `run_app` loop paired with an in-memory harness for headless tests.

---

## GPU images and graphics, plus `video`

- **`images`**: adds a `Pipeline` of around 60 operations (blur, sharpen, median, warps, color, blend modes, shadows), histograms, ICC color management, and multi-core CPU kernels. Operations run on the GPU automatically when available and faster, or can be forced via code or `CARROT_ACCELERATOR`.
- **`graphics`**: the raster canvas now batches drawing and executes on the GPU or across all CPU cores, with coverage-scaled antialiased edges.
- **`video`**: a new official package over FFmpeg 8 and 9 (loaded at runtime) with whole-file helpers, decoder/encoder/filter layers, and raw bindings.
- **`gpu` and `gltf`**: `TextureFormat.Rgba16Float` renders and samples both natively and in the browser, and `gltf.load_model` now preserves indexed meshes, normals, tangents, texture coordinates, transforms, PBR materials, samplers, and encoded images.

---

## Mobile GPU and audio, and browser C libraries

- **Android and iOS GPU & audio**: packages the pinned GPU provider for Android and iOS (keeping native window references alive for the lifetime of a surface) and adds AAudio and CoreAudio streams with interruption, route-loss, and permission handling.
- **Browser C libraries**: `wasm32-browser` builds can now link C objects and archives directly, alongside browser `f32` parsing.
- **Language ergonomics**: borrow directly from an `any` downcast, serialize fixed-size `[T; N]` arrays, and lend closures to locks without allocating.

---

## Compiler, ABI, and 10 new official packages

- **Compiler & ABI**: monomorphization budgets with causal diagnostics, origin-mapped diagnostics for generated Carrot code, opt-in `carrot bindgen` ownership annotations, target-specific ABI reports and diffs, a Wasm Component Model WIT + Canonical ABI adapter, and typestate protocol transitions.
- **New official packages**: `video`, `ndarray`, `bounded` (bounded integers), `plugin` (versioned plugin ABI), `dicom`, `xlsx`, `fts`, `k8s`, `oci`, and `openapi`. Existing packages also gain `db`/`sqlite` schema drift checks and `httpmock` extensions.
- **Radish UI**: adds a reading magnifier, a property sheet, windowless/external host parity, static AccessKit linking (`link_accesskit`), `Element.role`/`Element.described`/`Role.Status`, quiet dock tab hover fills, and `Renderer.painted_overlays`.

---

## Windows, performance, and tooling

- **Windows**: `std.fs` and the runtime accept paths longer than 260 characters; Windows Unicode arguments and console stdio work reliably; `[target.windows.executable]` configures subsystem, icon, version, and manifest; and `Command.output()` preserves non-UTF-8 output. `std` also adds `io.os_message`, `io.last_os_error`, `String.from_utf16_lossy`, and `path.absolute`.
- **Runtime & compiler speed**: 64 KiB stdout buffering with direct large writes, `BufWriter.with_buffer` and `into_parts`, SIMD 4-chunk Blake3 hashing, cross-CGU inlining for small hot functions and closures (with profile `codegen-units`), faster `List.resize` and `Mutex`, identical function folding in library archives (excluding test code), shared job pools with free-memory work limiting, merged doc tests, and faster cache eviction.

---

## What may break

Carrot is still pre-1.0. When you upgrade, look out for:

- **Editions are removed.** Carrot now has one language (the former edition 2027). The `Edition` type, the cross-edition call bridge, `carrot fix --migrate`, and the `own` keyword are gone, and `own` is now an ordinary identifier. Manifests no longer need an `edition` field (`"2027"` is still accepted and ignored; any other value is an error with migration instructions). Diagnostics `E0114`, `E0115`, and `E0301` are retired.
- **`tui` is now `beet`.** Update imports and dependencies from `tui` to `beet`; see the [Beet migration guide](/beet/docs/migration/).

---

## Try it out

Download `0.13.0` from the [GitHub Release](https://github.com/RicardoMilos7/carrot/releases/tag/v0.13.0) or follow the [Installation Guide](/getting-started/installation/). For every commit in this release, browse the [v0.12.1...v0.13.0 changelog](https://github.com/RicardoMilos7/carrot/compare/v0.12.1...v0.13.0).
