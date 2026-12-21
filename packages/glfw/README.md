# GLFW 3.4

Use the GLFW window manager without writing C. `Session` owns the native
runtime and all windows it creates. Manually close a window by ID, or drop
the session to close outstanding windows before terminating the runtime.
A stale or foreign ID is rejected and never dereferenced.

```carrot
use glfw.{Platform, Session}

fn open_hidden(): Result<()> {
    // The calling OS thread is the process main thread.
    let mut glfw = unsafe { Session.open(Platform.Null)? }
    let window = glfw.create_window(320, 200, "Headless", visible: false)?
    let (width, height) = glfw.size(window)?
    println(format("{width} x {height}"))
    Result.Ok(())
}
```

The main-thread requirement is part of the unsafe constructor contract, as is
exclusive control over the active GLFW implementation. Subsequent session
methods are safe and the session is not transferable to a worker thread.
Input is polled and native errors preserve their code and message. A window
can be created with no client graphics API (also for Vulkan use) or with
OpenGL. To use Vulkan, enable the extensions from `vulkan_extensions` on
your instance, open a `ClientApi.None` window, and call
`with_vulkan_surface`. It destroys the native surface on both success and
a callback error, before the window can close. The callback can still poll
the session. Keep your instance and loader alive until the call returns,
and destroy any swapchains before returning from the callback. A Vulkan
surface is not a swapchain or a rendering engine.

Runtime prerequisite: system GLFW 3.4 with the upstream ABI. Install it
separately or call `unsafe Session.open_path` with a trusted absolute
library path. The default names are `libglfw.so.3`, `libglfw.3.dylib`,
and system `glfw3.dll`, respectively. No vendoring or fetching occurs at build
time. The private raw declarations are generated from `bindings/glfw34.h`
with `carrot bindgen`.

Run `carrot test packages/glfw` for the layout checks, and
`carrot run packages/glfw/examples/null_platform.ct -- /absolute/path/to/glfw`
for a mandatory native smoke test. The smoke exercises the null platform,
window size changes, typed input and a native error, stale-handle rejection,
automatic cleanup, and a fresh session. With GLFW development headers, compile
`tests/null_reference.c` against the same libraries to check native size,
offsets, expected error callback, and output against the independent C ABI.

```sh
cc -std=c11 packages/glfw/tests/null_reference.c -lglfw -o /tmp/glfw-reference
/tmp/glfw-reference
```

Desktop compositors, real graphics contexts and leak-sanitizer runs are
separate verification.

## Verify Vulkan presentation

With Vulkan development headers, GLFW 3.4, and a Vulkan driver installed:

```sh
cc -std=c17 -fPIC -shared packages/glfw/tests/vulkan_probe.c -lvulkan -o /tmp/glfw-vulkan-probe.so
CARROT_TEST_VULKAN_VALIDATION=1 carrot run packages/glfw/examples/vulkan_surface.ct -- \
  /absolute/path/to/libglfw.so.3 /tmp/glfw-vulkan-probe.so
```

The optional environment variable requires Khronos validation layers. The
example queries presentation support on a real surface, exercises failure
and success cleanup, and verifies that a window with an active surface
cannot close. It passes with Linux Xvfb and Mesa lavapipe, a software Vulkan
driver. Native macOS/Windows presentation and physical GPUs are separate
verification. On macOS, the loader and instance also need the platform's
Vulkan portability configuration.

For a layout-only check against an installed compatible C SDK, compile
`cc -std=c17 -fsyntax-only packages/glfw/tests/null_reference.c` with the SDK's
include directory. The corresponding Carrot test checks the same sizes,
alignments, and field offsets for all covered types.
