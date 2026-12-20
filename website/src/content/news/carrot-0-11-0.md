---
title: "Carrot 0.11.0: Radish, WebAssembly, Foreign Packages, and Pure-Carrot Audio"
description: "Carrot 0.11.0 introduces Radish for desktop and browser UI, WASI and browser WebAssembly with WebGPU, typed npm/PyPI/crates.io/Maven dependencies, two-way multi-language interop, native windowing, a pure-Carrot audio stack, and faster builds."
date: 2026-12-20
author: "Carrot Team"
version: "0.11.0"
---

Carrot **0.11.0** is out today, spanning **405 commits** since `v0.10.1`.

Where `0.10.0` focused on precompiled `.ctlib` libraries and parallel builds, `0.11.0` dramatically expands *what you can build with Carrot and where it runs*. This release ships **Radish**, our Elm-style UI framework for desktop and browser apps; **WebAssembly targets** for both WASI and browsers with **WebGPU** support; **typed foreign dependencies** from npm, PyPI, crates.io, and Maven; **two-way interoperability** with Python, JavaScript, C#, Swift, and Kotlin; **native OS windowing** replacing SDL3; a **pure-Carrot audio stack**; a modernized **C interop syntax**; and an opt-in **Cranelift backend preview**.

Install or upgrade to `0.11.0` with the toolchain manager:

```bash
carrot toolchain install 0.11.0
```

---

## Introducing Radish: Desktop and Browser UI in Carrot

Carrot `0.11.0` marks the debut of **[Radish](/radish/)**, a declarative, Elm-style UI framework built entirely in Carrot. Write one model, one view, and one typed message enum—and run the same application in a **native desktop window**, inside a **web browser via WebAssembly**, or **headlessly in tests** with no display required.

Highlights include:

- **Native OS windowing & GPU rendering** on Win32, Cocoa, X11, Wayland, and Headless—with bundled `wgpu-native` auto-discovery and deterministic software rendering.
- **Browser WebAssembly runner** with WebGPU presentation and automatic Canvas 2D fallback, plus **14 live examples** you can run directly in the browser on the redesigned [Radish website](/radish/examples/).
- **Declarative startup** via `#[radish_app(model: ..., message: ..., desktop: ..., browser: ...)]`, powered by Carrot's new typed annotation arguments.
- **Rich widgets, text, and audio**: forms, virtualized lists/tables/trees, command palettes, Unicode Find, screen stacks, HarfBuzz/FreeType text shaping, and app-owned `AudioService`.
- **Headless testing & packaging**: `Driver` and `Program` with a logical clock, widget inspector, theme reload, and `radish-cli` packaging for portable archives, Debian `.deb`, Windows MSI authoring, and macOS `.pkg` authoring.

Read the full launch announcement in **[Introducing Radish: One Elm-Style UI Framework for Desktop and Browser](/news/introducing-radish/)**.

---

## WebAssembly (`wasm32-wasi` & `wasm32-browser`) and Browser WebGPU

Carrot can now compile directly to both **WASI** and **browser WebAssembly** (`wasm32-browser`).

- **Freestanding browser runtime**: Ships entry points, capability imports, cooperative Promise handling, bounded HTTP requests, scalar math routed through host JS math, `i128` arithmetic, and panic flushing—with no host CRT required.
- **Contextual `js fn` exports**: Export typed Carrot functions straight to JavaScript with explicit host-object retention and ABI validation.
- **Bulk-memory primitives**: Compiling freestanding memory routines with WASI SDK 35.0 emits native `memory.copy` and `memory.fill` instructions instead of byte loops. In isolated measurements (Node 24.24 x64, median of seven alternating warmed runs of 384 × 1 MiB):

| Primitive (isolated benchmark) | Byte Loop | Bulk Memory (`wasm32-browser`) |
| --- | --- | --- |
| `memcpy` | 153.64 ms | **9.48 ms** |
| Overlapping `memmove` | 179.93 ms | **5.60 ms** |
| `memset` | 66.80 ms | **4.90 ms** |
| Raw fixture size | 3,826 bytes | **2,713 bytes** |

*(These numbers measure isolated memory primitives, not general application speedups.)*

- **Browser WebGPU in `packages/gpu`**: Adds a bundled WebGPU host adapter (`packages/gpu/browser/webgpu.mjs`), compute and render passes, textures, mapped-view ownership enforcement, canvas surface presentation, and a shared platform-neutral `window_handles` package.

See [Run Radish in the browser](/radish/docs/browser/) and the [GPU guide](/packages/gpu/) to try WebAssembly and WebGPU today.

---

## Typed Foreign Packages: npm, PyPI, crates.io, and Maven

You can now declare external packages from four major ecosystems directly in `carrot.toml`, run `carrot fetch`, and import generated, type-checked modules—no manual bindgen step required:

```toml
[foreign.npm]
escape_js = { package = "escape-string-regexp", version = "5.0.0" }
```

| Registry | Runtime & Integration |
| --- | --- |
| `[foreign.npm]` | Prepares declarations with Node without running lifecycle scripts. Native code calls Node or Bun; `wasm32-browser` builds use the JavaScript loader. |
| `[foreign.pypi]` | Pins a CPython version and stages verified wheels privately without touching system Python. |
| `[foreign.crates]` | Pins `[rust] toolchain` and builds verified Rust shims for selected features on native targets. |
| `[foreign.maven]` | Resolves Maven coordinates on an installed JDK; verified Kotlin 2.2.21 tooling retains Kotlin parameter names and nullability. |

Key guarantees and workflow improvements:

- **Reproducible, offline builds**: `carrot.foreign.lock` pins each target's external graph, artifact hashes, and dependency edges alongside `carrot.lock`, so `carrot build --locked --offline` replays builds without network access.
- **CLI support**: `carrot add` and `carrot remove` now write target-specific and foreign dependencies (for example, `carrot add express --foreign npm --version 5.1.0 --target browser`).
- **Safe verification**: Fetching verifies checksums and reads declarations without executing npm lifecycle scripts, Python build backends, or Maven plugins.
- **Editor integration**: Verified foreign bindings load directly into the compiler query workspace and LSP for completion, hover, and jump-to-declaration, while clear `E0316` diagnostics explain missing pins, incompatible archives, or unsupported targets (WASI cannot host these registry bridges).

Read the full walkthrough in [Use npm, PyPI, Rust, and Maven packages](/guide/foreign-packages/).

---

## Two-Way Multi-Language Interop & Modern C Syntax

### Five New Two-Way Language Adapters

For local code and in-process integration, `0.11.0` adds official packages for calling *into* and *from* Carrot across five languages:

- **Python**: CPython executable calls and a CPython Limited API wheel shim.
- **JavaScript (Node.js & Bun)**: ES module calls and a Node-API addon with generated TypeScript declarations.
- **C# (.NET)**: .NET console adapter calls and `LibraryImport` C-ABI bindings with `SafeHandle`.
- **Swift**: Versioned C interface calls and a SwiftPM modulemap with generated header and `Result` wrapper.
- **Kotlin/JVM**: Java executable calls and a JNI shim with closeable session lifetimes.

For fast, zero-shim bindings, annotate ordinary Carrot functions and run **`carrot interop`**:

```carrot
annotation python on fn

#[python]
fn add(left: i32, right: i32): i32 {
    left + right
}
```

Combined markers (`#[python]`, `#[javascript]`, `#[csharp]`, `#[swift]`, `#[kotlin]`) emit typed runners and client wrappers over a bounded JSON protocol (`1 MiB` limit). See [Call code in other languages](/guide/language-interop/).

### Contextual C Interop Syntax & Build-Script Bindgen

- Replaced legacy `extern` C ABI syntax with contextual `c` declarations and `C` layout markers, complete with migration diagnostics.
- Added `build.Bindgen` in build scripts with tracked C header inputs.
- Completed C bridge and shared-library improvements (`#1764–#1768`) and ported official package C shims to Carrot (`#1769`).

See the [C interop guide](/guide/c-bridge/) for the updated syntax and migration path.

---

## Native Windowing, Pure-Carrot Audio, Fonts, Unicode, and glTF

- **Native window host (SDL3 removed)**: `packages/window` now powers both Radish and standalone apps through native OS backends—**Win32**, **Cocoa**, **X11**, **Wayland**, and **Headless**—with system tray icons, image clipboard, native message boxes, drag position, theme detection, hit regions, and Win32 multitouch. SDL3 has been removed from both `radish` and `audio`.
- **Bundled `wgpu-native` 29.0.1.1**: Carrot releases now ship and auto-discover `wgpu-native` out of the box.
- **Pure-Carrot `audio` package**: Decodes WAV, FLAC, Ogg Vorbis, and MP3 in pure Carrot and ships a polyphonic `Mixer`, high-level `Player` and `AudioRecorder`, `DeviceMonitor`, and live platform backends—**WASAPI** (default) and **WinMM** on Windows, **PulseAudio/PipeWire** and dynamically loaded **ALSA** on Linux, dynamically loaded **Core Audio** on macOS, and **Null** for headless tests. See the [audio guide](/packages/audio/).
- **Typography & Unicode**: Added `fonts` (OpenType shaping with HarfBuzz, FreeType rasterization, bounded LRU glyph mask caching, COLR v0/CPAL color glyphs, and baseline/underline metrics) and `unicode` (UAX #29 grapheme/word/sentence/line-wrap, normalization, case mapping, bidirectional layout, and collation backed by UCD test suites).
- **Static 3D assets (`packages/gltf`)**: Bounded static glTF and GLB scene loading with an offscreen CPU render example.

---

## Language, Standard Library & Official Packages

- **Typed annotation fields**: Annotations can now declare `type`, `struct`, `enum` (with optional `impl A + B | C` constraints), or function signature fields (including `Option<...>`). The compiler type-checks every argument at the annotation site, and reflection exposes type fields via `std.reflect.TypeRef` / `a.field.Type` and function fields as callable values—with full formatter, `.ctlib`, and LSP support.
- **Ownership & pattern-matching refinements**: Shared bindings across or-pattern alternatives (`#1591`), more precise owning fields for explicit shared indexed borrows (`#1627`), ending confined shared loans after closed loop `Bool` blocks (`#1621`), and clearer clone diagnostics (`#1623`).
- **`std.net`**: IPv4/IPv6 address and CIDR prefix values (`#1787`).
- **`json`**: Bounded document values and JSON Pointer (`#1790`).
- **`csv`**: Bounded incremental `StreamReader<R: Read>` over `std.io.Read` with pre-growth field, record, and column limits (`#1785`).
- **`images`**: Bounded APNG frame decoder returning frame rectangles, blend/dispose ops, delays, loop counts, and the default image (`#1788`).

---

## Compiler, Package Manager & Tooling

- **Cranelift preview**: Introduces a measured, opt-in scalar Cranelift dev/JIT backend and explicit native Cranelift AOT previews on Linux, macOS, and Windows MSVC x64—with automatic selection for verified Linux scalar dev builds.
- **Build and `List` speedups**: Bounded optimized library inliner copies (`#1526`), skipped redundant bitcode round trips for single-member archives (`#1524`), preallocated `List` storage when moving fixed-size arrays, faster scalar `List` cloning in dev builds, and reduced redundant capacity checks when extending from slices.
- **Package management improvements**:
  - Plain platform names replace `cfg` target tables in `carrot.toml` (`#1777`).
  - Git dependencies from monorepo subdirectories (`#1784`).
  - Minimum Carrot compiler version enforcement in package manifests (`#1957`).
  - Reused pinned dependencies in doc tests plus atomic lockfile and executable writes (`#1783`).
- **Smarter LSP reloads**: On `carrot.lock` changes, the language server now compares pins and reloads only affected package graphs, keeping open document text intact and publishing diagnostics only for the package that failed (`#1818`).
- **Stable & Nightly docs**: The documentation website now publishes separate Stable and Nightly deployments with shared navigation, alongside the redesigned Radish site and updated diagnostic/lint links.

---

## Breaking Changes & Current Status

Because Carrot is still pre-1.0, `0.11.0` includes a few deliberate breaking changes:

- **Legacy `extern` C ABI syntax** has been replaced by contextual `c` declarations and `C` layout markers (with migration diagnostics).
- **`cfg` target tables** in `carrot.toml` have been replaced by plain platform names (`linux`, `macos`, `windows`, `browser`, etc.).
- **SDL3** has been removed from both `radish` and `audio` in favor of native OS backends.

For an honest breakdown of what is verified in CI versus what still requires real hardware or further work, see [Status and limitations](/reference/status/) and [Radish support status](/radish/docs/status/).

---

## Try It Out

Download `0.11.0` from the [GitHub Release](https://github.com/RicardoMilos7/carrot/releases/tag/v0.11.0), follow the [Installation Guide](/getting-started/installation/), or explore **[Radish live in your browser](/radish/examples/)**. For every commit in this release, browse the [v0.10.1...v0.11.0 changelog](https://github.com/RicardoMilos7/carrot/compare/v0.10.1...v0.11.0).
