---
title: Images and graphics protocols
description: Crop, fit, and render RGBA pictures with Kitty, iTerm2, Sixel, Braille, half-block, and monochrome fallbacks.
---

`Picture` stores RGBA pixel buffers in memory (decoded with the `images` package or generated procedurally with
`Picture.from_fn`). `PictureView` and `PictureState` handle cropping (`crop`), aspect-ratio fitting (`Contain`,
`Cover`, `Stretch`), scaling cache, protocol selection, cell-diff coordination, and cleanup.

## Capability detection and protocol fallbacks

`ImageCapabilities.detect()` inspects `KITTY_WINDOW_ID`, `TERM_PROGRAM`, `TERM`, and `ColorLevel` (or simulate any
terminal deterministically with `ImageCapabilities.from_environment`).

`ImageProtocol.Auto` selects the highest-fidelity protocol the terminal supports:

1. **`Kitty`** — APC 32-bit RGBA graphics protocol with image IDs and delete-by-id cleanup.
2. **`ITerm2`** — OSC 1337 inline image placement.
3. **`Sixel`** — DCS 6-row-band Sixel graphics.
4. **`HalfBlock`** — 1×2 pixels per cell using `▀`/`▄` with foreground/background colors.
5. **`Braille`** — 2×4 subpixels per cell (`U+2800`..`U+28FF`) for crisp line art and shapes.
6. **`Monochrome`** — shaded Unicode blocks (`░`, `▒`, `▓`, `█`) with zero color codes.

## Coordinating cell diffs and cleanup

When a native graphics protocol (`Kitty`, `ITerm2`, or `Sixel`) renders into an area, `PictureView` automatically marks
those cells `DiffOption.Skip` so ordinary cell diffs do not overwrite the graphic. The encoded placement is available
via `state.placement()`. Moving, resizing, switching protocols, or calling `state.hide()` (when covered by a modal or
unmounted) records cleanup sequences accessible via `state.take_cleanup()`:

```carrot
use beet.{Buffer, ColorLevel, ImageCapabilities, ImageProtocol, Picture, PictureFit, PictureState, PictureView, Rect}

test "picture protocol selection, skip diff, and cleanup" {
    let pic = Picture.from_fn(4, 4, |_x: usize, y: usize|: (u8, u8, u8) {
        if y < 2 { (220, 68, 118) } else { (98, 204, 140) }
    })
    let area = Rect.new(0, 0, 4, 2)
    let mut buf = Buffer.empty(area)
    let mut state = PictureState.new(1)
    let kitty = ImageCapabilities.from_environment("xterm-kitty", "", "1", ColorLevel.TrueColor)
    PictureView
        .new(&pic)
        .fit(PictureFit.Contain)
        .protocol(ImageProtocol.Auto)
        .capabilities(kitty)
        .render_stateful(area, &mut buf, &mut state)
    assert(state.placement().unwrap().sequence.contains("_Ga=T"))?
    assert(state.hide().contains("_Ga=d,d=i,i=1"))?
}
```
