# Verify native terminal pictures

Build the actual interactive app from the repository root:

```sh
carrot build packages/beet/examples/native_pictures.ct -o /tmp/beet-pictures
carrot build tests/beet/native_error.ct -o /tmp/beet-picture-error
python3 tests/beet/verify_pictures.py /tmp/beet-pictures --failure-fixture /tmp/beet-picture-error
```

This POSIX PTY test uses the real event reader, renderer and terminal session.
It supplies **simulated replies**, decodes each Kitty RGBA pixel, checks Sixel
palette planes and geometry, checks moving/covering/uncovering and shutdown
bytes, and verifies raw mode restoration after a normal exit, a returned error and a panic. It also exercises silent, negative
and late replies, tmux fallback and forced cells. It does **not** substitute
for a terminal implementing the protocol.

Inside Kitty (not tmux), run:

```sh
python3 tests/beet/verify_pictures.py /tmp/beet-pictures --live kitty
```

Inside a Sixel-capable terminal, e.g. xterm configured with DEC terminal ID 340
and `allowWindowOps: true`, run:

```sh
python3 tests/beet/verify_pictures.py /tmp/beet-pictures --live sixel
```

The live test relays the actual terminal's replies rather than injecting
capabilities. To exercise both from a Linux build worker, install Xvfb, xauth,
xterm (built with Sixel), Kitty, X11 fonts, Mesa software GL, ImageMagick and Pillow and run
`bash tests/beet/live-pictures.sh /tmp/beet-pictures`. The CI step uses an
authenticated virtual X display, two genuine emulator processes and software GL. It samples
the dedicated display to confirm the two colored regions move and disappear under an overlay;
it does not certify a physical display, hardware GPU or every terminal.

For a human visual check, directly run the gallery: a red left half and blue
right half should appear at the indicated rectangle. Press **m** (move), **c**
(cover), **c** again (uncover), resize the terminal, then **q** (quit). Verify
there is one image, no old pixels or scrolled-away text, and a restored prompt.
Try a plain terminal and `--cells` for the text fallback.

Protocol references: [Kitty graphics](https://sw.kovidgoyal.net/kitty/graphics-protocol/)
and [xterm control sequences](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html).
