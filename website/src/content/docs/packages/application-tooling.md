---
title: Application tooling
description: Build command-line applications, layer configuration, observe services, and work with files, subprocesses, or operating systems.
---

Start a CLI with [`args`](/api/args/index.html) and add [`console`](/api/console/index.html) if you only
need styled terminal output. Choose [`beet`](/api/beet/index.html) when the application owns a full screen and needs
layout, focus, and input handling. For application settings, use [`config`](/api/config/index.html) to combine
sources instead of writing separate precedence rules in each executable.

## Parse a command line

`Args` derives a parser and help text from one struct. The example accepts `--count` and one positional name:

```carrot
use args.{Arg, Args, Command, Positional}

#[Command(name: "greet", about: "Print a greeting")]
struct Greet : Args, Deserialize {
    #[Arg(short: 'n', default: "1", help: "Number of greetings")]
    count: u32,
    #[Positional(help: "Name to greet")]
    name: String,
}

fn main() {
    let options = Greet.parse_env()
    for _i in 0..options.count {
        println("Hello, {}", options.name)
    }
}
```

Save it as `greet.ct`, then run `carrot run greet.ct -- -n 2 Ada`. The `--` separates Carrot's options
from your program's. Try `carrot run greet.ct -- --help` to see the generated help.

`version: "1.0.0"` in `#[Command]` adds `--version`. In a package, `package_version: true` takes that text from
`[package] version` in `carrot.toml`, so the version is written once. Any code can read it as `build.package_version`.

## CLI and configuration

- [`args`](/api/args/index.html) — define options, flags, positionals, and subcommands; produce help, completions,
  or man pages from the same command definition.
- [`console`](/api/console/index.html) — use color, style, progress indicators, and terminal helpers without taking over
  the screen.
- [`beet`](/api/beet/index.html) — draw interactive terminal interfaces with layouts, styled text, widgets, charts, and
  an event loop. The [TUI guide](/packages/beet/) covers terminal setup and headless rendering.
- [`config`](/api/config/index.html) - layer defaults, files, environment variables, and CLI flags into typed
  settings. It can report which source supplied a bad value.
- [`dotenv`](/api/dotenv/index.html) — read `.env` files for a development environment or explicitly load their
  values into the process. Use `config` if you need more sources or typed precedence rules.
- [`appdirs`](/api/appdirs/index.html) — resolve per-user config, data, and cache directories for a reverse-DNS
  application ID, explicitly create the chosen directory, and atomically replace settings files. Radish uses the
  same helpers; standalone CLIs and services can use them without a UI dependency.

## Store per-user settings safely

[`appdirs`](/api/appdirs/index.html) keeps path resolution separate from filesystem changes. `storage_dir` and
`preferences_dir` only compute a path; `create_storage_dir` creates it explicitly, and `save_atomic` replaces one
file through a synced temporary file in the same directory. `resolve_storage` takes explicit platform inputs for
tests, and the path rules follow XDG on Linux, `Library` on macOS, and AppData on Windows.

```carrot
use appdirs.{StorageKind, load_settings_text, resolve_storage, save_atomic}
use std.target.Os
use tempfile.TempDir

fn main() {
    let path = resolve_storage(Os.Linux, StorageKind.Cache, "org.example.notes", "/xdg", "/home/ada").unwrap()
    assert_eq(path.as_str(), "/xdg/org.example.notes")

    let dir = TempDir.new().unwrap()
    let target = dir.join("settings.toml")
    save_atomic(target.as_str(), "show_hints = true\n".as_bytes()).unwrap()
    assert_eq(load_settings_text(target.as_str()).unwrap().unwrap().as_str(), "show_hints = true\n")
}
```

The [appdirs specification](https://github.com/RicardoMilos7/carrot/blob/main/spec/appdirs.md) lists the platform
roots, identifier rules, and atomic-rename guarantees. The package README covers the complete API.

## Processes and files

- [`subprocess`](/api/subprocess/index.html) — run child commands with explicit arguments, pipes, redirection,
  pipelines, and deadlines. See the [subprocess guide](/packages/subprocess/) for output and cleanup.
- [`tempfile`](/api/tempfile/index.html) — create temporary files or directories for scratch output with explicit
  lifetime and cleanup behavior.
- [`filelock`](/api/filelock/index.html) — coordinate cooperating processes with an advisory file lock. It does not
  prevent access by programs that don't take the lock.
- [`mmap`](/api/mmap/index.html) — map a file into memory when you need random access without reading it into a
  separate buffer first. Mind file lifetimes and concurrent modifications.
- [`kv`](/api/kv/index.html) - keep durable ordered key-value state or small typed tables in a single crash-safe
  file without a database server. See the [embedded key-value guide](#embedded-key-value-storage) below.
- [`watch`](/api/watch/index.html) - receive filesystem change events for reloaders, development tools, and
  folder monitors.

## Watch files

[`watch`](/api/watch/index.html) delivers filesystem changes as `Event` values on a channel. A bounded channel
(`Config.with_channel_capacity`) applies backpressure while preserving order, and `Config.with_debounce` coalesces
rapid edits. If a backend loses notifications, it discards stale rename and debounce state and sends
`EventKind.RescanRequired`; rebuild the affected tree by scanning `event.path` (or every watched root when the path is
empty). `Watcher.close()` closes the event channel without waiting for a receiver: events already queued remain
receivable, pending events are discarded, and closing again or dropping the watcher is safe.

```carrot
use std.channel.TryRecv
use std.time.Duration
use watch.{Backend, Config, EventKind, WatchMode, Watcher}

fn main() {
    let mut watcher = Watcher
        .with_config(Config.default().with_backend(Backend.Poll).with_debounce(Duration.from_millis(50)))
        .unwrap()
    watcher.watch(".", WatchMode.Recursive).unwrap()
    let events = watcher.events()
    match events.recv_timeout(Duration.from_millis(10)) {
        TryRecv.Value(event) => {
            match event.kind {
                EventKind.RescanRequired => println("rescan {}", event.path),
                EventKind.Create => println("created {}", event.path),
                EventKind.Modify => println("modified {}", event.path),
                EventKind.Remove => println("removed {}", event.path),
                _ => {}
            }
        }
        TryRecv.Empty => {}
        TryRecv.Closed => {}
    }
    watcher.close()
}
```

## Embedded key-value storage

[`kv`](/api/kv/index.html) is a single-file, crash-safe key-value store for state a program needs to keep across
runs. A commit writes a new copy-on-write B-tree generation and switches between two checksummed meta pages, so
readers see a fixed snapshot, a single writer commits atomically, and dropping a write transaction rolls it back.
Raw keys are arbitrary bytes; typed tables encode values through `bincode`.

```carrot
use kv.{Database, Table}
use std.serialize.{Deserialize, Serialize}

struct Profile : Clone, Eq, Debug, Serialize, Deserialize {
    visits: u64,
    name: String,
}

fn main(): Result<()> {
    let db = Database.open("kv-guide.kv")?
    let profiles = Table<Profile>.new("profiles")

    let mut tx = db.begin_write()?
    let profile = Profile { visits: 1, name: String.from("Ada") }
    tx.put_table(&profiles, "alice", &profile)?
    tx.commit()?

    let snapshot = db.begin_read()?
    let stored = match snapshot.get_table(&profiles, "alice")? {
        Option.Some(value) => value,
        Option.None => panic("missing profile"),
    }
    assert_eq(stored.visits, 1)
    for (key, _value) in snapshot.range("a", "z").iter() {
        println("range key {key}")
    }
    Result.Ok(())
}
```

Writers coordinate through an exclusive advisory lock on the companion `<path>.lock` file, while readers do not
block and never wait for each other. Ranges are inclusive on both bounds and prefix scans return keys in ascending
order. The [kv specification](https://github.com/RicardoMilos7/carrot/blob/main/spec/kv.md) records the B-tree
design and crash-safety rules; the package README covers the full API.

## Observe and integrate

- [`log`](/api/log/index.html) — emit structured events and traces. Use logs to investigate an individual request or
  failure.
- [`metrics`](/api/metrics/index.html) — record counters, gauges, and histograms for trends and alerts, with Prometheus
  exposition and OTLP export. Start with the [metrics guide](/packages/metrics/).
- [`datetime`](/api/datetime/index.html) — represent calendar dates and IANA time zones, including explicit handling
  of ambiguous local times. Use `std.time` for elapsed time and deadlines.
- [`linux`](/api/linux/index.html) — use raw POSIX and Linux-specific C ABI bindings when the portable APIs don't
  expose an OS feature.
- [`macos`](/api/macos/index.html) — use raw Darwin/BSD POSIX and kqueue bindings for macOS-specific integration.
- [`windows`](/api/windows/index.html) — call raw Win32 APIs. Use the higher-level Carrot packages where they already
  cover your operation.

For native bindings, see [platform bindings](/packages/platform-bindings/). For actual desktop windows rather than
terminal interfaces, see [graphics, audio, and windows](/packages/graphics-and-media/).


## Schedule jobs and test stateful applications

- [`cron`](/api/cron/index.html) parses civil-time schedules and exposes UTC deadlines using an explicit time
  zone. Gaps are skipped; repeated wall times fire at each corresponding instant, even for brief custom TZif
  changes. Each search is bounded to 3,662 days. The application controls waiting and shutdown.
- [`state_machine`](/api/state_machine/index.html) validates typed transition tables and emits deterministic DOT
  for inspection. You can also use an exhaustive match as your transition function.
- [`test_support`](/api/test_support/index.html) compares a stateful reference model to your implementation,
  and prepares JSON or YAML text for the built-in snapshot runner. Replay a recorded command trace without
  its generator, or reduce it with a bounded search that keeps the same mismatch. Use a stable projection
  or redact selected keys before snapshotting JSON or YAML.

```carrot
use cron.Cron
use datetime.TimeZone

fn main(): Result<()> {
    let hourly = Cron.parse("0 * * * *")?
    assert_eq(hourly.next_after(0, &TimeZone.utc())?, 3600)
    Result.Ok(())
}
```

For host integration, see [CPU feature and topology queries](/api/cpu/index.html),
[thread affinity](/api/affinity/index.html), [serial ports](/api/serial/index.html), [USB](/api/usb/index.html),
[Bluetooth LE](/api/bluetooth/index.html), [zero-copy transfers](/api/zerocopy/index.html), and
[Linux io_uring](/api/iouring/index.html). These APIs report unsupported capabilities explicitly.

For Bluetooth, `GattConnection` retains the exact service and characteristic
chosen by discovery. Pass the `PeripheralId` reported by `Scan` to
`GattConnection.connect` to connect and discover services. On Linux this opts
in to a device-wide BlueZ connection. Use `GattConnection.open` instead to
adopt an existing, resolved BlueZ link, and call `Bluez.disconnect` explicitly
if you need to close the shared link rather than just your client.

```carrot
use bluetooth.{BluetoothError, GattConnection, PeripheralId, Uuid}

fn service_ids(peer: PeripheralId): Result<List<Uuid>, BluetoothError> {
    let mut link = GattConnection.connect(peer, 5000)?
    let mut ids = List<Uuid>.new()
    for service in link.services()?.into_iter() {
        ids.push(service.uuid())
    }
    link.close()?
    Result.Ok(ids)
}
```

Windows apps can subscribe with `winrt_notifications`
and keep making GATT requests while the stream is active. The stream
releases its native callbacks on the connection's worker, and stopping it
does not close the GATT connection. Linux uses `bluez_notifications`
instead; that stream is independent of the local connection.

```carrot
use bluetooth.{BluetoothError, GattAttribute, GattConnection, WinrtNotificationStream, WinrtWatchMode}

fn watch_windows(link: &mut GattConnection, item: &GattAttribute): Result<WinrtNotificationStream, BluetoothError> {
    link.winrt_notifications(item, WinrtWatchMode.Notification, 32)
}
```

For file-to-file transfers, use `zerocopy.copy_range`. It keeps both file
cursors unchanged and can stop early at EOF. In a task, Linux's native copy
and the portable fallback each run on the I/O helper pool without a
scheduler round trip for every buffered chunk.
Windows checks the existing lengths and attempts extent cloning on a
helper without moving either cursor. It can clone an aligned prefix and
copy the remaining bytes through the bounded fallback. macOS uses the
buffered path for arbitrary ranges: its whole-file copy API would not
preserve an existing destination suffix. `zerocopy.clone_file` creates a
new file without replacing an existing path. On Windows, it retains any
confirmed extent clone and buffers only the tail. From a task, both the
native clone attempt and the buffered fallback run on an I/O helper.

```carrot
use zerocopy

fn copy_header(source: &mut File, destination: &mut File): Result<u64, IoError> {
    let copied = zerocopy.copy_range(&mut *source, 16, &mut *destination, 64, 32)?
    Result.Ok(copied.bytes)
}
```

Use `zerocopy.send_file` to serve an open file range over an ordinary TCP
stream. It tries the platform's native transfer before falling back to
bounded buffered I/O, preserves the file cursor and reports whether it used
the native route. For cold files in a task, `send_file_portable` forces the
helper-pool read path. For an explicit transfer deadline, use
`send_file_kernel`. These routes honor the stream's configured write timeout.

```carrot
use zerocopy

fn send_asset(stream: &mut net.TcpStream, source: &mut File, size: u64): Result<zerocopy.Transfer, IoError> {
    stream.set_write_timeout(Option.Some(time.Duration.from_secs(2)))
    zerocopy.send_file(&mut *stream, &mut *source, 0, size)
}
```

When tuning block sizes, use each `CacheInfo.size_bytes` for the capacity of
one cache, or `total_size_bytes()` for the capacity of all reported instances of
that cache configuration. The total is unknown when the OS doesn't identify
sharers. For example, on Apple silicon Carrot can count an L2 cache shared by
one fully enabled core tier, but it doesn't assume other clusters have the
same width.

On Windows, `cpu_set_candidates` lists CPUs with selectable native CPU Sets.
`set_current_thread_cpu_preferences` expresses a soft preference for the
calling native thread; it never edits a hard affinity mask or pins a task.
Read the explicit selection with `current_thread_cpu_preferences`, or pass
an empty `CoreSet` to return to the process default. Windows can disregard a
preference when a hard mask conflicts. The CPU Set APIs require Windows 10
or newer. On a multi-group Windows system, `process_groups()` gives you
the assigned group IDs. `process_mask_in_primary_group()` gives you only the
process mask as seen from the calling thread's primary group. Neither is
the process's full hard mask.

On Linux, `affinity.allowed_memory_nodes()` reports the memory nodes the
calling native thread's cpuset allows. Use those IDs to choose a policy
instead of assuming every node in `affinity.nodes()` is available inside a
container. The results are a snapshot, not an allocation guarantee.

```carrot
use affinity

fn local_allocator(): Result<affinity.NodeAllocator> {
    let allowed = affinity.allowed_memory_nodes()?
    let local = affinity.current_node()?
    let node = if allowed.iter().any(|id| id == local) { local } else { allowed[0] }
    Result.Ok(affinity.NodeAllocator.on_node(node)?)
}
```

`NodeAllocator.interleaved` requests the Linux kernel's NUMA interleave policy.
On Windows, use `NodeAllocator.interleaved_preferred` to cycle preferred NUMA nodes
in order across one contiguous buffer. Windows can still serve a page from a different
node. Stripes default to 1 MiB; an explicit `stripe_bytes` must be a multiple of the
system's allocation granularity. This constructor needs VirtualAlloc2 and is not
available on macOS or older Windows. The allocator never silently substitutes an
unstriped buffer.

```carrot
use affinity

fn main(): Result<()> {
    let topology = affinity.nodes()?
    if topology.len() >= 2 {
        let ids = [topology[0].id, topology[1].id]
        if let Result.Ok(policy) = affinity.NodeAllocator.interleaved_preferred(ids[0..2]) {
            let buffer = List<u8, affinity.NodeAllocator>.try_with_capacity_in(4 * 1024 * 1024, policy)?
            let capacity = buffer.capacity()
            println("Reserved space for {capacity} bytes")
        }
    }
    Result.Ok(())
}
```

On Linux, Bluetooth LE discovery accepts a service-UUID list and a name prefix; recheck matches when reading the
BlueZ cache because the OS can combine scan filters across applications. A cached device exposes RSSI, TX power, and
advertised data when available, and GATT results include characteristic flags and MTU where the platform exposes them.
Use `Bluez.scan_events` for filtered advertisement updates and adapter-local connection events, or
`Bluez.notifications` for characteristic value updates on a connected device. Both use bounded task-parking
streams and `stop()` releases their respective session. BlueZ can coalesce radio packets before reporting
advertisement changes. For ordinary GATT calls from a task, use `Bluez.on_worker` so calls run on a worker-owned bus.
BlueZ is Linux-only; Windows uses WinRT and macOS uses CoreBluetooth.
A cross-target or fixture build doesn't verify hardware or permissions. Linux
CI builds the virtual HCI fixture in debug and release without using a radio.
The live virtual check separately needs an isolated Linux guest with two
powered virtual controllers and a private BlueZ daemon; it exercises
portable GATT reads, writes, notification delivery, and handle ownership.
For an explicit physical check on a Mac, use
`tests/check_bluetooth.py --prepare-macos-app` to build the fixture without
using the radio. After signing and authorizing the app, the separate
`--macos-app` mode checks the app signature and scans for the supplied
CoreBluetooth UUID before reading Battery Level. It does not run in CI.

A zero-context unified diff uses an empty range to identify the gap after the specified line; line zero means the start of the file. The `diff` package applies these coordinates in both forward and reverse mode.

A recursive Linux `watch` follows a directory renamed within its root and reports descendant edits under the new path. Moving it outside the root produces a removal after the rename window; subsequent edits outside the root are not reported.

For a bank in a large file, use `Mmap.open_range(path, offset, len)`, or `MmapMut.open_range` for shared writes. Offsets are bytes and need not be page-aligned. The returned slice is only the requested length, not a view of the entire file.
