---
title: Call Rust from Carrot
description: Import crates.io packages and local Rust crates, then work with concrete generics and async futures.
---

Use **`[foreign.crates]`** for a crate published on crates.io and
**`[rust.crates]`** for a local Rust crate. Both generate a Carrot module and
link a Rust shim into your native program. Your program calls the shim
through the C ABI, in the same process, without launching a Rust subprocess.

You'll need Carrot, Cargo, the exact Rust toolchain named in your manifest,
and your platform's native linker. An online crates.io fetch also needs
`curl`. Carrot doesn't install these tools for you. The examples below pin
Rust **1.100.0**, which writes the rustdoc JSON format this version of Carrot
reads.

## Add a crates.io dependency from the terminal

From the directory containing `carrot.toml`, first pin the Rust compiler that
will build the native bindings. Add this table once:

```toml
[rust]
toolchain = "1.100.0"
```

Then use **`carrot add`**, not `cargo add`:

```sh
carrot add tnoodle --foreign crates --package tnoodle-rs --version "=0.1.1"
```

Here `tnoodle` is the name you import in Carrot; `tnoodle-rs` is the package
published on crates.io. `--foreign crates` selects Cargo's registry instead
of Carrot's package registry. On the native host, `add` resolves and pins
the graph, verifies the archives, and **generates typed Carrot bindings
immediately**. As soon as it succeeds, import `tnoodle` in your editor:
completion, signatures, hover documentation, and available Rust definitions
work without a first application build.

Only add Rust dependencies you trust. This explicit command can run Cargo
build scripts and procedural macros to obtain rustdoc metadata; it does not
run your Carrot application. The first `carrot build` or `carrot run` compiles
and links the native shim. Commit the manifest and lockfiles, not `target/`.
On another computer, first
run `carrot fetch . --locked` to populate its cache before using `--offline`.

For this command, the dependency in `carrot.toml` is equivalent to:

```toml
[foreign.crates]
tnoodle = { package = "tnoodle-rs", version = "=0.1.1" }
```

Omit `--package` when the Carrot alias and Cargo package name are identical.
Use `--no-default-features` or `--features <list>` when selecting a crate's
features. To remove the dependency use `carrot remove tnoodle --foreign crates`.

## Use Rust methods as Carrot methods

The alias after `carrot add` is an ordinary Carrot module. Here is a complete
program using the real tnoodle-rs 0.1.1 package from the previous section:

```carrot fragment
use tnoodle.PuzzleRegistryValue

fn main() {
    // An unknown key gives Option.None; "333" is the upstream key for 3×3×3.
    let three = PuzzleRegistryValue.from_key("333").unwrap().scrambler()
    let scramble = three.generate_seeded_scramble("carrot")
    println("{}: {scramble}", three.long_name())
}
```

This prints `3x3x3: B2 F2 L U2 L2 …`. No `unsafe`, C pointers, or handwritten
Rust facade are involved. `from_key` yields a Carrot `Option` of the Rust
registry enum's checked value. `scrambler()` returns a read-only reference
to a process-lifetime Rust object. `generate_seeded_scramble` accepts a
Carrot `str` and returns a Carrot-owned `String`. Right after the successful
`carrot add`, type `three.` to complete its methods; hover shows the generated
signature and upstream docs. Go to definition offers the generated Carrot
binding and, when a verified source span is available, the Rust declaration.

The [complete tnoodle example](https://github.com/RicardoMilos7/carrot/tree/main/examples/rust-tnoodle)
also draws a scramble and handles an error, turns a returned Rust vector
into a Carrot list, constructs and moves a cube through trait methods, and
passes a seeded random generator by mutable reference.

| On the Rust side | What you use in Carrot |
| --- | --- |
| A returned, owned opaque struct | A generated owner (for example `CubePuzzleOwned`) with methods and automatic destruction. |
| A shared `&'static T` | A read-only view such as `ScramblerRef`, with shared methods only. |
| A fieldless value enum | A checked value such as `PuzzleRegistryValue`; use its generated constructors or lookup methods. |
| Supported `Option`, `Result`, `Vec`, tuples and fixed arrays | Carrot options, results, lists, tuples and arrays when all their elements have an implemented mapping. No Rust memory layout is assumed. |
| Rust `char`, integer ranges and inclusive ranges | Ordinary Unicode scalar `char`, `Range<I>` and `RangeInclusive<I>` where the checked input representation is supported. |

A crate doesn't need to expose any functions for you to import its data.
An exhaustive public Rust `#[repr(C)]` record with supported fields also
gets an ordinary checked Carrot record, such as `PointValue { x: 42 }`.
Read or write its fields directly. The checked record is a value; use the
raw C form only if the original memory address or native layout is important.

**Borrowing versus copying.** A returned `Cow<str>` becomes an owned Carrot
`String`, regardless of whether Rust borrowed or allocated that particular
value. Supported borrowed aggregates also return snapshots, not pointers into
the upstream allocation. This includes supported `&mut T` **returns**:
the Carrot result is a snapshot, not a write-through reference. In contrast,
supported mutable numeric arrays passed as inputs are borrowed directly,
so Rust's writes to them are visible in your Carrot array. If a method takes `&[String]` or a slice of a
supported cloneable opaque type, pass a Carrot slice (for example
`names.as_slice()`). The bridge makes temporary contiguous Rust values for
the call; it does not consume your list or promise zero-copy conversion.

**Ranges and borrowed observers.** A Rust API accepting solely the
standard `RangeBounds<usize>` can receive a Carrot range such as `2..5`;
its generated `_inclusive` alternative accepts `2..=5`. For a supported
lifetime-bearing Rust result, inspect the generated `_then_` methods.
For example, the regex-lite bindings can chain capture extraction with a
text observer inside one Rust call, returning the copied text in a Carrot
option if the capture exists. The names spell out exactly which observers
run; no borrowed Rust result survives the call.

**Handling errors.** An ordinary Rust `Result<T, E>` becomes a Carrot
`Result` when `T` can be converted. A supported `E` remains typed. When the
error has no usable Carrot type, the returned error is a `String`: Rust's
`Display` message, its `Debug` output, or its type name if neither is
implemented. Use the typed error when your application needs to distinguish
cases; the fallback text is for diagnostics, not a stable error code.

## Import your first crates.io package

Create a project with these two files. The key `cpu_count` is the module name
in Carrot; `num_cpus` is its upstream package.

`carrot.toml`:

```toml
[package]
name = "rust_cpu_demo"
version = "0.1.0"
edition = "2027"

[rust]
toolchain = "1.100.0"

[foreign.crates]
cpu_count = { package = "num_cpus", version = "=1.17.0" }
```

`src/main.ct`:

```carrot fragment
use cpu_count.get

fn main() {
    println("Logical CPUs: {}", get())
}
```

From the project directory:

```sh
carrot fetch .
carrot run . --offline --locked
```

The program prints your machine's logical CPU count. `=1.17.0` means that
exact release. Cargo version requirements such as `^1.17` also work; check in
the resulting lockfile to retain your selected versions. When the module
and package names match, the declaration can be as short as
`num_cpus = "=1.17.0"`. To control Cargo features, add
`features = ["feature-name"]` and, if needed, `default-features = false` to the
inline table. Those settings affect both the rustdoc API and the linked crate.
Use features that the selected Rust crate actually exposes.

### What gets run, and when?

| Step | What it does |
| --- | --- |
| `carrot fetch .` | Resolves the sparse index, verifies crate archives against their SHA-256 digests, and records the graph in `carrot.foreign.lock`. It doesn't execute Rust build scripts or procedural macros. |
| `carrot add <alias> --foreign crates …` | Resolves, verifies, and documents the explicitly selected native Rust crate (and its Cargo dependencies), then publishes the binding and dependency edits together. Rust build scripts and proc macros may run. |
| First trusted `carrot build`, `run`, or `test` | Builds and links the shim using the pinned Rust tools and generates missing or stale bindings. For registry crates, Cargo works offline from the verified archives. |
| `carrot doc` | Publishes the binding's API documentation; like a trusted build, this explicit command may compile package build inputs and native shims. |
| `carrot check` and the language server | Read previously generated local or registry bindings without executing Cargo. An explicitly added crate is ready immediately. For a fresh checkout or a manually edited manifest, run a trusted native build once if bindings are missing. |

**Add and build only Rust code you trust.** The explicit Rust add and
trusted build can execute upstream `build.rs` scripts and procedural macros. When a *Carrot dependency* declares
native Rust crates, the entry project's `[build] allow` must name that
Carrot package before it can compile them. For example, to trust a Carrot
package named `telemetry`:

```toml
[build]
allow = ["telemetry"]
```

Commit `carrot.foreign.lock` and `carrot.lock` if generated. Don't commit
the `target/` cache. On an empty CI cache, run `carrot fetch . --locked`
with network access before `carrot build . --offline --locked`. The two
flags do different jobs: `--locked` refuses to change dependency pins;
`--offline` refuses to download missing registry files. A lockfile doesn't
contain the archives themselves.

On Windows, when the project cache is too deep for Cargo or the system
linker, trusted builds compile the registry shim in a short directory
under `TEMP`. Generated bindings and editor source locations stay in the
project cache. Native Cargo outputs in the temporary workspace are not
reused in later invocations. If the temporary path is also too long, set
`TMP` and `TEMP` to a shorter local directory.

## Bind a local Rust crate

Use the path table instead if you maintain the Rust crate. For a minimal
example, run `cargo new --lib rust/math --name math` in your Carrot project
and put this in `rust/math/src/lib.rs`:

```rust
pub fn double(value: i32) -> i32 {
    value * 2
}
```

Add the local dependency to the Carrot manifest. The path is relative to
`carrot.toml` and must identify a crate, not just a Cargo workspace:

```toml
[rust]
toolchain = "1.100.0"

[rust.crates]
math = { path = "rust/math" }
```

```carrot fragment
use math.double

fn main() {
    println("{}", double(21))
}
```

Run `carrot run .` to get `42`. You don't need an extra binding-generation
command: the native build generates and links the shim for you. Unlike a
registry binding, a local crate's Cargo dependencies are managed by its
own Cargo project. If you need that Cargo subprocess to stay offline,
prepare its dependencies first and set `CARGO_NET_OFFLINE=true` when you run
Carrot. You can check in and verify the local crate's own `Cargo.lock` with
`cargo fetch --locked` in that crate, but the generated shim is a separate
Cargo workspace with its own lock. Use `[foreign.crates]` when you need
Carrot-managed dependency pins.

To inspect the binding without adding it to a build:

```sh
carrot bindgen --rust rust/math --out math-bindings.ct --shim math-shim --rust-toolchain 1.100.0
```

This writes the Carrot declarations and the Rust shim project. Public Rust
documentation is copied to `///` comments on the bindings, whether the
crate came from a path or a registry. After a successful registry add
(or trusted native build for a path dependency), run `carrot doc .`
to browse the binding under its import alias, or
`carrot doc . --output-format json` to inspect its declarations and docs.
For example, hover over a generated owning type to read its Rust struct's
documentation. Go to definition on an enum's checked variant constructor
to open the corresponding Rust variant. Source navigation requires a usable
upstream span; the generated declaration is still available when there isn't one.

Don't add the generated declarations to `src/` under an alias already generated by the
manifest. For the other direction, a Rust consumer can call a Carrot
`c fn` export through the [C ABI](/guide/c-bridge/).

## Work with generics and owned values

Rust generics don't have a single C ABI signature. In a registry manifest,
`instantiate` lets you pick a concrete version by name. For example:

- `"copy_i32 = identity::<i32>"` chooses an `i32`-to-`i32` version of a public
  generic free function. Integer const arguments can also be explicit, as
  in `"scale = numbers::scaled::<i16, 3>"`.
- `"type AppRouter = Router::<()> { new, has_routes }"` chooses an owned
  `Router<()>` handle and two methods. This was verified against Axum 0.8.6:
  create the router, check that it has no routes, then free it.

You can select a generic method as well as a generic free function. For
example, these are real bindings for the published `anyhow` 1.0.104 crate:

```toml
[foreign.crates]
anyhow = { version = "=1.0.104", instantiate = ["msg_text = Error::msg::<String>", "context_text = Error::context::<String>", "take_text = Error::downcast::<String>"] }
```

With a pinned Rust toolchain, add the same options directly from the terminal:

```sh
carrot add anyhow --foreign crates --version "=1.0.104" --foreign-option 'instantiate=["msg_text = Error::msg::<String>", "context_text = Error::context::<String>", "take_text = Error::downcast::<String>"]'
```

The aliases become typed methods on the Rust owner:

```carrot fragment
use anyhow.Error

fn main() {
    let source = Error.msg_text("network issue")
    let combined = source.context_text("failed")
    println("{}", combined.take_text().unwrap())
}
```

The program prints `failed`. `context_text` consumes the prior Rust error
and returns a new owner; `take_text` consumes that owner and returns
`Result<String, ErrorOwned>`. Rust checks the selected type's actual
bounds during native shim compilation. For an instantiated generic owner,
the explicit method path uses the Carrot alias of that concrete type.

When a Rust type implements the standard `Display` or `Debug` trait, Carrot
generates `display()` or `debug()` to return an owned string (where supported
by the checked bridge). The standard `FromStr` trait can supply a typed
`from_str(text)` with a `Result`; this lets you parse log levels with the
published `log` crate's `LevelValue.from_str("warn")`. Parsing errors remain
owned, typed Rust errors when they have a representable Carrot type.

For the earlier router example, with `[rust] toolchain` set as above:

```toml
[foreign.crates]
ax = { package = "axum", version = "=0.8.6", default-features = false, features = ["http1", "json", "tokio"], instantiate = ["type AppRouter = Router::<()> { new, has_routes }"] }
```

```carrot fragment
use ax.{axum_app_router_new, axum_app_router_has_routes, axum_app_router_free}

fn main() {
    unsafe {
        let app = axum_app_router_new()
        println("Has routes: {}", axum_app_router_has_routes(app) != 0)
        axum_app_router_free(app)
    }
}
```

When a concrete generic type is visible in the crate's public API,
Carrot can discover supported specializations from that type. Use an
explicit `instantiate` when you need to choose a different concrete
type or a specific generic function; Rust checks the trait bounds while
compiling the shim. In checked code, a supported trait receiver can also
be exposed through overloads for its known concrete implementors (for
example, `generate_wca_scramble_with_java_random`). This does **not** make
every Rust lifetime, arbitrary trait object or type-level expression
representable.

Prefer the generated **checked** methods and functions. The prefixed
names in the Axum example above illustrate the **raw** ABI, retained when
you need explicit ownership control or when a checked wrapper is unavailable:

- Free an owned raw `CPtr<T>` result with its generated function, such as
  `axum_app_router_free`. Do not reuse a handle after freeing it or passing it
  to a consuming function. Do not free static or borrowed storage.
- Raw slices use a pointer and a length and must remain valid for the
  documented borrow. A raw NUL-terminated Rust string must be released with
  the generated Rust string-free function, not Carrot's allocator. Checked
  string APIs use a length and preserve embedded NULs.
- Only use emitted `: C` records at the layouts the binding actually
  verifies. If neither layer supports a signature, read its generation
  note and expose a smaller Rust facade instead of reinterpreting bytes.

## Poll a Rust future when you own the schedule

Add `async = ["lookup = query::lookup"]` to opt a supported public
`async fn` into generation. A generic async function can take explicit
arguments, such as `"lookup_u32 = query::lookup::<u32>"`. The future must satisfy
`Send + 'static` and use owned arguments the ABI can pass. Calls still use
`unsafe`.

1. **Start:** `<crate>_lookup_start(...)` constructs the future without
   polling it. Check for null before using the handle. Treat valid owned
   handle arguments as transferred when you call it.
2. **Check for a notification:** `<crate>_lookup_is_ready(handle)` means the
   first poll or a wake notification is available. It doesn't mean the
   result is complete.
3. **Poll:** `<crate>_lookup_poll(handle, result, ...)` polls at most once.
   Schedule another poll under your event loop instead of spinning.
4. **Free:** `<crate>_lookup_free(handle)` consumes the handle after success,
   failure, or cancellation. Dropping a pending future does not cancel
   unrelated tasks it detached. Serialize operations on each handle.

Poll status `0` is pending, `1` is success, and `2` is `Option.None`.
Negative statuses distinguish a caught Rust unwind (`-1`), invalid or
consumed state (`-2`), and a Rust error (`-3`). Output storage is written
only on success. A returned error string uses the same Rust string release
function. A Rust build configured to abort on panic can still terminate
the program.

The bridge doesn't start an executor, spawn threads, or wait on a reactor.
Use the default `async-runtime = "caller"` for runtime-independent futures.
With `async-runtime = "tokio"`, start from inside a compatible
application-owned Tokio runtime. The graph must already contain a single
pinned Tokio with `rt` enabled. The generated handle re-enters that runtime
for poll and cleanup but doesn't own it or drive its timers and I/O. Use a
Rust facade if you need to create and run an executor from Carrot.

## Run the full Axum example

The [Axum social-feed project](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/axum)
combines both manifest tables. Carrot imports `num_cpus` directly and owns
post validation. A local Rust facade owns the Axum 0.8.6 router, HTTP
requests, and the Tokio runtime, and calls the Carrot validator through a
C export.

From a Carrot checkout with a built compiler and the pinned Rust toolchain:

```sh
python3 examples/foreign-social/check_axum.py --carrot ./target/ci/carrot
```

The smoke check starts a loopback server and exercises health, create,
list, and invalid input requests. This is a runnable Carrot-to-Rust and
Rust-to-Carrot boundary, not a claim that every Axum method is automatically
bindable. On the verified Linux x86-64 run, the first build with archives
cached took 27.89 s, including rustdoc, shim builds, and linking. A repeat
on the same compiler took 2.24 s. These are build times, not HTTP throughput.

## Release builds and common errors

Use `carrot build . --release --offline --locked` after populating the
registry cache. The release build uses a release Rust shim. Build each
registry shim with the matching native Rust toolchain and linker on the
target host. Native builds are the supported path: don't use this bridge
for browser/WASI Wasm or to cross-link a Rust shim from a different host.
The Axum example records pins for six native targets; its live run above
was on Linux x86-64.

| What you see | What to check |
| --- | --- |
| Binding missing or stale in the editor | Explicitly add/update the registry dependency again, or run a trusted native build for an existing manifest or path dependency. The language server doesn't run Cargo. |
| `E0316` on a registry declaration | Read the cause after the alias: a missing target pin, missing offline cache, failed checksum, invalid feature, or failed shim build need different fixes. Fetch on the intended target with the manifest and lock you expect; never disable a checksum check. |
| `E0264` on a local crate | Check the path, the exact `[rust] toolchain`, and the first Cargo or rustdoc error in the diagnostic. A toolchain channel such as `stable` isn't an exact pin. |
| Rust compilation isn't trusted | Only if you trust the dependency's native code, add the **Carrot package name** to the entry manifest's `[build] allow`. |
| A Rust item wasn't generated | Read the generation note. Select a valid Cargo feature or concrete instantiation, or expose a C-compatible function in a small Rust facade. Don't cast a function pointer to guess a signature. |

See the [C interop guide](/guide/c-bridge/) for layout and pointer rules,
or return to the [language interop overview](/guide/language-interop/) for
other package registries.
