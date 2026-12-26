# Optional local worker request lifecycle

`radish.WorkerRequests<Reply>` is an app-owned, bounded lifecycle tracker.
It performs no I/O, creates no threads or subprocesses, and is suitable
for ordinary nonblocking Radish messages. It is not a process boundary.

When an explicitly configured local helper connects, call `attach()` and
retain its connection tag. Submit work with the same monotonic clock that
the app uses for `expire()`. Retain each returned ticket alongside its
typed payload in an application-owned transport. Report replies in the
update loop through `reply()`, and then drain completed tickets with
`take_outcome()`. Unread outcomes count toward the configured capacity.
`cancel()` cancels delivery; stopping computation itself depends on the
helper and transport. A reply is considered late at exactly the deadline.

When the connection closes, call `disconnect(tag)`. Pending tickets report
`Disconnected`; already accepted replies remain available exactly once.
After an app-owned restart, reconnect with `attach()` and send new requests
only when the app explicitly chooses to. Late replies to old tickets
and duplicate notifications from the old connection have no effect.
Give each transport a separate ledger; tickets belong only to the ledger
that issued them.

`radish.LocalWorker` builds an optional nonblocking line-framed subprocess
transport (`<generation>:<request>:<payload>\n`) on top of
`WorkerRequests<String>` using `subprocess.Command` pipes. Call `start()` to
spawn or explicitly reconnect after a disconnect, `submit(...)` to send a job,
and `poll(now_ms)` from the Radish update loop to drain replies, detect worker
exits, and expire overdue tickets without blocking the UI thread. Browser
builds stub `LocalWorker` as `WorkerTransportError.Unsupported`.
