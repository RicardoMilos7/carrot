# JVM dependencies

**JVM1 — Manifest.** A native Carrot package names an import and one published Maven release:

```toml
[foreign.maven]
text = { package = "com.example:text-tools", version = "1.2.3", classes = ["com.example.TextToolsKt"] }
```

The version is exact; ranges, `LATEST`, `RELEASE`, and snapshots are refused.
Optional fields are `repository` (one HTTPS repository, or an explicit local
mirror), `classifier`, `exclusions` (an array of `group:artifact` pairs with
optional whole-segment wildcards), `variant` (one named published JVM runtime
variant), `classes` (fully qualified names from the root JAR), and `jdk`
(`"21"`, or an exact JDK 21 release). Maven Central is the default.
Set `CARROT_JAVA_HOME` to an installed full JDK; no toolchains are installed.
Browser Wasm, WASI, Android, and cross-host execution are not supported.

**JVM2 — Static resolution.** Carrot reads bounded POM XML and optional Gradle
module JSON as data, and does not invoke Maven or Gradle. It follows compile
and runtime dependencies, inherited properties and dependency-management
entries, and imported BOMs. Conflicts use Maven nearest-wins: the first version
at the shallowest dependency depth wins, with declaration order breaking ties.
Explicit root and edge exclusions apply along paths. Optional, test, provided,
and system dependencies are not added to the runtime classpath. Build plugins,
profiles, POM repository declarations and POM parent filesystem hints are not
executed or used to select repositories. Gradle variant selection is optional;
externally redirected variants and Gradle constraints are not implemented. For
multiplatform releases, use the actual published JVM coordinate.

**JVM3 — Integrity and offline.** The foreign lock records the source, exact
revision, SHA-256, and dependency edges for JARs and all used metadata. Initial
acquisition requires a SHA-256 source checksum, a verified module checksum for
its JAR, or an explicit reviewed `checksums = ["repository/path.ext=sha256"]`
entry in the declaration. Some older releases publish only weaker checksums:
either supply reviewed SHA-256 digests or use a vetted mirror. The resolver
never silently substitutes weaker checksums. `--offline --locked` rechecks
existing artifacts and does not use a network repository. A JAR with its own
manifest `Class-Path` is refused; dependency JARs are selected by the lock, not
discovered by Java at runtime. Checked data is stored by content hash.

**JVM4 — Binding subset.** `carrot fetch` prepares importable generated source
without executing application code. The generator uses the pinned JDK's
`javap`, not Java runtime reflection. Supported declarations are public
static methods and final static fields (including Kotlin top-level functions)
and public methods on Kotlin's JVM singleton `INSTANCE` layout. It supports
primitive values, `String`, single-dimensional arrays, nullable boxed
primitives, public enums, and flat public JVM records (including Kotlin
`@JvmRecord` data classes) and concrete `List<T>` and `Map<String, T>` values
with supported nested types. Raw lists/maps, maps with non-string or nullable
keys, unresolved generic parameters, and unbounded wildcards are not inferred.
`byte[]` maps to `List<u8>`; JVM signed scalar
`byte` maps to `i8`. Kotlin top-level methods omit the generated facade class
prefix. Select both the API class and referenced enum/record classes in
`classes` when you limit generation. Unbound declarations appear as stable
notes. With pinned Kotlin metadata, ordinary public Kotlin data classes
become by-value Carrot records when their primary constructor parameters have
matching public getters for supported types. List Java beans under
`beans = ["com.example.User"]` to opt into their by-value shape; a bean needs
a public no-argument constructor, no inherited state, and matching public
getters and setters for each exposed property. Read-only or mismatched bean
shapes are refused. Both forms copy values through the bridge rather than
retaining object identity. Arbitrary collection interfaces, extension
receivers, and ambiguous overloads remain unsupported. With pinned Kotlin
metadata, concrete suspend functions are callable as deadline-bound `Result<T>` operations;
the bridge supports immediate and resumed results, null values, `Unit`,
and remote failures. The library's Kotlin standard library must be on the
verified runtime classpath. Unsupported callbacks and flow values are not
translated into synchronous values. For opaque, session-owned objects, opt in
to explicit classes with `objects = ["com.example.Counter"]`; they must
also be selected by `classes` when you limit generation. A public concrete
class with a supported constructor gets a generated handle, typed member
calls, and explicit release. Kotlin/JVM getters and setters are ordinary
typed methods; direct Java fields can be read. To preserve Kotlin's
nullable reference and nested value types and stable parameter names, set
`CARROT_KOTLIN_HOME` to an official Kotlin **2.2.21** compiler distribution
(`KOTLIN_HOME` is the fallback). The scanner checks the expected SHA-256 for
both tooling JARs before running the metadata reader. It reads classfile
annotations as byte data; dependency JARs are never on the scanner classpath.
Without that toolchain the Java descriptor binding remains available, but
does not infer Kotlin nullability; boxed Java primitives remain optional. Use a small application-owned Kotlin facade for those
APIs; the [Ktor example](../examples/foreign-social/ktor/README.md) shows Ktor
hosting a Carrot export. This does not imply Kotlin's DSL can be generated.

**JVM5 — Adapter.** `carrot build`, `run` and `test` compile a generated
Java adapter JAR with processor discovery disabled. Real library code runs
only when a caller invokes a bound operation. Calls use `kotlin.Module` and
the existing one-request-per-process transport, with private request and
response files, at most 1 MiB per file, and a ten-second child deadline. Calls
return `Result<T>`. Java checked and runtime exceptions are represented by
`JvmCallError.Exception` with the JVM exception class and a bounded message.
Unexpected process or JVM failures retain the transport error. This execution is not a sandbox.
Only use JVM libraries and toolchains you trust. Warm calls still include a
JVM startup; for interactive callbacks or high request rates, keep the HTTP
server or other stateful runtime as the host and use generated Carrot exports.


**JVM6 — Managed sessions.** Use the generated `open_session(time_limit)`
for a selected Maven dependency. Its JVM process accepts one request at
a time via a private atomic mailbox. A handle belongs to the adapter and
session that created it; wrong-session and released handles are refused.
Each session allows up to 256 live handles with monotonically assigned IDs.
Explicit handle close invalidates it and calls `AutoCloseable.close()` if
implemented. Explicit session close releases remaining handles in reverse
order and waits for the JVM; timeout, protocol failure or dropping an
unclosed session terminates its process group or job instead. Do not rely on
callbacks after forced termination. This transport isolates process lifetime,
not filesystem, network or other privileges.
