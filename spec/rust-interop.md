# Rust interop

A Carrot package can call a Rust crate. The crate is not compiled by Carrot and is not linked to the compiler:
`carrot bindgen --rust` reads the crate's public API from **rustdoc JSON** and writes two things, a small Rust crate
of `extern "C"` functions (the **shim**) and a Carrot module of declarations for them. The shim is built as a static
library and the program links it. Everything that crosses the boundary is the C ABI, so the Carrot side needs nothing
beyond the C interop it already has (`c`, `: C`, `CPtr<T>`), and the Rust side runs its own code with its
own allocator, destructors, and panics.

The module provides two surfaces over the same native crate. The **raw** declarations describe the
C ABI and are unsafe to call directly. The **checked** functions and methods expose supported Rust
values through Carrot types and manage owned allocations. For example, a Rust method on a shared
static scrambler is called as `three.generate_seeded_scramble("carrot")` and returns a Carrot `String`.
A shape that cannot be represented safely is not silently mapped to a pointer or a guessed layout.

## RI1. The command and the build step

```
carrot bindgen --rust <crate> --out <file> --shim <dir> [--rust-toolchain <version>] [--rustdoc-json <file>]
```

`<crate>` is a crate directory or its `Cargo.toml` (a workspace manifest with no `[package]` is refused). `--out` is
the Carrot module, `--shim` the directory that receives the shim crate (`Cargo.toml`, `rust-toolchain.toml`,
`src/lib.rs`). `--rust-toolchain` pins the Rust version the layouts are computed for (RI2); `--rustdoc-json` reads a
JSON file instead of running `cargo doc`, which is how the format checks are tested without a toolchain run.
`--rust` takes no C compiler options and no wrapper options, and `--shim`, `--rust-toolchain`, and `--rustdoc-json`
are refused without `--rust`.

A package gets the same result with no command: a `[rust.crates]` entry in `carrot.toml` makes every `carrot build`,
`run`, and `test` generate, build, and link the shim (RI7-RI9). The command is for
looking at the output and for projects that commit it.

## RI2. The API comes from rustdoc JSON, on one pinned toolchain

rustdoc's JSON output is unstable: its `format_version` changes with the compiler. The tool therefore reads exactly
one version (`61`, produced by Rust `1.100.0`) and refuses every other (exit 1, naming both numbers), and it runs the
Rust tools under one pinned toolchain, selected through `RUSTUP_TOOLCHAIN`. Without a `--rust-toolchain`, the pin is
the exact version in this repository's `rust-toolchain.toml`; with a package, it is `[rust] toolchain` (RI7). The
installed `rustc` must report the pinned version exactly, or the command stops with exit 2 and says how to install it.
The JSON is requested on a stable compiler through `RUSTC_BOOTSTRAP=1` and `-Z unstable-options --output-format json`,
which is why the version is pinned and not a channel.

The tool reads the crate's public items, their attributes (`repr`, `no_mangle`), signatures, constants, and the spans
that name each item in a note (`src/lib.rs:199`, always with `/`). A document that is not JSON, or JSON that lacks what
the tool needs, is exit 1 with a message; it is never a panic.

## RI3. Which items are bound

Only items reachable by a public path are bound, and a `pub use` re-export binds the item under the path it is
visible at (a private module's `pub use` is fine). Items are visited in a fixed order, so the output is the same on
every run and on every platform.

| Item | Result |
|---|---|
| `pub const` of a primitive or `&str` | a Carrot `const`; one in a nested module is prefixed `MODULE_NAME` |
| a struct with `#[repr(C)]`, only public fields, every field C-compatible, no `Drop` | a **value**: a `: C` struct, with layout checks (RI10) |
| any other struct or enum | a **handle**: an opaque `: C` struct with no fields, used through `CPtr<T>` |
| a fieldless enum with `#[repr(u8..u64)]`, `#[repr(i8..i64)]`, or `#[repr(C)]` | the integer type as an alias, and a constant for every variant (`KIND_POINT`) |
| a public fieldless enum with default Rust representation | a checked `u32` wire tag per variant in declaration order, unrelated to Rust storage or discriminants |
| a constructible unit, tuple or named variant of an opaque enum | a constructor function (RI4), returning an owned handle; fields use the ordinary parameter rules |
| a free function, inherent method or concrete trait method of a bound type | a shim function (RI4); implemented and inherited trait methods use explicit Rust trait dispatch |
| a `#[no_mangle] pub extern "C" fn` | declared directly; the shim needs no wrapper for it |
| supported nested `Option`, `Result`, tuples, fixed arrays and vectors | checked Carrot values assembled through typed shim operations; their Rust layouts are not assumed to be C layouts |
| available concrete generic signatures; explicitly requested generics and async free functions | finite generated bindings under the rules in RI12 |
| unsupported shapes, for example unconstrained generic methods or arbitrary closures | **skipped** with a note |

Every skipped item gets one line at the top of the Carrot module (`// bindgen: the function `first` at src/lib.rs:195
was skipped: it is generic, and C has no generics`) and one `warning:` line on standard error when the build step
generates, so a skipped item is visible without opening the module. The lines are sorted, and a re-run on the same
crate prints the same ones. A skip is never an error: the other items are still bound.

## RI4. Signature shapes

The following table describes the **raw ABI**, not the user-facing checked methods. The checked layer may
bind a richer signature even when no raw declaration with a single corresponding signature is available.

| Rust | C-ABI form |
|---|---|
| `i8..i64`, `u8..u64`, `isize`, `usize`, `f32`, `f64` | the same Carrot type |
| `bool` | `u8` (`0` or `1`); the shim converts both ways |
| `&str`, `String` (parameter) | `CPtr<u8>` and a `usize` length, named `<name>` and `<name>_len`; the shim checks UTF-8 and panics (so aborts) if it is not |
| `&[T]`, `&mut [T]` for a primitive `T` | `CPtr<T>` and a `usize` length, named `<name>` and `<name>_len` |
| `String` (result) | `CPtr<CChar>`, a NUL-terminated string the shim allocated; release it with the generated `<crate>_string_free` |
| a value struct, by value | `CPtr<T>` to a value the shim reads; as a result, an out parameter named `result` of type `CPtr<T>` that the shim writes |
| `&T` / `&mut T` of a value struct | `CPtr<T>` |
| a handle, by value (`self`, or a parameter) | `CPtr<T>`; the shim takes ownership, so the handle is **consumed** |
| `&self` / `&mut self`, `&T` / `&mut T` of a handle | `CPtr<T>`; the shim checks it is not null |
| a handle returned by value | `CPtr<T>` to a new boxed value; the caller owns it |
| `&T` returned from a method of a handle (primitive `T`) | `CPtr<T>` into the handle, valid until the handle is changed or freed |
| a fieldless enum | its verified integer tag; by-value or shared-reference inputs are reconstructed by matching variants; unknown input aborts. A mutable enum reference takes a pointer to a tag and writes back the resulting tag before returning. |
| a shared `&'static T` result for an exposed handle or value | a distinct immutable `CPtr<TStaticRef>`; the storage is Rust-owned, never freed by Carrot, and only shared receiver methods are generated for it |
| `unsafe fn` | the same shape; the shim calls it in an `unsafe` block, and the Carrot declaration needs `unsafe` as every other |

A null pointer where the raw shim requires one is a panic. Rust cannot unwind across an ordinary
`extern "C"` boundary: an uncaught panic there aborts. A supported synchronous Rust `Result<T, E>`
does not need to be rewritten as a panic or a sentinel. It becomes a Carrot `Result` retaining the
success and error payloads; the checked shim extracts the selected branch. A supported `Option<T>`
likewise preserves its presence or absence. Not every possible payload has a mapping.

## RI5. Names and the Carrot module

On the **raw** surface, a free function is `<crate>_<module path>_<name>` (`geometry_length`, `geometry_util_clamp`); a method is
`<crate>_<type in snake case>_<method>` (`geometry_counter_inc`); a handle has `<crate>_<type>_free`, which drops the
value; `<crate>_string_free` is generated once when a function returns a `String`. The receiver parameter is named
`this`. A Rust name that is a Carrot keyword gains a trailing underscore. The type and constant names keep the Rust names.

Distinct types with colliding short names or method-name stems get module-qualified names computed
from their shortest distinguishing public paths. A unique type keeps its short name; a conflicting
generated name never displaces a unique one. A computed constant with a supported result is read
through a zero-argument getter (`<crate>_get_<module>_<constant>` on the raw surface). Rust evaluates
the constant; its initializer is not copied into Carrot.

A borrowed, unconstrained `&dyn Trait` or `&mut dyn Trait` input produces one method or function
per eligible concrete local implementor. The overload is named `<function>_with_<concrete type>`;
for example `generate_wca_scramble_with_java_random`. Rust performs the vtable coercion inside
the shim, and the argument remains borrowed. An explicit `'static` input borrow, compound object
bounds and unproven blanket implementations are not exposed as shorter-lived borrows. Multiple
dynamic inputs are expanded only up to 64 combinations.

The module has a header comment (the crate's name and version and the rustdoc format version, never a path or a
date), the notes, then the constants, types, layout assertions, and one `c` block, each group in a fixed
order, followed by checked functions and implementations where available. The checked layer
uses ordinary method syntax. An owning handle such as `CubePuzzleOwned` drops Rust storage once;
a `ScramblerRef` can expose the shared methods of a Rust static but never takes ownership. A
fieldless enum such as `PuzzleRegistryValue` has nominal checked constructors and methods.
All entry points (standalone bindgen, path crates and registry crates) carry upstream rustdoc as
`///` comments on corresponding declarations. Paragraph breaks and Markdown headings are preserved;
control characters are filtered and at most 48 lines are emitted per declaration. Checked owning and reference
types inherit the underlying Rust type's documentation and source location; a checked enum variant factory
inherits the individual Rust variant's. Skip notes name crate-relative source files rather than machine-specific
vendor directories, without mapping out-of-crate spans to a guessed source file.
`carrot doc` includes the bound modules named in the manifest, not arbitrary build output.
It imports nothing, so a package uses it as a generated module (RI7): `use geometry.{Vec2, Segment}`.

**Concrete traits and constructors.** A method unique to its type retains the short name. If an inherent method or
another trait has the same name, each conflicting trait gets a path-qualified name such as
`puzzle_api_cube_puzzle_faces`. The shim calls `<Concrete as Trait>::method` and uses the implementation's span for
go-to-definition. Provided methods use the trait declaration and its docs. An associated type such as `Self::State`
is resolved using the concrete implementation. The generator needs a public trait path in the crate or a stable
standard-library method it recognizes (including Clone, Default and PartialEq). An external trait publicly reexported
by the crate is callable via that reexport when rustdoc contains the implementation signature. Generic/blanket
methods without a concrete signature are named in notes; private or non-exhaustive constructors are not guessed.

**Representations and ownership.** A Rust-layout fieldless enum can be passed by value even if Rust's discriminants
or storage width differ from Carrot's tags. A `repr(C)` struct embedding such an enum does **not** acquire a guessed
C layout. A fieldless type with a custom destructor remains an owned handle. Only a shared reference with a proven
`'static` result creates a process-lifetime nominal tag. An explicitly static input or a borrow that may require
static storage is not backed by a temporary. Static handles have no free operation, mutable methods or consuming
methods. Cloning a static via a bound `Clone` method returns a new owned handle, not a way to take the static.

**Checked value boundaries.** Rust `char` maps to a Carrot Unicode scalar, with the shim
validating scalar values at the boundary. Fixed primitive numeric arrays can cross by exact-length
borrow, including mutable input arrays; mutations of a mutable input are visible to the caller.
By contrast, a returned `&T` or `&mut T` is exposed only when the supported values can be
snapshotted, cloned, or safely represented by the special shared-static rule above. Ordinary
borrowed returns create independent Carrot-owned snapshots, including copied mutable returns;
modifying a snapshot is **not** mutation through a Rust reference.

A lifetime-bearing public borrowed record without an owning representation can expose an
explicit combined observer such as `lookup_then_get_then_text(haystack, index)`. This calls only
the named Rust functions in one scope and publishes the supported owned scalar, copied text,
or optional result. An absent intermediate Option skips downstream calls. It does not publish
the borrowed record, invent a lifetime, call unrelated getters, or allow the caller to retain a
Rust loan. The generation is bounded to supported public shared observers, not arbitrary
chaining or mutable observer calls.

For the combined checked and raw ABI example, run
`carrot run tests/m22_build/rust_trait_registry` (also `--release`). The fixture exercises a no-repr registry,
two traits with a colliding method, an inherited default, an owned mutable receiver, and payload constructors.
A normal Carrot caller can borrow a generated enum without passing a pointer:

```carrot
use puzzle_api.{PuzzleRegistryValue}

fn main() {
    let mut tag = PuzzleRegistryValue.Three()
    println("{}", tag.number()) // 3: calls Rust with &self
    tag.switch()                // Rust's &mut self changes this value to Two
    println("{}", tag.number()) // 2
}
```

The shim matches the tag to its Rust variant for each call. For a mutable borrow it writes the resulting variant's
tag back before returning, without depending on the enum's layout or on its explicit Rust discriminants.

## RI6. The shim crate

`<dir>/Cargo.toml` is a `staticlib` named `<crate>_carrot_shim` that depends on the bound crate by path (relative to
the shim when it can be, absolute otherwise), in its own `[workspace]` so a workspace around the crate does not adopt it.
`<dir>/rust-toolchain.toml` pins
the toolchain (RI2). `<dir>/src/lib.rs` holds the layout checks (RI10), then one `#[unsafe(no_mangle)] pub extern "C"`
function per bound function, in the same order as the Carrot `c` block. Nothing in it depends on the
machine, so it is byte-identical across runs; the files are written only when their content changed, so cargo's own
freshness check is not disturbed.

## RI7. The manifest

```toml
[rust]
toolchain = "1.100.0"        # exact major.minor.patch; a channel such as "stable" is refused

[rust.crates]
geometry = { path = "../rust/geometry" }
```

`[rust.crates]` names crates by the module name the package imports them under, and `path` is relative to the
package. `[rust] toolchain` is required when any crate is named: the layouts are computed for it, so it must be a
decision, not a default. A crate that is not found (no `Cargo.toml` at the path), a toolchain that is missing or not
exact, and a toolchain that is not installed are each E0264, reported at the entry package's first source line before
any tool runs. Like a build script (`spec/build-scripts.md`, BS2), a crate runs native code (its `build.rs` and procedural
macros), so a **dependency's** `[rust.crates]` is used only when the entry package's `[build] allow` names that
dependency; otherwise E0260 ("the Rust crates of dependency `lib` are not allowed by this package's manifest").
Dependencies are processed before the packages that use them.

## RI8. Build and cache

For each crate, in the manifest's order, into `<package>/target/carrot/<profile>/rust/<name>/`:

1. **Generate** `shim/`, `bindings.ct`, and `rust.key`, when the key changed. The key is the compiler's fingerprint, the
   profile, the toolchain, the crate's name, location, and package name, and the content hash of every `.rs`,
   `Cargo.toml`, and `Cargo.lock` file in the crate (directories named `target`, and hidden ones, are skipped). Notes
   are printed as warnings only when this step runs. The key is written after the shim built, so a crate that
   failed to build is generated again next time.
2. **Build** the shim: `cargo rustc --lib [--release] -- --print native-static-libs` under the pinned toolchain,
   always, because cargo decides when the archive is fresh. Cargo takes its slots from the build's pool
   (`spec/build-tool.md`, BT15). A failure is E0264 with cargo's output.
3. **Register** the module: it is copied to `<out>/rust-src/<name>.ct` and merged as a generated module (BS4), so
   a name that repeats a source module is E0262.

`--emit-deps` lists every crate source as an input, so a build system reruns the build when the crate changes.
The release profile builds the shim in release; a debug build builds it in debug. On MSVC the shim is built with
`RUSTFLAGS=-C target-feature=+crt-static`, the static C runtime Carrot programs link.

## RI9. Linking

The program links the shim's static library, then the system libraries the archive needs, which `rustc` reports as
`native-static-libs` (`-lgcc_s -lutil -lrt -lpthread -lm -ldl -lc` on Linux, `kernel32.lib ntdll.lib ...` on
Windows). They are stored in `native-libs.txt` beside the archive, and a build that reuses the archive without cargo
printing them reads that file, then falls back to the platform's defaults. The libraries come after the `--link-lib`
options and are not repeated. `carrot test` links them too, so a `test` block calls the shim.

Two copies of Rust's runtime in one process are not a concern: the program has one shim per crate, each with its own
runtime and `std`, and nothing but C types crosses between them. A handle belongs to the shim that made it: a pointer
must go back to the `<crate>_<type>_*` functions it came from.

## RI10. Layout is checked on both sides

A value struct is the one place where Carrot and Rust must agree on bytes, so it is checked twice.

- The **Carrot module** carries a `priv const` of type `()` for every value struct, whose initializer is `if T.size() == N { } else { panic(...) }`
  and another for `T.align() == N`, where `N` is what rustc computed. A `const` is evaluated whether or
  not it is used (`spec/const-eval.md`, CE2), so a Carrot compiler whose `: C` layout differs fails the build
  with E0222 (a panic during constant evaluation) and the message "`T` must have size N, as in the Rust crate".
- The **shim** carries `const _: () = { assert!(size_of::<T>() == N) ... }` for the size, the alignment, and
  `offset_of!` of every field, and for an enumeration's width. A crate whose layout changed since the shim was
  generated stops `cargo` with "evaluation panicked: `T` must have size N" (rustc E0080), reported as E0264.

The numbers come from the rustdoc JSON for the pinned toolchain. Nothing is assumed about another toolchain, which
is why RI2 pins one.

## RI11. Diagnostics, exit codes, and tests

**E0264** (Rust interop failed) is reported by the build step for an invalid `[rust]` table, a crate with no
`Cargo.toml`, a toolchain mismatch, a `cargo doc` or `cargo` failure (the tool's output follows the message), and a
shim that does not build, a layout failure included. E0260 is a dependency's crates without a grant (RI7), E0262 a
generated module that repeats a source module. `carrot bindgen --rust` exits 0 on success, 1 for rustdoc or JSON
problems, and 2 for usage errors, I/O errors, and a toolchain mismatch.

Tests:

- `carrot_test_driver check_rust_interop` generates the fixture crate `tests/rust/geometry` and compares the module
  (`tests/rust/expected/geometry.ct`), the shim (`geometry_shim.rs`), and the shim's `rust-toolchain.toml` byte for
  byte, checks the notes and warnings, runs the generator twice for determinism, checks `--rustdoc-json` with
  valid, wrong-version, non-JSON, and missing files, builds the shim, shows that a wrong shim size and a wrong
  Carrot size are each rejected, checks the usage errors and a fake `rustc` of another version, and builds and
  runs a package in a temporary copy: the first build, the cached second build, a changed source, `--emit-deps`,
  `--release`, and a crate that does not compile.
- `tests/m22_build/rust_shim` (run, 32 output lines: constants, layouts, handles, slices, strings, enumerations,
  `#[no_mangle]` functions, nested modules, structs by value) and `rust_shim_test` (`carrot test`) are conformance tests.
- `tests/m22_build/rust_missing_crate`, `rust_unpinned`, `rust_toolchain_missing`, `rust_toolchain_inexact`, and
  `rust_missing_grant` are the E0264 and E0260 packages.
- `docs/error-codes.md` carries the E0264 example, which `carrot_test_driver check_error_docs` runs.
- Unit tests in `carrot_rustgen` (rustdoc parsing, classification, naming), `carrot_driver` (the option parser,
  version checks, source discovery, native-library parsing), and `carrot_query` (the manifest tables).

## Deliberate limits

Carrot does not expose arbitrary Rust layouts, invent lifetimes for escaping borrows, coerce unknown
types into trait objects, or export unbounded generic signatures. Rust callbacks/closures and
unsupported external types may still need a small Rust facade. A crate's own Rust dependencies
belong in its Cargo manifest; a second Rust compiler version in the same Carrot program is not
supported. The native host build is distinct from merely resolving registry pins for another host.

## RI11. Published crates

Use `[foreign.crates]` for crates.io packages. This is separate from the
existing path-based `[rust.crates]` table:

```toml
[rust]
toolchain = "1.100.0"

[foreign.crates]
cpu_count = { package = "num_cpus", version = "=1.17.0" }
```

The left side is the module name in Carrot. `package` defaults to that
name; an inline table also supports `features = ["..."]` and
`default-features = false`. Use a quoted Cargo version requirement, or the
same requirement as `version` in the inline table. A credential-free sparse
HTTPS index can be selected with `registry`; an absolute `file://` index is
available for offline fixtures. One declaration resolves one registry;
dependencies on another registry are refused.

`carrot fetch` reads sparse metadata and verifies the selected `.crate`
archives without executing code. The graph records versions, URLs, SHA-256
digests, and dependency edges in `carrot.foreign.lock`. Commit it; use
`--locked` in CI. `--offline` uses the project's verified archive cache
and does not contact the network. The resolver ignores development
dependencies, respects the toolchain minimum, and only reuses a yanked
release if it was already pinned with the same digest. It includes portable
normal and build dependency edges from the index, including target-specific
ones; Cargo then builds just the dependencies needed by the host target.
Incompatible version lines can coexist in the verified graph.

A trusted native build uses the pinned Rust toolchain, generates the same
C-ABI shim as RI3–RI6, and links it from a Cargo directory source containing
only verified archives. The subprocess runs offline. Like the path
workflow, native Cargo build scripts and procedural macros may execute:
only use crates you trust, and grant the entry package's `[build] allow`
before a transitive Carrot dependency can compile its Rust crates. Fetching,
checking, and language-server requests do not execute Cargo build scripts.
An explicit active `carrot add <alias> --foreign crates --version <req>` for the
native host resolves, verifies and documents its selected crate before
publishing the new manifest, locks and editor binding index. The editor uses
those signatures and public rustdoc comments immediately; no application
build or run is needed. The add may execute native Rust build scripts and
proc macros needed for rustdoc, but it does not build the Carrot application.
For existing declarations on a cold cache, run one trusted native build to
generate missing bindings. Install Cargo/Rust and curl before starting; the compiler does
not install tools.

```carrot
use cpu_count.num_cpus_get

fn main() {
    println("Logical CPUs: {}", unsafe { num_cpus_get() })
}
```

This projects C-compatible APIs, not every Rust signature. Unrepresentable
items are noted in the binding and not called through unchecked casts.
The `examples/foreign-social/axum` example combines a direct crates.io
binding with a checked-in, typed native facade for Axum's generic and
asynchronous server API.

## Rust registry dependencies

Use `[foreign.crates]` for crates.io or an explicitly configured compatible registry. It retains the required `[rust] toolchain` pin and the native trust rule; see [Foreign registry dependencies](foreign-dependencies.md) (FD1–FD6). `[rust.crates]` remains the path-only form.

## RI12. Concrete generics and explicit async bindings

A published crate can opt into a finite set of additional Rust bindings:

```toml
[foreign.crates]
example = { version = "=1.2.3", instantiate = ["sum_i32 = math::sum::<i32>", "type IntBox = Boxed::<i32> { new, get }"], async = ["lookup = query::lookup", "next_count = next::<u32>"] }
```

Local crates accept the same `instantiate` list, for example:

```toml
[rust.crates]
example = { path = "../example", instantiate = ["type IntBox = Boxed::<i32> { new, get }"] }
```

Changing these requests invalidates the path binding and its shim on the next trusted build.
With `instantiate`, a free function's type and integer const arguments appear
in Rust declaration order. The generator substitutes types into the ABI
signature; the pinned Rust compiler checks the actual call, including trait
bounds. A `type` request creates an opaque, owned handle for a concrete generic
struct or enum, with its normal `_free` function and only the explicitly
listed public inherent methods. Type arguments are names of primitives,
`String`, `()`, public concrete types in that crate, or supported bounded fixed-array types.
Nested generic type expressions,
trait inference, arbitrary const expressions, borrowed type handles, and
const-generic type handles are not interpreted as Rust source.

A request can also select a public inherent method's own generic parameters:
`"msg_text = Error::msg::<String>"` chooses the associated function on the
concrete Rust `Error` type, and `"context_text = Error::context::<String>"`
chooses its owning receiver method. When the type itself is generic,
declare the concrete owner first (for example
`"type IntBox = Generic::<i32> { new }"`), then select
`"replace_i16 = IntBox::replace::<i16>"`. The chosen method alias becomes a
checked Carrot constructor or method on that owner where its argument and
result types can be represented. Generated Rust UFCS paths carry explicit
type/const arguments; Rustc enforces the actual trait and associated-type
bounds, including bounds such as an owned type parameter's `'static`
requirement. This is not permission to promote a caller's borrow to
`'static`; explicit process-lifetime input borrows and uncertain named
static lifetime obligations are refused. Private methods or ambiguous
concrete implementations are not exposed.

The generator also recognizes concrete types already present in public nongeneric signatures,
including an inherited trait method after substituting its implementation's associated types.
For example `PuzzleStateAndGenerator<CubeState>` becomes `PuzzleStateAndGeneratorCubeState`;
no manifest option is needed. It projects matching unconditional inherent methods. For an inferred
plain record without a Rust destructor, `into_<field>` consumes the owner to extract a public field;
`from_fields` constructs it only if it is exhaustive and all fields are public and supported.
Exhaustive constructible payload variants also get checked constructors on their specialized owner (for
example `Pick.variant_left(17)` for a selected concrete generic enum), taking the concrete field types.
Explicit names take precedence over inferred ones.

Only compiler-known input bounds with a single proved standard-library representation are specialized
automatically: `AsRef<str>`, `AsRef<[u8]>`, and `RangeBounds<I>` on supported integral endpoint types.
For a Rust interval argument, an ordinary Carrot `Range<I>` carries the two endpoint values; the
inclusive alternative `name_inclusive(RangeInclusive<I>)` preserves the inclusive end. Explicit
Rust `Range<I>` or `RangeInclusive<I>` parameters likewise carry scalar endpoints, not Rust
layout. Combined or unknown trait bounds and generic-dependent returns are not inferred by this rule.
Other bound-dependent methods still need an explicit request.

The async option binds public free `async fn` functions with owned, ABI-compatible
arguments and results. The future must be `Send + 'static`, which Rust checks
at compile time. The caller owns an opaque future handle:

- `_start(...)` constructs the future without polling it. It returns null on
  conversion failure or a caught unwind. Owned handle arguments transfer to
  the Rust call; do not reuse them or free them on the Carrot side.
- `_is_ready(handle)` reports whether a first poll or wake notification allows
  another poll. It does not mean the result is complete.
- `_poll(handle, result, ...)` polls at most once without waiting. Return
  `0` for pending, `1` for ready, `2` for `Option.None`, `-1` for a Rust
  unwind, `-2` for a null argument or a consumed future, or `-3` for Rust
  `Result.Err`. Result storage is written only on success. A `Result` binding
  accepts an optional error-string output pointer; free a returned string
  with the generated crate string-free function.
- `_free(handle)` consumes the handle, including after completion. For a
  pending task this drops the future, not any detached tasks it spawned.
  It returns `1` on success, `-1` on a caught destructor unwind, or `-2` for
  null.

Serialize operations on each handle and do not access it after `_free`. The
bridge does not create a runtime, spawn a thread, or wait on a reactor. The
default `async-runtime = "caller"` works with futures that can be manually
polled without an executor-specific context. Rust panics built with
`panic = "abort"` cannot be caught. Calls to this raw future ABI remain `unsafe` in Carrot.

Set `async-runtime = "tokio"` to capture a compatible, active Tokio runtime
at `_start` and re-enter its context around each poll and destructor. The
dependency graph must already pin exactly one Tokio version with its
`rt` feature enabled. The shim uses only that verified version and does not
activate optional Tokio transports or resolve a separate runtime. Call
`_start` from inside the matching application-owned Rust runtime, usually
inside a typed facade. It returns null without one. Keep the owner running
and drive its timers and I/O until all handles are released; a captured
Tokio handle does not keep its runtime alive and these bindings never wait
for it.

### Checked record values

An exhaustive `#[repr(C)]` record with public, supported fields also gets a
Carrot `NameValue` record. Its fields are ordinary Carrot scalars, `bool`,
typed enum values, fixed arrays, or other checked records. For example,
`let mut f = FrameValue.first(); f.shift(5)` both calls the Rust method and
writes its mutations back. An ordinary borrowed record result is a snapshot,
not a pointer into Rust. Record arguments are reconstructed in Rust by field
name; slices, raw pointers, private fields, explicit Drop, and non-exhaustive
construction are not treated as Rust values one may freely manufacture.
The compatibility `: C` form remains available when native address identity or
layout is the point of the call; checked snapshots do not preserve addresses.
