# SDL3

SDL 3.2 windows, events, software surfaces, 2D textures and PCM16
conversion and device playback over a system-installed SDL3 library. The package does not use
SDL2, vendored libraries, or the SDL GPU API.

```carrot
use sdl3.{Color, Config, Session}

fn pixels(): Result<()> {
    // When SDL exclusively belongs to this application on the OS main thread:
    let mut sdl = unsafe { Session.open(Config.new(video: false))? }
    let surface = sdl.create_surface(48, 24)?
    sdl.fill_surface(surface, Color.rgba(31, 123, 194))?
    println(format("{:?}", sdl.pixel(surface, 0, 0)?))
    Result.Ok(())
}
```

The unsafe constructor requires process main-thread use and exclusive
control of SDL initialization and termination. After initialization, the
session and its windows are confined to that thread. Handles name resources
owned by the session and are checked before every use. Closing a window
invalidates its textures and destroys its renderer; dropping the session
releases all remaining resources before ending the SDL runtime.
`next_event` pulls typed events; unsupported event variants preserve their
numeric type. The BMP file calls operate on explicit local trusted inputs
and the native save call can overwrite its named destination. Audio
conversion works in memory; playback uses an explicitly opened device
stream and never invokes Carrot on an audio thread.

The default libraries are `libSDL3.so.0`, `libSDL3.0.dylib`, and the Windows
system `SDL3.dll`. For another installation use `unsafe Session.open_path`
with a trusted absolute path. Direct calls to `sdl3.raw` instead require
the application to configure the native link library. The raw subset was
generated with `sh packages/sdl3/bindings/regenerate.sh` from the reviewed
SDL 3.2 ABI. CI or maintainers with the native development headers can run
`cc -std=c11 -fsyntax-only packages/sdl3/tests/layout.c`.

Run `carrot test packages/sdl3` for the layout checks and
`carrot run packages/sdl3/examples/dummy.ct -- /absolute/path/to/SDL3`
for a mandatory native run. The latter uses SDL's dummy audio and video
drivers and exercises pixels, BMP round-trip, 2D rendering, a synthetic
wake event, PCM conversion, and pause/resume on the dummy device. Real video/audio output and native leak
sanitizer verification are not asserted.
