---
title: Coming from Ratatui
description: API mappings, naming differences, and built-in capabilities when moving from Rust's Ratatui to Carrot's Beet.
---

Beet is inspired directly by Ratatui's immediate-mode rendering model while shipping a complete native terminal driver,
event stream, interactive controls, Markdown/code/image viewers, themes, animations, and an optional application loop
in one official package.

## Concept and type mapping

| Ratatui (Rust) | Beet (Carrot) | Notes |
| --- | --- | --- |
| `Terminal<CrosstermBackend>` | `Terminal` + `Session` | Built-in POSIX termios & Windows Console backend |
| `Frame` | `Frame` | `render_widget`, `render_stateful_widget`, `_ref` variants, `set_cursor_position` |
| `Buffer`, `Cell` | `Buffer`, `Cell` | Inline 4-byte cells, clean-buffer fast path, `set_char`, `set_string`, `set_style` |
| `Rect`, `Position`, `Size`, `Margin` | `Rect`, `Position`, `Size`, `Margin` | `centered`, `centered_horizontally`, `offset`, `clamp`, `rows`, `columns`, `positions` |
| `Layout`, `Constraint`, `Flex` | `Layout`, `Constraint`, `Flex`, `LayoutCache` | Deterministic integer solver, overlap, spacers, and caller-owned FIFO cache |
| `List`, `ListState` | `ListView`, `ListState` | Named `ListView` so Carrot's prelude `List<T>` stays unshadowed |
| `Table`, `TableState`, `Row` | `Table`, `TableState`, `Row` | Multiline cell measurement + `VirtualTable` for million-row datasets |
| `Block`, `Paragraph`, `Tabs`, `Scrollbar` | `Block`, `Paragraph`, `Tabs`, `Scrollbar` | Explicit border sets, rounded/thick/double borders, title alignment |
| `Chart`, `BarChart`, `Gauge`, `Sparkline`, `Canvas` | Same names + `Calendar` | Adaptive legends and Braille/half-block canvas |
| `TestBackend` | `TestBackend` + `Harness` | Full app replay with simulated clock, pointer gestures, and failure diagnostics |

## What Beet adds out of the box

Where Ratatui applications typically assemble separate crates for input, editing, trees, images, themes, and app
structure, Beet includes them cohesively:

- **Native terminal session & panic safety**: `Session.open()` enables raw mode, alternate screen, mouse, focus, and
  bracketed paste, and restores the console automatically on return or Carrot panic.
- **Interactive components**: `TextInput`, `TextArea` (grapheme-aware with undo/redo), `Form`, `MenuBar`, `Select`,
  `Dialog`, `Toasts`, `CommandPalette`, `StatusBar`, `Badge`, and `KeyValueList`.
- **Large data & rich content**: `VirtualList`, `VirtualTable`, `Tree`, `FileBrowser`, `MarkdownView`, `CodeView`, and
  `PictureView` (Kitty, iTerm2, Sixel, Braille, HalfBlock, Monochrome).
- **Optional `App` loop**: Start with immediate mode and adopt `App`, `TaskScope`, `Timers`, and `Harness` whenever
  the app grows.

```carrot
use beet.{Block, Constraint, Frame, Layout, ListState, ListView, Line, Terminal}

fn main() {
    let mut term = Terminal.new(28, 5)
    let mut state = ListState.new()
    state.select(Option.Some(1))
    let items = List.from([Line.raw("First"), Line.raw("Second"), Line.raw("Third")])
    let _ = term.draw(|frame: &mut Frame| {
        let chunks = Layout.vertical([Constraint.Fill(1)]).split(frame.area())
        let list = ListView.new(items.clone()).highlight_symbol("> ").block(Block.bordered().title("Items"))
        frame.render_stateful_widget(list, chunks[0], &mut state)
    })
    println(term.current_buffer().plain())
}
```
