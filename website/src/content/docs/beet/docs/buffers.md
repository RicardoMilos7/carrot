---
title: Buffers and ANSI diffs
description: How Beet stores cells inline, measures Unicode graphemes, and emits minimal ANSI frame updates.
---

Every `Frame` draws into a `Buffer`—a dense grid of `Cell` values addressed in zero-based screen coordinates.

## Inline cells and wide glyphs

Ordinary ASCII, box-drawing, and single-scalar Unicode symbols (up to 4 UTF-8 bytes) live directly inside each `Cell`
with zero heap allocation. Only multi-codepoint grapheme clusters allocate a `Heap<String>`.

Two-column glyphs (such as CJK ideographs and wide emoji) occupy a leading cell with `width() == 2` and a continuation
cell with `width() == 0`. Overwriting or clearing either half automatically clears both cells so no orphan fragments
ever leak to the terminal. Control characters cannot be written as raw terminal commands through text cells.

```carrot
use beet.{Buffer, Color, Rect, Style, width}

test "buffer coordinates and inline cells" {
    let area = Rect.new(0, 0, 12, 2)
    let mut buf = Buffer.empty(area)
    buf.set_string(0, 0, "Beet 界", Style.new().fg(Color.Green).bold())
    buf.set_char(0, 1, '>', Style.new().cyan())
    assert_eq(width("Beet 界"), 7)?
    assert_eq(buf.cell(5, 0).unwrap().width(), 2)?
    assert_eq(buf.cell(6, 0).unwrap().width(), 0)?
    assert_eq(buf.cell(0, 1).unwrap().symbol(), ">")?
}
```

## Minimal ANSI diffs and `DiffOption`

`Terminal` keeps a front buffer and a back buffer. On each frame, `front.diff(&back)` scans row by row and emits
cursor-position sequences only when a run of changed cells starts. If two consecutive frames match, `draw` emits zero
bytes.

Use `Buffer.set_diff_option(x, y, policy)` to coordinate with external renderers or terminal graphics protocols:

- `DiffOption.Normal` — include in normal diff comparison.
- `DiffOption.Skip` — omit this cell even during a full repaint (used automatically under Kitty/Sixel/iTerm2 images).
- `DiffOption.Force` — always re-emit this cell on the next update.

## Synchronized output (DEC mode 2026)

Enable `Terminal.with_synchronized_output(true)` (on by default in `run_app` and `run_app_with`) to wrap non-empty
frame flushes in `\x1b[?2026h` … `\x1b[?2026l`, preventing partial-frame flicker in modern terminals.
