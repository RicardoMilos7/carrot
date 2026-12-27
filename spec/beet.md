# The beet official package (#270, #1372)

`use beet` loads the bundled terminal UI library and opt-in application framework under the usual official-package
resolution and lockfile rules. The package is written in Carrot and uses the standard library, the `markdown` package,
and the host's terminal APIs.

## Architecture Decision (#1389)

Beet provides **two layered APIs in one package** with a strict **one-way dependency boundary**:

1. **Immediate-mode core** (`Session`, `Events`, `Buffer`, `Cell`, `Style`, `Rect`, `Layout`, `Frame`, `Terminal`,
   `TestBackend`, `Widget`, `StatefulWidget`, and built-in widgets/charts): owns no event loop, starts no tasks outside
   explicit `Events.start`, and never depends on `App`, `run_app`, or `Harness`. Programs that only want full control
   over their own terminal loop import only these types (`packages/beet/examples/counter.ct`, `dashboard.ct`,
   `inline.ct`, `explorer.ct`).
2. **Opt-in application framework** (`App`, `Flow`, `AppConfig`, `run_app`, `run_app_with`, `CancelToken`, `TaskScope`,
   `Timers`, `Harness`, and interactive components): built purely on top of the immediate-mode core.
   - **State ownership**: the application owns its state struct and every component state (`TextState`, `TreeState`,
     `FileBrowser`, `Form`, `CommandPaletteState`, `PictureState`). No hidden framework widget tree or global mutable
     state exists.
   - **Component identity**: callers identify focusable and clickable widgets with ordinary `Copy + Eq` IDs (`Focus<T>`,
     `HitMap<T>`), keeping state stable across resizes, theme changes, and screen switches.
   - **Messages, effects, and cancellation**: background tasks communicate through typed `EventSender<M>` messages and
     `TaskScope<M>` with `CancelToken` and `spawn_latest` so stale task results are dropped automatically.
   - **Drop-down escape hatch**: `App.view(&mut self, frame: &mut Frame)` receives the exact same `Frame` and `Buffer`
     as standalone immediate-mode code, so raw widgets and custom `Widget` implementations mix freely with high-level
     components.

**Alternatives considered**:
- *Retained widget tree with framework-owned state*: rejected because Carrot's value semantics and local borrow checker
  make application-owned state simpler, faster, and trivially inspectable in headless tests without virtual DOM diffing.
- *Separate mandatory framework package*: rejected in favor of keeping the zero-dependency immediate-mode core and the
  opt-in `App` layer inside `beet` so `use beet` gives one cohesive Ratatui-class import surface while standalone
  immediate-mode clients pay nothing for `App`/`Harness`.

## BEET1. Sessions and input (#318)

`Session.open()` requires terminal stdin and stdout. It saves console modes,
enables raw input, enters the alternate screen, hides the cursor and requests
mouse, focus and bracketed-paste reports. `open_inline()` saves the cursor on
the main screen instead. Dropping a session restores the saved modes and leaves
the alternate screen or restores the saved cursor. Ordinary error returns run
this cleanup. A session reserves the process-wide cleanup slot. A second open
fails while it is active. Failed setup rolls back the terminal changes.
The runtime invokes cleanup before reporting a Carrot panic (#1373).
Forced process termination can bypass it.

Unix uses termios, poll, read, write and TIOCGWINSZ. Windows uses console modes,
wide input records and output, and the visible console rectangle. Coordinates
are zero-based. The incremental decoder retains partial UTF-8 and escape
sequences across chunks. Bracketed paste contents are delivered literally.
Windows hosts can report unframed clipboard input as individual keys.

## BEET2. Buffers and frames (#319)

`Rect` is half-open. Cells store a glyph and a style. A two-column glyph owns a
continuation cell. Clearing or replacing either column clears the whole glyph.
Control characters cannot be emitted as raw commands through a text cell.
The width and style rules are in [BUFFER.md](../packages/beet/BUFFER.md).

Each draw resets the back buffer and cursor request. On completion the terminal
emits maximal adjacent changed runs per row, swaps buffers and increments the
frame count. An unchanged frame and cursor emit no bytes. The first draw, a
viewport change, explicit invalidation and recovery from output failure force a
full repaint. `Terminal.with_synchronized_output(true)` wraps non-empty flushes
in DEC mode 2026 markers (`\x1b[?2026h`…`\x1b[?2026l`). `try_draw` discards a
failed render without swapping. `draw_on` queries the current size before
painting. `draw_with` supplies the completed buffer, ANSI changes and cursor to
a custom backend. Fixed viewports are clipped to the screen. Inline viewports
occupy the bottom rows, and `insert_before` scrolls the region above them.

For manual rendering (#1377), `get_frame` resets the pending frame.
`flush` returns the pending update without committing it. `swap_buffers`
commits once. `flush_with` commits on successful presentation and invalidates
on failure, retaining the pending surface for retry. `apply_buffer` clips a
prebuilt surface in absolute coordinates and commits it. A cell marked
`DiffOption.Skip` is omitted even on repaint. Returning to normal forces
a write, as does `Force`. Both columns of a wide glyph share one policy.

`TestBackend` (#1378) stores styled cells, an optional visible cursor and
a bounded history of rows removed by upward scrolling at the screen origin.
The oldest row is evicted first. History is disabled by default.
Plain assertions include trailing spaces. Styled assertions compare rendered
colors and modifiers as well as glyphs.

## BEET3. Layout and widgets (#320)

A split returns one region per constraint, in order, even when some regions
are empty. Margins and spacing consume space first. Requests are allocated
in priority order (Min, Length, Percentage, Ratio, Max). Conflicting peers
share remaining space proportionally using cumulative floor rounding.
Adjacent requests in the same proportional class carry fractional cells
while the denominator stays constant. A zero denominator requests zero.
Positive fills share the rest by weight, rounding down each share against
the remaining space and weight. In their absence minima expand equally. Flex
places unused space at the end, start, both edges or between regions. Legacy
assigns it to the last region. This is a deterministic integer allocator.

The [layout rules](../packages/beet/LAYOUT.md) specify overlap, rectangular
iteration and FIFO caching (#1374–1375). A cache hit must return the same
regions as a fresh split. Capacity zero disables storage. Empty regions
break overlap. Rectangle positions are absolute and visit rows in order.

`Widget` receives a rectangle and a mutable buffer. `StatefulWidget<S>` also
receives application-owned state. Their reference variants borrow the widget.
The [widget guide](../packages/beet/WIDGETS.md) and [chart guide](../packages/beet/CHARTS.md)
describe the built-ins. Widgets paint in call order. Clear an overlay's area to
remove previous glyphs and styles before drawing its contents.

Panels, tabs, shadows and scrollbars use explicit glyph and style settings.
Lists and tables measure multiline content before applying selection and
scrolling (#1379–1382). See [navigation](../packages/beet/NAVIGATION.md).
Charts fit legends to the remaining plot. Canvas shapes share the built-in
coordinate transform. Calendar providers style visible dates (#1383–1386).
See [maps and calendars](../packages/beet/MAPS.md), [style composition](../packages/beet/STYLE.md)
and [Beet branding and migration](../packages/beet/MIGRATION.md) (#1387–1388).

## BEET4. Event stream (#321)

`Events<M>` owns a session and a task. Input, size changes, optional timer ticks,
application messages and input errors share a bounded 128-entry channel.
Producers wait for capacity. A zero interval disables ticks. The input task
checks the viewport and input every 10 ms and resolves an ambiguous Escape
after 30 ms of inactivity. Shutdown closes the channel, wakes blocked senders,
joins the input task and releases the session. A failed send returns its message.

## BEET5. Backend operations (#1376)

[Backend capabilities](../packages/beet/OPERATIONS.md) distinguish unsupported
operations from transport errors. Scroll intervals are half-open, and counts
are clipped to the available rows. Unsupported queries return no value.
The event reader handles cursor reports without discarding unrelated input.

## BEET6. Components and input (#1391–#1396)

The components live in `beet` and are optional. Each is a widget plus a
state value that the application owns. `handle` takes one input and returns an
`Outcome`; `Ignored` means that nothing changed and another component may use the
input. No component opens a session, starts a task or reads a clock. Mouse input
is compared with the areas of the last draw.

A shortcut matches the character that a key produces, so Shift is not part of a
printable shortcut. `Focus` keeps one current id per scope, and closing a scope
restores the id from before it. `HitMap` returns the region that was added last
and gives drags and the release to the component that received the press.

Text is edited by grapheme cluster. Line breaks in a paste become spaces in a
one-line field, and other control characters except tabs are removed. Typing in a
row is one undo step. A virtual list or table calls its provider only for rows
near the viewport. A disabled menu entry is never highlighted or chosen.
`Tree` supports stable IDs, lazy loading, filtering, virtualization of visible
rows, and Unicode/ASCII/hidden branch guides. `CommandPalette`, `StatusBar`,
`Badge`, and `KeyValueList` compose directly with `Theme`.

A form shows an error once its field has been left or a submission was tried. It
reports a submission only when every check of every enabled field passes and no
slow check is running. Slow checks, suggestions and directory listings carry a
ticket: an answer with an old ticket changes nothing.

## BEET7. Files, documents and images (#1397–#1399)

A file browser changes its directory only after the listing succeeded. Directories
come first, then the chosen order (ascending or descending), then names without
regard to case. Multi-select mode marks files with Space and returns `ChosenMany`.
`cancel_pending` discards in-flight directory loads. A link reports the kind of
its target, and an entry whose details cannot be read is listed as broken and
cannot be chosen.

Markdown is parsed by the official `markdown` package and laid out once per width.
Raw HTML, unknown languages and control characters are shown as plain text; no
part of a document can emit a terminal command. A highlighter gives ordered byte
ranges, and ranges that overlap, leave the text or cut a character are ignored.

A live picture starts as cells. In automatic mode the event loop asks for Kitty graphics, primary device
attributes (Sixel flag 4), and cell dimensions in pixels (CSI 16 t). The first frame never waits; only replies during
the bounded negotiation window enable a protocol. Without a positive answer and usable dimensions the cell renderer
remains active. An application can force cells or a known protocol and measured cell size. Multiplexers are cell-only
unless explicitly enabled. Known Kitty and Sixel replies must not turn into keystrokes or consume unrelated input.

Native images use the same source crop and Contain, Cover or Stretch fit as cells, but in actual pixels. Clip against
the viewport before encoding. A live frame owns its placements: remove a picture when a later painter covers it, it is
omitted, the viewport changes, or the session exits. Erase only the previously occupied rectangle; never clear the
entire screen to remove an image. Scrollback and cells belonging to other applications are not drawing surfaces.
Kitty uploads each retained raster once and places it by ID, including on moves. Sixel uses a bounded palette and
redraws only changed placements. Do not write untrusted text as a graphics command. Bounds, IDs and data come from
the renderer, and the pixel-data transport uses an encoding with no embedded control sequences. Native raster sizes
are bounded; oversized pictures fall back to cells. Existing standalone buffer rendering keeps `ImagePlacement`,
`hide` and `take_cleanup` for custom backends.

## BEET8. Themes, color levels and motion (#1400–#1401)

A theme is a `Copy` set of styles by role (`Theme.beet()`, `dark()`, `light()`,
`monochrome()`, `high_contrast()`, `nord()`, `solarized_dark()`, `catppuccin()`).
`ColorLevel.detect` reads `NO_COLOR`, `COLORTERM` and `TERM`. `Buffer.limit_colors`
and `Theme.limit` reduce colors while preserving modifiers for focus and selection.
`Animation`, `ColorTransition`, `Spring`, `Spinner`, and `Throbber` are pure
functions of caller-supplied elapsed time and honor `MotionPreference.Reduced`.

## BEET9. Application loop, tasks, timers, and harness (#1389–#1390, #1402)

`run_app` and `run_app_with` own the session, the event stream and the terminal.
`start` runs once before the first draw; `shutdown` runs on clean exit or input
error, and the session is always restored. Waiting events are coalesced (up to 64)
before redrawing, and redraws occur only after `Flow.Draw` or `Event.Resize`.
`TaskScope<M>` ties background tasks and `CancelToken`s to component lifetime and
drops stale results via `spawn_latest`. `Timers<M>` schedules deterministic
one-shot and recurring messages. `Harness` replays applications in memory with
simulated time (`advance`, `now`), pointer gestures (`click`, `drag`, `scroll`),
row-level frame diffs (`frame_diff`), assertion helpers (`assert_screen`,
`assert_contains`), and focus/hit-map diagnostic reports (`diagnostic_with`).

## BEET10. Cost of a frame

Drawing measures only visible content: a list, a table, wrapped text, code or a
laid out document costs a screenful of work at any length, apart from locating
the scroll offset. Cells hold up to four bytes of text inline, clean buffers
skip redundant resets and diffs, `Layout.split` avoids heap scratch buffers for
up to 16 tracks, and `Language.tokens` pre-indexes keywords and comment/quote
guards. `packages/beet/benchmarks/render.ct` and `layout.ct` time complete frames
and splits.

## Verification

Run `target/carrot_test_driver s3_beet` and repeat with `--release` for the
[public API cases](../tests/s3_beet/). Run `target/carrot_test_driver check_beet`
for the package and integration suite. The package source tests exercise
BEET1–BEET10 in debug and release.
