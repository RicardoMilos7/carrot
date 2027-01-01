---
title: Call code in other languages
description: Connect Carrot with local Python, JavaScript, C#, Swift, and Kotlin code in both directions.
---

Choose the adapter for the language you already have. Each package includes
an example of Carrot calling the other language and an example of that
language calling Carrot. The setups use local tools and do not install a
runtime for you.

**Which guide should I read?** Use [foreign packages](/guide/foreign-packages/)
for npm, PyPI, crates.io, Maven, NuGet, and SwiftPM dependencies; [Rust interop](/guide/rust-interop/)
for local crates, native shims, and async calls; and [C interop](/guide/c-bridge/)
for native libraries, headers, callbacks, and ownership.

| Language | Carrot calls… | That language calls Carrot through… |
| --- | --- | --- |
| [Python](https://github.com/RicardoMilos7/carrot/tree/main/packages/python) | A named function in a trusted local module using an explicit CPython executable. | A local CPython Limited API wheel; its shim copies the result and releases Carrot-owned storage. |
| [JavaScript](https://github.com/RicardoMilos7/carrot/tree/main/packages/javascript) | A named ES module export under Node.js **or Bun**. | A Node-API addon and generated TypeScript declarations, importable by Node.js and Bun. |
| [C#](https://github.com/RicardoMilos7/carrot/tree/main/packages/csharp) | An explicitly selected .NET console adapter, or generated typed bindings from a NuGet package. | `LibraryImport` for a C ABI, with `SafeHandle` for Carrot-owned resources. |
| [Swift](https://github.com/RicardoMilos7/carrot/tree/main/packages/swift) | A compiled Swift library through a versioned C interface, or generated bindings from SwiftPM source on native Linux. | A SwiftPM modulemap, generated header, and `Result` wrapper; the package documents an XCFramework build for macOS. |
| [Kotlin/JVM](https://github.com/RicardoMilos7/carrot/tree/main/packages/kotlin) | A trusted, built Kotlin JAR through an explicit Java executable. | A JNI shim that wraps native lifetime in a closeable Kotlin session. |

## Start with one function

1. With the package available in your compiler’s package directory, import the
   API you need, for example `use python.Function`. Follow its guide for the
   required runtime, build command, and exact function signature.
2. Exchange a small value first. The examples use byte buffers so embedded
   NULs survive, and typed errors so a failed call isn't mistaken for a
   successful empty response. Convert richer values at the boundary with an
   application-owned schema.
3. For the other direction, build the Carrot library first and run the
   other language's local fixture against that artifact. Rebuild the adapter
   when a native signature changes.

If the native library lends you a pointer and a byte count, use
`unsafe { bytes.copy_from_ptr(pointer, count) }` before the library releases or
reuses the buffer. The list owns the bytes. A zero-byte call does not read the
pointer, and a null nonempty range returns `None`. A non-null pointer still
needs to be readable for the whole call; the helper does not validate native
memory or decode UTF-8.

## Generate named, typed bindings

`carrot interop` exports ordinary Carrot functions without writing a C shim.
In `src/api.ct`, import the marker from the matching official package,
for example `use python.{python}` or `use javascript.{javascript}`.
Completion inside `#[...]` can add the import for you. Apply `#[python]`, `#[javascript]`,
`#[csharp]`, `#[swift]`, or `#[kotlin]` to the functions you want to expose.
The markers can be combined on one function:

```carrot
use python.{python}

#[python]
fn add(left: i32, right: i32): i32 {
    left + right
}
```

Declare a binary target for the generated runner, then generate it:

```toml
[[bin]]
name = "interop-python"
path = "src/interop_python/main.ct"
```

```sh
carrot interop --lang python --module api --source src/api.ct --out src/interop_python
carrot build . --bin interop-python -o ./interop-python
```

`carrot interop` parses the source without executing or rewriting it and
writes `main.ct`, `bindings.json`, and, for C#, Swift, and Kotlin, a typed
`CarrotExports` source file. The generated output directory must be new or
removed before regenerating. Python's `carrot_exports.load` binds
`bindings.json` to an executable and gives you `client.add(20, right=22)`;
JavaScript's `generate-client.mjs` emits an ES module and TypeScript
declarations. Combine the generated host file with the runtime client for that
package (`CarrotModule.cs`, `GeneratedCarrotModule.swift`, or Kotlin
`Runner.kt`). Python keywords use trailing underscores: for a Carrot argument `from`, call `from_="north"`. Existing names keep their spelling (if `from_` also exists, the keyword becomes `from__`). The original names stay on the wire. The bundled frontend can be imported directly from `packages/python/runtime` without modifying its locked package identity; no `-B` or read-only installation is required. `Option<List<String>>` is exposed in `typing.get_type_hints` as `list[str] | None`; `None` and an empty list remain distinct.

Calls can take several named arguments and pass `String`, `bool`, `i32`,
`f64`, unit, recursive `List<T>`, `Option<T>`, and public structs from the
same file that derive `Serialize` and `Deserialize`. `i64` is supported for
Python, C#, Swift, and Kotlin; the JavaScript client rejects `i64` rather than
rounding, so pass large integers as `String` there. Integer fields require
plain JSON integer tokens, and nested nullable values such as
`Option<Option<T>>` are not accepted. A fallible Carrot function returning
`Result<T, E>` publishes `T` on success and exits with status 3 on failure;
invalid input, unknown operations, and transport failures exit with status 2.
The generated runner takes three arguments — the operation name, an absolute
request JSON path, and a new absolute response JSON path — and bound requests
and responses at 1 MiB.

Generated bindings use a local process, not the native ABI in the table
above. Keep the native adapters when you need in-process calls. See
[the annotation reference](https://github.com/RicardoMilos7/carrot/blob/main/docs/annotated-interop.md)
for the full contract and limits.

## Declare a registry dependency

A foreign dependency's key is the Carrot import name. Select the registry
in the table name. Use a short version string when the registry name and
Carrot name match, or an inline table to select a package and options.

```toml
[foreign.npm]
express = { version = "5.1.0", types = "@types/express@5.0.6" }
```

An unsupported optional trailing TypeScript parameter (for example a callback-bearing `options?` record) does not hide a callable shorter signature: the generated wrapper omits that argument entirely. Unsupported required arguments and ambiguous overloads still need an explicit adapter.

For throughput, native generated npm bindings also expose `npm_module()?`. Pass a list of up to 256 `javascript.Arguments` rows to its `call_many<T>("exportName", &rows, timeout)` method. One Node process awaits rows in input order, sharing module state for that batch. The returned list contains one typed success or error per input. The deadline and 1 MiB aggregate input/output limits apply to the entire batch. Ordinary calls still launch fresh workers and are never silently combined.

For npm packages without bundled types, Carrot can select a matching-major
`@types` package automatically. The example pins an exact types package.

`carrot fetch` prepares verified inputs and generated declarations without
running package code. Commit `carrot.foreign.lock` and use
`carrot build --locked --offline` once the cache is populated. The language
server reads the prepared cache for the selected target; it does not fetch
packages while you type. If the editor shows stale or missing bindings after
a manifest change, run `carrot fetch` again. For a web project, select
`wasm32-browser` in both the editor and CLI.

For a typed import without an application object, start with this npm package:

```toml
[foreign.npm]
escape_js = { package = "escape-string-regexp", version = "5.0.0" }
```

```carrot fragment
use escape_js

fn main() {
    println("{}", escape_js.escapeStringRegexp("café.+".to_string()).unwrap())
}
```

Completion and hover show the generated signature; go to definition opens the
verified TypeScript source when the upstream declaration is available. The same
manifest model works for [PyPI](https://github.com/RicardoMilos7/carrot/tree/main/packages/python),
[crates.io](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/axum),
and [Maven](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/ktor):
the table changes to `foreign.pypi`, `foreign.crates`, or `foreign.maven`. NuGet
uses `foreign.nuget` and an installed pinned .NET 8 SDK; SwiftPM uses `swift.packages` and its pinned Linux Swift SDK.
Some ecosystems need an installed runtime or a trusted native build.

Express servers run on **Node or Bun**, not in a browser. The
[Express example](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/express)
shows both directions: Carrot can create an app with
`express.application()`, register a typed route callback, and own the
listener. Or JavaScript can own routing and call Carrot's typed post
validator. In either case, Express's live JavaScript objects stay in the
runtime process; Carrot receives bounded request values, not the entire
middleware object graph. Browser-target npm packages need browser-compatible
modules and host APIs. For supported TypeScript classes, browser bindings
keep instances separate per Wasm module and expose typed methods and
explicit disposal.

## Add a SwiftPM library

On a native Linux host, install the exact pinned Swift SDK and bubblewrap (`bwrap`). A source package must expose a Swift library product without executable plugins, macros, binary targets or unsafe compiler flags. For a local package named `Fixture`:

```toml
[swift]
toolchain = "6.4.4"

[swift.packages]
fixture = { path = "fixture", version = "path", product = "Fixture" }
```

With the pin already in your manifest, the same dependency can be declared with:

```sh
carrot add fixture --foreign swiftpm --version path \
    --foreign-option 'path="fixture"' --foreign-option 'product="Fixture"'
```

A HTTPS Git project instead uses `url`, `package`, and an exact version or range. The add resolves and checks source snapshots, generates typed bindings from Swift symbol graphs, and publishes them for the editor. Commit `carrot.foreign.lock` and run `carrot run --locked --offline`. A copied native executable still requires its matching shim/runtime libraries. The Swift source and shim compile inside a restricted namespace without network access; library code runs only when the application calls it.

For example, if the selected module exports `public func add(a: Int32, b: Int32) -> Int32`, the generated Carrot facade exposes a typed `Result<i32, SwiftError>`:

```carrot fragment
use fixture
fn main() {
    println("{}", fixture.add(20, 22).unwrap())
}
```

Owned Swift classes and structs appear as opaque Carrot handles, constructors and method groups; strings, Data, arrays, optionals and simple enums cross the checked ABI. Unsupported generic, async, actor, tuple, closure and complex enum declarations are omitted rather than guessed. Linux native is the initial supported host. See the [complete verified Swift fixture](https://github.com/RicardoMilos7/carrot/tree/main/tests/swift/registry_fixture) and its [Carrot program](https://github.com/RicardoMilos7/carrot/blob/main/tests/swift/registry_fixture_program.ct) for a runnable example including transitive dependencies, owned values, arrays, errors and strings. The editor updates when verified metadata is published. A native driver LSP can generate missing bindings in the background from local or cached sources without blocking edits or executing library code. It refuses missing offline inputs rather than downloading them while typing.

## Call .NET libraries from NuGet

```sh
carrot add jsonnet --foreign nuget --package Newtonsoft.Json --version '[13.0.3]' --foreign-option 'classes=["Newtonsoft.Json.JsonConvert"]'
```

`add` resolves and pins the NuGet graph, checks archive hashes, and generates typed
bindings for the editor even before a build. On native desktop targets Carrot uses
a local exact .NET 8 SDK (default `8.0.428`; point `CARROT_DOTNET` to the installed
executable), and builds its own C# adapter when you build or run. It never imports
package MSBuild targets or analyzers. `carrot fetch --locked --offline` reconstructs
bindings from the verified cache. Static methods, record snapshots, enum values,
collections, nullable values and opaque class handles are supported where
representable. Open a generated module's `open_session` and pass the mutable session
to the generated typed calls. Explicitly dispose of object handles or close the
session. Unsupported async/generic/ref/out signatures are skipped with a diagnostic
note. Review third-party code before running it: the bridge is not a sandbox.
Run the [Newtonsoft.Json example](https://github.com/RicardoMilos7/carrot/tree/main/examples/nuget-jsonnet) to try actual generated overloads.
See the [C# package documentation](https://github.com/RicardoMilos7/carrot/tree/main/packages/csharp)
and [NuGet specification](https://github.com/RicardoMilos7/carrot/blob/main/spec/nuget-deps.md).

## Serve a Carrot-backed feed over HTTP

The [social-feed examples](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social)
put routing and JSON parsing in the HTTP framework and keep the post rules in
one annotated Carrot module. The app binds to loopback, keeps at most 128 posts
in memory, and rejects an empty or overlong UTF-8 body. It's a small local demo,
not a hosted service with authentication or a database.

Run the ASP.NET Core example with a local .NET 8 SDK and a built Carrot:

```sh
python3 examples/foreign-social/check.py csharp --carrot ./target/ci/carrot
```

The check generates the C# client, builds the Carrot runner and HTTP host,
then sends real requests to `GET /posts` and `POST /posts`. The Swift variant
uses Hummingbird and the same Carrot module; pass `swift` instead of `csharp`
with a compatible Swift toolchain. These two examples call **into Carrot**
through generated clients: they are separate examples from Carrot-to-library registry imports.

[The FastAPI example](https://github.com/RicardoMilos7/carrot/blob/main/examples/foreign-social/check_fastapi.py)
starts a real Uvicorn loopback server from the verified wheel graph and
calls the same generated Carrot policy. Installation does not change the
user's Python environment. FastAPI's ASGI app and route callbacks stay in
Python; this is separate from direct calls into typed wheel functions from
Carrot. For an owned Python object, see the
[packaging.Version example](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/packaging)
from PyPI. It constructs a live instance, reads typed properties, and
closes its session. Generated Python registry calls default to a 10-second
deadline. Set `CARROT_PYTHON_TIMEOUT_MS` (1 through 600000 milliseconds)
when the runtime needs a different budget, including cold interpreter
startup. A live instance can still override the timeout for its methods
using `set_timeout`.

[The Axum example](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/axum)
imports `num_cpus` directly from crates.io and links a small Rust facade for
Axum 0.8.6. Carrot owns post validation; Axum owns async routing and Tokio's
executor. This makes the boundary explicit instead of guessing bindings for
async/generic Rust types. Only build trusted crates: Cargo compilation can
run upstream build scripts and procedural macros. Explicitly instantiate
supported Rust generics when the Rust API requires them; Carrot does not
guess type arguments or run an async executor on your behalf.
See [the Rust interop specification](https://github.com/RicardoMilos7/carrot/blob/main/spec/rust-interop.md)
for the ownership and async rules.

[The Ktor CIO example](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/ktor)
uses locked Maven artifacts to compile a Kotlin host on JDK 21. The host
handles suspend-based HTTP routing and calls the generated Carrot policy.
Direct JVM imports can use statically typed values, including Kotlin data
classes and selected Java beans, or keep live objects in an explicitly owned
JVM session. Supported Kotlin suspend signatures run with a deadline; an
arbitrary callback or generic JVM type still needs an adapter.

On one Linux x86-64 test machine:

| Host | First Carrot runner build | Same-directory Carrot runner rebuild | Host build |
| --- | ---: | ---: | ---: |
| ASP.NET Core (.NET 8.0.419) | 12.10 s | 0.03 s | 3.24 s first build; 2.98 s repeat |
| Hummingbird 2.17.0 (Swift 6.4.4) | 12.33 s | 0.03 s | 6.92 s with dependencies already compiled |
| Express 5.1.0 (Node 24.24 / Bun 1.3.8) | 4.21 s | not measured | none for the JavaScript host |
| FastAPI 0.115.12 / Uvicorn 0.34.3 (CPython 3.12.16) | 7.73 s | not measured | none for the Python host |
| Axum 0.8.6 (Rust 1.100.0) | 27.89 s with verified archives cached | 2.24 s | included: rustdoc, shim compilation, and native link |
| Ktor CIO 3.3.3 (Kotlin 2.2.21, JDK 21) | 12.78 s | 0.03 s | 5.45 s |

These are observed debug wall times, not throughput comparisons. The Swift
first successful host build reused compiled framework dependencies, so it
is not a cold-build measurement. Initial SwiftPM dependency resolution took
48.31 s including network fetches; it is not included in the host build
time. Express package resolution and 82 verified archives took 22.35 s on
the first online run, and 0.58 s for offline replay. These are separate
from Carrot compilation. In a separate run, the FastAPI graph took 138.50 s
to resolve and stage with intermittent network access and one wheel already
cached; Uvicorn took 39.20 s from a fresh alias. The scripts report each
phase independently. Axum’s cached dependency-resolution step took 0.03 s. Ktor’s
Maven resolution and binding preparation took 1.93 s from a verified local mirror;
the timings exclude downloads used to populate that mirror.

## Know which side owns the boundary

A process-backed adapter starts trusted code with normal user permissions;
it is not a sandbox and does not share the other language's heap. A native
adapter runs in the caller's process. Only load or start code you trust, use
explicit paths, and don't pass untrusted input as a runtime or module path.

At a native boundary, agree on layout, pointer lifetime, and error mapping.
Borrow buffers only for the documented lifetime. If Carrot allocates a native
result, use the library's release function rather than freeing it in another
runtime. See [the C interop guide](/guide/c-bridge/) for those rules in detail.

## Pick a verified starting point

The examples have offline smoke runners for the following **Linux x86-64**
combinations. These are tested starting points, not a platform support matrix.

| Pair | What the local verification exercises |
| --- | --- |
| Python 3.12 and 3.13 | Calls in both directions, explicit local imports, deadlines and cleanup, and the same Limited API wheel on both versions. |
| Node 22, Node 24, and Bun 1.3 | Calls in both directions, rejected promises, deadlines, exact-size byte buffers, and native result ownership. |
| .NET 8 | Calls in both directions, deadlines and cleanup, error paths, and Carrot allocations released through explicit disposal or GC. |
| Swift 6.4 | Actual Swift-to-Carrot and Carrot-to-Swift calls, SwiftPM tests, invalid pointers at the native boundary, and repeated use of one loaded library. |
| Kotlin 2.2 on JDK 21 | Calls in both directions, deadlines, bounded binary files, JNI exception mapping, and concurrent calls racing close. |

For a process-backed call, use the package's timeout option if the foreign
code can block. A deadline is not a sandbox or permission boundary. For
Swift, the synchronous native call runs in the caller's address space;
use a trusted provider with a bounded lifetime. Generated-client round trips also passed on each listed Linux runtime. Native Windows and macOS
coverage is not established by the Linux tests, and XCFramework assembly
still needs Xcode verification.

### Embedded Lua rules

For trusted Lua scripts, open a `lua.State` then call `vm.enable_library(StandardLibrary.Math)?` before using `math.min`. The string, table, UTF-8 and coroutine libraries have separate opt-ins. This does not enable file I/O, OS commands, debug or module loading. Even a VM without libraries is not a CPU or memory sandbox.
