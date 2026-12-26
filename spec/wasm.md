# WebAssembly for WASI Preview 1

This is the contract for the WASI target (#836). A successful build produces
a WASI command, not a browser module. The browser target (#1530) has its own
runtime and import contract and does not inherit these host capabilities.

## Target and layout

WA1. `wasm32-wasi` is the canonical command-line target. The spelling
`wasm32-wasip1` denotes the same target, not a separate artifact cache.
`target.arch` is `Arch.Wasm32` and `target.os` is `Os.Wasi`. A WASI build
does not satisfy a native Unix or Windows predicate. Compile-time target
facts describe the output, while build scripts and compile-time file reads
still run on the host.

WA2. The target is little-endian. Pointers, `usize`, and `isize` are 32-bit;
`i64` and `f64` remain 64-bit. This applies to constant evaluation, layout,
LLVM lowering, and calls where the WASI libc ABI uses pointer-sized
integers. A native build keeps its existing 64-bit layout. WebAssembly has
linear memory and no implicit access to the host's address space.

A portable dependency can include native bindings without using them. Windows and Apple SDK
pointer-layout assertions describe those native ABIs, not wasm32. They must not mask a reachable
memory-map call's E0313 at the call site. Application layout assertions still use the real 32-bit
target layout; a generated-looking source comment does not make an application a native SDK.

## Runtime and commands

WA3. The portable core covers ordinary Carrot values and collections,
allocation, formatting, arithmetic, input and output, process exit, and
panic reporting. The WASI Preview 1 environment provides argument and
environment access, clocks, randomness, and files inside directories that
the runner explicitly preopens. Opening a file does not grant access
outside those directories. The native signal-based stack overflow guard
and native stack backtrace are not part of this target. A runtime may
report a WebAssembly trap instead. Threads, the native task scheduler and
reactor, sockets, child processes and pipes, memory mapping, pseudo
terminals, dynamic libraries, and user native C linkage are not available.
Passing an in-memory value does not require a filesystem capability.

WA4. `carrot check --target wasm32-wasi` checks target-specific code without
requiring a WASI SDK. `carrot build --target wasm32-wasi` emits a
`.wasm` command with a `_start` export; its host imports are limited to
WASI Preview 1. Its objects and executable are not reused as native
artifacts. A WASI clang and sysroot may be selected with
`CARROT_CC_WASM32_WASI` and `CARROT_SYSROOT_WASM32_WASI`; the build does
not install tools. A raw LLVM or object emission does not need a runner.

WA5. `carrot run --target wasm32-wasi` and
`carrot test --target wasm32-wasi` use a local WASI runner, set explicitly
by `CARROT_WASI_RUNNER` or discovered as Wasmtime. The driver invokes
an executable without a shell. It forwards program arguments, standard
streams, and the runner's exit status. A normal run preopens its current directory as the guest's `.`. Guest
environment variables are absent by default; `CARROT_WASI_ENV` is a
comma-separated allowlist of host variable names to forward. The test
runner preopens its isolated working directory and the directories needed
for the test protocol and forwards explicit test settings. Programs that
need stricter or different capabilities can run the built module directly
under Wasmtime with their own preopens.

## Refusals and verification

WA6. Reject unsupported features before linking and point the user to the
source use where possible. A target-only branch that compiles out is not
a use. Native-only sanitizer, PGO, fuzzing and debugger tooling is not
supported for WASI. Rejected options are usage errors, independent of
whether the WebAssembly toolchain is installed.

WA7. Verify executable output in both debug and release on a WASI runtime:
validate the module, compare portable stdout and exit status to a native
build, and exercise target facts, Unicode, argument forwarding,
explicit file capabilities and error paths. A source refusal is covered
by a line-marked fixture with its registered diagnostic. Compile-only
checks alone do not demonstrate WASI runtime support.

## Constrained Component Model WIT & Canonical ABI (issue #1846)

WA8. `carrot bindgen --wit <target> --out <world.wit> [--wit-adapter <adapter.ct>] [--wit-package <ns:name@ver>] [--wit-module <import>]`
generates a deterministic WIT `package` / `interface` / `world` and an optional Carrot Canonical ABI adapter for a
strictly constrained portable subset without claiming full WebAssembly platform parity:

- **Supported types:** fixed-width scalars (`bool`, `u8`, `u16`, `u32`, `u64`, `i8`/`s8`, `i16`/`s16`, `i32`/`s32`,
  `i64`/`s64`, `f32`, `f64`), unit `()` return, owned `String` (`string`), `Result<T, E>` (`result<T, E>`), and
  tagged enums whose cases are unit or single-payload values in this subset (`variant`).
- **Explicitly excluded (rejected with diagnostics):** threads, tasks, channels, HTTP/networking, browser host APIs,
  borrowed references and views (`&T`, `&mut T`, `str`, `[T]`), raw pointers (`CPtr<T>`), pointer-sized integers
  (`usize`/`isize`), 128-bit integers, closures, `any`, `Heap`, structs, and generic or `unsafe` exports.
- **Canonical ABI adapter:** emits `cabi_realloc` / `cabi_dealloc` with live allocation/byte accounting, UTF-8 string
  lifting and lowering `(ptr, len)` with ownership transfer and cleanup on invalid UTF-8, tagged-enum discriminant and
  payload lifting/lowering with invalid-discriminant rejection, `Result` lowering, and per-function `cabi_post_<fn>`
  cleanup hooks so round-trip host calls leave zero leaked allocations or dangling pointers.
