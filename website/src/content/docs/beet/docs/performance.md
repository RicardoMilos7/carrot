---
title: Performance and benchmarks
description: How Beet keeps 200x60 frame rendering sub-millisecond and how to run the built-in benchmarks.
---

Beet is designed so full-screen 200×60 terminal applications run comfortably at 60+ FPS with minimal allocations and
minimal bytes written to the TTY.

## Design principles for speed

- **Inline cells**: Every `Cell` stores up to four UTF-8 bytes inline with packed `Style` fields—ASCII, box-drawing,
  and single-codepoint Unicode glyphs allocate zero heap memory.
- **Clean-buffer fast path**: Clean buffers skip redundant `reset()` sweeps and short-circuit unchanged `diff()` calls
  in nanoseconds.
- **Minimal ANSI runs**: Only changed runs emit cursor moves and style deltas; identical frames emit zero bytes.
- **Stack-allocated layout solver**: `Layout.split` avoids heap scratch buffers for up to 16 tracks, and `LayoutCache`
  reuses evicted entries in place.
- **Visible-only measurement**: `ListView`, `Table`, `Paragraph`, `VirtualList`, `VirtualTable`, `CodeView`, and
  `MarkdownView` measure only visible rows, keeping 10,000+ item views constant time per frame.
- **Pre-indexed syntax highlighting**: `Language.tokens` builds a keyword lookup set and first-byte comment/quote
  masks once per document, highlighting 10,000 lines of source code in single-digit milliseconds.

## Running the benchmarks

Run the frame and layout benchmarks in release mode from the repository root:

```sh
carrot run --release packages/beet/benchmarks/render.ct
carrot run --release packages/beet/benchmarks/layout.ct
```
