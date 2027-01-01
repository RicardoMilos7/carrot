# Libraries: the `[lib]` table, static and shared artifacts

A package with a root module (`src/<package>.ct` or `src/lib.ct`) and no program is a library. The `[lib]` table of
`carrot.toml` says what a build of it writes: the compiled Carrot library, a `.ctlib` file (the default), or a static
archive or a shared library (issue #1000), for callers written in C or any language with a C ABI. This page is the rule set, with a rule ID for each
point and the tests that cover it (`carrot_test_driver check_library`, fixtures in `tests/library/`).

The pieces: the manifest table is read by the package loader (`crates/carrot_query/src/package.rs`, which keeps the
raw entries); the driver validates it and reports E0265 (`crates/carrot_driver/src/library.rs`); the artifact is
linked in the driver (`link_library` and `link` in `crates/carrot_driver/src/main.rs`); the codegen has a library mode
(`carrot_codegen::Options::library`, `crates/carrot_codegen/src/runtime.rs` and `emit/function.rs`). A library is a
package, so the dependency rules (PKG25-PKG34) apply to it unchanged.

## The decisions

- **Kinds.** `source` (the default) writes the package's `.ctlib`. `static` and `shared` write a C library. There is no `root` key (the
  library's root module is the one `use <package>` reaches, as today), and no per-profile `[lib]`.
- **Carrot callers compile the source.** A Carrot package that depends on a library (PKG25) compiles the library's
  source, once, through the library cache (`spec/ctlib.md`, CL11-CL14); a build of the library fills the same cache.
  The static and shared artifacts are for callers that link a C ABI. A manifest cannot name a `.ctlib` as a dependency.
- **A library has no `main`.** A static or shared library with `src/main.ct` is an error, so the artifact is never
  ambiguous between a program and a library.
- **The C surface is the `c fn` items.** A library exports the `c fn` items that have a body and are
  not `priv`, under their plain names, with the C ABI. The same set goes in the C header (BG10). A `priv c fn`
  has no C symbol in any build, which is a change for executables too: `priv` hides the function from C as well as
  from other packages, as the header rule already did.

## The `[lib]` table

**LB1. The table.** `[lib]` has two keys: `kind` and `c-header`.

```toml
[lib]
kind = "shared"             # "source" (the default), "static", or "shared"
c-header = "include/app.h"  # optional: the C header of the exports, relative to the package
```

`kind` is a string, one of `source`, `static`, and `shared`. `c-header` is a string that is a relative path with no
`..` and no leading `/`. Any other key, a `kind` that is not one of the three, a value of the wrong type, and a
`c-header` on a `source` library are E0265 at the line of the entry, and the build stops before anything is written.
A `c-header` on a `source` library is refused because its artifact has no C surface. A package with no `[lib]`
table is a `source` library with no header.

**LB2. `source`.** `carrot build` of a `source` library writes `NAME.ctlib` (`spec/ctlib.md`) to the current directory,
or to the path `-o` names. A `source` library is a package with a root module, no binary target, and no other `kind`;
the official packages are such packages, and so is `std`, which has no root module. The build:

1. checks the package once, as a dependency of an empty program that takes all of it, and stops at an error of its
   code, wherever in the package it is and whether or not anything uses it. The checked state stays in the library
   cache (CL12). Its tests are not checked, as a build of a program does not check the program's: `carrot check` and
   `carrot test` do. A helper that only tests call may use the assertions of a test (`assert(...)?`);
2. compiles it into its code archive, also in the library cache (CL14), where the programs that use the package find
   both;
3. writes the `.ctlib`: the stored one, with the checked state, or one without that state when none was stored (the
   cache is off, or a package before it in the chain does not check as a library). The state is what the package adds to
   the libraries before it, which it names (CL12), so only a compiler that has those can read it.

When no archive of its code could be kept, a note says so and the build succeeds: each program compiles what it uses of
the package. `carrot build --tests` writes the program of its tests instead, as for any package. `carrot run` fails with
"has no entry point"; `carrot check` checks it, its tests included (`spec/check.md`, CK5), and `carrot test` runs them.
A package with neither a program nor a root module still fails to build with "has no entry point".

**LB3. Static and shared libraries.** A standalone Carrot source can also be archived with
`carrot build --lib bridge.ct -o libbridge.a`. It keeps the script's original source-relative embeds and path
dependencies and exports its C ABI definitions without requiring or emitting a process entry point. Use
`carrot check --lib bridge.ct` to check such a source without linking or archiving.

For packages, `kind = "static"` or `"shared"` makes `carrot build` (and `carrot build -p` and a
workspace build, LB10) write the artifact. Such a package's artifact checks production declarations and dependencies without requiring a `main` or
declaring its test blocks (including host-only tests on a different target). `carrot check` and `carrot test` accept
it and check its tests; `carrot test` runs them. `carrot check --lib --no-tests` checks the same production surface
without generating the artifact. Native static/shared artifact kinds remain unavailable on WebAssembly;
portable Carrot source libraries use LB2 instead. `carrot run` refuses it with "has no entry point", since a library has nothing to run. A build writes the
artifact into `target/carrot/<profile>/bin/`, where a program's executable is cached, and copies it to where the
executable would go: the current directory for a single package, or the path `-o` names. Its file name is the package
name `NAME`:

| Kind | Windows (MSVC) | macOS | Linux and other Unix |
| --- | --- | --- | --- |
| `static` | `NAME.lib` | `libNAME.a` | `libNAME.a` |
| `shared` | `NAME.dll`, with the import library `NAME.lib` beside it | `libNAME.dylib` | `libNAME.so` |

A static or shared library with `src/main.ct` is E0265, reported at the `[lib]` table's `kind` line.

**LB4. The root module.** A static or shared library needs no `main`. Its root module is the one `use <package>`
reaches, as today. A library whose root has no `c fn` still builds: its artifact has no exports, and a header
(LB8) declares nothing and warns.

**LB5. Exports.** Every `c fn` with a body that is not `priv`, in any module of the package, is exported
under its plain name with the C ABI. Every other function is local to the artifact: a static library's and a shared
library's local symbols do not collide with another library's, and a shared library exports nothing else. The
program's static initializer (LB6) is local too. A `priv c fn` has no symbol (LB5 is the rule for every build;
`tests/bindgen/export` already left it out of the header). The task runtime's context switch is module assembly that
names two symbols globally, `carrot_rt_ctx_asm_switch` and `carrot_rt_ctx_boot`, so a library's `carrot_rt_ctx_*` globals
are the only non-export global symbols allowed.

**LB6. Initialization and the host process.** A library's static initializer (`spec/globals.md`, GL1) runs when the
artifact is loaded, before any exported function runs: a static library's initializer is a global constructor of its
object, and a shared library's runs when the loader maps it (`.init_array` on Unix, the CRT initializer section on
Windows). The standard output buffer is flushed at process exit. On Apple targets libraries instead write
directly to standard output so there is no output exit hook to retain after unload. Shared libraries and their
precompiled dependency archives use the plain allocator, never an executable's thread-local block cache and its
thread/process callbacks. They can be closed without retaining that allocator state. Static atomic cells reside in the image and are
reclaimed with it (GL5). `env.args()` of a library
returns no arguments, since the process's arguments belong to the host. A library installs no signal handler, so a
stack overflow or fault in it is the host's, and a panic ends the host process as a panic ends a program. Test
blocks, benches, and fuzz targets are not part of a library artifact (they are not roots of its code).

**LB7. Linking.** A static library is an archive: `ar rcs` on Unix and `lib /OUT:` on MSVC, of the program's objects.
An archive records no system libraries, so a C program that links it names the runtime's libraries itself: `-lm` on
Unix, and on Windows the libraries the program's own link names (`kernel32.lib`, `ws2_32.lib`, `shell32.lib`, and the C runtime). A
shared library is linked the way a program is linked (`cc -shared` on Unix and macOS, `cl /LD` with MSVC), with the
package's `[link]` libraries (PKG34) recorded as its dependencies, so a loader finds them. The Windows exports are
marked `dllexport`. `--link-lib` names libraries for a library's link as for a program's.

**LB8. The C header.** `c-header = "<path>"` makes `carrot build` also write the C header of the library's exports,
exactly as `carrot bindgen --export` writes it (`spec/bindgen.md`, BG10 and BG11): the same prototypes, structs, and
constants, the same E0263 for a signature C cannot spell, and a guard named from the file's stem. The header is
written when the library is built, after the artifact; a header that fails leaves the artifact in place and fails the
build. A header with no exports is written and a warning says so, as `--export` does.

**LB9. Options.** The `[lib]` table is the same in every profile (`spec/profiles.md`). `--release`, `-g`, `--strip`,
`-o`, `--emit`, and `-v` apply to a library as to a program. On macOS a `-g` shared library writes its `.dSYM`
beside the output, named `<output>.dSYM` with its DWARF file named after the output, even though the link runs in
`target/carrot/<profile>/bin/` before the library is copied to `-o`. `--lto`, `--pgo-generate`, `--pgo-use`, and
`--sanitize` do not: a library build with one of them is a usage error (exit status 2) that names the option. `--emit` and
`--emit-ir` do not apply to a `source` library either, and `-g` or per-package flags leave out its code archive (CL14).

**LB10. Workspaces.** `carrot build` of a workspace builds every selected member that has a program or is a library of any
kind. A member that is neither is skipped with a note, and `-p <name>` of one is an error. With an option that names one
file (`-o`, `--emit-ir`, `--emit-deps`), a `source` library is skipped with the note unless `-p` names it or it is the only member selected. A workspace build writes each member's artifact under its own `target/`.

**LB11. What a library does not change.** `[lib]` is not part of the dependency graph: `carrot.lock` does not record
it, and `--locked` does not check it (PKG8). A library's artifact is not stored in the target cache (`spec/target.md`):
each `carrot build` writes it again. A shared library can reuse dependency archives (CL14) and its own
codegen unit objects (TG11). Debug information still requires lowering dependencies with the library. Two builds of one library at a time take turns writing and copying it, by a lock on
`target/carrot/<profile>/bin/.<name>.lock`, so each copies a whole file. The table of a dependency is ignored: a package's build reads only the `[lib]` of
the package it builds.

## Diagnostics

E0265 is an invalid library configuration: a `[lib]` key or `kind` that is not known, a value of the wrong type, a
`c-header` that is not a relative path, a `c-header` on a `source` library, or a static or shared library with a
`src/main.ct`. The message names the key or file and gives the fix. A link failure is the linker's error, as an
executable's is, with the tool's output.

## Tests

`carrot_test_driver check_library` builds the fixtures in `tests/library/` with the driver and checks, for each rule:

- LB1-LB4: a `source` library builds its `.ctlib`, and `run` refuses it (LB2); a static and a shared library build
  (LB3, with the file names of the table, checked on the host's platform); each invalid `[lib]` entry, a `main` next to a
  library kind, and a `c-header` on a `source` library are E0265 with the line number (LB1, LB4).
- LB5: the exports are the non-`priv` `c fn` items (`nm` reports them on Unix and macOS; the priv function is
  absent), and a C program that calls an exported function links and runs.
- LB6: a C program reads a static atomic through an export and checks the output of another export.
  The shared library IR shows the atomic cell moved into image storage and the original allocation freed.
  On macOS the initializer registers no exit hook. The runtime unit test checks direct writes for Apple targets.
- LB7: the C program links the static library with `-lm` and the shared library by its name, and runs with the shared
  library found through `LD_LIBRARY_PATH`.
- LB8: the `c-header` file matches `carrot bindgen --export`'s output for the same package, and the C program compiles
  against it.
- LB9: `--lto` and `--sanitize` on a library exit with status 2.
- LB10: a workspace build writes the artifacts of its library members the `.ctlib` of the `source` member included.
- LB11: `--locked` accepts a changed `[lib]` table.

`crates/carrot_driver/tests/shared_library.rs` covers LB11's turns: several builds of one shared library at once all
succeed and write it.

`crates/carrot_driver/tests/source_library.rs` covers LB2: an error in a private function stops the build, a program
reuses the archive the build made, the file without the cache, and a copy of `std`.

The `nm` checks run on Unix and macOS. The C-program checks run on Linux only, where they were verified; on macOS and
Windows they are skipped, because the macOS and MSVC links are not run in the checker's CI job yet. The Rust side is `crates/carrot_query/src/package.rs`'s unit tests for the parse (`lib_*`) and
`crates/carrot_driver/src/library.rs`'s unit tests for the validation and the file names.

## Not yet

- A `root` key; a per-profile `[lib]`; and `--lto` and the sanitizers for a library.
- Carrot programs that depend on a built `.ctlib` or C artifact instead of the package's source.
- Two multi-unit static libraries (`CARROT_CODEGEN_UNITS`, or a program large enough to be split) linked into one
  program may both define the split's hidden helper symbols, since they are named by the unit split, not by the
  package. A single-unit library has no such symbols.
- A library's runtime is not initialized with the host's arguments, stack guard, or signal handlers (LB6).
- The Windows and macOS artifact paths (`lib.exe`, `/LD`, `dllexport`, `-shared` on macOS) are not yet exercised by the
  checker's CI job.
