# Declarative desktop UI (issue #271)

## UI1. Values and messages

A view returns an owned `Element<M>` value. A container consumes children, never
borrowed model data. A button or checkbox starts as an `Action`; supplying its
activation message with `.on_press(msg)` determines `M`. A leading `text("Count")`
can infer its message type from the next child. In a row of only passive labels,
spell out the first one as `text<Msg>("Count")` instead.
`Element<M>.group(..., items)` accepts a dynamic list. The component tree is
homogeneous in the application's message type, not in the widget kinds.

```carrot
use radish.{button, column, row, text}

enum Msg : Clone { Increment, Decrement }

fn main() {
    let count = 0
    let view = column([
        text("Count: {count}"),
        row([button("-").on_press(Msg.Decrement), button("+").on_press(Msg.Increment)]).spacing(8.0),
    ]).padding(16.0)
    assert_eq(view.children.len(), 2)
}
```

See `docs/packages/radish-design.md` for ownership, rejected models, and backend policy.

## UI2. Geometry

Layout uses logical pixels. A half-open rectangle includes its top and left edges.
Hit testing excludes right and bottom edges to give adjacent siblings an unambiguous
boundary. Empty intersections have zero extent. Device-pixel snapping rounds edges
independently, so an edge shared in logical space remains shared on fractional scales.

The package's `core_tests.ct` and runnable declaration examples exercise UI1 and
UI2 via `carrot test packages/radish`.

## UI3. Identity and lifecycle

A mounted view is a flat `Tree<M>`. Its root has index zero and is its own parent.
`Node.end` is exclusive; to visit direct children of `i`, start at `i + 1`,
then advance by `nodes[child].end` until reaching `nodes[i].end`. `Node.id` is a
stable token, not an array index. Zero represents no focused/captured/hovered node.

A keyed child matches an old sibling of the same kind and key. Without a key, the
sibling ordinal and kind must match. Changing a parent identity also replaces its
children. `try_rebuild` rejects duplicate non-empty sibling keys before touching
the live arena. `rebuild` treats them as a programmer error. `changes` is the
lifecycle journal for this commit: mounts, moves and updates are in preorder,
then removals child-first. Removed elements release their messages and owned state.

`memo(version)` promises that equal versions imply equal inputs **including**
activation messages. A matching version reuses the whole old span, even if the new
view provided no children. Changing any input requires a new version. Clean spans
keep measurement and layout caches; changed intrinsic inputs dirty ancestors.
Use `carrot bench packages/radish mount_and_reverse_10000_keyed_rows --release` for
a full mount and reversed-key rebuild, including view construction and layout.

## UI4. Layout

The viewport supplies the root's size. Descendants first measure bottom-up and
then receive logical rectangles top-down. A row or column accounts for insets and
gaps before distributing free space by grow weight, or shortages by shrink weight
times base length. Saturated min/max constraints free their remainder for peers.
Wrap flows into lines. A grid resolves fixed and auto columns before sharing the
balance among fractional tracks. Fractional tracks honor the greatest explicit
child minimum width in their column: tracks below that floor are frozen before the
remaining weighted balance is shared. Minimum overflow stays ordered and is
clipped by the parent. Auto tracks retain intrinsic sizing. A fixed track keeps
its declared extent; an oversized cell retains its minimum bounds but clips
paint and hit testing to that track. `layout_grid_min_tests.ct` covers these
rules, weighted/gapped and zero-weight tracks, RTL, and a many-column case.
A stack overlays children in paint order.
`.at(x, y)` removes a child from normal flow and positions it relative to the
parent's content box. `.mirrored()` reflects child x coordinates locally.

A width-sensitive positioned child resolves its automatic height for its final
requested and constrained width, just like a child in flow. Explicit heights
and min/max limits still apply. The containing box clips overflow, and an
absolute child's size does not contribute to its parent's normal-flow measure.
`layout_position_tests.ct` covers wraps, grids, columns, nested overlays,
constraints, pixels/hit testing, and unchanged bounded modal placement.

`scroll(child)` measures beyond the viewport, clips its content and retains
bounded offsets by ID. `resize` and `set_scale` do not require a new view.
`Tree.measured`, `Tree.arranged` and `Tree.memo_hits` expose actual work for
regression tests. Geometry tests use the deterministic embedded font.

## UI5. Elm program and input

Implement `App<M>` on a model. `Program<A,M>.new(model,w,h)` commits the initial
view immediately. `send` applies a message synchronously; `dispatch` first
routes synthetic enter and leave messages, then the physical event. `frame()`
drains up to 64 stream messages, renders at most one new view and returns whether
a backend should present. A host should call `advance(delta_ms)` with elapsed
monotonic milliseconds, use `next_delay_ms(idle_budget)` to bound its wait,
and only present at its next display opportunity. `after` and `every` return
cancellable tokens. Missed repeated timer intervals coalesce to one message.
`Effect.every_elapsed` keeps the same phase and shared timer budget, but reports
`FrameTime { now_ms, elapsed_ms, ticks }`. Elapsed time is measured from timer
installation or the previous delivery, while ticks counts the due periodic
intervals represented by this delivery. Replacing the scoped key resets both
the elapsed baseline and phase; named or scope cancellation retires the timer.
Use elapsed milliseconds for time-based animation rather than multiplying a
fixed increment by the number of handler calls.

`perform` starts a command and non-blockingly joins its task before delivering
the result. `subscribe` consumes a dedicated channel; close it to signal end of
stream. `cancel(token)` stops receiving and closes that channel, waking blocked
producers. It never interrupts arbitrary running user code. The channel bridge
requires `M: Send`; the model, view and callbacks remain on the UI thread.
`Derived<K,V>` compares an Eq key before recalculating a derived value.

A normal close request still runs the reducer and its effects. After
destruction, `Runner` and `WindowSet` deliver `CloseEvent.Destroyed`
for final model cleanup without submitting its returned effect. The stopped
window releases its pending timers and subscriptions. Already-started work
may finish, but its replies no longer update that window. See
`runner_teardown_tests.ct`.

Input coordinates use logical pixels. A positive wheel delta scrolls the viewport
right/down. Pointer capture belongs to the initial target until release, blur or
unmount. A window cursor leave clears hover and sends the previous hover target
`Input.Leave` without moving or releasing the captured pointer. Only real motion
has coordinates, which may be negative during a drag.
A click requires release over the same target without exceeding the
drag threshold. Double-click and drag events use the same clock in native and
headless loops. The frontmost clipped widget wins; a disabled control does not
let a click fall through to a sibling behind it. `pointer_children_only()`
excludes just that element from pointer targeting, including wheel and context
input. Descendants still take hits and can bubble to their parent. The search
never leaves the active modal, and painting, keyboard traversal and accessible
actions are independent of this flag. The default is false. `NoticeQueue.view`
opts in for its host, not for the cards. See `core_tests.ct` and `notices_tests.ct`.

Wheel events over disabled controls can still move a built-in scroll viewport
at an enabled ancestor. They neither invoke the disabled control's handler
nor scroll a viewport inside its disabled subtree. The nearest eligible
ancestor must remain within the active modal and propagation stops; disabled
menu and list rows still allow their in-scope menu or list to scroll. See
`disabled_wheel_tests.ct`.

When a wheel event moves a built-in viewport, an existing hover follows
the control now under the wheel coordinates. Leave precedes Enter, and the
new tooltip delay starts at that transition. A wheel at the scroll limit,
a model-consumed wheel, keyboard reveal and assistive scrolling do not
synthesize pointer transitions. See `wheel_hover_tests.ct`.

When a new view, a resize or a scale change puts another control under a pointer
that has not moved, the hover follows it in the same way: Leave goes to the old
control (if it is still mounted and enabled), then Enter to the new one, and the
tooltip, the scrollbar highlight and the cursor follow. The last position the
pointer reported is used, until it leaves the window. Nothing happens while a
press or a scrollbar drag holds the pointer, or when the target is unchanged,
and no move or click is synthesized. See `still_pointer_hover_tests.ct`.

`on_event` can consume a signal with `Option.Some(message)`; `Option.None` allows
normal bubbling and defaults. `on_local_event` instead receives pointer positions
relative to the current node bounds plus a zero-origin allocation rectangle;
scroll deltas and non-pointer input are unchanged. Each ancestor receives its own
conversion of the original event, and captured drags may be outside the rectangle.
Legacy `on_event`/`Widget.event` stay in window coordinates; `custom_local` opts a
widget into `Widget.event_local`. See `render_canvas_tests.ct`.
`stop_bubbling` limits the ancestor walk. Tab cycles through enabled focusable
nodes, Shift+Tab reverses, and a focus scope bounds the cycle. Buttons support
Enter, Space and explicit shortcut chords. Sliders map pointer and key changes
through `on_change`. Accessible actions use the same `Tree.focus(id)` and
`Tree.activate(id)` paths as ordinary controls.

On a viewport resize, ordinary `scroll` ancestors reveal the same focused
control if a previously nonempty clip becomes empty. A partial clip does
not trigger a correction. Neither does a zero-sized viewport, moved focus
or a target that was already hidden before resizing. The walk stops at
the active modal and at model-owned lists, trees and tables. Modal menus
retain their command-specific reveal behavior. See `resize_focus_tests.ct`.

An explicit focus request, including Tab, Shift+Tab or assistive Focus that
cycles to the current ID, also reveals a fully hidden control through the
same ordinary scroll ancestors. If a wider editable field remains visible
but its shaped caret is entirely clipped horizontally, explicit refocus can
pan it horizontally without changing vertical browsing. Passive scrolling,
resizing a partially visible control and already-visible carets do not trigger
that adjustment. Refocus neither blurs the control nor resets selection or IME
composition. During preedit, Tab still belongs to the input method, not focus
traversal. See `refocus_tests.ct` and `caret_refocus_tests.ct`.

## UI6. Text fields

`text_input<Msg>(value.as_str(), "Name").on_input(|s| Msg.Edit(s))` binds a
single-line field to model text. `text_area` preserves line endings and wraps
to the available width. Give repeated fields sibling keys; their selection,
composition and history follow that identity, not a row number. Replacing the
model text from outside the widget resets the editor to the replacement.
`.validate(|s| ...)` runs before committing an edit. A rejected edit changes
neither value nor undo history. `.password()` masks paint and the mounted label
and refuses copy and cut. The model still owns sensitive text; do not log it.
`text<Msg>("Read me").allow_selection()` opts a label into selection and copy.

`text<Msg>(label).ellipsize()` opts a nonselectable plain label into a
single-line preview. Layout and paint shape at most the first 4096 bytes
of source, stopping before a split grapheme or hard line break. When the
preview is shortened, the shaped logical suffix U+2026 appears at the
visual trailing edge. Width is checked at the active font and device scale,
with half a physical pixel of snapping slack so a fitting label (including a
right-aligned or centered one) is not shortened at fractional DPI. If the mark
cannot fit, no partial glyph is drawn. The original label,
accessible name and live text stay intact. The default is off. Rich text,
editors, selectable and secret content are unaffected. Regressions and the
CPU/GPU reference are in `text_overflow_tests.ct`.

The editor stores byte offsets at extended grapheme boundaries. A binary-searched
line index supports jumps in long documents. Text edits record only replacement
deltas and prior selections, keeping at most 256 records and a soft 4 MiB limit
(the most recent operation remains undoable). Ctrl/Command+A/C/X/V/Z/Y and
Shift+Command+Z use the same path in headless and desktop operation. Hosts import
clipboard contents into `tree.clipboard` before paste, and export only when
`tree.clipboard_changed` has been set by a successful cut or copy.

`Runner` and attached `WindowSet` panes read fresh clipboard text on explicit
Ctrl/Command+V in a live, enabled, in-scope, writable editor, even if scrolling
has hidden its caret. Paste does not move the scroll position. During preedit,
the input method owns the key and the host does not read clipboard text. A
read error skips only that paste instead of inserting an older value or
ending the event loop. Headless tests can still supply `tree.clipboard`
directly. See `desktop_paste_tests.ct`.

`Input.Preedit` changes the inline composition and candidate anchor without
sending a model message. `Input.Text` commits. `Tree.ime_rect()` returns the
clipped logical caret for the focused editable widget. When an ordinary
scroll view reveals a wider writable field, it retains normal horizontal
alignment if the shaped caret fits. Otherwise it pans to keep the insertion
point in view. This does not pin focus during wheel browsing. See
`caret_reveal_tests.ct`.

`editor.viewport(area, font_size)` returns only visible rows, selection boxes,
composition underlines and the caret. Wrapping prefers Unicode line opportunities, falling back to
graphemes where a word exceeds the available width. A logical line with a
right-to-left base direction reverses hit testing and visual arrow movement.

Run `carrot test packages/radish editor_tests` for field, IME, validation, password,
selection and document-size regressions. `carrot bench packages/radish
edit_and_undo_middle_of_1_mib --release` includes creating and indexing 1 MiB
and ten complete insertion/undo pairs at the document midpoint.

## UI7. Deterministic interaction

`Driver<A,M>.new(model, width, height)` constructs a headless Radish session.
Its source-compatible defaults are scale 1, logical dimensions, the embedded
font and the light theme. `Driver.with_options(model, width, height, options)`
applies `DriverOptions` before consuming the first frame (#1733). Options set
`scale`, `text_face`, `theme`, and `physical_pixels`; the latter divides input
width/height by scale. Bounds, hit testing and `Driver.resize` stay in logical
units, while screenshot dimensions are `ceil(logical size * scale)`. Invalid
scales use 1. `DriverOptions.native(scale, theme)` draws in Carrot Sans, the face
native windows use, and `DriverOptions.desktop(scale, theme)` requests system
fonts; both set an explicit palette without querying a display or changing the
default profile. Layout/editors and renderer share the same `TextFace`, and
the tree takes the palette's reduced-motion preference. System fonts fall back
to Carrot Sans when system face discovery is unavailable (including a failed
explicit provider override), so portable pixel goldens should use Carrot Mono
(the default) or Carrot Sans. Native window and font-provider verification remains
separate from these synthetic configuration tests.
There is no native window or OS message queue. `find_text`, `find_role` and
`find_key` return stable IDs; `bounds(id)` and `semantics().get(id)` observe the
current frame rather than retaining stale geometry. Use `click(key)` or
`click_id(id)`, `hover(key)`, `drag(x,y,end_x,end_y)`, `focus(key)`,
`press(key, modifiers)`, `type_text(text)` and `scroll(key,dx,dy)` to run actual
input routing, including capture and focus. `advance(milliseconds)` drives the
same clock as the desktop host. The public `program` and `renderer` permit
model assertions and image registration before a screenshot.

For a concrete fixture run `carrot test packages/radish "headless driver"`. Its
counter verifies role lookup, keyed clicks, disabled controls, keyboard input,
focus, a timed message and a zero-size viewport.

An externally owned event loop can use the same headless driver as a host
adapter. Forward logical input (Input.Blur when focus leaves), use
Driver.resize for logical size and scale, and pass the actual elapsed
milliseconds to Driver.advance. host_wake_delay() reports the next
relative scheduling deadline, or none when the host can sleep until external
input. host_frame(last_revision) offers a new backend-neutral display
list, or none at idle or for an invalid pixel extent. Supply none for initial
paint or after recreating a surface. Only remember a revision after accepting
its frame; the caller owns presentation and event dispatch in either case.

An in-process GPU compositor can allocate a target from Driver.host_extent
and use Driver.paint_host_gpu. Damage statistics are in physical pixels.
The caller owns the texture and must keep it unchanged between draws or
call release_host_gpu. On an error the driver's GPU cache is invalidated,
so a replacement target can repaint without resetting the model. This
contract does not share textures across processes.

Small display adapters can instead pass an opaque display list and a dirty
rectangle to paint_rgb565_rows. Radish replays only the requested scanlines,
in order, and calls the sink with the left edge, row index, and borrowed RGB565
words (device byte order is the adapter's choice). Scratch pixel storage is
four bytes per frame column plus two bytes per dirty column rather than four
bytes per frame pixel (`rgb565_memory_comparison` reports both byte counts).
The tradeoff is scanning the draw commands for each requested row; this is not
a promise of broad MCU or no-OS support.

`ViewportInsets` separates logical `safe_area` insets (notches, system bars)
from `obscured` insets (software keyboard/IME) independently of window size and
scale. `Tree.set_viewport_insets` and `Driver.set_viewport_insets` update both
layers and keep focused fields clear of obscured regions. Elements default to
the usable viewport; opt in with `.edge_to_edge()` on a root container so
full-bleed artwork never shifts while interactive layers opt into
`.safe_area()` or `.usable_area()`.

`ScopedAction<A>` and `Tree.resolve_action` (and `Driver.resolve_action`) walk
from the focused control through enclosing panes to the active modal boundary
(or app scope `0` when no modal is open). `ScopedAction.Blocked` stops bubbling
so a less specific context cannot reinterpret a chord; menus can query the same
resolver for command enablement.

`Popover.show_with_context` carries an explicit `ViewContext<T>` across a
portaled popover that escapes an ancestor's scroll clip while inheriting
scoped actions through its anchor. Removing the anchor hides the portal,
removes it from accessibility and hit testing, and clears portal focus without
stealing focus onto unrelated controls.

`DocumentScene` coordinates `Clean`, `Dirty`, `Saving`, and `Conflict` states
across multiple windows sharing one opened document identity, protecting
external edits until resolved explicitly and integrating with `CloseGuard`.

`RichClipboard` + `RichClipboardAdapter` (`MemoryRichClipboard`,
`DesktopRichClipboard`) bound plain and inert sanitized HTML payloads to
256 KiB with caller-ordered flavor preference and plain-text fallback.

`LocalWorker` pairs `WorkerRequests<String>` with a nonblocking, line-framed
local subprocess transport and explicit app-owned start/restart lifecycle.

`SharePayload`, `ShareProvider`, `execute_share`, and `PlatformShareProvider`
provide an explicit user-click share action for text, public HTTP(S) URLs, and
app-owned or temporary exported files (cleaned up on drop after settlement),
with no silent clipboard fallback or implicit network transfer.

`NativeChildView<H>` (`sync_from_tree`, `Win32ChildViewHost`) attaches an
externally owned native child view with explicit clipping, scale, z-order,
focus handoff, and non-destructive detach without altering the default backend
or renderer.

The optional FontPicker transaction accepts an app-supplied catalog of
FontChoice IDs, families, and weights. font_choices supplies bounded
family/weight matches for a custom chooser. Use preview() to resolve a draft
through the existing AppFont pipeline. Cancel leaves the applied choice
untouched; apply revalidates the stable ID against the latest catalog and
reports an unavailable choice without substituting a family. No catalog
enumeration, native dialog, or font loading happens in the picker itself.

VideoSurface accepts caller-owned, decoded RGBA8 frames from an optional
local media provider. `VideoSurface.new()` keeps at most three queued frames
and one displayed frame, each no larger than 4 MiB (at most 16 MiB resident).
`VideoSurface.with_budget(max_bytes)` opts into an explicit total resident
budget shared by queued and displayed frames; a zero budget returns
`VideoSurfaceError.InvalidBudget`. Frame sizes use checked width x height x 4
multiplication without overflow. A frame larger than the surface limit is
`VideoOffer.InvalidFrame`; a valid frame that does not fit the remaining
resident budget is `VideoOffer.Full` without discarding accepted frames. The
caller drives elapsed time and observes available queue capacity and
`retained_bytes()`; a full queue or exhausted byte budget is backpressure, not
a dropped unseen frame. Seek returns a generation ticket, clears queued and
displayed pixel storage from the budget, and rejects results from prior
generations. The provider supplies the frame covering the requested position,
including when paused. An app can drive this from a monotonic or audio clock;
the module does not ship codecs, access files, stream over the network, play
audio, or make a hardware synchronization guarantee.

## UI8. Compound widgets

Radish widgets are view values. `radio_group` consumes label/message choices.
`tabs(index, [tab(title, msg, body), ...])` takes already constructed bodies
and mounts only one. For dynamic header metadata, `keyed_tabs` accepts
owned `TabHeader` values with stable IDs independent of titles. It rejects
empty or duplicate IDs before calling the single body builder. Only a
present selected ID builds a body; `None` or an absent ID leaves all headers
unselected until the model chooses another page. Header IDs retain focus
across rename and reorder. A selected body's retained state is scoped by
its tab ID: a new selection cannot inherit the previous body's local
editor state. Both APIs use the tab list and selected-tab roles. State
and work that must survive switching tabs belong in the model.

`split(name, ratio, a, b)` lays out resizable panes with a draggable handle
and honors compatible min/max
constraints. Set `.vertical()` to stack the panes. Attach `.on_change` to feed
the normalized ratio back into the model. Arrow keys, Home and End work when
the handle is focused.

`rich_text<Msg, 2>([Span.new("Hello "), Span.new("world").underlined()])`
keeps one accessible and selectable plain-text label. Each span supports
color, highlight, underline and strike. `.padding()`, `.border()` and
`.background()` can decorate any container. `Fit.Contain`, `Fit.Cover`,
`Fit.Native` and `Fit.Fill` select the destination rectangle of registered
images. A cover image is clipped at the widget boundary.

To show a dialog, mount `dialog(title, body, dismiss_message)` last in a
center-aligned stack. For a context menu, map `Input.ContextMenu(x,y)` to
model state and mount `context_menu(x,y,items,dismiss_message)` there instead.
Only the top modal subtree accepts input. Wheel gestures can pass from an
inner scroller at its edge to an enclosing one, up to and including the
active modal. They never scroll an ancestor behind a dialog or menu, even
when all its content fits (`modal_wheel_tests.ct`, `menu_overflow_tests.ct`).
After any IME preedit is handled, Escape goes to the focused control within
the active modal. An unconsumed Escape falls back to the modal's dismissal
policy, without routing the same key twice. Outside presses also respect that
policy. Unmount restores the preceding focus if the widget still exists.
See `modal_escape_tests.ct` and `popover_tests.ct`.

A `ComboBox.view` keeps a thirty-logical-pixel trigger in flow and mounts
its open option menu as an anchored, window-clamped popover. Its search
header stays outside the option scroller. Only selection commits a candidate;
Escape or outside press closes and restores the trigger. Tab and Shift+Tab
close and continue form traversal, explicit valid focus changes keep their
destination, and window blur clears focus. An outside press is consumed.
`Popover.local` scopes an anchor key to the panel's immediate parent, and
`PopoverDismiss.Transient` additionally retires on focus departure or a hidden
anchor. Other dismissal policies keep their existing behavior. Synthesized
dismissals drain through bounded ordinary Program/WindowSet frame turns.
See `combo_overlay_tests.ct` and `data_combo_tests.ct`.

`.autofocus()` requests focus on mount or a false-to-true edge. A `.tooltip(text)`
appears at the end of `tree.tooltip_delay` milliseconds of uninterrupted
hover, without keeping the window awake while idle.

Visual rows use the same complete shaped-run caret maps as the font package.
Mixed-direction selections can produce several disjoint highlights. Hit testing
maps visual x back to a source grapheme, not to the width of a separately shaped
prefix. Soft-wrapped fields use visual rows for Up/Down, Home/End and wheel
scrolling. Scrolling does not modify the selection; editing and explicit keyboard
movement reveal the caret. A pointer press resolves against the pre-focus
viewport, so a first click on a long field does not jump to the old caret.

## UI9. Deferred views and lifecycle observation

`Element<M>.new(Kind.Column).lazy_children(version, || rows)` invokes the
owned builder only on mount or revision change. Use `Derived.revisions` for
a revision that advances only when an Eq input changes. Supplying the same
revision promises the same view **and messages**. The builder replaces eager
children; keep it side-effect free. An equal root revision avoids allocating,
reconciling, measuring or arranging an arena, but does not erase outstanding
input or animation damage.

`tree.observe(|change| ...)` receives committed mount, update, move and unmount
records. A rejected duplicate-key view publishes no callbacks, including when
the duplicate came from a deferred builder. The old arena and its editor state
remain alive during unmount callbacks; resources are released on return.

## UI10. Layout helpers

- **Aspect ratio (#1786).** `.aspect_ratio(r)` reserves a box whose width
  divided by its height is `r`. The width comes from the parent and the height
  follows it; an explicit `.height()` alone derives the width instead. Two
  explicit dimensions win over the ratio, and `.constrain()` limits win over
  both, even when they distort the box. A shortage of room shrinks the whole
  box rather than one edge. Zero, negative, infinite and NaN ratios change
  nothing. Only the bounds change: an image inside keeps its own `Fit`
  (`aspect_ratio_tests.ct`).
- **Sticky headers (#1812).** `.sticky_header()` on a child of a column inside
  `scroll` keeps the child in its ordinary place until it would scroll past the
  visible top; it then stays there until the next sticky sibling or the end of
  its own column pushes it out. Content passing below is clipped, so the header
  is painted, hit and announced once. Outside a scroll view, or in a row or a
  grid, it has no effect. Virtual lists and tables own their rows and need
  their own headings (`sticky_tests.ct`).
- **Table virtual rows (#2281).** `DataTable` exposes hidden columns, multi-row
  selection, tree rows, a draggable virtual scrollbar, and `row_count` /
  `row_index` semantics for virtualized tables. Rules and tests are in
  `ui-data.md` (`DW4a`-`DW4d`); platform projection is described in
  `ui-platform.md`. `data_table_advanced_tests.ct` covers the behavior.
- **Container widths (#1868).** `adaptive([t0, t1, ...], |class| element)`
  chooses content from the container's own content width, not the window's.
  `class` counts the thresholds reached: 0 below the first, 1 from exactly
  that width. The container's width comes from its parent or an explicit width
  or minimum, never from its content, so a branch cannot undo the choice that
  produced it. A control with the same key and kind in both branches keeps its
  focus, selection, scroll offset and editor state even when its parents
  differ. The builder can run after a resize without a new `view`, so it must
  own what it needs (`adaptive_tests.ct`).

## UI11. Pointer, pen, keyboard and focus

- **Double-click settings (#1811).** `PointerSettings {double_click_ms,
  double_click_x, double_click_y}` holds the longest time and distance between
  the clicks of a double-click. Desktop runners read the platform's setting
  when a window opens, gains focus or changes scale: Win32
  `GetDoubleClickTime` and `SM_CXDOUBLECLK`/`SM_CYDOUBLECLK`, Cocoa
  `NSEvent.doubleClickInterval`, and GNOME's `double-click` setting. Headless
  trees and platforms that report nothing use the fallback of 400 ms and four
  logical pixels to each side. `Tree.set_pointer_settings` overrides both and
  keeps the override; `Tree.pointer_settings` reads the values in use.
- **Buttons and modifiers (#2050).** An unmodified primary press is `Down`, with
  Shift alone `ShiftDown`, and an unmodified secondary press `ContextMenu`.
  Every other press is `PointerDown(button, x, y, modifiers)`. It goes to the
  target under the pointer. Unhandled, a primary one continues as `ShiftDown`
  (with Shift) and then `Down`, and a secondary one as `ContextMenu`; the others
  end there. A primary release is `Up`; any other is `PointerUp`, sent to the
  element that handled the press or else to the one under the pointer. Buttons
  other than the primary one do not capture, focus or activate. Shift, Control,
  Alt and Meta are keys of their own that never form a shortcut or interrupt a
  chord (`pointer_button_tests.ct`).
- **Pointer shapes (#2051).** `Element.cursor(icon)` declares the shape over an
  element and its descendants. The capturing element decides during a drag, else
  the hovered one; the nearest declaration wins, up to the modal root or a
  popover. `Runner`, `WindowSet`, `NativeRunner` and the browser runner apply
  `Tree.cursor()` when it changes and otherwise leave the window's cursor alone
  (`cursor_tests.ct`). `Desktop.set_cursor_visible` hides or shows the pointer
  over one window while keeping its selected shape and other windows unchanged;
  pointer exit, focus loss and window teardown restore visibility
  (`desktop_cursor_tests.ct`).
- **Escape order (#1799).** One Escape press goes to the first owner in this
  order and never to two: IME composition, an open editor menu, the active
  modal or popover (through its dismissal policy), a visible tooltip, and
  finally accelerators and app routes. A tooltip that Escape hides stays hidden
  until the pointer leaves its anchor (`modal_escape_tests.ct`,
  `tooltip_hover_tests.ct`).
- **Spatial focus (#1869).** `.spatial_focus()` lets arrow keys and
  `Tree.focus_direction(Direction)` move focus by position inside that subtree.
  Tab order is unchanged. Editors, sliders, splits, radio groups, tabs, menus,
  lists, trees and tables keep their own arrow keys, and an `on_event` handler
  that returns a message comes first. The nearest region around the focused
  control applies and focus never leaves it. Off-screen controls of an
  ordinary scroll view count and are revealed. `.focus_neighbor(direction,
  key)` names an explicit neighbour; a missing, repeated, disabled or hidden
  key falls back to the geometry. `Effect.focus_direction` does the same from
  `update`, for a D-pad or a remote. Directions do not mirror in right-to-left
  layouts (`spatial_focus_tests.ct`).
- **Pen input (#1884).** `Input.Pen(PenContact)` carries an `id`, a
  `PenPhase` (`Started`, `Moved`, `Ended`, `Cancelled`), a position, and
  optional pressure (0 to 1), tilt (degrees from vertical, each from -90 to
  90) and `PenTool` (`Pen` or `Eraser`). `None` means unreported, never zero.
  An element claims a stroke by returning a message for `Started`; later
  samples then go to that element alone, also outside its bounds, and no
  pointer input follows. Without a claim the contact acts as the primary mouse
  button, so ordinary widgets work with a pen. A cancelled stroke means the
  system took the contact away; undo it. Hover-only contacts and the barrel
  button stay mouse input. Only Win32 reports pen contacts today; X11, Wayland
  and Cocoa report none (`pen_tests.ct`).
- **Scoped two-stroke shortcuts (#1859).** `Keymap.register(id, scope, label,
  chord)` adds a command with a stable ID to a scope (the empty scope is the
  whole app). A `KeyChord` has one or two `KeyStroke`s, such as Control+K then
  S. `Keymap.root` and `Keymap.scope` wrap the view; the innermost scope around
  focus wins. A second stroke must follow within `wait_ms` (1500 ms) of the
  logical clock; a wrong stroke, Escape, the timeout, or IME preedit ends the
  wait without typing, and composition is never consumed. Registration and
  `rebind` refuse same-scope duplicates and a chord that would hide or start
  another one, so a timeout never has to choose. Plain typing strokes,
  Control+A/C/V/X/Z/Y and Control+Alt+character (AltGr) are refused as first
  strokes. `menu_command(id)` gives a `MenuCommand` that shows the current
  shortcut: one stroke as its accelerator, two in its label. `encode` and
  `restore` keep user bindings as `radish-keymap-1` text, and `KeyRecorder`
  captures a new chord in a settings page. Nothing registers OS-wide
  shortcuts (`keymap_tests.ct`, `examples/shortcut_settings.ct`).

## UI12. Editing components

The four editors below own no files, media or text comparison. Each is a model
value with `update(event)` and `view(...)`; drags preview and only a finished
gesture or key returns a change to save. Their handles are keyed, focusable
custom widgets with names, values and ranges for assistive technology.

- **Gradient stops (#1883).** `GradientEditor.new(label, stops)` edits from 2
  to 32 `ColorStop {id, offset, color}` with unique IDs and straight RGBA
  colors. Stops stay sorted by offset; equal offsets are kept as a hard edge in
  their previous order. A click on the bar adds a stop with an interpolated
  color and a new ID. A drag previews (`preview()`) and saves once on release;
  Escape cancels it. On a focused stop, Left/Right move by 1% (Shift 10%),
  Home/End move to an end and Delete removes it, but never below two stops. The
  selected stop's color is edited with the `ColorPicker` rules. Undo and redo
  keep 64 steps. Each stop is keyed `stop-{id}` and named "Stop N" with its
  color as its value (`gradient_editor_tests.ct`, `examples/gradient_stops.ct`).
- **Timeline (#1861).** `TimelineEditor.new(rate, tracks)` edits clips on
  tracks with exact integer ticks (`rate` ticks a second). A clip has a start,
  a length, and an `offset` into a `source` of known length, so trims never
  show more than the source has. Clips of one track never overlap: a move or a
  trim stops at a neighbour, and a clip keeps at least one tick. A drag on a
  clip moves it and a drag on an edge trims it; drags snap to clip edges, the
  playhead and zero within 8 pixels unless snapping is off. Keys on a focused
  clip: Left/Right move by a tick (Shift ten), with Alt they trim the start
  and with Control the end. A finished change returns a `TimelineEdit {track,
  before, after}`; undo and redo keep 100. Zoom keeps the first visible time;
  clips outside the visible range are not built. There is no playback, media
  or cross-track move (`timeline_editor_tests.ct`, `examples/timeline.ct`).
- **Docking (#1858).** `Dock.new(panels)` lays out app-owned `DockPanel {id,
  title}` values in a tree of splits and tab groups inside one window. A tab
  drags onto another group's tabs or to an edge of a group, with a preview; a
  splitter drags or uses arrow keys. On a focused tab, Control+Shift+Left/Right
  reorder, Alt+Shift+arrow docks it to that side, Control+W closes and Escape
  cancels a drag. Panels and tabs are keyed siblings (`panel-{id}`,
  `tab-{id}`) of one stack, so moving a panel keeps its editor state and focus.
  `encode` writes `radish-dock-1` text with IDs and shares only. `restore`
  drops unknown IDs and later duplicates, leaves the app's other panels closed
  and lists them, shows every panel when nothing is left, and changes nothing
  for text it cannot read. There are no tear-off windows (`dock_tests.ct`,
  `examples/dock_workspace.ct`).
- **Diff viewer (#1886).** `DiffView.new(blocks, decide)` shows `DiffBlock`s
  (`Same(lines)` or `Change {id, before, after}`) that the app computed. The
  split view pairs both sides in one virtualized row, so they always scroll
  together; below 480 pixels it falls back to unified rows. Tabs expand to
  `tab_width` display columns, with wide characters counting two
  (`expand_tabs`); alignment is exact with a monospace face, such as the
  embedded one. F7 and Shift+F7, or Alt+Down and Alt+Up, move between changes
  and wrap around, and a live status names the change and its line. With
  `decide`, each change has keyed Accept and Reject buttons that toggle a typed
  `DiffDecision`. The app sends `DiffEvent.Resize` when the viewer's size
  changes (`diff_view_tests.ct`, `examples/diff_review.ct`).

## UI13. Developer tools

Each tool is opt-in and records nothing while off.

- **Effect timeline (#1865).** `Program.trace_effects(capacity, watch_late)`
  records the life of each effect (`Started`, `Superseded`, `Cancelled`,
  `Settled`, `Delivered`, `Stale`) against the logical clock, keyed by opaque
  handles. It never keeps URLs, paths, clipboard text, models, messages or
  payloads. The buffer is bounded and counts what it dropped. Late replies to
  replaced requests are watched only on request, at most 32; streams close at
  once. A stopped program keeps its timeline. `export()` writes the same data
  as text. Only the single-window `Program` offers it (`effect_trace_tests.ct`).
- **Reconciliation trace (#1867).** `Tree.trace_reconciliation(limit)` records,
  for each rebuild, whether every widget was `Mounted`, `Reused`, `Reordered`,
  `Memoized` or `Retired`, and the `ReconcileReason`, such as a new key, a
  changed kind or key, or the same revision. Duplicate sibling keys are listed
  separately. `explain(id)` answers for one widget, and `losses()` lists the
  widgets whose editor or focus state was dropped. The trace holds node IDs and
  generations, never keys, labels or model text, and costs nothing while off
  (`reconcile_trace_tests.ct`).
- **Contrast audit (#1863).** `Driver.contrast_audit([keys])` checks the
  colors the renderer actually recorded for text, icons and focus rings, in
  the normal, hovered and focused states, with alpha blended over what lies
  below. Text needs 4.5:1, or 3:1 from 24 pixels; icons and focus rings need
  3:1. Images and custom painting are reported as unknown instead of passed.
  The report names keys but no labels, and the audit sends nothing to the app
  (`contrast_audit_tests.ct`).
- **Replays (#1866).** A `Replay` is `radish-replay-1` text of keyed clicks,
  focus, hovers, presses, typing, resizes, clock advances, fake replies and
  captures. `run` drives a `Driver`; `FakeReplies` answers named sources so a
  run needs no network. Two runs give the same semantic trees and screenshots,
  and a failing step names its line (`replay_tests.ct`).
- **Component stories (#1862).** `Stories` renders each story in every
  `StoryVariant` (theme, `UiLocale`, viewport and scale), optionally after
  replay steps. `compare(golden)` never writes goldens; `approve(golden,
  names)` writes only the named images. `StoryReport.write(dir, limit)` writes
  a static HTML page with at most `limit` differences
  (`stories_tests.ct`, `examples/component_stories.ct`).

## UI14. Default look, text face and marks

Issues #2000, #2001 and #2002.

- **Palette.** `Theme.light()` and `Theme.dark()` are shadcn/ui's zinc palette
  mapped onto the theme's tokens. Where shadcn/ui's value misses WCAG AA, the
  nearest zinc that meets it is used: `input` (control boundaries, 3:1),
  `focus` (3:1) and the light `destructive` (4.5:1 with its label). Every stock
  theme, the high-contrast and classic ones included, keeps 4.5:1 for text,
  placeholders and every label on its fill, and 3:1 for control boundaries, the
  accent and the focus color. `Theme.classic_light()`/`classic_dark()` and
  `DesignPreset.ClassicLight`/`ClassicDark` keep the earlier blue look
  (`theme_defaults_tests.ct`, `choice_visual_tests.ct`, `field_chrome_tests.ct`,
  `button_recipe.ct`).
- **Built-ins read tokens.** Buttons (six variants, four sizes: 32, 36, 40 and a
  36-pixel square), badges (four variants, 22 pixels), fields (36 pixels, 12
  pixels of padding, `control`-size text), check boxes and radio buttons
  (16 pixels), switches (32 by 18), the tab tray, sliders, progress bars,
  dialogs, menus and cards take their colors, label size and radius from the
  theme, so a `ThemeFile` or `parse_theme` overlay restyles them all; tokens it
  leaves out are inherited (`theme_defaults_tests.ct`).
- **Local themes (#2270).** `Element.themed(theme)` paints and measures that
  element and every descendant with a local `Theme`, including built-in
  control chrome, scroll bars, text and font sizes, editors, shadows and custom
  canvas `paint_theme()`. A descendant's own `.themed(...)` overrides its
  ancestor. Anchored popovers and tooltips inherit the theme of the subtree
  they belong to, and contrast audits judge each element with its effective
  theme (`local_theme_tests.ct`).
- **Focus.** A focused control has a one-pixel edge in `focus` and a
  three-pixel halo of `focus` at half opacity outside it (opaque in high
  contrast). The halo may extend into the parent up to the nearest scrolling or
  floating ancestor; the contrast audit judges the edge, not the halo
  (`contrast_audit_tests.ct`).
- **Text face.** `TextFace.Embedded` (Carrot Mono) is the headless default.
  Native windows use `TextFace.Sans`, Carrot Sans, embedded Inter 4.1 in three
  weights; its own glyphs need no provider and it never warns. Scripts Carrot
  Sans and Carrot Mono lack (Arabic, CJK, Devanagari, Thai and others) are
  drawn from lazily discovered system faces in the same line through the
  built-in sfnt engine (or the optional providers when present), widening the
  line metrics to the fallback face. `TextFace.System` asks for the platform
  font and falls back to Carrot Sans with a single warning when even built-in
  discovery fails. Control labels are Medium (`render_fonts_tests.ct`,
  `driver_options_tests.ct`).
- **Marks at the device size.** Built-in icons, check marks, icon-button glyphs
  and focus outlines are rasterized at their exact physical size and copied 1:1:
  the square is snapped to whole device pixels at every scale, with no
  resampling (`builtin_icons.ct`: every glyph and the checkbox check at 1, 1.25,
  1.5 and 2).
- **Screenshot review.** `packages/radish/examples/gallery.ct` writes every
  built-in in the light, dark, high-contrast and classic themes at 1, 1.25, 1.5
  and 2; `AGENTS.md` requires inspecting those images after a visual change.
