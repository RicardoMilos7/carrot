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
main thread. Raylib does not need a display for image processing, color
conversion, or the `world_to_screen` and `screen_to_world` 2D camera helpers.
On Linux, ordinary window creation checks that the X11 display is reachable
before entering upstream raylib initialization. Custom raylib platform builds
can explicitly use the unsafe native window entry point after provisioning their
display and context. Query keyboard, mouse, and gamepad buttons for
held, pressed, or released state. Wheel motion retains horizontal and
vertical components, and a disconnected gamepad returns None. Input is
sampled after raylib's frame event poll. The session also provides
frame timing, OpenGL rendering, and native sound playback. Load only
trusted local image, font, model and sound data. PNG export can overwrite
the explicit destination. To work entirely in memory, use `crop_image`
to copy a pixel rectangle from a CPU image and `png_bytes` to encode it
as owned Carrot bytes. Neither needs a window, and the bytes remain live
after the image or session closes.

```carrot
use raylib.{ImageId, RayError, Session}

fn icon_png(ray: &mut Session, atlas: ImageId): Result<List<u8>, RayError> {
    let icon = ray.crop_image(atlas, 16, 0, 32, 32)?
    let encoded = ray.png_bytes(icon)
    ray.close_image(icon)?
    encoded
}
```

Install a trusted raylib **5.5** native build. No vendor library is bundled
or downloaded. Defaults are the 5.5 sonames on Linux and macOS and the
system raylib DLL on Windows; use `unsafe Session.open_path` for another
installation. The private raw declarations come from upstream 5.5
`raylib.h`. Use `rgba` for typed colors instead of C color macros.

Run `carrot test packages/raylib`, then
`carrot run packages/raylib/examples/headless.ct -- /path/to/raylib packages/raylib/tests/fixture.png packages/raylib/tests/crop.png`.
The C program `tests/write_reference.c` checks native layout, verifies the
camera round-trip, and produces both golden images when compiled and
linked against upstream raylib. The Carrot example checks byte-exact memory
export, independent crop editing, and stale handle rejection. For graphical testing, run the three-frame
`examples/hidden.ct` under a desktop or Linux Xvfb. It checks neutral
input, closes and reopens a window while keeping CPU images alive, and
draws again after a stale-texture error. It passes with Xvfb and Mesa
llvmpipe; physical input, GPU and audio output remain separate checks.

The Linux LeakSanitizer job also runs `tests/window_reference.c` using
upstream raylib directly. Its Xvfb fixtures pin just Mesa's software DRI
driver for the process so its global allocation roots remain visible after
close. Leak detection remains enabled: the job must still report a known
Carrot allocation leak under the same driver configuration, and checks
the actual native window and texture destructor counts separately.

For a layout-only check against an installed compatible C SDK, compile
`cc -std=c17 -fsyntax-only packages/raylib/tests/write_reference.c` with the SDK's
include directory. The corresponding Carrot test checks the same sizes,
alignments, and field offsets for all covered types.

## Sound playback

Call `open_audio` once. Load a trusted sound from disk or make a sound
from interleaved mono or stereo `i16` PCM with `sound_from_pcm16`. The
input slice is only borrowed for the synchronous conversion; raylib owns
the playback copy. `SoundSettings` controls volume, pitch, and stereo pan.
Play, pause, resume, stop, and query playback through the typed sound ID.
`close_audio` unloads every remaining sound before closing the device. It
leaves the window and CPU images alone, and you can reopen audio later.

Run `carrot run packages/raylib/examples/sound_playback.ct -- /path/to/raylib`
with an audio device configured. For a deterministic Linux test with no
physical device, build the mock against the same raylib SDK:

```sh
cc -std=c17 -fPIC -shared -I "$RAYLIB_SDK/include" packages/raylib/tests/audio_lifecycle.c \
  -Wl,--no-as-needed -L "$RAYLIB_SDK/lib" -Wl,-rpath,"$RAYLIB_SDK/lib" -lraylib \
  -o "$PWD/raylib_audio_lifecycle.so"
carrot run packages/raylib/examples/sound_playback.ct -- "$PWD/raylib_audio_lifecycle.so" --fixture
```

The mock checks the PCM ABI, conversion failure cleanup, invalid settings,
playback transitions, stale IDs, and exact unload/close order and counts.
It does not verify physical playback or audio rendering quality.

## 3D scenes

Inside `Session.draw`, call `Frame.draw_3d` once for a camera and submit
multiple models and cuboids to that pass. `ModelPose` provides axis-angle
rotation and independent scale per axis. The pass restores 2D drawing on
return, so HUDs can be drawn afterward even if a scene draw returned an error.
Use `Frame.model` as a shortcut for drawing one model.

```sh
carrot run packages/raylib/examples/scene.ct -- /path/to/raylib packages/raylib/tests/triangle.obj
```

This opens a hidden window and checks invalid cameras, model upload and draw,
3D-to-2D transitions, and error recovery after a model is released.
