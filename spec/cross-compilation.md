# Cross-compilation

`carrot build --target <triple>` builds a program for a platform other than the one the compiler runs on, and
`carrot check --target <triple>` checks the program as it is for that platform (issue #282). This file is the
behavior: what `--target` accepts, which facts follow it, how the object and the link are chosen, and what it does not
do. The tests are `carrot_test_driver check_cross` and the unit tests named in each rule.

Without `--target` nothing changes: the platform is the machine the compiler runs on.

## The targets

XC1. `--target` takes one of the following native triples, or a WebAssembly target in [WA1](wasm.md):

| Triple                       | `target.os` | `target.arch` |
| ---------------------------- | ------------- | --------------- |
| `x86_64-unknown-linux-gnu`   | `Linux`       | `X86_64`        |
| `aarch64-unknown-linux-gnu`  | `Linux`       | `Aarch64`       |
| `x86_64-apple-darwin`        | `MacOs`       | `X86_64`        |
| `aarch64-apple-darwin`       | `MacOs`       | `Aarch64`       |
| `x86_64-pc-windows-msvc`     | `Windows`     | `X86_64`        |
| `aarch64-pc-windows-msvc`    | `Windows`     | `Aarch64`       |
| `aarch64-linux-android`      | `Android`     | `Aarch64`       |
| `x86_64-linux-android`       | `Android`     | `X86_64`        |
| `aarch64-apple-ios`          | `Ios`         | `Aarch64`       |
| `aarch64-apple-ios-sim`      | `Ios`         | `Aarch64`       |

An unknown triple is a usage error (exit status 2) that names the supported triples. Native cross targets are
accepted by `build` and `check`, not by `run`, `test`, `bench`, or `fuzz`. WASI can also run and test through
a WASI runtime; its rules are in [WA5](wasm.md).
It cannot be combined with `--sanitize` or profile-guided optimization, whose runtimes and profiles belong to the host.
`--target <the host's own triple>` is a native build and behaves exactly as a build without `--target`.

## What follows the target

XC2. The compile-time facts follow the target, not the host: `target.os` and `target.arch` (`spec/const-eval.md`,
CE4) in a compile-time `if` and at run time, the plain platform names of a manifest's `[target.<platform>.<kind>]`
tables (`spec/packages.md`), and the `[link]` tables chosen by them. The driver records the target once, before the front end
starts (`carrot_tir::target`); the checker, the compile-time interpreter, and the code generator all read it from
there, so they cannot disagree. Compile-time evaluation still runs on the host, so what it *does* (reading a file with
`embed`, a `const` initializer that calls the file system) is the host's; only what it reports about the target is the target's.

XC3. Code generation uses the target's machine: the module's triple and data layout are the target's, and the object
file is in the target's format (ELF, Mach-O, or COFF) for the target's architecture. `--emit obj`, `--emit asm`,
`--emit llvm-ir`, and `--emit llvm-bc` write the target's artifacts. `--emit asm`'s `--intel` and `--att` need an
x86-64 target. The object file's extension is the target's (`.obj` for Windows).

XC4. The native targets are 64-bit and little-endian: `usize`, `isize`, and pointers are 8 bytes.
The WASI target is little-endian with 32-bit pointer integers (see [WA2](wasm.md)). The C ABI of an `extern` function or a `: C` type is the target's, as LLVM
lays it out for the triple.

XC5. The generated runtime is the target's. It reads the operating system's structures through fixed offsets, and those
are tables per platform (`crates/carrot_codegen/src/platform.rs`), not the host's headers: `struct stat`
(glibc x86-64 and arm64 differ; macOS and Windows are the same on both architectures), `struct dirent`,
`struct addrinfo`, the socket option numbers, the `errno` values that mean "try again", and the `open` flags. The
file-metadata symbol is `lstat` on Linux and arm64 macOS, `lstat$INODE64` on Intel macOS, and `_wstat64` on Windows. The Windows entry point accepts UTF-16 and retains the `_stat64` structure layout.
Unit tests check the host's table against the host's C headers; the other tables follow the same headers and are
checked by the cross build's IR (`carrot_test_driver check_cross`), not by running the program.

XC5a. Platform-varying runtime system calls are isolated in the generated platform layer
(`crates/carrot_codegen/src/platform.rs`, internal `carrot_plat_*` wrappers) rather than branched inline across
`crates/carrot_codegen/src/runtime.rs` (issue #336): `init_stdio` (`_setmode` on Windows, no-op elsewhere),
`isatty`/`_isatty`, `write`/`_write` (and browser host `write`), `read`/`_read`, `close`/`_close`, `lseek`/`_lseeki64`,
`fsync`/`_commit`, `ftruncate`/`_chsize_s`, `sched_yield`/`SwitchToThread`, `fopen`/`_wfopen`, `system` status
decoding, and `abort`/`_set_abort_behavior` (and browser host `exit`).

The five C-library functions below carry an explicit per-target contract enforced by the platform layer:

| Function | Linux / Android (`glibc` / `bionic`) | macOS / iOS (`libSystem`) | Windows (`MSVC UCRT`) | WASI (`wasi-libc`) | Browser (`wasm32-unknown-unknown`) |
| -------- | ------------------------------------ | ------------------------- | --------------------- | ------------------ | ---------------------------------- |
| `atoi(ptr) -> i32` | Parses ASCII decimal into 32-bit `int` (independent of LP64 `long`); used only for test/bench harness indices. | Same as Linux. | Same (`int` is 32-bit on LLP64). | Same (`int` is 32-bit on wasm32). | Not emitted (no native test/bench harness). |
| `strlen(ptr) -> usize` | Byte length to first NUL as 64-bit `size_t` (`i64`). | Same as Linux (`i64`). | Byte length to first NUL as 64-bit `size_t` (`i64`); UTF-16 paths use `wcslen`. | Byte length to first NUL as 32-bit `size_t` (`i32`). | Byte length to first NUL as 32-bit `size_t` (`i32`). |
| `fopen(ptr, ptr) -> ptr` | UTF-8 path and binary mode (`"rb"`/`"wb"`), returns opaque `FILE*` or `NULL`. | Same as Linux. | Byte-path callers (fuzz/profile) call `fopen` in binary mode; runtime filesystem streams call `_wfopen` via `carrot_plat_fopen_stream` with UTF-16 path and mode. | Same as Linux (WASI preopened paths, binary mode). | Not emitted (no host filesystem). |
| `system(ptr) -> i32` | Runs `/bin/sh -c`; returns `-1` on fork/exec failure (`errno` set), otherwise a `wait(2)` status decoded by `carrot_plat_system_decode_status` as `(status >> 8) & 0xff`. | Same as Linux. | Runs `cmd.exe /c`; returns `-1` on launch failure (`errno` set), otherwise the command's exit code directly (`carrot_plat_system_decode_status` returns `status` unchanged). | Declared with `i32(ptr)` signature when referenced; returns `-1` when no shell is available. | Not emitted (no host shell). |
| `abort() -> !` | `noreturn`; calls `abort()` without running `atexit` handlers (`SIGABRT`). | Same as Linux. | `noreturn`; `carrot_plat_abort` first calls `_set_abort_behavior(0, _WRITE_ABORT_MSG \| _CALL_REPORTFAULT)` to suppress modal crash dialogs and WER, then calls `abort()`. | `noreturn`; calls `abort()` (Wasm trap). | `noreturn`; `carrot_plat_abort` calls the host `exit(1)` import (`browserrt`). |

XC6. The task runtime (context switch and thread entry) and the stack-overflow and fault handlers are the target's: the
architecture selects the assembly and the operating system the signal or exception code, exactly as in a native build
for that platform (`spec/tasks.md`).

## Output and link

XC7. The default name of an executable has the target's extension: `app.exe` for a Windows target, `app` elsewhere.
`-o app` on a Windows target is `app.exe` when it has no extension. A library's file names follow the target as well
(`spec/library.md`, LB3).

XC8. A cross link runs the compiler driver told to target the platform. The driver is, in order, `CARROT_CC_<TRIPLE>`
(the triple in upper case with `-` as `_`, for example `CARROT_CC_AARCH64_UNKNOWN_LINUX_GNU`), `CARROT_CC`, then the
first of `clang` and `clang-23` that starts. The host's `cc` is never used: it targets the host. If none is found the
error names `CARROT_CC_<TRIPLE>` and `CARROT_SYSROOT_<TRIPLE>`, and an `--emit obj` file already written stays.

The command line is:

- `--target=<triple>` first. Mobile builds use the corresponding SDK-aware spelling for codegen and Clang:
  `aarch64-unknown-linux-android29`, `x86_64-unknown-linux-android29`, `arm64-apple-ios15.0`, or
  `arm64-apple-ios15.0-simulator`. The user-visible triple stays unchanged. Device and Simulator Mach-O objects
  cannot be substituted for each other, even though both are arm64 and report `target.Os.Ios`; Simulator reports
  `target.Env.Simulator`.
- `--sysroot=<dir>` when `CARROT_SYSROOT_<TRIPLE>` or `CARROT_SYSROOT` is set: the target's C library and startup
  files (a Linux sysroot, or the macOS SDK);
- `-fuse-ld=lld`, or `-fuse-ld=<name>` when `CARROT_LD` names another linker, because the host's own linker cannot link
  another architecture;
- then the same objects, `-o`, `-g`, `-rdynamic` (Linux), `-shared`, `-flto`, `-s`, and libraries as a native link, with
  `-lm` omitted on Windows targets, where `-lkernel32 -lws2_32 -lshell32` take its place.

An MSVC-style driver (`clang-cl`) is the one form for Windows targets that has the Windows SDK: it gets
`--target=<triple>`, `/winsysroot <dir>` for the SDK, and the MSVC-style arguments of a native Windows link; it picks its
linker itself.

A static library is archived by `llvm-ar` (or `CARROT_AR`), which indexes every object format. A failed cross link
prints the driver's output and names the sysroot variable.

XC9. A cross build is not served from the artifact cache and does not write to it (`spec/target.md`, TG2): the cached
executable would be one of another platform under the host's name. The object cache is keyed by the triple, so
codegen units are still reused between cross builds of the same target. `--target <host triple>` is native and caches.

XC10. A build script (`build.ct`) runs on the host, so it is compiled for the host and sees the host as the target
(`spec/build-scripts.md`). The package it generates code for is built for `--target`.

XC11. `carrot check --target <triple>` type-checks, evaluates `const`s, and runs the memory checks with the target's
facts (XC2). It generates no code and links nothing, so it needs no cross toolchain. `carrot lint --target <triple>` does
the same before it lints (`spec/lint.md`, LN55).

## What is not supported

XC12. A `[rust.crates]` package is built with `cargo` for the host (`spec/rust-interop.md`), so `--target` with one is
an error. `--sanitize` and PGO are refused (XC1). A native cross build cannot be run, tested, or benchmarked by
Carrot; run the executable on the target. For WASI `run` and `test`, see [WA5](wasm.md). `carrot asm`, `carrot bloat`, and `carrot expand` have no `--target`: use
`carrot build --target <triple> --emit asm`.

For Android apps, build a static library with `carrot build --lib` and link it into the host JNI shared
library using Android NDK Clang (API 29 or higher, for native ELF thread-local storage). Bionic before API 33 lacks libc backtrace functions; panics emit
their normal message and terminate, leaving the native trace to Android crash reporting. For iOS apps, link the
static library into UIKit with the corresponding Xcode SDK and target; the minimum deployment version is iOS 15.
Use `radish build --target android` or `radish build --target ios-simulator` for the integrated SDK build.

No toolchain is installed or located by the compiler. A cross link needs a clang driver, lld, and the target's
sysroot, all supplied by the user (XC8).

## Tests

- `carrot_test_driver check_cross`: the six objects' formats and machines (XC3), the target facts in the IR and in
  `carrot check` (XC2, XC11), the runtime symbols and structure sizes per platform (XC5), the file names (XC7), the link
  command line with a stand-in driver (XC8), the cache (XC9), and the usage errors (XC1).
- `crates/carrot_tir/src/target.rs`, `crates/carrot_codegen/src/platform.rs`, and `crates/carrot_driver/src/platform.rs`:
  the triple table, the host's layout against the C headers, and the variable names.
- `tests/check_mobile_compiler.py --carrot <path> --llvm-bin <path>` checks the four standalone mobile archives,
  source-relative loading, C exports, and iOS device/Simulator object tags. Optional `--ndk <NDK LLVM bin path>`
  and `--xcode` also link the corresponding SDK fixtures without claiming device execution.
