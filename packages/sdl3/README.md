# SDL3

SDL 3.2 windows, events, software surfaces, 2D textures and PCM16
conversion and device playback over a system-installed SDL3 library.
The package does not use SDL2, vendored libraries, or the SDL GPU API.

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
Use `for event in sdl.events()` to pull a bounded batch of typed events, or
`next_event` to poll one event. Mouse wheel values are normalized, and SDL
logical-size and pixel-size changes are distinct. Numeric events do not
allocate. Text and IME composition copy their UTF-8 before the next poll,
so `Event` is cloneable rather than copyable. Unsupported or oversized
events preserve their numeric type. The BMP file calls operate on explicit
local trusted inputs
and the native save call can overwrite its named destination. Audio
conversion works in memory; playback uses an explicitly opened device
stream and never invokes Carrot on an audio thread.

The default libraries are `libSDL3.so.0`, `libSDL3.0.dylib`, and the Windows
system `SDL3.dll`. For another installation use `unsafe Session.open_path`
with a trusted absolute path. The private raw declarations were generated
with `sh packages/sdl3/bindings/regenerate.sh` from the reviewed SDL 3.2 ABI. CI or maintainers with the native development headers can run
`cc -std=c11 -fsyntax-only packages/sdl3/tests/layout.c`. The Carrot test compares all fields of the mapped
ABI types. The C fixture checks every SDL 3.2 event union arm,
including events not exposed by the wrapper.

Run `carrot test packages/sdl3` for the layout checks and
`carrot run packages/sdl3/examples/dummy.ct -- /absolute/path/to/SDL3`
for a mandatory native run. The latter uses SDL's dummy audio and video
drivers and exercises every fixture pixel, byte-for-byte BMP round-trip,
2D rendering with atlas regions and exact backbuffer pixel readback, native error text, ordered synthetic events, PCM conversion,
pause/resume on the dummy device, and a session restart. Real video/audio
output and native leak sanitizer verification are not asserted.

Call `start_text_input` when a field takes focus and `stop_text_input`
when it loses focus. `set_text_input_area` gives the platform the field
bounds and caret offset for candidate-window placement. Composition
ranges count characters, not UTF-8 bytes.

The headless desktop CI check builds the pinned SDL 3.2.10 shared library
and runs the layout and dummy-driver examples in debug and release. It
forces dummy audio/video and removes SDL's dynamic-API override from the
test process. No physical input devices, audio devices, or displays are used.
To reproduce the packaged native check, place the pinned SDL, Box2D, and GLFW
source trees under one directory as `sdl`, `box2d`, and `glfw`, then run:

```sh
python3 tests/check_stage3_headless_bindings.py --sdk-root target/stage3-sdk --carrot target/ci/carrot
```

For native input and ABI checks, compile the fixture with SDL3 development
headers and run the dummy-video example:

```sh
cc -std=c17 -fPIC -shared packages/sdl3/tests/input_events.c -lSDL3 -o /tmp/sdl3-input.so
carrot run packages/sdl3/examples/text_input.ct -- /absolute/path/to/SDL3 /tmp/sdl3-input.so
```

This checks copied multilingual text, IME composition payloads,
candidate rectangle, deliberate oversized input, wheel direction,
focus and drawable size. An actual desktop IME or screen keyboard is
not required for this synthetic test and remains separate verification.

## Sprite atlases and frame captures

Use `fill_surface_region` to prepare a rectangle of a CPU surface. After
uploading that surface, `draw_texture_region` picks the source rectangle in
texture pixels and the destination in logical renderer coordinates.
`capture_region` reads a piece of the rendered frame in physical output
pixels and returns an owned surface. Use it before `present`, and only when
needed: a GPU readback can block. You can read its pixels, save it to BMP,
or close it just like a surface you allocated yourself.

```carrot
use sdl3.{FRect, Rect, SdlError, Session, SurfaceId, TextureId, WindowId}

fn draw_icon(sdl: &mut Session, window: WindowId, atlas: TextureId): Result<SurfaceId, SdlError> {
    let source = FRect { x: 16.0, y: 0.0, w: 16.0, h: 16.0 }
    let destination = FRect { x: 8.0, y: 8.0, w: 32.0, h: 32.0 }
    sdl.draw_texture_region(atlas, source, destination)?
    sdl.capture_region(window, Rect { x: 0, y: 0, w: 64, h: 48 })
}
```
