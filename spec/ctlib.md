# `.ctlib`: compiled Carrot libraries

A `.ctlib` file is one Carrot package in a form the compiler reads without parsing its text first: the package's
identity, its modules, an index of the names it declares, and the hashes a build uses to decide what a change to it
invalidates. This file is the format and its guarantees, with a rule ID for each point and the tests that cover it.
It is the foundation of the compiler-performance plan (issues #1481, #1484, #1489, #1490, #1491, #1492).

The crate is `crates/carrot_ctlib`. It depends on `carrot_diag`, `carrot_syntax`, and `carrot_sha256`, and on nothing
in the checker, so a build script, the query library, and a tool can all read and write libraries.

A library holds everything a program that uses the package needs: its sources, their syntax trees and index, the
checked state the package leaves (typed declarations, bodies, constants, and tables), what it was built from, and the
native libraries it links. Its compiled code is in a static archive beside it. The compiler makes both the first time a
program uses the package (CL12, CL14), and a release comes with those of `std` and the official packages (CL17). A program then reads only the
parts it uses, checks only its own code, and links the rest, as a Rust program does with its `rlib`s.

```
std.ctlib (in the compiler)      std's sources and syntax trees
<cache>/std/libraries/
  <package>-<key>.ctlib          a checked package
  <package>-<key>-<hash>.a       its compiled code (`.lib` on Windows)
  <package>-<key>.code           what that archive defines and needs
```

## The container

**CL1. Layout.** A library is one byte buffer: a 48-byte header (the magic `CTLIB\0\r\n`, the format version, the
section count, the file length, and a checksum of everything after the header), a table of 24-byte section entries (tag,
offset, length, and the section's checksum), and the sections, each starting at a multiple of 8. Every number is
little-endian and every record is a run of `u32`s, so a reader answers a question by reading the few words it needs,
without deserializing the file: the buffer may be a file read into memory, a memory map, or bytes compiled into the
executable. A reader ignores a section it does not know; changing a record's layout changes the version.

| Section | Contents |
| --- | --- |
| `META` | the package name, root module, cache key, interface hash, implementation hash |
| `STRX`, `STRS` | the interned strings: each string once, named everywhere else by its index |
| `MODS` | per module: its dotted path, its file name, and the range of its source in `SRCS` |
| `SYMS` | per declared name: the name, its module, and its kind (item, module, private item), sorted by name |
| `SRCS` | the modules' source texts |
| `SYNT` | optional: per module, its encoded syntax tree (CL7), or none |
| `INPT` | optional: what the package was built from and what it links (CL12) |
| `CHCK` | optional: the checked state after the package, without the entries of its tables; empty when the package does not check as a library (CL12) |
| `ENTR` | with a state: the table entries the package's round added or changed (CL12) |
| `BASE` | with a state that is on top of others: the libraries whose `ENTR` sections it refers to (CL12) |

**CL2. Deterministic.** Writing the same package twice gives the same bytes: strings are interned in first-use order,
symbols are sorted, and nothing records a time or a path outside the package.

**CL3. Validated before use.** `Library::open` checks the magic, the version, the recorded length, the checksum, and
every record (each string is UTF-8 and in range, each module's source is in range, the symbols are sorted). A
truncated, damaged, or foreign buffer is an `Error`, never a panic: the unit tests open every truncation of a library
and every single-byte change of it. `Library::open_with(bytes, false)` skips only the checksum, for bytes compiled
into the executable, which cannot have changed.

**CL4. Zero-copy reads.** A module's source, path, and file name are slices of the buffer. `Library::lookup(name)`
finds the modules that declare a name by binary search over `SYMS`, in `O(log n)`.

## The index and the hashes

**CL5. The index.** `index_module` records the top-level names a module declares: functions, types, interfaces,
constants, statics, type aliases, and the module's own dotted path. A `priv` item is recorded as private. The
visibility of `std` follows the prelude: the values of `target`, `build`, and `testing`, and the annotations of
`serialize`, are reached only by their qualified names, and the index records them that way.

**CL6. Interface and implementation hashes.** A library records two SHA-256 hashes of its modules. The
implementation hash covers every byte of every module. The interface hash covers what another package can depend on:
the text outside the bodies of non-generic functions. The body of a generic function, of a method of a generic type,
and of an interface's default method is part of the interface, because a dependent package instantiates it. An edit
inside a private, non-generic body changes only the implementation hash; an edit to a signature changes both. The
unit tests in `crates/carrot_ctlib/src/index.rs` pin each case.

## Syntax trees

**CL7. The codec.** A library may store each module's syntax tree, encoded by `carrot_ctlib::codec`: LEB128 varints
and length-prefixed bytes in field order, an enum as its variant's tag and fields, and each span as its two offsets
relative to the module's file, so a decoded tree takes the file id of the build that loads it. `ast_codec.rs` lists
every syntax type's fields once; a new field fails to compile there until it is listed, and changing the encoding
bumps the format version. Every read is checked, and a short or damaged tree is an error, never a panic. A module
whose source does not parse cleanly (a warning included) stores no tree, so its diagnostics come from the parser as
for any other file. The unit tests encode and decode every `.ct` file of the repository and compare the printed
trees, spans included, and decode every truncation of a tree.

**CL8. Lazy bodies.** A function body is encoded as its span and a length-prefixed blob. A tree read from bytes that
live for the whole run (a library compiled into the compiler) leaves each body encoded until something reads it
(`ast::LazyBlock`, which reads as a `Block`); its span is known without decoding it. A build of hello world decodes
fewer than 300 of `std`'s bodies. A module's items are a list of their own, so one declaration can be decoded without the
rest of its module (`ast::File::item`), and a module nothing names stays encoded. A tree read from any other buffer is
decoded whole. `crates/carrot_query/tests/lazy.rs` counts what a small program reads.

**CL9. Transitive inputs.** `INPT` has the hash of the package's content, its interface hash, each file an `embed` of it
or of a library before it read with the hash of its contents, and the libraries of its `[link]` tables on this target.
A library whose embedded file changed is not used.

## `std`

**CL10. The embedded `std.ctlib`.** `crates/carrot_query/build.rs` builds `std.ctlib` from the modules listed in
`crates/carrot_query/std_modules.rs` (every `std/src/*.ct` but the compiler's `builtins.ct` and the test runner's
`testout.ct`) and compiles it into the query library. The compiler opens it once (`carrot_query::package::
std_library`), serves each module's source from the library's bytes, and gives each module the decoded syntax tree
instead of parsing it (`Db::from_workspace`), unless the build replaces the module's text. Its cache key names the
compiler version. A test in `crates/carrot_query` requires the list to match `std/src`, and the library to open with
one module per entry.

## Checking a library once

**CL11. Rounds.** A program is checked in rounds: one for each of its libraries, in the order of the chain (CL13), and
one for the rest. The packages are reordered so the libraries come first, and each round runs every declaration phase
from where the one before it stopped (`Start`), so the ids a library's modules, types, functions, and constants get
depend on the chain and not on the program. A library's round checks every body of the package, the memory checks
(`spec/memory-rules.md`) included, and freezes them with the functions, types, and closures each one reaches. A
default-argument constant becomes a hidden constant of its own, so its id stays put when a later round declares more. A
package that reports anything, a warning included, is not a library: the chain ends before it, and it is checked with
the program. A library that reads an annotation from a run-time value (`spec/reflection.md`, RFL18) lists the uses
declared when its round checked it; when a later package writes that annotation again, the chain ends before the library,
and it is checked with that package (`tests/m21_reflect/value_query_packages`). The program's round checks only its own bodies and the instances it asks for: a frozen body is replayed,
and the closures of frozen bodies the program does not reach are emptied, keeping their ids.

`carrot build` of a library (`spec/library.md`, LB2) has a program round over an empty program
(`EntryMode::Library`). That round takes every function of the library: what the library's round froze is replayed, and
what it left out, generic bodies and bodies that did not check, is checked and reported.

An impl block a later package gives an instance of a library's generic type (`spec/impls.md`) has its functions created
when something names them, because the library's round ended before the impl was known
(`tests/m21_reflect/impl_for_library_instances.ct`).

The errors of a program are those of one round over everything, except that an error placed inside a library (a generic
body that does not fit the program's type) depends on which of its methods were created. A run that reports one is
repeated from source in one round, with every method, and that run's diagnostics are the answer.

**CL12. The checked state.** The state a library's round leaves is the `CHCK` section of its file, and later runs start
from it (`crates/carrot_sema/src/snapshot.rs`). Plain data is written with the codec (CL7), each type's fields listed
once with the macros `codec_struct!`, `codec_enum!`, and `codec_tuple_struct!` (`carrot_ctlib::tir_codec` for the typed
tree); a value an `Rc` shares is written once and shared again when read. A declaration of a syntax tree is named by its
module, its item, and its number inside that item; one the compiler made itself (a derived impl) is written in full in a
table of its own and named by its place in that table.

What is read is what is used. The tables a program looks into by id (functions, signatures, types, interfaces, generic
declarations, constants, frozen bodies, methods per type) are lists whose entries are decoded when first read
(`carrot_tir::LazyVec`), and the ones it looks into by key are sorted by the key's hash and searched without decoding the
others (`carrot_tir::LazyMap`). The bytes stay for the run.

*Layers.* The state after a library covers every library before it, and its file holds only what its own round added:
the state is the last of a stack of layers, one per library file. The entries of a layer's tables are a section of their
own, `ENTR`. A table in the state (`CHCK`) is a list of *runs*: so many entries from here on, in this layer or in an
earlier one, and where they are in the `ENTR` section of that one. A run names the layer that wrote the entries, never
one that refers to them in turn, so an entry is read in one step however long the chain is. The state after a further
library:

- refers to an entry that its round did not decode, and to one it decoded that is written as the same bytes; every other
  entry is in its own `ENTR`;
- goes on with the string table, whose strings are entries too, and with the table of declarations the compiler made.
  Both only grow, so a number in an earlier layer keeps its meaning. A file is numbered by its module's place in the
  chain, which stays too;
- has everything that is not in a table in full. Only the last layer's is read: of the ones below, a run reads `ENTR`
  alone.

`BASE` lists the layers below, the first one first: the package, the key, and the length and checksum of `ENTR`. A layer
that is missing, damaged, or not that one is a cache miss (CL3): the run starts from the last library whose state it can
read, checks the ones after it again, and stores them again. A layer is found by its key, so chains that start with the
same libraries share its file, and a process keeps its bytes once. A file whose state is on top of nothing has no
`BASE`: that of `std`, and that of the last library of a bundle, which is written whole (CL17).

A constant of `std` or of an official package is known to evaluate, so a run that generates no code
(`carrot check`, a language server) evaluates one only when an evaluation reads it (`spec/query.md`, QL3).

A file is written to a temporary name and renamed into place, and a missing, damaged, or mismatched one is made again
(CL3). A round that has another library after it continues from the state it just wrote, so the next save finds the
earlier libraries' entries where they are and refers to them. `CARROT_SNAPSHOT_ROUNDTRIP=1` also continues from the last
state written, so a run of the conformance suite with it and an empty cache checks every program against states that
were read back.
Tests: `crates/carrot_sema/src/round_tests.rs` checks that rounds check what one round checks, that a program with errors
gets the errors of one round, that a state read back gives the program the state that wrote it, also under other file
ids, that a state written from copied untouched parts reads back to the same program as one written in full, also under
other file ids, that so does a state on top of another, which holds only what its round added, and that a damaged one, or
one without the layers below it, is refused. The tests of `crates/carrot_ctlib/src/codec.rs` read a table of three layers,
each truncation of the last, and each single-byte change of it. `crates/carrot_driver/tests/library_code.rs` builds with a
layer that is missing, damaged, or another one (`a_lost_or_damaged_layer_is_checked_again`) and programs whose chains
part (`programs_with_different_chains_share_the_layers_they_have_in_common`).

**CL13. Which packages, in which order, under which key.** `std`, the official packages, and the program's
dependencies (path, git, registry, and workspace packages) are libraries. The package being built is not, nor is one
whose file an editor changed, one that a package of the program overrides, one whose name another package also has, one
with a syntax diagnostic, or one that depends on a package that is not a library. `std` is first, then the official
packages, then the dependencies, each after the ones it depends on and otherwise by name, so programs that use the same
packages share them. Only the packages a program uses are in its chain.

A library therefore depends on every package before it in the chain, not only on its own dependencies: `json` after
`std` and `json` after `std` and `csv` are two libraries. The official packages a release comes with are one chain of
all of them, whichever a program uses (CL17).

The key of a library is a SHA-256 of the key before it in the chain and its own content: its name,
dependencies, and each module's path, file, and text. The first key covers the format of the state, the compiler's
identity (CL17), and the target. Enabled features are covered by the modules, which include the generated ones.

Development, release, and test builds share the same checked state. A checked body keeps the location of each dynamic
error conversion and propagation (`spec/errors.md`, ERR7) in calls to the private trace helpers. When materializing a
program or a library for code generation without traces, the compiler replaces a creation with the plain conversion
and a propagation with its error value. The stored body is unchanged.

**The cache.** The files are in `<cache>/std/libraries`, where `<cache>` is the directory `spec/query.md` (QL11) gives:
one for every package and program of the user. Runs at the same time may write the same file; each leaves a whole one. A
library notes in its modification time, at most once every ten minutes, that it was used. When one is stored, the files
of the same package and kind beyond the 4 used last are removed, unless they were used in the last hour: a build that
is running may be about to link those. Every rebuilt compiler has keys of its own, so without this the cache of someone
who works on the compiler grows by a full set of libraries with each build. Reading a state notes the use of every file it
has a layer in, so the layers of a chain in use stay together; a state that lost one is made again (CL12).

## Compiling a library once

**CL14. Compiled library code.** A build does not compile the libraries' functions with the program. The first build
that needs them compiles, for each library of the chain, the functions its round froze and the instances of generic
functions it uses itself, into a static archive, and every later build links the archives and compiles only the program:
its own functions, the instances of library generics that no library made, and its glue, closures, and vtables. The
archive of `std` also has the generated runtime and the task runtime. The objects agree on the symbols they share:

- A library function is `carrot.<name>`, defined by its library's archive. Its index and name come from the checked
  state, so they are the same in every program (`tir::Precompiled`).
- A parameter or result with 32 or more scalar parts passes by pointer
  (`crates/carrot_codegen/src/legalize.rs`). The rule looks at the type alone, so a program and an archive agree on it
  from a declaration, at every optimization level (issue #2139).
- An archive has what the library's public functions reach. A private function they do not reach is left out: it may
  be another platform's and name C functions this one lacks, or be there for the library's tests only. A function is
  private when no other package can name it: it is `priv`, it is a method of a `priv` type, or it is an instance of a
  generic function or type for one (`show<Hidden>`). A program can still reach one through a generic function, and then
  compiles it.
- The runtime's functions and variables are in `std`'s archive, so a program has one standard-output buffer, one
  allocator, and one scheduler.
- An exported `c fn` of a library package is not defined by its archive: the program that uses that package defines
  its plain C symbol itself, so the archive stays declaration-only for it and the linked objects never define it twice.
- A library's statics are the program's, whose static initializer sets them; the archives declare them.
- The program an archive is made from has the values of the constants of every library before it. A build that makes
  several archives evaluates each constant once: the program of a library takes the values the one before it had, and
  the functions that evaluating them ran, which its `.code` file accounts for as before (CL16;
  `crates/carrot_interp/src/library.rs`, `crates/carrot_query/tests/library_constants.rs`).
- A type's runtime identity in an `any` is a hash of the type, not its index in the program.

The `.code` file begins with the full SHA-256 of the archive bytes. A missing, truncated, or mismatching
archive is a cache miss: never link it. Installed distribution files are read-only; a rebuilt
archive and manifest are written only into the user cache.

The `.code` file beside an archive lists the functions it defines, the ones of earlier libraries it calls, the files it
embeds, and the libraries whose private bodies it holds a copy of. An archive that no longer fits the libraries before it
is made again. A library that does not compile on its own has a `.code` file that says so.

An archive's key covers the compiler and LLVM, the first key of the chain, the optimization level, the overflow checks
and debug assertions (which also select error traces), which allocator the runtime has (a `carrot test` build uses
the checking allocator, `spec/allocators.md`, AL9), the library's content, and the *interface* hashes of the libraries
before it (CL16).

A build that cannot make or store an archive compiles that library's functions itself, and `-v` says why.
`CARROT_NO_LIBRARY_CODE=1` always does that, and so does every build that needs the whole module
(`Options::can_link_library_code`): `-g`, `--lto`, PGO, `--sanitize`, profiling, `--emit`, `CARROT_CODEGEN_UNITS`,
per-package flags, a `carrot fuzz` build, a package that builds a static library (`spec/library.md`), and a program that
exports `carrot_before_panic`, which the runtime would have to call.

*Optimized builds* have optimized archives. A call into one would stop the inliner, so the program also compiles a copy
of each small library function its own code directly reaches, for the inliner alone. This includes calls through the
program's local wrappers and callbacks. It may also import one further layer of smaller library callees, using a lower
size limit (64 TIR expressions rather than 150), so thin wrappers do not hide simple helpers. It does not recursively
copy deeper library bodies. The archives themselves retain their transitive import policy when compiling against an
earlier library. A call that was not inlined goes to the optimized archive; copies are dropped after the last pass
(`crates/carrot_codegen/src/emit/library_code.rs`). `-v` reports how many library bodies were copied for the inliner
(a body copied into two codegen units counts twice). This is not a count of successful inline decisions.

*An optimized archive has one copy of identical code.* Many instances of a generic function are the same function:
`List<Meters>.push` and `List<Grams>.push` when both types have one layout and are copied and dropped alike. An archive of
several units compiles one of them, and one of each piece of glue its units would all have. Two functions are the same
when LLVM's text of them is, before it is optimized, and what they call and refer to is the same in turn. The others
keep their symbols and jump to it, so what an archive defines does not change, and an address taken of one is still its own.
Calls inside the archive go to it directly. A function of fewer than 40 instructions is left alone, since the inliner
copies it. A panic backtrace can then name another instance of the same generic function, so an unoptimized archive
keeps every copy. The one compiled has the name that sorts first in every archive, so that jumps in two of them cannot
form a loop when both have the instances and the linker keeps one of each. `-v` says how many functions were left out
(`crates/carrot_codegen/src/share.rs`).

*`--lto` does not use the archives* (decided). They could hold bitcode, and did for a time: the linker then optimizes
whole libraries instead of the functions the program reaches, and hello world took about 1.4 times as long to build, for
a program of the same size.

Tests: `crates/carrot_driver/tests/library_code.rs` (including an exported `c fn` in a library dependency, and
`large_values_cross_between_a_program_and_an_archive`).

**CL15. What a program takes from an archive.** An archive has up to 64 members, and each function has a section of
its own (a COMDAT on Windows, and in ELF a section group that also holds the function's jump tables), so the linker
leaves out what the program does not reach: the MSVC linker by default, the others with `--gc-sections` and
`-dead_strip`. A member is taken whole before that, so every C function it names
must exist on the platform. A public library function that calls a C function another platform lacks puts the call
behind a test of `target.os`, as `std`'s do; the code after the test is removed before the archive is written. A build
that compiles the libraries' functions itself emits only those the program reaches: the vtables and allocators the
libraries use for themselves are not roots.

A Linux program exports its Carrot functions, so a panic backtrace without `-g` can name them, and a linker keeps every
function that is exported. The manifest of an archive therefore lists what each of its functions uses, and the link gets
a version script that exports the functions of the program and the library functions they reach, and no others. Tests:
`carrot_test_driver check_build_flags`, which bounds the size of a stripped program.

**CL16. An edit inside a private body only links again.** An edit that changes a dependency's implementation hash and not
its interface hash (CL6) compiles that package, and nothing that uses it: the archives of the libraries after it are
keyed by its interface, and the program's objects still fit. A build of a package that links archives records its objects
beside its fingerprint (`spec/target.md`, TG4), with each library's interface hash, the functions they define and need,
and the libraries whose private bodies they hold a copy of: one compile-time evaluation ran, or one the inliner took. The
next build whose fingerprint differs only in the sources of libraries, and whose libraries fit the record, checks and
compiles the edited package and links. Anything that does not match the record runs the whole build
(`crates/carrot_driver/src/relink.rs`).
Tests: `an_edit_in_a_private_body_of_a_dependency_compiles_that_package_and_links`,
`a_change_dependents_can_see_compiles_them_again`, `a_constant_made_by_a_dependencys_private_body_follows_it`, and
`builds_at_the_same_time_share_one_cache` (`crates/carrot_driver/tests/library_code.rs`).

## Releases

**CL17. A release comes with `std` and the official packages compiled.** A release archive has, in `lib/carrot` beside
the compiler, the files a release build would make for `std`, and for a program that uses every official package: the
*bundle*. A fresh installation checks and compiles none of them for a release build, whichever official packages a
program uses; development and test builds compile their own archives into the user cache. The compiler looks there
before the cache.

The bundle is one chain (CL13): `std`, then every official package. Only its last library keeps a checked state (CL12),
written whole and not on top of the others; those keep their package and what it was built from. A program's own chain
is on top of that one state, and reads one file for all of the official packages. Each library's archive is made too
(CL14). Beside them, `official-<key>.bundle`, named by the first key of the chain, lists the libraries in order: each
package's name, key, content, root module, dependencies, and native libraries. `CARROT_MAKE_BUNDLE=1` makes it: the
release script builds a program that uses every official package with it, once, in the release profile
(`docs/releasing.md`). While that bundle is made, the compiler reports each package on standard error as it checks
it (`compiling package` followed by the package name in backticks) and as its archive finishes (`compiled package`
and the name), and the release script passes the compiler's output through so a long release build shows its
progress.

A program that uses official packages is checked against the whole bundle when it fits: every official package the
program uses is in it, and adding the others to the program's packages gives the chain the bundle's keys. The packages
it does not use are added from their libraries, texts and syntax trees included, so nothing is parsed or checked. No
package of the program reaches them, so they are *dormant*: their exported functions are not compiled, their constants
are not evaluated, their statics are not initialized, and their archives are not linked. An archive takes only from the
archives of the libraries its package depends on. A dormant package can also implement an interface for a type of `std`,
such as `Shared<T>`; the methods that gives the instances of the program's own libraries are not compiled either, so
those libraries never need the native libraries of a package the program does not use (issue #2057). What the bodies of
a dormant package read at compile time, such as an annotation a later library declares, does not make the program
check its libraries again: nothing runs those bodies (issue #2138). A program that does not fit (one that edits an official package, or
whose packages are not the bundle's) gets its own chain, made on first use as before. A check repeated from source in
one round (CL11, CL18) leaves the dormant packages out.

The keys cover the identity of the compiler: the size and modification time of its executable, which an installation
changes. A packaged compiler is known by its content instead: `lib/carrot/compiler` has the executable's size and its
SHA-256, and is ignored when the size is not that of the executable beside it. Compiling `std` twice gives the same
bytes, so a release stays reproducible (`docs/releasing.md`).
Tests: `a_packaged_compiler_uses_the_std_it_came_with`, `a_packaged_compiler_uses_the_official_packages_it_came_with`,
which also checks the per-package progress and that an edited official package is compiled again, and
`an_unused_official_package_that_reads_an_annotation_leaves_a_programs_libraries_alone`
(`crates/carrot_driver/tests/library_code.rs`).

## The same answer as from source

**CL18. Equivalence.** A program means the same with the libraries and without them. `CARROT_NO_STD_ROUND=1` checks in one
round from source, and `CARROT_NO_LIBRARY_CODE=1` compiles everything with the program. `carrot_test_driver check_ctlib`
compares the two: the diagnostics of every program of the conformance suite, the conformance suite's results in both
modes, and the tests of every official package (of `turnip`'s doc tests, one in sixteen; `check_turnip doc` runs them
all with the libraries).

## Portable names

**CL19. Portable names.** The official packages are in a directory beside the compiler, which is somewhere else on every
machine. What the compiler keeps of them between runs, or ships in a release, names their files `<packages>/` followed
by the package's directory and file, as it names the files of `std` `<std>/`: the content a library's key covers, the
location a panic or a trace frame reports, the files an `embed` read, and those an archive's manifest lists. A bundle
made in one place therefore fits an installation in another. Diagnostics, the editor, and the debugger keep the real
paths (`carrot_diag::portable_path`).
Tests: `crates/carrot_diag/src/portable.rs`, and `a_packaged_compiler_uses_the_official_packages_it_came_with`, which
makes the bundle in two places and requires the same bytes.

When comparing direct archive lowering with the whole-module path, the package executable
fingerprint includes the selected archive policy, inline/whole-module override and forced codegen
unit count. Changing the policy therefore actually rebuilds/relinks even when no source changed;
unchanged inputs under the same policy may still hit the ordinary executable cache.

On Wasm, a library archive is allowed to be partial. It roots only checked scalar functions whose bodies provably need no other library function or external service. Each emitted symbol is named in the manifest; the application compiles reached bodies not in that manifest. The std archive supplies the target's existing runtime, not a native thread or process shim. The normal Wasm capability checker remains in force. Direct multi-member lowering is the default when building for the native desktop, Wasm or mobile (Android and iOS); `CARROT_DIRECT_ARCHIVES=0` turns it off, and the older name `CARROT_EXPERIMENTAL_DIRECT_ARCHIVES` is still read when the new one is not set. Public C exports and their Carrot bodies are defined by the final executable, not duplicated in the archive. Instrumented, whole-module, one-member and unsupported ABI cases, including archives needing internal C function-pointer wrappers, keep their existing route. Offline source fallback and cache cleanup are unchanged.

For ordinary private Carrot-to-Carrot calls on both Wasm targets the caller owns temporary slots for large by-value aggregate arguments. This keeps private signatures below engine validation limits; the callee still owns/drops a moved value, and native, host-import and public C/JS signatures do not change. The archive and final app use exactly the same private ABI.
