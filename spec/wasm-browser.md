# WebAssembly for browsers

This is the contract for the browser target (#1530). Unlike
[the WASI target](wasm.md), this target does not import WASI or grant
filesystem, process, or environment access to the guest.

## Target and artifacts

WB1. `--target wasm32-browser` selects `Arch.Wasm32` and `Os.Browser`.
`--target wasm32-unknown-unknown` is an equivalent compatibility spelling.
Both use the LLVM target triple `wasm32-unknown-unknown`, which is also the
value of `target.triple`; they share the same target facts and artifact keys.
Its 32-bit pointer and integer layout is the same as the WASI target
(WA2). Compile-time evaluation and build scripts run on the host. The
browser target's build output is a freestanding `.wasm` module and an
adjacent JavaScript ES module. The same ES module supports browsers,
workers, and Node.js for tests that do not need a DOM. Running a program
under Node does not grant guest access to Node's filesystem, process or
network APIs.

WB2. Link a WebAssembly object without a WASI sysroot, without system CRT
or native libraries, and without allowing arbitrary undefined symbols.
Freestanding C objects join the link only when the build names them (WB8).
The module exports its linear memory, an explicit entry function and
the allocation/free entry points needed by the loader. No start section
runs application code before the host has initialized the module.
The loader resolves the module relative to itself by default and may
accept an explicitly provided path, bytes, or precompiled module.

For Carrot-to-Carrot calls on this target, a large by-value aggregate
argument occupies one Wasm scalar parameter: the address of a private
slot for the moved or copied value. Small aggregates can still pass
directly. The indirect representation does not borrow the caller's
original value. A later argument that returns early with `?` still drops
the already-evaluated owned value in the caller; after the call starts,
the callee takes over. On direct calls the compiler can mark this fresh
slot non-null, disjoint, and naturally aligned, without claiming that
ordinary borrowed arguments point at different objects. Both browser
and WASI use this private Carrot-to-Carrot convention; JS, C, WASI host
imports and native calling conventions do not change (#2005).

## Runtime and interoperation

WB3. The freestanding runtime supports ordinary values, strings,
collections, math and allocation. It forwards standard output, errors
and clock reads through the explicit `carrot_host` import namespace.
Host pointer/length pairs always refer to the current module instance's
linear memory; the host checks bounds and refreshes views when memory
grows. Ordinary successful termination and a panic or WebAssembly trap
are distinguishable. An OS-provided signal handler, native unwinder,
or native stack trace is not part of this target.

Large by-value aggregates in private Carrot calls can use caller-provided
storage in linear memory instead of expanding into a Wasm parameter per
field. The callee still receives a value: mutating it does not mutate a
copied caller value, and moving an owned value transfers its normal drop
responsibility. This is a private compiler ABI, not a way to pass a
JavaScript array or object into a Carrot export. The JavaScript and C
interfaces do not change.

WB4. Applications pass an explicit registry of host functions into the
loader rather than exposing JavaScript globals to the guest. The
`browser` package exposes named app requests and cooperative replies.
The wire format uses UTF-8 data with an explicit length; the bridge does
not rely on NUL termination or silently round integers. App code can
register host functions that use DOM, canvas, fetch, or timers, subject
to the browser's own permissions and policies. Neither C linkage (WB8)
nor a WASI import is a way to call JavaScript.

An app exports a scalar function explicitly:

```carrot
js fn add(left: i32, right: i32): i32 {
    left + right
}

fn main() {}
```

JavaScript uses `instantiate` from the generated ES module, starts the
instance with `run()`, and invokes a declared export using
`callExport("add", 40, 2)`. Scalars use WebAssembly's numeric ABI
(JavaScript `BigInt` for 64-bit integers). Unsigned results have the same
bits as the signed WebAssembly result; JavaScript can interpret them with
`>>> 0` or `BigInt.asUintN(64, value)`. These exports are not C bindings and
do not implicitly serialize Carrot strings, records, or memory references.
The registered-function bridge handles UTF-8 strings and arbitrary bytes
explicitly and provides a convenience codec for little-endian `f64`.

WB5. A pending result or host object is identified by an opaque handle
owned by one instance. A completion must not re-enter Carrot while the
original call is still executing. The guest observes completion after
it polls, and the loader retires completed or cancelled handles;
invalid handles and rejected promises must not become successful
values. A cooperative pending result is not the native stackful
`std.task` scheduler and does not create worker threads.

## Refusals

WB6. Filesystem, child process, sockets, signals, dynamic linking,
pseudo terminals, memory mapping, native task/thread primitives, and
the host's native C libraries are unavailable. Sanitizers, PGO, fuzzing and
debugger support require native tooling and are refused. A branch
removed by compile-time target evaluation does not use a capability.
Unsupported calls are diagnosed at source rather than becoming
undefined linker symbols or mock successes.

The C declarations of a program that links no C object, and a call to a
C function that no linked object defines, are E0314.

## C libraries

WB8. **Linking C objects (issue #2117).** `--link-lib <path>` and the
manifest's `[target.browser.link] libs` (PKG34) name freestanding wasm32
relocatable objects (`.o`) and static archives (`.a`) of them:

```sh
clang --target=wasm32-unknown-unknown -ffreestanding -O2 -c twice.c -o twice.o
carrot run app.ct --target wasm32-browser --link-lib ./twice.o
```

```toml
[target.browser.link]
libs = ["./libphysics.a"]
```

A value is a path; a bare library name (`z`) is refused, because there is
no directory of browser libraries. The compiler reads the files before it
checks the program. The program may then declare (`c fn`, `c { }`) and call
the C functions they define, pass Carrot `c fn` functions to them as
callbacks, and define a `c fn` that they call by name. A declaration that no
file defines is E0314 at its name. `carrot check` reads the manifest's
files and needs them to exist. The files are inputs of the build, so a
changed one is linked again. The module is still built without a C
library, and `wasm-ld` resolves every symbol.

WB9. **What an object may contain.** Each object that the link includes is
checked first, and an error names the file, the archive member, and the
change that fixes it. An archive member that nothing reaches is not linked
and may contain anything. Refused are:

- a file that is not a wasm32 relocatable object: ELF, Mach-O, and COFF
  objects, LLVM bitcode, linked modules and components, thin archives (E0314);
- an import from any host module, WASI included (`import_module` in C): the
  module's only imports are Carrot's `carrot_host` functions, and the linked
  module is checked for that again;
- a symbol that nothing defines, and one that the program or another object
  defines already;
- a function whose WebAssembly type differs between its users and its
  definition, such as an `i32` parameter declared for a C `long long`;
- threads and shared memory (`-pthread`, `-matomics`, thread-local data);
- WebAssembly exceptions and `setjmp`;
- static constructors: nothing runs before `main`, so initialize in a
  function that the program calls;
- WebAssembly features other than bulk memory, mutable globals, sign
  extension, non-trapping conversions, multiple values, reference types,
  extended constants, and 128-bit SIMD.

The runtime provides the allocator and the functions that C compilers call
on their own: `malloc`, `calloc`, `realloc`, `free`, `memcpy`, `memmove`,
`memset`, `memcmp`, `memchr`, `strlen`, and the 128-bit integer helpers. An
object must not define them. Everything else of a C library (`sinf`,
`printf`) has to come from a linked object.

WB10. **The ABI.** Calls follow the basic C ABI of clang's
`wasm32-unknown-unknown`. Integers of up to 32 bits and `CPtr` are an `i32`
(smaller ones are extended by the caller), 64-bit integers are an `i64`,
floats are `f32` and `f64`. A `: C` record with one scalar in it is passed and
returned as that scalar; any other record is passed by the address of a copy,
and returned through an address that the caller gives. Variadic arguments go
through memory. `usize` and `CPtr` have 32 bits, so a record's layout can differ
from a 64-bit build of the same source. Function pointers are indexes of the
module's own table.

Memory is shared: C sees the program's linear memory, stack included. The stack defaults to 1 MiB
when linking an object or archive, using the official WebGPU host, or compiling an unoptimized
(`-O0`, including default dev/test) profile; optimized pure Carrot builds use 64 KiB.
`carrot build`, `carrot run`, and `carrot test` accept `--wasm-stack-size <bytes>` only for `wasm32-browser`.
The override is a positive 32-bit byte count divisible by 16 and takes precedence over either default.
The rules of `unsafe` C calls hold as on a native target. In particular, a buffer
passed to C must live for the call, C must not keep it unless both sides
agree, and memory that C allocated is released by the C function made for it.
A wrapper with an opaque handle, a `Drop`, and buffers owned by the caller is
the recommended form; `tests/wasm_browser_compiler/c_abi/package` is one.

**Decision (#2315): keep the freestanding exception-free C ABI.** A C++ object
compiled with `-fno-exceptions -fno-rtti -fno-threadsafe-statics`, without static
constructors or unsupplied C++ runtime dependencies, can link through an
`extern "C"` wrapper. Express validation failures as an ordinary status
return, leave output parameters unchanged on failure, and use ordinary
scoped destructors to release local resources along each return path. The
status-return example is tested in the real browser-target guest, including
cleanup on both success and explicit errors. Even a try/throw/catch wholly
inside the C++ wrapper is refused: no separately verified freestanding C++
exception runtime is provided. Do not bypass WB9 or rely on unwinding through
a Carrot ABI boundary. A physics engine such as Jolt also needs
`operator new` and `operator delete`, math functions, and its static data
initialized by a call; those remain the bridge's responsibility.

A future separately enabled exception ABI needs an identified compatible
runtime, native C++ local unwinding tests, confined C++ catch boundaries,
real browser interoperability, and all existing host-import checks.
This decision does not claim that feature today.

`tests/check_wasm_browser_compiler.py` compiles the fixtures of
`tests/wasm_browser_compiler/c_abi` with clang and runs them under Node and in
Chromium in debug and release: a scalar call, every ABI form above compared
with a native build of the same sources, a small rigid-body library as an
archive, and one refusal per item of WB9 (`--c-only` runs only these).

## Verification

WB7. Compare portable Carrot programs in debug and release with their
native stdout and exit status. Verify the freestanding module's import
list and export contract, test the ES module under Node, and run in
headless Chromium for browser-only behavior. Interop evidence must
include Unicode and binary edge cases, signed/numeric values, a real
DOM effect, promise fulfillment and rejection, opaque handles and
bounds validation. A loader-only fixture proves the JavaScript ABI,
not that the Carrot compiler can emit callers for it.

The [browser WebGPU backend](gpu-webgpu.md) uses the same loader and
cooperative completion model. Its graphics and compute work is submitted
to the browser's GPU implementation, not to WASI or a native provider.

## WB11. Bounded multipart browser capabilities (#2320)

The official `browser` package exposes BulkUpload, BulkDownload and convenience
upload_bytes/download_bytes; `packages/javascript/browser/bulk.mjs` registers the
explicit host operations for one application prefix. Ordinary calls retain WB's 1 MiB
limit. Multipart data chunks are at most 256 KiB; caller and host separately declare
their total cap (at most 256 MiB), and the host bounds the aggregate live reservation
per Wasm instance and number of live transfers (at most 32).

The host obtains instance-local ownership through the existing callback object table.
Accepted transfers use non-recycled positive tokens, strict contiguous offsets and
checked remaining sizes. The upload owns a single pre-sized buffer, and only a
complete commit moves it to the synchronous receiver. A download owns one immutable
snapshot and returns bounded views. A rejected/partial commit, malformed offset with
a valid token, explicit cancel or successful finish releases the transfer. Guest
owners are non-cloneable and cancel on drop; disposed loaders release object-table
state, including abandoned transfers. Terminal host replies are consumed by the
existing Pending API; the synchronous multipart adapter does not poll pending
Promises or re-enter the guest. The caller chooses when to schedule the next chunk.
A callback owns the object after successful commitment; storage quotas and atomic
durable persistence are independent application policies.

Tests: `tests/wasm_browser_compiler/bulk.ct` and `bulk_browser.mjs`, invoked for debug
and release by `tests/check_wasm_browser_compiler.py`, use the actual compiled guest
and generated loader in Node and a real browser. The independent JS oracle checks a
4 MiB+ byte-exact upload and download, bounded linear chunk counts, quota refusal,
incomplete commit, explicit and destructor cancellation, malformed offsets, and
fresh loader-instance ownership.
