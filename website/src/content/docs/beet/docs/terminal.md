---
title: Sessions, events, and operations
description: Native POSIX and Windows terminal sessions, panic-safe restoration, inline viewports, and backend operations.
---

## Panic-safe terminal sessions

`Session.open()` saves console modes, enters raw mode and the alternate screen, hides the cursor, and enables mouse,
focus, and bracketed-paste reporting. `Session.open_inline()` stays on the main screen so your UI can live below
ordinary CLI output using `Viewport.Inline(rows)` and `Terminal.insert_before`.

When the `Session` drops—including on `?` early returns and Carrot panics—Beet restores the saved terminal state
before process exit.

## Bounded task-based `Events<M>`

`Events<M>.start(session, tick)` reads keyboard, mouse, paste, focus, and resize events on a background task and
multiplexes them with optional periodic ticks and typed `EventSender<M>` application messages over a bounded 128-entry
channel.

## Direct backend operations

For custom backends or hardware scroll optimization, implement `AdvancedBackend` and call `apply_operation` (or
`native_operation` on live sessions) with `Operation.Clear`, `Operation.InsertLines`, `Operation.ScrollUp`, or
`Operation.ScrollDown`. Unsupported operations report `Ok(false)` rather than failing so callers can fall back to a
normal redraw.
