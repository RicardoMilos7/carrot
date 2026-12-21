# raylib 5.5

A native game and drawing package. The `Session` owns images, GPU textures,
fonts, models, audio sounds and its raylib window/audio context; typed IDs
are checked before use. Resources can be closed early, or are released in
dependency order at session drop. Drawing operations exist on a borrowed
`Frame` value that `Session.draw` opens and closes, including on an error
return from the closure.

```carrot
use raylib.{Session, rgba}

fn headless(): Result<()> {
    // At the application entry point on the OS main thread:
    let mut ray = unsafe { Session.open()? }
    let image = ray.image(48, 24, rgba(60, 90, 130))?
    ray.image_rect(image, 4, 4, 8, 8, rgba(218, 89, 46))?
    ray.export_png(image, "render.png")?
    Result.Ok(())
}
```

The constructor requires exclusive ownership of raylib on the process
main thread. Raylib does not need a display for the image/color APIs.
On Linux, ordinary window creation checks that the X11 display is reachable
before entering upstream raylib initialization. Custom raylib platform builds
can explicitly use the unsafe native window entry point after provisioning their
display and context. The package also provides keyboard polling, cursor/gamepad state, frame
timing, OpenGL-backed rendering, and native sound playback. Load only
trusted local image, font, model and sound data. PNG export can overwrite
the explicit destination.

Install a trusted raylib **5.5** native build. No vendor library is bundled
or downloaded. Defaults are the 5.5 sonames on Linux and macOS and the
system raylib DLL on Windows; use `unsafe Session.open_path` for another
installation. `raylib.raw` is generated from upstream 5.5 `raylib.h`;
direct calls bypass resource/scoping checks and require the application
to link raylib. The bindgen subset omits compound C macros such as named
colors; use `rgba` for typed colors.

Run `carrot test packages/raylib`, then
`carrot run packages/raylib/examples/headless.ct -- /path/to/raylib packages/raylib/tests/fixture.png`.
The golden image is produced by `tests/write_reference.c` compiled and
linked against upstream raylib. For graphical testing, run the three-frame
`examples/hidden.ct` under a desktop or Linux Xvfb. It exercises draw
scopes and texture lifetime, but does not check physical audio output.
