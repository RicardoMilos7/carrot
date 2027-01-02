# Foreign registry dependencies

A Carrot package can declare libraries published to npm, PyPI, crates.io, a Maven repository, NuGet, or SwiftPM source packages. The compiler
prepares a generated Carrot module for each declaration, using the existing foreign-runtime bridges. These declarations
are not Carrot package dependencies: they do not behave like `[dependencies]`, and the ordinary Carrot lock and
feature selection remain independent. The ordinary lock records bundled Carrot runtime adapters and their
transitive packages for all supported targets, regardless of which generated bindings exist on this machine.

## FD1. Declaration and target

In `carrot.toml`, use `[foreign.npm]`, `[foreign.pypi]`, `[foreign.crates]`, `[foreign.maven]`, `[foreign.nuget]`,
`[swift.packages]` (SwiftPM), or the target-specific forms `[target.<platform>.foreign.<registry>]` where `<platform>` is `windows`, `linux`, `macos`,
`wasi`, `browser`, `android`, `ios`, or `unix` (PKG27).
The key is the Carrot module name. The short form uses that name as the registry package name. The inline form gives
the external `package` name, a `version` requirement, and registry-specific options.

```toml
[foreign.npm]
express = "^5.0.0"

[foreign.pypi]
fastapi = { version = "0.116.1", python = "3.12.16" }

[rust]
toolchain = "1.100.0"

[foreign.crates]
itoa = { version = "^1.0", default-features = false }

[foreign.maven]
ktor = { package = "io.ktor:ktor-server-core-jvm", version = "3.2.3" }
```

These declarations illustrate the manifest format, not a promise that every API of the named library is representable.
An alias must be a Carrot identifier and must not collide with another package dependency, a local module, the
prelude, or a reserved module name. Registry names follow the respective registry spelling; for example, use
`formatting = { package = "@scope/formatting", version = "^1" }` for a scoped npm package. The alias, not a spelling
derived from the distribution name, is passed to `use`. Legacy path-only `[rust.crates]` still works as before.

| Registry | Eligibility | Additional options |
|---|---|---|
| npm | Native Node.js or Bun; browser WebAssembly | `registry`, `types`, `export` |
| PyPI | Native CPython | Required exact `python` version; optional `index`, `module`, `interpreter`, `extras`, `exclusions`, `stubs`, `wheel_tags` |
| crates.io | Native Rust shims; same target as installed host toolchain | `registry`, `features`, `default-features`; exact `[rust] toolchain` |
| Maven | Native JVM | `repository`, `classifier`, `variant`, `exclusions`, `classes`, `jdk` |
| SwiftPM | Confined native Linux host, exact Swift SDK and bubblewrap | `url` or `path`, `product`, `module`; exact `[swift] toolchain` |
| NuGet | Native desktop host, .NET 8 | `feeds`, `framework`, `sdk`, `classes`, `exclusions`, `token-env` (NG1–NG4, [NuGet dependencies](nuget-deps.md)) |

WASI has no foreign runtime bridge. Browser WebAssembly only admits browser-compatible npm packages. A native npm
package can use the native JavaScript bridge, but it does not thereby become browser compatible. Unsupported declarations
are errors at their manifest site (E0316), not silently ignored.

## FD2. Pinning, integrity, and cache

Resolve each alias's graph for the exact target. Write a deterministic, versioned `carrot.foreign.lock` next to
`carrot.toml`. Check it into version control. The lockfile records the target triple, registry kind, alias, digest of
the semantic declaration, and each graph node's identity, exact release, canonical artifact source, SHA-256 digest,
and sorted dependency edges. Node identities may include installation slots or artifact kinds, not only project names.
The declaration digest includes registry options but excludes line numbers and comments. A matching pin must be used;
a different graph or artifact checksum is an error even without `--locked`. Changing a requirement/option retires
the old pin. Different targets have independent pins. Resolving a new target does not invalidate an unchanged target
when its declaration and pin are unchanged.

`--locked` requires existing matching pins and never rewrites either lockfile. A normal fetch writes or updates
the separate ordinary `carrot.lock` if its potential Carrot package graph requires it. `--offline` uses compatible sources
already in the local cache or configured local mirrors; cache misses are errors, never opportunities to fetch remotely.
The cache is under `target/carrot/foreign/v1/` in each declaring project, independent of the object output directory.
Its generated artifacts are not package sources and are not shipped in `carrot package`. A package's foreign lockfile
is shipped even with an explicit include list. Generated module/index paths and their format are implementation details,
not a public API.

Carrot packages resolved from immutable Git or official sources (and the nested packages they depend on)
must ship a foreign lock that already pins the requested target. A consumer's build can populate the derivative
cache but never edits these source files to add pins. The package maintainer should run `carrot fetch` for each
supported target in the source checkout and commit `carrot.foreign.lock`. Nested generated foreign caches are not
included in a checkout's source checksum; committed foreign pins remain part of that checksum.

The lock identifies bytes to reuse; it does not certify third-party code as secure. Verify downloaded artifacts before
use and reject unsafe archive paths, unexpected artifact types, invalid checksums, and oversized inputs. Do not repair
a wrong checksum by changing the pin.

## FD3. Commands and edits

```sh
carrot fetch
carrot fetch --target wasm32-browser
carrot fetch --locked --offline
carrot add express --foreign npm --version '^5.0.0'
carrot add fastapi --foreign pypi --version 0.116.1 --foreign-option 'python="3.12.16"'
# After pinning [rust] toolchain in carrot.toml:
carrot add tnoodle --foreign crates --package tnoodle-rs --version "=0.1.1"
carrot add jsonnet --foreign nuget --package Newtonsoft.Json --version '[13.0.3]'
carrot remove express --foreign npm
```

`carrot fetch [<dir>]` prepares the declared target and editor bindings without a package build. Without `--target`,
it prepares the host target. From a workspace root it prepares all members; from a member it only prepares that
member unless `--workspace` is set. Both root forms preflight all selected members and the workspace's ordinary
dependency graph before publishing lock changes. A failed member does not commit another member's changes. Large
workspaces can fetch individual members to stay within the transaction size limit. `carrot check` can prepare bindings as part of normal compilation without executing
foreign code. `build`, `run`, and `test` prepare bindings and link or stage the relevant runtime components.
The declared artifacts and generated adapters are compilation dependencies. Changes have to invalidate subsequent builds.

The foreign edit form is `carrot add <alias> --foreign <registry> --version <requirement>` with optional
`--package <coordinate>`, repeated `--foreign-option <key=TOML-value>`, `--target <platform|triple>`, `--offline`,
and `--manifest-path <path>`. A platform key (`windows`, `linux`, `macos`, `wasi`, `browser`, `android`, `ios`, or `unix`) declares into
`[target.<platform>.foreign.<registry>]` (inactive platforms are validated without fetching on non-matching hosts); a
build target triple prepares bindings for that target, and both forms may be given together. For registry crates,
`--features` and `--no-default-features` are conveniences. An explicit add of an active Rust registry
crate for the native host generates that selected alias's bindings using the verified Cargo graph and the pinned
toolchain before publishing the edit. The command does not compile or run the Carrot application, compile the
generated native static shim, or execute the build scripts or macros of unrelated deferred aliases. Editor, fetch,
and removal operations stay passive. A Rust documentation or
binding generation failure preserves the previous manifest, both lockfiles and published editor index. A successful
native add provides completion, signature help, hover and available upstream definitions immediately.
`carrot remove <alias> --foreign <registry> [--target <platform|triple>]` removes the declaration (from `[foreign.<registry>]`
or `[target.<platform>.foreign.<registry>]`) and its pins. Edits preserve surrounding
comments and line endings, validate the proposed manifest in memory, and write neither manifest nor lock when
validation, foreign or ordinary package resolution, or artifact integrity checking fails. Cache verification and staging are permitted before an
edit succeeds.

## FD4. Generation and editor behavior

Generate only types and call shapes the selected bridge can represent. Unsupported signatures receive stable notes;
a skipped declaration must not generate a guessed wrapper. Existing explicit interop/export, C ABI, and package
APIs continue to work. A generated module is part of the owning package, not automatically a public re-export.

The CLI publishes a target-specific binding index after preparation. The standalone editor loads verified module bytes and
optional declaration coordinates from that index. The driver-provided offline worker may prepare missing native SwiftPM or NuGet
bindings from cached or local sources without blocking editor requests, but never downloads a package while typing or links a shim (FD7, NG4). A stale, missing, or
corrupt index keeps the workspace available, reports the affected declaration and preparation command, and provides
syntax services and completions for unaffected sources. Prepare new dependencies with `carrot fetch` (or build)
and review `carrot.foreign.lock`. A cold Rust registry fetch resolves and verifies archives without executing Cargo.
An explicit native Rust add generates the selected bindings as part of the edit, while a trusted native build
prepares missing bindings for dependencies already declared in the manifest.

## FD5. Trust and runtime

The compiler's metadata tooling is separate from application execution. Resolution, binding metadata generation, and
editor loading do not run npm, Maven, Gradle or Python package installation/build scripts, import JavaScript or Python
library code, initialize JVM library classes, or invoke Cargo for registry resolution. Only verified wheels are
accepted in the initial PyPI bridge, not source distributions. SwiftPM uses an exact toolchain restricted to controlled
manifest evaluation and symbol graph generation (FD7). Local runtime and toolchain dependencies remain
explicit; the compiler does not install or upgrade them.

An explicit native Rust registry add uses Cargo/rustdoc to prepare the selected crate's binding; a native Rust
configured build compiles the C-ABI shim. Cargo can execute dependency build scripts and proc macros during both
operations. The native add is trusted only for its selected crate and its Cargo dependency graph, not unrelated
Rust declarations. The entry project's explicit configuration authorizes its own compilation. To compile registry Rust
crates of a Carrot dependency, the entry project's `[build] allow` must name that dependency (E0260). Fetching, checking, or adding/removing a manifest dependency never grants that permission to another Carrot package. The native shim links only for the supported host
target. See [Rust interop](rust-interop.md) for what the C ABI can represent.

At runtime, a foreign library runs with the selected host's permissions. Registry integrity, process boundaries,
and typed marshalling are not a sandbox. Keep runtime-facing code and dependencies trusted.
Generated CPython wheel functions and live sessions use a 10-second default deadline; the process environment
may set `CARROT_PYTHON_TIMEOUT_MS` to an integer from 1 through 600000 milliseconds. Invalid values fail
before launching a worker. Explicit call or live-method timeout values take precedence. A timed-out worker
is terminated and reaped, and a timed-out live session cannot be reused or replayed.

## FD6. Failures

Report unsupported targets, incompatible selector/types, unavailable releases or matching artifacts, offline cache
misses, lock drift, and invalid or unsupported generated bindings before running application code (E0316). Native
Rust build grants remain E0260. Manifest syntax errors retain the ordinary manifest's file and line diagnostics.


### Native npm and PyPI distribution bundles

With an explicit host executable, `carrot build --bundle-foreign --locked -o <binary>` emits verified npm and PyPI runtime assets under `carrot.foreign/` next to that binary. `--offline` additionally requires cached, already pinned artifacts. The provider materializes only its known archive files and compiler-generated adapters; conflicting files in the destination fail closed. A generated runtime resolves asset keys from the actual executable path, never from the working directory or a fallback registry. Shipping compatible external runtimes, the executable and its intact resource directory is the distributor's responsibility. This mode does not change ordinary local builds or browser/WASI output.


## FD7. SwiftPM source packages

An explicit native SwiftPM add statically generates the selected package's typed module from Swift symbol graphs, not by executing its library. The source graph is resolved by Carrot and every source tree and sandboxed manifest result is pinned in `carrot.foreign.lock`. SwiftPM receives only a reconstructed graph of local pinned source directories, never a package installer or original executable manifest outside the sandbox. Fetch/check preserve the CLI's no-library-execution policy; the native add, build, or offline background editor worker publishes the module. The standalone LSP still reads the verified index without spawning tools.

```toml
[swift]
toolchain = "6.4.4"

[swift.packages]
fixture = { path = "fixture", version = "path", product = "Fixture" }
```

Or create the same declaration after pinning the toolchain:

```sh
carrot add fixture --foreign swiftpm --version path --foreign-option 'path="fixture"'
# External URL and identity are explicit; the resolver pins the selected tag and commit.
carrot add math --foreign swiftpm --package math --version '=1.0.0' --foreign-option 'url="https://example.org/math.git"'
carrot run --locked --offline
```

Install the exact trusted Swift release and `bwrap` separately. Set `CARROT_SWIFT` to the absolute `swift` executable if it is not on PATH. The toolchain must match the declared patch version. HTTPS Git dependencies may use a configured local Git mirror; for example, `.carrot/config.toml` can specify `[source."https://example.org/math.git"]` with `replace-with = "math-mirror"`, then `[source.math-mirror]` with `git = "vendor/math"`. Root paths must stay inside the project; nested path packages must stay inside their source snapshot. Git source refs may be exact versions, `from:1.0.0`, `1.0.0..<2.0.0`, `branch:<name>`, or `revision:<40-hex>`; local paths use `path`. Every read uses the matching lock; drift or cache tampering fails before running Carrot code. Changing source requirements requires a new declaration pin; for intentional local path source edits, remove and re-add the dependency so the new bytes are explicitly pinned.

Executable/plugin/macro/binary targets, unsafe build flags, mixed C headers, and unsupported package settings are refused. The original manifest runs under a private namespace with a read-only source tree, bounded time and output, no user home, no credentials, and network syscalls denied. Native builds also run confined. Library products with more than one target require an explicit `module`; multiple products require `product`. Dynamic bridge libraries are cached by target/profile/graph/toolchain and linked by absolute path; rebuilding a copied executable requires its matching build cache and runtime SDK. Distribution bundles are not implemented for SwiftPM.

Supported symbol shapes are scalar values, UTF-8 strings, bounded arrays, Data, optionals, simple enums, global and static functions, constructors, properties, and owned opaque class/struct handles. Methods return `Result<T, SwiftError>`; throws become a typed error carrying Swift's description. The bridge owns and releases handles once through Carrot's `Drop`; mutating struct methods update the retained value. Complex enum payloads, unbound generics, asynchronous methods, protocols, actors, closures, tuples and unsupported types are skipped with notes. The JSON/C bridge is bounded to 1 MiB per call, and 65,536 retained handles. Native library calls still run as trusted application code at runtime. Generated Carrot functions and parameter names use snake_case; Swift type names and simple enum cases remain typed. Other Carrot dependencies require the existing `[build] allow` grant before native Swift compilation.

This implementation targets native Linux; Darwin and Windows need their own verified manifest-build confinement and native-link support. The standalone editor reads and reloads the verified index. The native driver LSP uses one bounded, nonblocking worker for local/cached Swift sources; requests and unsaved buffers remain available during generation. It reports cache/toolchain/manifest errors rather than fetching remotely.
