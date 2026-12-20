---
title: "Introducing Radish: One Elm-Style UI Framework for Desktop and Browser"
description: "Meet Radish, Carrot's declarative UI framework for native desktop windows and WebAssembly browsers—with typed messages, GPU and software rendering, audio, headless testing, and packaging."
date: 2026-12-20
author: "Carrot Team"
---

Today we are introducing **[Radish](/radish/)**, the declarative UI framework built for Carrot.

Radish follows a simple idea: **one model, two homes**. You describe your application state as ordinary Carrot values, return an owned `Element<Msg>` tree from a pure `view` function, and handle user intent through typed messages in `update`. Native window handles, GPU resources, focus tracking, and browser canvases live inside the runtime—never tangled into your application state.

The exact same app runs as a **native desktop executable** (with no external runtime to install), compiles to **WebAssembly for the browser**, or runs **headlessly in tests** with deterministic pixel and accessibility checks.

Explore the redesigned [Radish home](/radish/), trace the architecture interactively at [Radish Architecture](/radish/architecture/), or try **14 live apps right in your browser** in the [Radish Examples gallery](/radish/examples/).

---

## One App, Configured Once for Desktop and Browser

With Radish's new `#[radish_app]` annotation—built on Carrot's typed annotation fields—a single model factory declares both desktop and browser startup with full compile-time type checking and zero string names:

```carrot no-run radish-app
use radish.{App, BrowserOptions, BrowserRenderMode, DesktopConfig, Element, RenderMode, RunOptions, button, radish_app}

struct Counter { count: i32 }

enum Msg : Clone { Increment, }

Counter : App<Msg> {
    fn view(&self): Element<Msg> {
        button("Count: {self.count}").on_press(Msg.Increment)
    }

    fn update(&mut self, msg: Msg) {
        match msg { Msg.Increment => self.count += 1 }
    }
}

struct Desktop {}

Desktop : DesktopConfig<Counter, Msg> {
    fn options(): RunOptions<Counter, Msg> {
        RunOptions<Counter, Msg>.new("My Counter")
            .logical_size(400, 240)
            .render_mode(RenderMode.Gpu)
    }
}

fn browser_options(): BrowserOptions {
    BrowserOptions.new()
        .size(400, 240)
        .renderer(BrowserRenderMode.Canvas2d)
}

#[radish_app(model: Counter, message: Msg, desktop: Desktop, browser: browser_options)]
fn new_counter(): Counter {
    Counter { count: 0 }
}
```

Install the Radish CLI with `carrot install packages/radish-cli`, then build both targets from the same file:

```sh
radish app counter.ct counter --target native
./counter
radish app counter.ct dist/counter.wasm --target wasm32-browser
```

The compiler verifies that `Counter` implements `App<Msg>` and `Msg` implements `Clone`. Each target calls only its own config factory, and the CLI generates the entry points before invoking Carrot.

---

## How Radish Fits Together

| Piece | Your job | Radish's job |
| --- | --- | --- |
| **Model** | Hold durable data in an ordinary Carrot value. | Keep the model alive between frames. |
| **View** | Return an owned `Element<Msg>` that describes the interface. | Reconcile the description with the retained tree. |
| **Message** | Define a typed enum for user intent. | Route input to the right element and deliver `Msg`. |
| **Update** | Mutate the model and return any `Effect<Msg>`. | Run effects, lay out, paint, and handle the window. |

Beyond the core loop, Radish includes the structural primitives real applications need:

- **Stable keys**: Keys preserve widget identity, keyboard focus, text selection, and undo history across rebuilds—even when items move or reorder.
- **Composable child views and scoped effects**: Reuse components with `Element.map`, isolate async work with `Effect.map`, `Effect.debounce`, `Effect.latest`, and `Effect.cancel_scope`, and share read-only view dependencies with `ViewContext<T>`.
- **Typed screen navigation**: `ScreenStack<S>` manages history limits, per-visit identity (rejecting stale async replies from earlier visits), return-key focus restoration, **Alt + Left** back navigation, and multi-pane namespacing.
- **Localization and RTL**: Store a `UiLocale` with `UiText` overrides for notices, command palettes, and spin boxes, with per-entry English fallback and `.mirrored(locale.rtl())` layout support.

---

## Native Desktop Windows—No SDL Required

Radish runs directly on Carrot's native OS window backends in `packages/window`—**Win32**, **Cocoa**, **X11**, and **Wayland**, plus **Headless** for CI and automated tests. SDL3 has been completely removed.

Apps get native desktop integration out of the box:

- **System tray icons**, native **message boxes**, **file dialogs**, and **menus with keyboard shortcuts**.
- **Image and text clipboard**, **drag-and-drop** feedback with drag positions, and **hit regions**.
- **DPI scaling**, **dark/light theme detection**, **IME composition placement**, and **Win32 multitouch**.
- **Close guards** to confirm unsaved work before a window exits.

Choose your desktop renderer explicitly with `RenderMode`:

| Mode | When to use it |
| --- | --- |
| `RenderMode.Auto` | Default for development and everyday apps: tries GPU first, falls back to software, and can retry GPU on later frames. |
| `RenderMode.Gpu` | Strict GPU verification: reports an error if the GPU provider is unavailable rather than falling back silently. |
| `RenderMode.Software` | Deterministic captures and diagnosing renderer differences without loading a GPU provider. |

---

## First-Class Browser Support and Live Gallery

Compile a Radish app to `wasm32-browser` and mount it onto any `<canvas>` with `mountRadish`. The browser owns the frame loop, canvas sizing, device pixel ratio, and input; Radish owns the model, layout, and rendering.

- **WebGPU with Canvas 2D fallback**: The browser host tries WebGPU first and automatically falls back to software Canvas 2D when WebGPU is unavailable.
- **Explicit capability security**: A browser app receives no ambient filesystem, clipboard, or storage access. Embedders grant only the named callbacks an app asks for (such as clipboard writes, site-local draft storage, or browser file selection/download), supporting both synchronous returns and Promises.
- **14 live examples on the web**: Visit the redesigned [Radish Examples gallery](/radish/examples/) to run apps directly in your browser, inspect their exact Carrot source, toggle 1:1 sizing, or save a PNG capture:
  - *Drawing & tools*: **Pixel Peaks**, **Print workshop**, **Asset studio**, **Chart canvas**, and a standalone 32×32 **Sprite editor** with zoomable pixel canvas, single-stroke undo, and PNG export.
  - *Apps & workflows*: **Counter**, **Typed form validation**, **Layout and reusable styles**, **Navigate between screens**, **Persisted task list**, **Undo without a dialog**, **Typed calendar input**, **Copy a note**, and **Keep a local draft**.

---

## Controls, Text, Graphics, and Audio

Radish ships with the widgets and subsystems to build desktop-grade tools without assembling a dozen unrelated libraries:

- **Rich controls & large data**: Buttons, controlled text editors (UTF-8 grapheme/word/line editing with undo/redo history, IME, and clipboard), spin boxes, keyboard calendars, tabs, disclosures, searchable combo boxes, popovers, notices, and command palettes with recent commands. Virtualized lists, tables, and trees handle **100,000-item queues** with checked rows, keyboard reordering, drag insertion markers, and accent-folding Unicode Find.
- **Text shaping & Unicode**: OpenType shaping via HarfBuzz, FreeType outline rasterization with bounded per-face LRU glyph mask caching, COLR v0/CPAL color glyphs, and complete UCD test suites for grapheme/word/sentence/line breaks, normalization, case mapping, bidi, and collation.
- **Graphics & animation**: Retained quad/image/vector batching backed by bundled `wgpu-native` on desktop and WebGPU in the browser, damage-tracked software compositing, typed easing and analytic springs, and static subtree layer caching.
- **App-owned audio (`AudioService`)**: Off-thread WAV, FLAC, Ogg Vorbis, and MP3 decoding, separate `Music` and `Sfx` buses, seeking, looping, rate-limited position events, explicit microphone recording with peak/dBFS metering, device enumeration and change notifications, and `AudioConfig.headless()` for deterministic tests. See [Play and record audio](/radish/docs/audio/).

---

## Headless Testing, Inspection, and Packaging

Because views are pure values and state lives in your model, testing a Radish app does not require opening a window:

```carrot
use radish.{App, Driver, Element, button, column, row, text}

enum Msg : Clone { Decrement, Increment }
struct Counter { count: i64 }

Counter : App<Msg> {
    fn view(&self): Element<Msg> {
        column([
            text<Msg>("Count: {self.count}").key("count"),
            row([
                button("−").on_press(Msg.Decrement).key("down"),
                button("+").on_press(Msg.Increment).key("up"),
            ]).spacing(8.0),
        ]).padding(16.0).spacing(8.0)
    }

    fn update(&mut self, message: Msg) {
        match message {
            Msg.Decrement => { self.count -= 1 }
            Msg.Increment => { self.count += 1 }
        }
    }
}

fn main() {
    let mut d = Driver<Counter, Msg>.new(Counter { count: 0 }, 320.0, 180.0)
    assert(d.click("up"))
    assert_eq(d.program.model.count, 1)
    assert(d.find_text("Count: 1").is_some())
}
```

- **Logical-clock simulation**: Advance timers and debounced effects instantaneously via `Program.advance(ms)` without sleeping.
- **Accessibility & visual assertions**: Inspect semantic trees, accessible names, focus, and actions (with an opt-in AccessKit bridge on desktop), and compare software-rendered frames against reference images with explicit per-channel tolerances.
- **Built-in developer tools**: Outline visible widgets with the pinned inspector (bounds, semantics, previous-frame draw counts), inspect frame timings, and opt into live TOML theme reloading during development.
- **Packaging with `radish-cli`**: Stage prebuilt apps across Linux, Windows, and macOS; build portable archives and Debian `.deb` packages (including desktop PNG icons); author Windows WiX v4 MSI and macOS `.pkg` payloads; and verify Ed25519-signed release manifests offline.

---

## Honest Status

Radish is **under active development**. Our automated CI suite rigorously covers headless layout, input, virtualization, software pixel references, Unicode vectors, HarfBuzz/FreeType shaping, software-Vulkan + Xvfb GPU surfaces, AccessKit bridge mocks, and browser WebAssembly execution.

Automated checks do **not** replace real hardware verification: physical GPU drivers, native IME behavior, real screen readers, display-server edge cases, OS code signing, notarization, and installer testing on clean target machines still require per-platform sign-off. Read the full breakdown in [Support status and release checks](/radish/docs/status/).

---

## Get Started

- **[Radish home](/radish/)** — overview, screenshots, and live Pixel Peaks preview
- **[Live Examples](/radish/examples/)** — 14 interactive browser demos with full Carrot source
- **[Interactive Architecture](/radish/architecture/)** — step through a click from message to pixels
- **[Get Started Guide](/radish/docs/)** — views, child composition, effects, and navigation
- **[Desktop Guide](/radish/docs/desktop/)** · **[Browser Guide](/radish/docs/browser/)** · **[Audio Guide](/radish/docs/audio/)**
- **[Full-Stack Guide (Harvest Sync)](/radish/docs/full-stack/)** · **[Migration Guide](/radish/docs/migration/)** · **[Testing Guide](/radish/docs/testing/)**
