---
title: Use foreign packages
description: Declare a foreign package, import its generated types, and reproduce the build offline.
---

Add an existing library to `carrot.toml`, run `carrot fetch`, and import it by the name you chose. You don't need a separate bindgen command for registry packages. Carrot generates a module for the part of the library it can map safely. Your editor uses that module for completion, hover, signatures, and navigating to available upstream declarations. For Rust, use `carrot add <alias> --foreign crates --version <req>` to generate bindings on the native host immediately; a manually edited or freshly checked-out Rust manifest needs a trusted native build after fetch.

If you're calling a local library instead, start with [language interop](/guide/language-interop/). For a C header or library, see [C interop](/guide/c-bridge/).

## First import: a typed npm function

Add this to a native Carrot package's manifest. `escape_js` is the import name in Carrot; `escape-string-regexp` is the published name on npm:

```toml
[foreign.npm]
escape_js = { package = "escape-string-regexp", version = "5.0.0" }
```

With Node available, run `carrot fetch` from the directory containing `carrot.toml`. Then use the generated function in `src/main.ct`:

```carrot fragment
use escape_js

fn main() {
    let literal = escape_js.escapeStringRegexp("café.+".to_string()).unwrap()
    assert_eq(literal, "café\\.\\+".to_string())
}
```

Run it with `carrot run --locked --offline`. If the key and published package name match, the short form works too: for example, `express = "5.1.0"` beneath `[foreign.npm]`. Keep an explicit alias for names that aren't Carrot identifiers, including scoped npm names and Maven coordinates. Add a `types = "@types/express@5.0.6"` override when you need an exact declaration release. Otherwise Carrot can select matching-major DefinitelyTyped declarations when the npm package has none of its own.

**Choose the right JavaScript target.** Node and Bun can host native npm calls. A web app selects `wasm32-browser` in the CLI and the editor; it needs browser-compatible modules, not a Node HTTP server. The browser bridge checks values and uses per-instance handles for supported classes. Dispose of live objects when finished. Browser promises complete cooperatively. See [the Express example](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/express) for the native path in both directions. WASI cannot host any of these registry bridges.

## One manifest model, several runtimes

| Registry table | Toolchain and useful starting point |
| --- | --- |
| `[foreign.npm]` | Node prepares declarations. Native code calls Node or Bun; browser builds use the JavaScript loader. See [JavaScript interop](https://github.com/RicardoMilos7/carrot/tree/main/packages/javascript). |
| `[foreign.pypi]` | Pin a CPython version and choose the import module when it differs from the distribution. Carrot stages verified wheels privately; it doesn't install into system Python. Try [a real Python version object](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/packaging). |
| `[foreign.crates]` | Pin `[rust] toolchain`. Explicit `carrot add` generates native Rust bindings; a native build compiles the corresponding shim for selected features; there's no Rust shim for browser or WASI. See [the Rust walkthrough](/guide/rust-interop/). |
| `[foreign.maven]` | Supply Maven coordinates and select classes on an installed JDK. Verified Kotlin 2.2.21 tooling can retain Kotlin parameter names and nullability. See [the Ktor project](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/ktor). |
| `[swift.packages]` | Pin `[swift] toolchain`, install bubblewrap on Linux, and declare a SwiftPM library by verified Git URL or local path. Explicit add and offline editor generation expose typed native methods. See [SwiftPM imports](/guide/language-interop/#add-a-swiftpm-library). |
| `[foreign.nuget]` | Use a locally installed exact .NET 8 SDK (default 8.0.428). The native desktop bridge generates typed declarations from managed assembly metadata and runs a session host. See [Newtonsoft.Json](https://github.com/RicardoMilos7/carrot/tree/main/examples/nuget-jsonnet). |

In the PyPI example, the distribution is named `packaging`; the public `Version` class lives in `packaging.version`:

```toml
[foreign.pypi]
packaging = { version = "25.0", python = "3.12.16", module = "packaging.version" }
```

Set `CARROT_PYTHON` to the absolute path to the matching interpreter. `Version.open(...)` returns a live value tied to its Python session. Read the typed properties and call `close()` when you're done. By-value records and lists are copied; a live handle isn't a serializable record.

Rust registry bindings use statically known concrete types. The [Axum example](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/axum) calls a registry crate directly and uses a small Rust shim for the async HTTP framework. For JVM bindings, the [Ktor manifest](https://github.com/RicardoMilos7/carrot/blob/main/examples/foreign-social/ktor/carrot.toml) shows exact Maven coordinates, selected classes, and reviewed pins where strong checksums aren't published. Set `CARROT_JAVA_HOME` to the JDK root. Selected live JVM objects belong to an explicit session; supported Kotlin data classes and selected Java beans can instead cross by value.

For NuGet, an exact requirement is a bracketed version (an unbracketed version is a lower bound):

```toml
[foreign.nuget]
jsonnet = { package = "Newtonsoft.Json", version = "[13.0.3]", classes = ["Newtonsoft.Json.JsonConvert"] }
```

```sh
carrot add jsonnet --foreign nuget --package Newtonsoft.Json --version '[13.0.3]' --foreign-option 'classes=["Newtonsoft.Json.JsonConvert"]'
```

Set `CARROT_DOTNET` to the absolute installed .NET executable. The default framework is `net8.0`; Carrot selects compatible managed `ref`/`lib` assets and checks the NuGet SHA-512 plus archive SHA-256. A native `add` generates bindings before returning. The editor can prepare local or cached NuGet metadata in the background without starting a runtime or downloading packages. A missing remote package requires explicit `carrot fetch`. Generated methods take a mutable `Session`; records and collections cross by value, live objects stay in their session until disposal. Generic, ref/out and asynchronous Task/ValueTask signatures that cannot cross this bridge are skipped with notes. See [NG1–NG4](https://github.com/RicardoMilos7/carrot/blob/main/spec/nuget-deps.md) for all options and refusals.

## Fetch, commit, and replay

1. **Prepare the selected target.** Run `carrot fetch` for the host, or `carrot fetch --target wasm32-browser` for browser npm. At a workspace root, fetch prepares all members together. In a member directory it normally prepares just that member; use `--workspace` to include the others.
2. **Commit both lockfiles.** `carrot.lock` pins Carrot packages, including the bridge packages. `carrot.foreign.lock` pins each target's external graph, artifact hashes, and dependency edges. Commit both, not the generated files under `target/carrot/foreign/`. Each target needs its own foreign pins.
3. **Prime the cache, then run offline.** On a new machine with network access, use `carrot fetch --locked` from the checked-out project to download the pinned inputs. Then use `carrot build --locked --offline`. A locked offline build can't download a missing artifact. Use `--emit-deps build-inputs.txt` if another build tool needs the verified files and locks.
4. **Review changes to the manifest.** To update, change the requirement or options and fetch without `--locked`, then review the lock diff. For a CLI edit, `carrot add express --foreign npm --version 5.1.0` and `carrot remove express --foreign npm` preserve unrelated manifest content. Pass a platform key with `--target <platform>` (such as `--target linux` or `--target browser`) to declare into `[target.<platform>.foreign.<registry>]`, or a target triple (such as `--target wasm32-browser`) to prepare bindings for that build target. Failed validation doesn't publish the proposed edits.

If you distribute a Carrot library through Git or as an official package, prepare and commit pins for every target you support in the library checkout. Consumers can populate the cache; their builds don't modify that immutable checkout to add missing pins.

## Ship a native app that uses npm or PyPI

A normal development build points at its verified local build cache. To move a program and its pinned dependencies to another directory or machine with a compatible runtime, request a bundle:

```sh
carrot fetch --locked
carrot build --release --bundle-foreign --locked --offline -o dist/my-app
```

Copy **both** `dist/my-app` (on Windows, use `-o dist/my-app.exe`) **and** the sibling `dist/carrot.foreign/` directory, preserving the layout. Start the executable from any working directory. Generated calls locate their adapters, wheel import roots, and JS modules next to the executable, not in your checkout or the registry cache. When writing a custom bridge, use the generated `npm_runtime_entry_path()?` or `python_runtime_import_path()?` for an absolute path. Existing `Module.new(node, dep.npm_entry_path())` calls also understand the compiler's bundle keys.

The build verifies the pinned archive bytes and copies only files supplied by those archives and the compiler's adapters. Rebuilding validates an existing bundle and refuses modified or extra files. Build/staging does not import wheel modules or execute npm lifecycle scripts. Runtime package code executes normally when called; install the binary and its resources in a trusted directory. Missing resources are reported, not downloaded or recovered from the developer's checkout.

This bundles **dependencies, not runtimes**: provide the same compatible Node executable at its configured path (or pass the new absolute executable to an explicit JS host adapter). For Python provide the pinned CPython release at `CARROT_PYTHON` or at the interpreter path you configured. These are native **host** builds, not a way to move platform-specific wheels or executables to a different OS or architecture.

## Troubleshoot without guessing

| What you see | First thing to check |
| --- | --- |
| An import is missing in the editor | Run `carrot fetch` for the project's selected target. The editor uses verified local data; it neither downloads dependencies nor starts a host runtime. Explicit native Rust add generates bindings immediately; for an existing manifest, a trusted native build may still be needed. |
| A function or class is absent | Read the generator's skip note. Dynamic properties, some overloads, and callbacks or object graphs that don't fit a supported bridge won't acquire guessed types. Use the runtime package or write a small explicit adapter. |
| `E0316` points into `carrot.toml` | Read the alias and cause in the diagnostic. Common causes are an unsupported target, stale or absent pins, an unavailable runtime, and an incompatible or damaged archive. Don't remove checksum checks to get past it. |
| The code checks but doesn't run | Verify the actual runtime path and version. Static generation doesn't test the library's behavior or install a runtime. NuGet requires the exact pinned SDK and compatible desktop host. |
| Linux works but another platform doesn't | Fetch and test for the actual target; don't copy a Linux native cache to Windows or macOS and call it a port. Use the [release checklist](https://github.com/RicardoMilos7/carrot/blob/main/docs/foreign-dependency-release-checks.md) to separate unit tests, real runtime runs, and platform CI. |

Fetching verifies artifacts and reads declarations without running npm lifecycle scripts, Python build backends, Maven plugins, or NuGet/MSBuild package targets, analyzers or source generators. Running the library gives it the permissions of its host. An explicit native Rust add or trusted native build can run the pinned crate's build scripts or procedural macros. Checksums make the build reproducible; they don't make untrusted code safe.
