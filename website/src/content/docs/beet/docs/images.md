---
title: Images and graphics protocols
description: Crop, fit, and render RGBA pictures with Kitty, iTerm2, Sixel, Braille, half-block, and monochrome fallbacks.
---

`Picture` stores RGBA pixel buffers in memory (decoded with the `images` package or generated procedurally with
`Picture.from_fn`). `PictureView` and `PictureState` handle cropping (`crop`), aspect-ratio fitting (`Contain`,
`Cover`, `Stretch`), scaling cache, protocol selection, cell-diff coordination, and cleanup.

## Draw the same view in a graphics terminal or over SSH

Keep a `PictureState` for each on-screen picture. In an `App.view`, give the picture a widget rectangle just as you
would a paragraph. You do not write escape sequences or detect a terminal brand.

```carrot
use beet.{Frame, Picture, PictureFit, PictureState, PictureView, Rect}

fn draw_preview(frame: &mut Frame, picture: &Picture, state: &mut PictureState) {
    frame.render_stateful_widget(
        PictureView.new(picture).fit(PictureFit.Contain),
        Rect.new(2, 2, 30, 8),
        &mut *state,
    )
}
```

Try the [interactive gallery](https://github.com/RicardoMilos7/carrot/blob/main/packages/beet/examples/native_pictures.ct):
`carrot run packages/beet/examples/native_pictures.ct`. Press **m** to move the picture, **c** to cover or
uncover it, and **q** to quit. Plain terminals still render the picture with Unicode cells.

## Which protocol does Beet use?

1. The first frame always draws without waiting. `run_app` and `run_app_with` ask the terminal itself about Kitty
   graphics and Sixel support, and ask for the pixel size of a cell. On POSIX, the terminal driver's pixel dimensions
   can supply the cell size too. The event stream is the only reader; bracketed paste, mouse and keys keep working.
2. With a positive Kitty reply and usable dimensions, Beet transfers bounded RGBA chunks once and reuses the
   image ID when only its origin moves. Otherwise an advertised Sixel capability uses an eight-color RGB palette;
   alpha below 128 is transparent. Sixel retransmits moved pictures because it has no retained image ID.
3. No timely positive reply, unknown dimensions, a blocked multiplexer or an oversized raster means ordinary text
   cells. Choose `ImageProtocol.Braille` or `Monochrome` for a deliberately text-only view. `Contain` centers,
   `Cover` crops, and `Stretch` fills. Clipping crops the fitted result rather than stretching the whole source into
   the part that happens to be visible.

### Disable probing or force a known protocol

```carrot
use beet.{AppConfig, GraphicsMode, GraphicsSettings}

fn main() {
    // Use a measured cell size when forcing graphics. No capability query is sent.
    let known = AppConfig.default().graphics(GraphicsSettings.force(GraphicsMode.Sixel, 8, 16))
    let text_only = AppConfig.default().graphics(GraphicsSettings.force(GraphicsMode.Cells, 0, 0))
    let through_tmux = AppConfig.default().graphics(GraphicsSettings.auto().through_tmux(true))
}
```

Automatic probing lasts 150 ms by default. Change `timeout_ms` in `GraphicsSettings` to choose another budget (up to
one second); zero disables probing. tmux and GNU screen default to cells. Opt into tmux only after explicitly
enabling `allow-passthrough` in tmux; Beet does not change it. GNU screen remains cell-only. Environment variables
that identify a graphics terminal are **not** proof that the current transport passes graphics through.

### Custom event loops, frames and cleanup

Use `Events.start_with_graphics` when you own the event loop, and apply `events.graphics_profile()` with
`term.set_graphics(...)` before drawing. The normal application loop does this for you. The frame tracks what it
displayed: moving, covering, changing or omitting a picture removes only its previous placement, not the whole
screen. A native session also cleans up on exit. When writing `Terminal.draw`'s ANSI yourself, emit
`term.remove_images()` before relinquishing the screen.

A standalone `Buffer.empty` does **not** own a raw terminal. For advanced custom transports the older
`ImageCapabilities`, `state.placement()`, `take_cleanup()` and `hide()` still expose low-level Kitty, Sixel and
iTerm2 bytes; the caller must handle placement and cleanup. The managed runner does not negotiate iTerm2.

See the [terminal graphics verification instructions](https://github.com/RicardoMilos7/carrot/blob/main/tests/beet/PICTURES.md)
for independent pixel checks and live emulator testing.
