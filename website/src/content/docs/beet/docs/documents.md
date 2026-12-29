---
title: Markdown and code
description: Render CommonMark and GFM Markdown documents and highlight 14 programming languages safely in the terminal.
---

## Scrollable Markdown documents

`MarkdownState` parses documents with Carrot's official `markdown` package and caches the wrapped layout per terminal
width. Headings, nested lists, tables, blockquotes, links, footnotes, and fenced code blocks render directly with the
active `Theme`. Raw HTML and embedded control characters are displayed inertly as text so untrusted documents can never
send terminal escape sequences.

```carrot
use beet.{Buffer, MarkdownState, MarkdownView, Rect, Theme}

test "markdown lays out headings and keeps controls inert" {
    let mut doc = MarkdownState.new("# Guide\n\n- **Fast** diffing\n- Safe text\n")
    doc.set_theme(Theme.beet())
    let area = Rect.new(0, 0, 28, 6)
    let mut buf = Buffer.empty(area)
    MarkdownView.new().render_stateful(area, &mut buf, &mut doc)
    assert_eq(doc.headings().len(), 1)?
    assert(buf.plain().contains("Guide"))?
}
```

## Highlighted source code

`Code` + `CodeView` supports 14 built-in languages (`carrot`, `rust`, `c`/`cpp`, `javascript`/`typescript`, `go`,
`python`, `shell`, `json`, `toml`, `sql`, `yaml`, `css`, `html`, `zig`) plus custom token sources via
`Code.with_tokens`. Unknown languages fall back cleanly to plain text.

`CodeView` adds optional line numbers (`line_numbers()`), custom starting line numbers (`first_line(42)`), active or
diagnostic line highlighting (`mark_line(Option.Some(index))`), and 2D scrolling via `ScrollState`:

```carrot
use beet.{Buffer, Code, CodeView, Rect, ScrollState, Theme}

test "code view highlights syntax with custom starting line" {
    let code = Code.new("fn main() {{\n    println(\"hi\")\n}}", "ct")
    let mut scroll = ScrollState.new()
    let area = Rect.new(0, 0, 24, 3)
    let mut buf = Buffer.empty(area)
    CodeView.new(&code).line_numbers().first_line(10).theme(Theme.beet()).render_stateful(area, &mut buf, &mut scroll)
    assert(buf.plain().contains("10 fn main()"))?
}
```

In multi-select file browsers, marks apply to visible files. Changing the filter or hiding files clears marks that no longer appear; refreshing also clears marks for removed, broken, or newly non-file entries. Enter confirms remaining marks in display order, or the highlighted file if none remain.
