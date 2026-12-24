# Radish browser applications

This document specifies the browser app host for [Radish](../packages/radish/README.md)
([#1972](https://github.com/RicardoMilos7/carrot/issues/1972)). It builds on
[Carrot's browser WebAssembly target](wasm-browser.md) and
[the gpu package's WebGPU backend](gpu-webgpu.md). This is separate from
native Android and iOS app support.

## App and host

**RW1.** A browser entry point runs the same model, update, and view as a
desktop or headless Radish program. The embedder supplies a canvas or an
explicit mount element. Event listeners, animation callbacks and host
capabilities belong to that mount, not to the document at large. Unmounting
stops callbacks, removes any host-owned controls, disposes the WebAssembly
session, and releases renderer resources. The host must not deliver events
after unmount.

**RW2.** The app's logical geometry is in CSS pixels. The backing buffer
tracks the canvas's measured size and device pixel ratio. Input coordinates
are relative to the canvas in those same logical units. Repeated resize or
display-density changes must not allocate unbounded backing buffers. A
zero-size or hidden view need not produce a frame. Animations and timers
use elapsed time; the browser is permitted to throttle background frames.

An app source may import `radish.radish_app` and annotate its initial model
factory with `#[radish_app(model: Model, message: Msg)]`. Radish declares
this ordinary Carrot annotation in the package. It accepts a model struct
implementing `App<message>` and a message type implementing `Clone`,
using the typed declaration fields from [RFL20](reflection.md#rfl20-annotation-fields-that-take-a-declaration-issue-1985).
The factory is a safe, non-generic, zero-argument function returning the model.

The `radish app` CLI, not the compiler, generates the entry point when building
annotated standalone app sources. On `wasm32-browser` it generates the empty Wasm
entry and the five existing host exports; the model factory runs on mount, not
at loader startup. For native desktop it generates an entry using Radish’s
standard single-window runner with an 800×600 logical window, the model type
name as its title, and automatic rendering. Keep manual and generated entry
points separate. Existing manual entries and custom hosts keep their behavior.
The CLI does not support a WASI Radish runner.

Optional `desktop: Desktop` and `browser: browser_options` arguments name
a struct implementing `DesktopConfig<Model, Msg>` and a zero-argument
function returning `BrowserOptions`, respectively. The generated wrapper
reflects the annotation rather than parsing or recreating declaration names.
The browser host reads the configuration export, if present,
before mounting, accepts explicit host renderer overrides, and never
treats a guest setting as a grant of browser capabilities.

## Rendering

**RW3.** WebGPU is preferred when the browser can create and use a device
and canvas presentation context. If WebGPU is unavailable or initialization
or presentation fails, continue using Radish's CPU renderer and present its
pixels through Canvas 2D. Fallback does not replace the app's model. The two
canvas context types are exclusive on a given element; the host must not
assume a canvas that acquired WebGPU can acquire Canvas 2D later. An
explicit software setting is useful for reliable tests and compatibility.

## Input and platform capabilities

**RW4.** Pointer, wheel, keyboard, focus and committed text become the same
Radish events as their native counterparts. Observe pointer cancellation,
IME composition and browser input focus separately. A composed character
must not be inserted again by a keyboard event. Intercept a browser shortcut
or scroll gesture only when the app actually owns it. A mouse press that
`Down`, `ShiftDown` and `ContextMenu` cannot describe arrives as `PointerDown`
with its button and modifiers, and the page's own menu stays closed over the
canvas. `Element.cursor` sets the canvas's CSS `cursor`, and disposing the mount
restores the page's value.

**RW5.** Canvas pixels do not expose semantics to a screen reader. Supply
a DOM accessibility representation for supported Radish roles and actions;
keep it in sync with application state and scope it to the mount. A real
browser running the DOM tree is verification of DOM behavior, not a claim
of screen-reader interoperability. Browser permissions and user activation
apply to services such as clipboard access. Native-only services must not
silently report success on the web.

## Verification

**RW6.** Check actual compiled apps in a real browser, including both
WebGPU and software, keyboard and text input, resize, and cleanup. An
unavailable WebGPU adapter is not a GPU pass. Canvas 2D must still run in
that case. Website examples should use built Carrot applications rather
than matching JavaScript mockups, and show a useful fallback while assets
are unavailable. Report tested browsers and any limitations separately.

Browser builds linked with the official GPU package reserve a 1 MiB guest
stack for normal UI layout and event dispatch, including when a Radish app
selects Canvas 2D at runtime. Ordinary non-GPU browser builds keep the
linker's default stack size.
