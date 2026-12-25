---
title: Status and limitations
description: What is finished in Carrot, which platforms it is tested on, and what it does not do yet.
---

Carrot is a native-compiled language with memory safety and no garbage collector. It is under active development and
makes no stability promise yet. Programs can change from one version to the next.

## Where the work stands

The summary below reflects the current state of the compiler and standard library.

| Part | Status |
| --- | --- |
| Stage 0 (milestones 1 to 11): the core language, ownership, generics, modules, the first standard library, the test runner, and a Carrot program that builds and verifies an LLVM function, emits a host object, links it, and runs the executable | Complete |
| Stage 1 (milestones 12 to 24): closures, iterators, formatting, `any`, errors, arguments, extension methods, operators, constant evaluation, reflection and derives, build scripts, allocators, and the standard library | Complete |
| Stage 2 tasks (2.1 to 2.4): the task scheduler, channels, shared state, and asynchronous I/O | Complete |
| Concurrency utilities: operation deadlines, timers, scoped cancellation, bounded worker pools, synchronization, broadcast and watch channels, rate limiting, retry, and parallel list processing | Available. See the [concurrency guide](/guide/concurrency/). |
| Tooling: the formatter, linter, documentation generator, language server, debug adapter, REPL, and toolchain manager | Available; see the [command line](/reference/cli/) |
| Official packages: data formats (`json`, `toml`, `csv`, `yaml`, `xml`, `ini`, `cbor`, `msgpack`, `bincode`, `protobuf`, `dotenv`, `config`), web & networking (`http`, `proxy`, `quic`, `grpc`, `tls`, `websocket`, `url`, `dns`, `mime`, `html`, `markdown`, `template`, `x509`), CLI & TUI (`args`, `console`, `beet`, `window`, `subprocess`, `log`, `metrics`, `watch`), systems & utilities (`crypto`, `checksum`, `semver`, `jwt`, `oauth`, `math`, `simd`, `bignum`, `rand`, `uuid`, `datetime`, `regex`, `parser`, `charset`, `collections`, `compress`, `archive`, `tempfile`, `appdirs`, `mmap`, `filelock`, `kv`, `images`, `graphics`, `audio`, `linux`, `macos`, `windows`) | Available |
| Database drivers: `db` (interface and pool), `sqlite`, `postgres`, `mysql` (and MariaDB), `mssql`, `redis`, and `mongodb` | Available |

The conformance suite is the measure of what works. Each milestone has tests in `tests/`, and the suite runs in debug and
release builds on every change.

## Platforms

| Platform | Support |
| --- | --- |
| Linux, x86-64 | Tested on every change, including the sanitizers and `carrot fuzz` |
| macOS, arm64 (Apple Silicon) | Tested on every change, without the address, leak, and thread sanitizers and without fuzzing |
| Windows, x86-64 (MSVC) | Tested on every change, without the LTO and PGO flags and without the sanitizers except `undefined` |
| Linux, arm64 | Not tested. The compiler uses the host triple, but no job runs the suite |
| macOS, x86-64 (Intel) | Not an officially supported compiler host. The legacy desktop cross target is accepted, but no Intel host suite runs. |
| Windows, arm64 | Not tested. The LLVM build that CI uses is x86-64 |
| Android 10+ | Native build target: arm64-v8a and x86-64 APKs. Hosted verification uses the Android Emulator; real Android hardware is separate. |
| iOS 15+ | Native build target: arm64 device and Apple Silicon Simulator apps. Simulator verification is separate from signed-device installation. |
| WASI and browser, wasm32 | Preview build targets. Tested under their respective host runtimes. |
| Other systems and 32-bit native hosts | Not supported |

The full matrix, with the test behind each row, is in
[`docs/platform-support.md`](https://github.com/RicardoMilos7/carrot/blob/main/docs/platform-support.md).

## Known limitations

- **Native typography selection.** The [fonts guide](/packages/fonts/) supports explicit TTC/OTC face indices,
  primary metadata and baseline/underline metrics. Installed family/weight/style matching, synthetic styles,
  named variable instances/axes, cap-height/x-height/strikeout metrics, renderer font injection, text effects
  and public atlas packing hooks remain outside that slice of #1730. Native HarfBuzz/FreeType providers are
  still explicitly supplied by the app/platform, not downloaded or bundled automatically.

- **Portable SIMD.** `simd` provides LLVM vector operations for 1–64 power-of-two
  lanes. Runtime CPU dispatch is outside its scope. Stores accept arrays or Lists;
  borrowed slice stores are not exposed. Use `value.lanes()` for the count and an
  ordinary checked index array for swizzles. See [portable SIMD](/packages/simd/).

- **Not for production.** The compiler, the standard library, and the tools are an experiment and may change without
  notice.
- **Packages come from paths, git, and the official set.** A registry is a local directory you can publish to and
  search, but consuming a registry package as a dependency is not supported yet, and an `https://` registry is
  refused by name. A dependency to build with is a directory or a git repository in `carrot.toml`, optionally
  replaced by `[patch]`. An official package is not declared at all: a `use` of its name loads it.
- **`Option.as_ref` is not provided.** A reference to a `match` binding is copied into a slot by the code generator, so
  `Option.Some(&v)` is accepted and then dangles. That is a compiler bug, recorded in the specification and not yet fixed.
- **Statics cannot hold atomics or `Mutex`.** A `static` is built at compile time, and those types cannot be built then.
  Pass a shared counter to the tasks that use it instead. See [global variables](/guide/globals/).
- **Some borrows last a whole statement.** `s = s + "x"` does not compile (E0111). Write `let t = s + "x"` and then
  `s = t`.
- **HTTPS is not in the `http` package.** The `tls` package is the way to secure a connection, and it needs OpenSSL 3 to
  link.
- **The cryptography is a demonstration.** The `crypto` package implements the algorithms in pure Carrot and checks them
  against known answers. It is not a security claim, and it should not protect real data.
- **Stack traces in `main` are rough.** An error returned from `fn main(): Result<T>` prints a trace that names an internal
  frame. The message itself is correct.
- **Native cross-compilation needs the target SDK or sysroot to link.** Carrot
  emits an object or static archive for the [selected target](/reference/cli/#building-for-another-platform)
  and does not install the cross toolchain. Generic desktop cross builds do
  not prove execution on that target. Radish's separate mobile workflow
  checks SDK linkage and launches the example in Android Emulator and iOS
  Simulator. `--sanitize`, profile-guided optimization, and Rust interop
  do not apply to a native cross target.
- **Mobile hosts are not desktop ports of every service.** Radish shares the
  model and views and uses a native presentation surface, touch, text input,
  and accessibility adapters. Desktop-only window controls, file dialogs,
  and providers do not follow the app automatically. See the
  [mobile guide](/radish/docs/mobile/) for signing and verification, and
  [Radish support status](/radish/docs/status/#mobile-verification) for
  what remains to be verified on devices.
- **Libraries are a first step.** A `[lib]` table builds a static or a shared library for C callers, on Linux as the
  tested platform. The Windows and macOS artifacts are not yet tested in CI, and a Carrot program cannot link a built
  artifact (it compiles the library's source). `--lto` and the sanitizers do not apply to a library, and there is no
  `root` key or per-profile `[lib]`. See [packages and modules](/guide/packages-and-modules/#libraries).
- **Audio has playback, capture, mixing, and decoding/encoding.** The [audio package](/packages/audio/) decodes WAV, FLAC, Ogg Vorbis, and MP3, provides a polyphonic `Mixer`, high-level `Player`/`AudioRecorder` with seek/loop/volume/device-loss state, a polling `DeviceMonitor`, and live WASAPI/WinMM/PulseAudio/ALSA/Core Audio/Null backends. Radish exposes app-owned `AudioService` effects and events for music, sound effects, and explicit microphone recording; real hardware routing, OS permission prompts, and hotplug event streams beyond polling still need per-desktop verification.
- **Terminal rendering varies by host.** The [tui package](/packages/beet/) uses an integer layout algorithm and native console backends. Its widget options differ from Ratatui's, and it does not include Rust backend adapters or Ratatui artwork. Complex emoji widths depend on the terminal. Windows hosts can deliver pasted text as individual keys.
- **Audio backend linking and dynamic loading.** The [audio package](/packages/audio/) decodes WAV, FLAC, Ogg Vorbis, and MP3 in pure Carrot and ships live playback and capture backends on every desktop platform: WASAPI (default) and WinMM on Windows, PulseAudio/PipeWire (native `AF_UNIX` protocol) and dynamically loaded ALSA (`libasound.so.2`) on Linux, dynamically loaded Core Audio (`AudioQueue` via `AudioToolbox`/`CoreAudio`) on macOS, and the headless `Null` backend everywhere. Only Windows adds build-time link libraries (`winmm`, `ole32`); Linux and macOS load system audio libraries dynamically at run time with `std.dylib.Library` and return `AudioError.Unsupported` if missing.
- **LLVM 23 is required to build from source.** Prebuilt releases bundle or statically link LLVM 23, while building the
  compiler from source requires the LLVM 23 development libraries (development builds also load the LLVM 23 shared
  library at run time unless built with `CARROT_STATIC_LLVM=1`). The
  [installation guide](/getting-started/installation/) describes each platform.

## Stage 3 package limits

Native-package coverage varies by backend. For example, the Bluetooth package's live device provider is Linux
BlueZ, and io_uring code requires a Linux kernel and a sandbox that permits ring setup. Headless audio/window
fixtures and mock USB transfers do not verify real hardware. Launch the example for the specific backend and
library version you intend to use before relying on it in an application.

## Reporting a problem

A problem with a program, a message, or a missing feature is worth reporting in the
[issue tracker](https://github.com/RicardoMilos7/carrot/issues). Include the smallest program that shows the problem, the
`carrot --version` output, and the platform.

### Native desktop migration

The [native window transport](/packages/native-windows/) is now the
default Radish host (#1639) and runs directly on `packages/window`'s native OS
backends (Wayland, X11, Win32, Cocoa, plus Headless for CI/tests); set `CARROT_WINDOW_BACKEND=wayland|x11|win32|cocoa|headless` to
select one. Real desktop behavior on each platform remains separate from the
headless unit tests and cross-compilation checks. Missing services must not be
reported as fully implemented or production-verified.
C interoperability includes typed function pointers, by-value C records, unions, packed layouts,
foreign-thread callbacks, and `std.dylib.Library`. See [the C bridge guide](../../guide/c-bridge/).
