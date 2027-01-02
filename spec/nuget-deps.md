# NuGet dependencies

## NG1. Manifest and selection

`[foreign.nuget]` (and target-specific FD1 tables) declares the package ID, a nonfloating NuGet
version requirement, and the Carrot import alias. Use `[1.0.0]` for an exact release; `1.0.0` means
at least that version. IDs are case-insensitive. Options: `framework` (default `net8.0`, supported
managed frameworks compatible with .NET 8), `sdk` (exact .NET 8 SDK, default `8.0.428`), `feeds`
(ordered HTTPS v3 service index URIs or local flat/hierarchical directories, default nuget.org),
`exclusions` (package IDs), `classes` (fully qualified names to limit root metadata generation), and
`token-env` (an environment variable named `CARROT_NUGET_TOKEN` or a suffix of that name; send only
to the configured feed authority, never the artifact CDN). Credentials are never stored in locks.

```toml
[foreign.nuget]
jsonnet = { package = "Newtonsoft.Json", version = "[13.0.3]", classes = ["Newtonsoft.Json.JsonConvert"] }
```

The native desktop host is required; no managed adapter runs on browser/WASI/mobile or a different
cross-compilation target. The SDK comes from `CARROT_DOTNET` (an absolute installed dotnet executable)
or the installed host `PATH`; Carrot never installs a toolchain. Missing SDK/target/invalid declarations
are E0316 with the declaration's location. Existing C# P/Invoke exports are independent.

## NG2. Static graph and integrity

`carrot.foreign.lock` (FD2) records exact, normalized IDs/releases, canonical feed and package URLs,
the SHA-256 archive identity, NuGet SHA-512, selected reference/runtime framework and ordered assets,
and sorted transitive edges. Resolve each dependency group via the SDK's `NuGet.Frameworks` nearest
compatible framework; use `ref` if present (otherwise `lib`) and managed `lib` for execution. Pick
the lowest compatible nonfloating version across the accumulated constraints with bounded backtracking;
for the same release, the first declared feed wins. Excluded package IDs and dependencies explicitly
excluding both compile and runtime do not contribute an edge; PrivateAssets retain dependencies for execution but never make them root bindings. Reject impossible graphs,
roots without a supported managed library, native/RID-only runtime, unsafe ZIP members, duplicate
paths, incompatible framework, invalid SDK and hash mismatch, without updating the manifest or pins.
A cached graph may only use its exact pinned bytes. `--locked` refuses drift; `--offline` reads the
verified cache or a configured local feed. An advertised SHA-512 from a feed sidecar or catalog is
verified against the archive before reading metadata; both hashes are also persisted. A local mirror
without a sidecar is trusted as the initial source, then both hashes are pinned. The resolver does not
execute or stage package MSBuild targets/props, installers, analyzers, source generators, tools or
native runtime assets. It uses bounded package/entry counts, bounded archive/XML/JSON sizes, safe
relative asset paths and ordinary-file checks. No external package assembly is loaded to generate a
binding: PE metadata and XML are inspected statically.

## NG3. Bindings and runtime

Generated modules use the Carrot alias; CLR class and value names become Carrot type names, and
methods/properties use `snake_case` (`get_`/`set_` for properties). Overloads get deterministic numeric
suffixes; collisions and unsupported signatures are reported in `nuget-notes.txt` in the alias cache.
Supported: scalar CLR and string values, managed arrays and lists, string-key dictionaries, nullable
representable values, known-typed enum and serializable value snapshots, static method namespaces,
classes (constructors/instance methods/properties), and representable interface handles. CLR record
fields become Carrot data fields with `#[rename]` preserving their wire names. Enum symbolic names
are used on the wire. CLR method identity and exact signature are fixed in the generated adapter.
Do not guess generic, ref/out, dynamic, event/delegate, operator, async `Task`/`ValueTask`, or unsupported
external signatures: skip them with a stable note. Root metadata is the public API of the selected
assemblies, not an unrestricted reflection API. Read-only XML documentation is staged and used for
available definition locations. Static methods and classes are invoked using a `csharp.Session`;
opaque handles are bound to their creating session and must be released (`dispose`) or closed with
that session. `IDisposable`/`IAsyncDisposable` are disposed by the managed host. Session operations
have a bounded deadline, 1 MiB request/reply, bounded object table, private temporary mailbox, and
direct process launch with tree cleanup. Remote exceptions become typed `csharp.InteropError.Remote`
inside `Result`; transport violations/timeouts invalidate the session. A session is exclusively mutable;
parallel calls use independent sessions. The bridge executes the user's selected trusted library only
when requested at runtime; hashes are integrity, not a sandbox or security endorsement.

## NG4. Build and editor

```sh
carrot add jsonnet --foreign nuget --package Newtonsoft.Json --version '[13.0.3]'
carrot fetch --locked --offline
carrot remove jsonnet --foreign nuget
```

`add`, `fetch`, and `check` stage static bindings without executing the library. Carrot compiles
its own controlled adapter source through the pinned SDK `csc.dll` directly, with explicit SDK
reference assemblies and a generated runtime config; never MSBuild or restore. `build`, `run`, and
`test` produce the generated adapter automatically. Cache identity includes SDK, reference version,
resolved runtime byte digests, exact generated host source, target and build profile; the verified
host is reused. `--emit-deps` lists resolved inputs. An unchanged pinned cache never queries feeds.

The normal `carrot lsp` driver loads verified bindings, offers completion/hover/signature/definition,
and schedules static offline generation when a native NuGet declaration lacks a current binding.
The generation runs in a bounded background worker with progress; it never consults the network,
loads selected package code, or runs the application. Explicit `carrot add`/`fetch` authorizes online
resolution on cache miss. An unavailable SDK or cache, invalid metadata or lock causes a manifest
diagnostic; skipped declarations are informational notes, not fatal failures. The index is reloaded
on manifest/lock changes and after successful preparation. Immutable consumer package source locks
are never rewritten by the editor.
