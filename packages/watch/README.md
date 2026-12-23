# `watch`

Cross-platform filesystem watching for Carrot (issue #592).

## Usage

```carrot
use watch.{EventKind, WatchMode, watch}

fn main() {
    let mut watcher = watch(".", WatchMode.Recursive).unwrap()
    let events = watcher.events()
    for ev in events.iter() {
        println("{:?} {}", ev.kind, ev.path)
        if ev.kind == EventKind.Remove {
            break
        }
    }
    watcher.close()
}
```

## Features

- **Backends:** `inotify` on Linux, `kqueue` on macOS, `ReadDirectoryChangesW` on Windows, and a cross-platform
  `Backend.Poll` fallback.
- **Recursive watches:** `WatchMode.Recursive` watches existing and newly created subdirectories.
- **Debouncing:** `Config.with_debounce(...)` coalesces rapid events on the same path (`Create` + `Modify` -> `Create`,
  `Create` + `Remove` -> dropped, `Remove` + `Create` -> `Modify`, `Modify` + `Remove` -> `Remove`).
- **Rename pairing:** `RenamePairer` pairs OS rename halves (by cookie on Linux or sequentially/heuristically on other
  backends) into `EventKind.Rename` with `from` and `path`.
- **Channel delivery:** `watcher.events()` returns a `std.channel.Channel<Event>` usable with `.recv()`, `.try_recv()`,
  `for ev in events.iter()`, and `select`.
- **Notification loss:** queue overflow on Linux or Windows emits `EventKind.RescanRequired` with the affected watch
  root in `Event.path` (empty when unknown). Cached filesystem state should be rebuilt by scanning that root, or every
  watched root when the path is empty. Stale rename and debounce state is discarded first, and recursive Linux watches
  are repaired before the notification is delivered.

## Closing

`Watcher.close()` closes the event channel without waiting for a receiver. Events already queued on the channel remain
receivable; events still pending in the backend, debounce buffer, or rename pairer are discarded. Closing again or
dropping the watcher afterwards does nothing, and a bounded event channel never blocks shutdown while it is full.
