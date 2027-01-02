---
title: Calling C and loading shared libraries
description: Call and export C functions, generate bindings from a header, and manage native libraries and callbacks.
---

C interop has two parts: **declare the types and calling rules** (the ABI),
then **provide the compiled code**. A `c fn` declaration tells Carrot the
symbol's name and type. It does not compile a C file, link a library, or make
a pointer safe to use.

| Goal | Start here |
| --- | --- |
| Call a few functions with simple signatures | [Write the declarations by hand](#call-c-in-a-single-file) and link the existing implementation. |
| Use an existing or changing C header | [Generate the declarations](#generate-bindings-from-a-header), then link the same library. |
| Let C call your Carrot code | [Build a Carrot library](#export-carrot-functions-to-c) and use its generated header. |
| Select an optional library at runtime | [Open it with `std.dylib`](#load-an-existing-shared-library) and check symbol lookups. |

## Call C in a single file

Save this as `length.ct` and run `carrot run length.ct`. The native executable
already links the platform C runtime, so this example needs no extra library.

```carrot
use std.cstring.CString

c fn strlen(text: CPtr<CChar>): usize

fn main() {
    let owned = CString.from("carrot")
    let length = unsafe { strlen(owned.as_ptr()) }
    assert_eq(length, 6 as usize)
}
```

The C signature is `size_t strlen(const char *text)`: `usize` matches
`size_t`, and `CPtr<CChar>` carries the address. `CString` owns the
NUL-terminated bytes and stays alive through the call. `strlen` counts bytes,
not characters, and stops at the first NUL. The raw pointer does not express
C's `const` constraint; the caller must still honor it. Use a bodyless
`c fn` for one declaration or `c { ... }` for a group.

The Windows functions whose names end in `W` take UTF-16: pass
`WideCString.from(text).as_ptr()`, a `CPtr<u16>`, and read a result back with
`std.encoding.from_utf16`, or `from_utf16_lossy` when it may hold an unpaired
surrogate. For a path use `WideCString.from_path(path)`, which also works
beyond 260 characters. After a call fails, `std.io.last_os_error()` is an
`IoError` with the system's own message and code.

## Link your own C library

This example makes the distinction between declaring a function and providing
its implementation explicit. Create this layout:

```text
tiny-demo/
├── carrot.toml
├── c/
│   ├── tiny.h
│   └── tiny.c
└── src/
    └── main.ct
```

`carrot.toml`:

```toml
[package]
name = "tiny_demo"
version = "0.1.0"
```

`c/tiny.h`:

```c
#ifndef TINY_H
#define TINY_H
#include <stdint.h>
uint32_t tiny_twice(uint32_t value);
#endif
```

`c/tiny.c`:

```c
#include "tiny.h"

uint32_t tiny_twice(uint32_t value) {
    return value + value;
}
```

`src/main.ct`:

```carrot
c fn tiny_twice(value: u32): u32

fn main() {
    assert_eq(unsafe { tiny_twice(21) }, 42)
}
```

From `tiny-demo`, build the C archive and pass it to the Carrot link.
These are the Linux and macOS commands:

```sh
cc -std=c11 -c c/tiny.c -o tiny.o
ar rcs libtiny.a tiny.o
carrot run . --link-lib ./libtiny.a
```

The assertion passes with no output. In an MSVC Developer Command Prompt,
use `cl /nologo /c c\tiny.c /Fotiny.obj`,
`lib /nologo /OUT:tiny.lib tiny.obj`, and
`carrot run . --link-lib .\tiny.lib`.

For a reusable package, put the link dependency in its manifest rather than
requiring each caller to remember a flag. For example, a native zlib package
can declare `[target.unix.link]` with `libs = ["z"]` if its Unix users have
zlib installed. Use the actual library name for each platform. A bare name
becomes a library lookup (`-lz` on Unix, the relevant `.lib` on MSVC);
an object or archive path names that file directly, starting in the directory
where you run `carrot`. On Apple targets, a name that ends in `.framework`,
such as `AppKit.framework`, links that framework. `carrot check` checks
the declaration, but only a linking command can tell you whether the symbol
is actually available.

## Generate bindings from a header

Use a handwritten declaration for a small, stable surface. If a library has
many types, conditional layouts, or signatures you need to keep in sync with
a header, generate the declarations instead. The generator needs libclang on
the build machine; the resulting program does not need libclang.

In the same example, run:

```sh
carrot bindgen c/tiny.h --out src/bindings.ct
```

Replace the handwritten declaration in `src/main.ct` with an import of the
generated one:

```carrot fragment
use bindings.tiny_twice

fn main() {
    assert_eq(unsafe { tiny_twice(21) }, 42)
}
```

Keep the same C archive and `carrot run . --link-lib ./libtiny.a` command.
This block depends on `bindings.ct` from the preceding command, so it isn't a
standalone program. Inspect the output before building a safe wrapper around
it. Pass the same include paths, defines, and target SDK to bindgen and the
C compiler.

### Generate bindings from a package build script

Instead of keeping `src/bindings.ct`, delete that generated file and add this
`build.ct` beside `carrot.toml`. Keep the same import in `src/main.ct`.
Do not keep both versions of the module.

```carrot no-run
fn main(): Result<()> {
    build.Bindgen.new("c/tiny.h").module("bindings").generate()?
    Result.Ok(())
}
```

Building the package supplies the script's output directory and target; the
same block on its own does not have that build context. The language server
reads the generated module from a successful `carrot check` or `carrot build`
without running the script itself, and refreshes when its output changes.
The helper tracks headers actually included, and accepts include directories,
defines, and extra clang arguments. It still **does not compile `tiny.c` or
link anything**.
Compile C separately, including any C files requested via a wrapper option,
and link the result as above.

## Export Carrot functions to C

Use a separate package directory for this example. Put the library code in
`src/lib.ct`, with no `src/main.ct`. A non-private `c fn` with a body
exports its plain name. Use a prefix to avoid colliding with other libraries'
symbols.

`carrot.toml`:

```toml
[package]
name = "carrot_demo"
version = "0.1.0"

[lib]
kind = "static"
c-header = "include/carrot_demo.h"
```

`src/lib.ct`:

```carrot
c fn carrot_demo_answer(): i32 {
    42
}
```

`client.c`, placed beside `carrot.toml`:

```c
#include "carrot_demo.h"

int main(void) {
    return carrot_demo_answer() == 42 ? 0 : 1;
}
```

Build and run the C client using the generated header:

```sh
carrot build .
cc -std=c11 -Iinclude client.c ./libcarrot_demo.a -lm -o client
./client
```

A successful run exits with status zero. On MSVC the archive is
`carrot_demo.lib`; link it from a Developer Command Prompt with
`cl /nologo /Iinclude client.c carrot_demo.lib kernel32.lib ws2_32.lib shell32.lib /Fe:client.exe`
and run `client.exe`. The C driver's normal runtime defaults still apply.
If your library calls other native libraries, the static archive doesn't
record them: also pass them on the client's link command.

Use `kind = "shared"` instead for a `.so` on Linux, `.dylib` on macOS, or
`.dll` with an import `.lib` on MSVC. A normally linked C client must be
able to find the shared library at runtime. Use
`carrot bindgen --export . --out include/carrot_demo.h` if you want to emit
just the header. Header generation does not build the artifact.

For faster rebuilds after a change to an export, shared libraries reuse compiled dependencies
and unchanged codegen units. A build with `-g` keeps its own unit cache and still runs the linker.
On macOS, `-g` also writes `<output>.dSYM` beside the output library (with `-o` too), with the DWARF file
named after the output, so lldb can find debug information next to the loaded image.
Static archives stay self-contained.

On Apple platforms, Carrot libraries write directly to standard output, including text without a
trailing newline. Repeated loads therefore need no exit hooks for flushing. Static atomic cells
belong to the library image and are released when the image unloads on all platforms.

## Load an existing shared library

Use runtime lookup when the library or symbol is optional, not to fix a
missing build-time link dependency. Use `std.dylib.Library` with the shared
artifact itself, not its static archive or import library. You don't need a
`[link]` entry if you only resolve its symbols at runtime. `open` requires an
absolute path; `open_system` accepts a basename. Windows system-name lookup searches System32,
excluding the current directory. Unix uses the configured system loader path.
Loading a library executes its initializers, so load trusted code.

```carrot
use std.dylib.Library
use std.target
fn main() {
    let name = if target.os == target.Os.Windows { "ucrtbase.dll" }
        else if target.os == target.Os.MacOs { "libSystem.B.dylib" }
        else { "libc.so.6" }
    let library = Library.open_system(name).unwrap()
    unsafe {
        let abs_fn = library.symbol("abs").unwrap() as c fn(i32): i32
        assert_eq(abs_fn(-42), 42)
        assert(library.symbol("carrot_missing_symbol_1768").is_err())
    }
}
```

`symbol` is unsafe because the caller states the symbol's type. Errors retain the
library name, symbol name where applicable, and system message. Dropping the handle
closes its loader reference. Every symbol, callback, and object destructor from
the library must finish before that happens. `keep_loaded(&mut self)` retains the
reference until process exit. The checker cannot track this lifetime through a raw pointer.

## Keep ownership on the correct side

Place raw calls in a small wrapper. That wrapper checks pointers, lengths,
error returns, and ownership before accepting safe Carrot values.

| What crosses the boundary | Rule |
| --- | --- |
| Text borrowed by C for one call | Keep the Carrot `CString` alive until the call returns. If the API stores the pointer, keep it alive until documented release, or give C a separately owned copy. |
| A C string borrowed by Carrot | Check null and prove the bytes are readable through NUL before calling `CStr.to_string`; it copies the text. If C gives a pointer and a length, validate that bounded slice instead of searching for a terminator. |
| A buffer or handle allocated by C | Use its matching release function. The C library might use a different allocator, especially across Windows runtime boundaries. |
| A buffer or handle allocated by Carrot | Export a Carrot release function when transferring ownership. Never ask a C caller to guess an allocator. |
| Status and out-parameters | Check the documented status or sentinel before reading an out-parameter. At the raw ABI use scalars and pointers; translate to Carrot `Result` in the wrapper. Don't let a panic cross the ABI. |
| A callback and userdata | Hold the userdata and any library handles until the provider has unregistered the callback **and** all calls are finished. |

Match the exact C type, calling convention, signedness, and layout. Prefer
fixed-width C types such as `uint32_t` for an API you control. Do not spell C
`long` as `i64` universally: it is 32 bits on Windows and 64 bits on the
other supported 64-bit native targets. Likewise, C `_Bool` maps to `u8`
in bindgen, not Carrot's one-bit `bool`. Use a C shim for C++ classes,
compiler-specific types, or layout that you cannot express safely.

### Records, packing, and unions

C-compatible `: C` records can be passed and returned by value. Fields may be
C scalars, pointers, nested C records, or arrays of these. Records with `Drop`,
non-C records, and owning Carrot types remain E0162. The compiler handles register
classification, homogeneous floating aggregates, and indirect results for the
native target ABI. To call a Carrot export from a mobile SDK host, follow the
[standalone library workflow](/reference/cli/#mobile-build-targets).

A union initializes one Copy field. Reading a field requires `unsafe` and valid
bytes for that interpretation. Writing a field changes the stored interpretation.
Packed records cap field alignment: `packed` means one byte, and `packed(N)` accepts
1, 2, 4, 8, or 16. Packed fields must be C-compatible and have no destructor. Copy a packed or union field into a local before borrowing it;
references into those fields are E0162.

```carrot
union Number: C { integer: u32, real: f32 }
struct Packed: C repr(packed) { tag: u8, value: i32 }
fn main() {
    let number = Number { real: 1.0 }
    assert_eq(unsafe { number.integer }, 1065353216)
    let mut record = Packed { tag: 1, value: 41 }
    record.value = record.value + 1
    let copied = record.value
    assert_eq(copied, 42)
    assert_eq(Packed.size(), 5)
}
```

`carrot bindgen` preserves typed function pointers, unions, packed records, and
functions taking records by value. It still checks generated sizes and alignments.
Bit-fields and unsupported anonymous layouts retain their byte representation.
Macro constants understand Microsoft's `i64`/`ui64` literal suffixes from Windows
headers as well as standard C suffixes, so generated modules match across hosts.
`carrot bindgen --export` writes callback declarators and the matching C layouts.

## Pass callbacks and userdata

Use `c fn(A): R` for a nullable C function pointer. These pointers are Copy and occupy one machine
word. A named C declaration or definition can be assigned to one. Capturing
closures and generic functions cannot cross this boundary.

```carrot
type Callback = c fn(i32): i32
c fn abs(value: i32): i32
c fn increment(value: i32): i32 { value + 1 }
fn main() {
    unsafe {
        let callback: Callback = increment
        assert_eq(callback(41), 42)
        let native: Callback = abs
        assert_eq(native(-7), 7)
        let missing = CPtr<CVoid>.null() as Callback
        assert((missing as CPtr<CVoid>).is_null())
    }
}
```

Check for null before calling a pointer returned by C. An unsafe cast between
`CPtr<CVoid>` and a function pointer preserves the address; it does not check the
signature. A trailing `...` declares a variadic signature. Extra `f32` arguments
promote to `f64`, and integers narrower than 32 bits promote to `i32`.
The constant interpreter reports C calls as operations requiring native execution.

C may call Carrot on a foreign OS thread. Allocation, printing, atomics, mutexes,
channels, thread-local storage, and spawning or joining tasks are supported. A wait
outside a Carrot task blocks the calling OS thread. A panic aborts and never unwinds
into C. Sending through a channel can safely wake a Carrot task.

Pass callback state through a separate userdata pointer (`void *` in C).
This synchronous example shows the same pointer and function signature a C
consumer would see. Only the caller's known, aligned `i32` address is valid
for this callback:

```carrot
type Apply = c fn(i32, CPtr<CVoid>): i32

c fn apply_offset(value: i32, context: CPtr<CVoid>): i32 {
    let extra = unsafe { *(context as CPtr<i32>) }
    value + extra
}

fn main() {
    let offset: i32 = 2
    unsafe {
        let callback: Apply = apply_offset
        let userdata = (&offset as CPtr<i32>) as CPtr<CVoid>
        assert_eq(callback(40, userdata), 42)
    }
}
```

If C saves the callback, a local like `offset` is not sufficient. Store the
state with a lifetime that lasts through unregistering and joining every
callback. The integration must preserve `Send` for ownership transfers,
`Sync` for sharing, and exclusive access for mutation; raw pointers erase
these properties. Reentrant callbacks must also preserve reference
exclusivity, and locks are not recursive.

### Own asynchronous registrations with a reviewed stop/join adapter

When a provider documents that stopping a registration prevents every future
callback and waits for every in-flight callback, use `std.callback.register`
inside your unsafe binding wrapper. The caller gets a typed `CallbackRegistration`
that owns the callback data and the native handle. Calling `stop()` once or dropping
the guard invokes the stop/join operation before releasing the data. A second
`stop()` returns `false` and does nothing. The guard stays on the registering
Carrot task or thread; the callback body may run on any native thread. Since a
Carrot task can migrate between OS threads, a provider that requires a particular
native thread needs its own dispatcher or a dedicated non-migrating thread.

Here is the lifecycle with a small stand-in provider; an actual adapter's `start`
closure passes the pointer to the C registration function and its stop closure
calls the documented C stop/join function. The state must own its data and be both
`Send` and `Sync` (interior changes use atomics or mutexes). The actual exported
`c fn` receives userdata, then invokes `with_userdata` in an unsafe block:

```carrot
use std.callback.{CallbackContract, register, with_userdata}

fn main() {
    let mut registration = unsafe {
        register(CallbackContract.StopJoins, String.from("greeting"),
            |raw|: Result<i32, i32> {
                // The example provider calls once during registration.
                with_userdata(raw, |state: &String| {
                    assert_eq(state.as_str(), "greeting")
                })
                Result.Ok(7)
            },
            |handle: &mut i32| {
                // A real provider adapter stops and joins its registration here.
                assert_eq(*handle, 7)
            })
    }.unwrap()
    assert(registration.is_active())
    assert(registration.stop())
    assert(!registration.stop())
}
```

The `StopJoins` contract is an explicit unsafe assertion by the binding author,
not a guess from the signature. A failed start must also leave no running or
future callbacks and must not retain the pointer. The helper rejects `Unknown`
and `StopOnly` before registration and preserves the provider's start error as
`StartFailed(E)`. Providers whose stop may return while callbacks remain active
cannot use this helper: use a provider-specific adapter with an actual join, or
keep raw callbacks until a safe lifecycle can be established.

Keep the library loaded through both stop and userdata destruction. If the typed
handle owns that library, the helper drops the handle after userdata; do not rely
only on the consumed stop closure to retain the library. Stopping may block; do
not drop the guard from its own callback or under a lock needed by that callback.
`with_userdata` is unsafe because it must receive the exact live pointer and type
provided to `start`; it grants only a shared view within the callback body.

Foreign-thread TLS persists across callbacks. Its owner drops retained values,
or the integration calls `unsafe std.thread.foreign_thread_exit()` after the final
callback and before the thread exits, with no active TLS borrows. Real-time
callbacks must preallocate their state and avoid allocation, printing, locks,
waits, TLS initialization, and scheduler operations; the compiler does not enforce
a timing guarantee.

## Portability and common errors

- These examples link native C artifacts. The C compiler, header/SDK, and
  library must match the Carrot **target**, not just the machine running
  bindgen. A successful host build is not proof of a different target's ABI;
  compile and run a small C caller or callback on each OS/architecture you ship.
- WASI and browsers cannot load the host's native libraries. A WASI build
  rejects these C declarations. A browser build accepts them for C code
  compiled to WebAssembly; see [the next section](#c-in-the-browser). To call
  the browser itself, use the [JavaScript bridge](/guide/language-interop/).
- An unresolved symbol at link time means the declaration compiled but the
  implementation was not found. Check the symbol spelling, export visibility,
  library selection, and target architecture. A runtime loader error instead
  calls for checking the absolute path or system name and its dependencies.
- For an unsupported by-value signature (E0162), replace owning or non-C
  types with a C-compatible record, fixed-width scalars, or an opaque handle
  and explicit allocation/release functions.

## Migrate older Carrot syntax

Older Carrot forms are errors, not aliases. Replace the syntax in your
Carrot sources and regenerate any checked-in bindings from their headers.
For `repr(C...)`, the compiler points to the new marker with E0164.

| Old Carrot spelling | Current spelling |
| --- | --- |
| `extern "C" { fn abs(value: i32): i32 }` | `c { fn abs(value: i32): i32 }` or `c fn abs(value: i32): i32` |
| `extern "C" fn add(value: i32): i32 { value + 1 }` | `c fn add(value: i32): i32 { value + 1 }` |
| `type Callback = extern "C" fn(i32): i32` | `type Callback = c fn(i32): i32` |
| `struct Point repr(C) { x: i32, y: i32 }` | `struct Point: C { x: i32, y: i32 }` |
| `struct Tag repr(C, packed(2)) { id: u32 }` | `struct Tag: C repr(packed(2)) { id: u32 }` |
| `union Number repr(C) { integer: u32, real: f32 }` | `union Number: C { integer: u32, real: f32 }` |

These changes are to Carrot syntax only. A C++ header may still need its
normal `extern "C"` linkage guard. Packing still needs the `: C` marker,
and neither the new syntax nor a generated declaration removes the need
for `unsafe` at a foreign call.

## C in the browser

A `wasm32-browser` program can link C code compiled for the same target: freestanding objects and static archives of
them. Compile with clang and name the file by its path:

```sh
clang --target=wasm32-unknown-unknown -ffreestanding -O2 -c twice.c -o twice.o
carrot run app.ct --target wasm32-browser --link-lib ./twice.o
```

Carrot and C share one stack. Linking a C object or archive raises the default from 64 KiB to 1 MiB.
WebGPU programs also default to 1 MiB. If a C function needs more room for local arrays or deep calls,
set the stack size in bytes. For example, this reserves 2 MiB:

```sh
carrot run app.ct --target wasm32-browser --link-lib ./twice.o --wasm-stack-size 2097152
```

In a package, put the path in the manifest:

```toml
[target.browser.link]
libs = ["./libphysics.a"]
```

The declarations and the `unsafe` calls are the ones this page describes, callbacks and `: C` records included. The C code
gets `malloc`, `free`, `memcpy`, and the other memory functions from Carrot. It has no C library beyond that, no threads,
no C++ exceptions, and no static constructors, and it cannot import functions from JavaScript or WASI. Carrot checks each
object before it links and says what to change. Pointers and `usize` have 32 bits in the browser, so do not assume the
record layout of your 64-bit machine.


### Exception-free C++ in browser Wasm

An ordinary native C++ archive is not a browser object. For a freestanding wrapper,
compile the C++ source for the browser target and expose only a C ABI:

```sh
clang --target=wasm32-unknown-unknown -ffreestanding -fno-exceptions -fno-rtti -fno-threadsafe-statics -O2 -c bridge.cc -o bridge.o
carrot build app.ct --target wasm32-browser --link-lib ./bridge.o
```

Return an explicit status on failure and use caller-owned output parameters or
ordinary return values. For example, a small C++ scope guard releases its local
resource along both success and error returns:

```cpp
struct Scope {
    int *cleaned;
    ~Scope() noexcept { ++*cleaned; }
};
extern "C" int adjust(int value, int *out, int *cleaned) noexcept {
    Scope guard{cleaned};
    if (value < 0 || value == 2147483647) return 1;
    *out = value + 1;
    return 0;
}
```

The compatible subset is deliberately exception-free. C++ try/throw/catch is rejected
even if a wrapper catches the exception internally, because Carrot does not ship a
compatible freestanding C++ exception runtime. Do not unwind through a Carrot C ABI
call. A C++ library may additionally need its own compatible allocator wrappers,
math functions or explicit static initialization; the supported C ABI does not make
host-native runtime symbols available in a browser.
