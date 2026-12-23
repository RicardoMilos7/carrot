# The `watch` package

The `watch` official package (issue #592, extended by issues #1801 and #1802) delivers filesystem notifications as
`Event` values on a `std.channel.Channel<Event>`. Its backends are `Inotify` on Linux, `Kqueue` on macOS,
`ReadDirectoryChanges` on Windows, and `Poll` everywhere; `Backend.Auto` selects the native backend or `Poll` on other
targets. Tests are the `test` items in `packages/watch/src/tests.ct`, run in debug and release by
`target/carrot_test_driver check_watch_pkg`, and the fixture-driven conformance program in
`tests/driver/src/programs/watch_pkg_program.txt` (debounce rules, rename pairing, and a live backend cycle).

## Closing a watcher (issue #1801)

**WP1. Shutdown never waits for a receiver.** `Watcher.close()` (and dropping a `Watcher`, which calls it) closes the
event channel before joining the worker, then tells the worker to stop. Closing the channel wakes a backend blocked in
`Channel.send` on a full bounded queue, so shutdown completes even when no consumer reads events. Normal bounded delivery
still blocks the producer while the queue is full (backpressure). Tests:
`packages/watch/src/tests.ct` (`poll watcher closes with a full one-slot queue without a consumer`, `native watcher
closes with a full one-slot queue without a consumer`, and `poll bounded channel preserves ordered delivery`).

**WP2. What close does to events and repeated calls.** Close is idempotent, and `close` followed by dropping the watcher
does nothing further. Events already queued on the event channel remain receivable in order until the queue is empty,
after which receivers get the channel's closed result. Events still pending in the backend, debounce buffer, or rename
pairer are discarded when the channel closes. Closing does not wait for the channel to drain. Calling `watch` or
`unwatch` after close returns `WatchError.Closed`. Tests: `packages/watch/src/tests.ct` (`watcher close and drop are
idempotent`, plus the queued-event checks in the two full-queue close tests).

## Notification loss and rescan (issue #1802)

**WP3. An explicit rescan notification.** `EventKind.RescanRequired` reports that notifications were lost and cached
filesystem state may be incomplete. `Event.path` names the affected watch root or scope when known; it is empty when
the scope is unknown. Callers rebuild state by scanning the affected root, or every watched root when `path` is empty.
The notification is sent directly (not coalesced by debounce) and preserves order relative to ordinary events. Tests:
`packages/watch/src/tests.ct` (`inotify overflow record requests rescan before watch descriptor lookup`, `windows
overflow completion requests rescan and clears stale state`).

**WP4. Backend loss detection.** Linux recognizes an `inotify` record with `IN_Q_OVERFLOW` before looking up its watch
descriptor, so the overflow record with descriptor `-1` is not dropped. Windows classifies a failed
`ReadDirectoryChangesW` completion whose `GetLastError` is `ERROR_NOTIFY_ENUM_DIR` as rescan-required instead of only
decoding nonempty successful completions; other failed or empty completions remain ignored. `Poll` compares complete
metadata snapshots every poll and has no loss path. Tests: the synthetic overflow record and synthetic completion cases
in `packages/watch/src/tests.ct`; ordinary ordered delivery remains covered by the live backends in the existing tests.

**WP5. State invalidation and watch repair.** On loss, pending rename pairing and debounce state is discarded before
the rescan event is queued, so stale halves and coalesced edits cannot leak across the gap. On Linux, recursive watch
coverage for every recursive watched root is re-established by rescanning its directory tree before the rescan
notification is delivered. On Windows, the watch is re-armed after the completion. Tests:
`packages/watch/src/tests.ct` (`inotify overflow record requests rescan before watch descriptor lookup`, `windows
overflow completion requests rescan and clears stale state`).
