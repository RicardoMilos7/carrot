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
OpenGL; it can query required Vulkan instance extensions. Vulkan surface
creation is not yet wrapped.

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
