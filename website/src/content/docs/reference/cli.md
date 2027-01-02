---
title: Command line
description: Every carrot command, what it does, and where to read more. Output from carrot --help for the installed version.
---

The `carrot` program builds, runs, tests, checks, formats, and documents Carrot code. Every command takes a single `.ct`
file or a package directory (one with a `carrot.toml`), unless it says otherwise. For Radish UI projects, use the
[Radish CLI and `radish.toml`](/radish/docs/cli/) on top of the Carrot compiler.

```console
$ carrot --help
$ carrot help build
```

`carrot help <command>` prints the full options of one command, and `carrot commands` lists every command in alphabetical
order.

## Building and running

For `--target wasm32-browser`, `build` and `run` accept `--wasm-stack-size <bytes>`. Supply a positive
32-bit byte count divisible by 16. The default is 1 MiB for programs linking C objects or archives or
using WebGPU, and 64 KiB otherwise.

On Windows, if antivirus software blocks or removes an executable during a cache check or publication
(Windows error 225 or 226), Carrot stops with exit code 2 and reports the affected path. Check Windows
Security’s Protection history for the detection details.

| Command | What it does |
| --- | --- |
| `build` | Compile a file or package into an executable. `-o` names the output, `--release` selects the release profile. |
| `run` | Build a program and run it. |
| `check` | Type-check a program and run the memory checks, without generating code. It is the fastest way to see errors. |
| `clean` | Remove a package's build output. With `--cache`, also remove its caches. |
| `debug` | Build a program with debug information and start a debugger on it. |
| `profile` | Sample a program's CPU time and write an interactive SVG flame graph, folded stacks, Speedscope JSON, or pprof protobuf (`spec/profile.md`). |
| `watch` | Rerun `check`, `build`, `test`, or `run` whenever the sources change. |
| `repl` | Start an interactive session that checks and runs what you type. |

```console
$ carrot run hello.ct
$ carrot run --profile-alloc hello.ct
$ carrot run --profile-alloc-flamegraph alloc.folded hello.ct
$ carrot build -o hello hello.ct
$ carrot check .
```

`build` and `run` print Cargo's basic status lines to a terminal's standard error while they work, so a large
compilation does not look stuck:

```console
$ carrot build .
   Compiling helper
   Compiling hello v0.1.0 (/path/to/hello)
    Finished `dev` profile [unoptimized] target(s) in 1.24s
```

When a dependency library's code has to be compiled too (for example `std` or a path dependency with no cached archive),
it gets its own `Compiling <name>` line before the entry package. `carrot run` prints ``Running `<program>` `` before
the program starts. `check` prints no progress lines. `CARROT_PROGRESS=always` prints the lines when standard error is
not a terminal, and `CARROT_PROGRESS=never` turns them off. `-q` keeps only errors, `-v` replaces the status lines with
each phase and codegen unit and its time, and non-human diagnostic formats emit no status lines so their output stays
machine-readable. See `spec/build-tool.md` (BT8).

Development, release, and test builds for the same target reuse the checked libraries when the dependencies and
features are unchanged. Switching to `--release` still compiles optimized library code, but does not check the
libraries again. Release builds still omit error trace frames.

### Watching for changes

`carrot watch [check|build|test|run] <target>` reruns a command when a watched source changes; `--watch` on `check`,
`build`, `test`, or `run` does the same, and `--no-clear` keeps the screen between runs. `carrot watch run` starts the
built program with the arguments after `--` and restarts it on a change.

The launched program and the helpers it starts are an owned process tree (a process group on Unix, a job object on
Windows). On a change or Ctrl-C, Carrot stops the whole tree with a bounded graceful request and then a forced stop
before building or exiting, so a worker helper does not keep a port or file open across restarts. Carrot signals only
that owned tree. A helper that deliberately detaches from it (a new Unix session or process group, or an allowed
Windows job breakaway) is outside the managed tree and may survive a restart. Ctrl-C exits with the status of the
last run. After a manifest or workspace edit, the watcher refreshes the transitive path-dependency roots, watching
new and retargeted dependencies and retiring removed ones, and keeps the previous roots while a manifest is
temporarily invalid. See the
[watch specification](https://github.com/RicardoMilos7/carrot/blob/main/spec/watch.md) for the exact rules.

### Experimental development backend

On native Linux, a compiler built with `cargo build -p carrot_driver --features cranelift` can opt in
to Cranelift for eligible dev programs, package examples and tests:

```console
$ carrot build --backend cranelift -o hello hello.ct
$ carrot run --backend cranelift hello.ct
$ carrot run --jit hello.ct
$ carrot run --jit -p app --example basic
$ carrot test --jit -p app
```

On a feature-enabled compiler, `CARROT_CRANELIFT_LEAF_CACHE=1 carrot build --backend cranelift` enables a bounded cache of unchanged, relocation-free native functions. It lives in the project's build directory and is never used by JIT or LLVM. Add `CARROT_TRACE_CRANELIFT_CACHE=1` to see how many functions were reused after an edit.

The JIT runs in a child process and skips system linking. This is a limited dev-mode experiment,
not selected automatically. A feature-enabled driver on x86-64 Linux can select Cranelift AOT by default
for supported programs and ordinary tests with eligible scalar helpers. Unmarked development tests
retain the native runtime and allocator; `test --backend llvm` forces the canonical backend. Release
and instrumented builds keep LLVM.

On supported native Linux hosts, `test --jit` runs each case without a system linker or temporary
native executable. The Cranelift dispatcher selects the test; canonical runtime code executes in the
same isolated process. Working directories, failures, snapshots and captured output still belong
to the normal runner. Use `-v` for backend selection. Run applications using
`carrot run --jit . -- arg1 arg2`; a supported mixed program can use the normal environment, cwd
and process arguments. JIT is not supported on Windows or macOS; eligible native O0 tests on
Apple Silicon or Windows x64 can explicitly use `test --backend cranelift` instead.

A baseline is a deployment requirement, not a feature probe on the developer's computer. For example, the
standard library's UTF-8 validator skips a long initial ASCII run, and the JSON reader scans long string literals
with guarded SIMD kernels on supported native machines. Short strings and targets without a verified ISA use a
scalar path. No special profile is necessary. `generic` is the portable choice when distributing one binary.

### Direct library archives

On native desktop, Wasm, Android and iOS, eligible multi-member libraries use direct code generation. Each member is lowered from the checked program instead of reading the
whole archive's LLVM bitcode. This targets fresh archive builds, not executable cache hits.

```console
$ CARROT_DIRECT_ARCHIVES=0 carrot build --release -v app.ct
```

`CARROT_DIRECT_ARCHIVES=0`, as above, selects the older whole-module path. Desktop-to-desktop cross builds, archives
with unsupported callback wrappers, and builds forced through the whole-module route always use it. The two paths have
separate archive cache keys. Verbose output names archives actually lowered directly. Switching this setting invalidates the package executable cache,
so a previous build cannot silently hide which path you are measuring.
It can change how code is optimized, so benchmark runtime-sensitive applications before shipping them.

### Profiling allocations

`carrot run --profile-alloc` installs the tracking allocation profiler as the default allocator (implying `-g` for
symbolized Carrot call stacks) and prints a report to standard error at exit: total allocations and bytes, peak live
memory and when it occurred, top call sites by bytes, short-lived allocations in loops, and leaks. Pass
`--profile-alloc-flamegraph <path>` to also write folded stacks (`frame1;frame2;... <bytes>`) for flame-graph viewers
such as `flamegraph.pl`, `inferno`, or `speedscope`.

### Building for another platform

`carrot build --target <triple>` builds for a platform other than the one you are on, and `carrot check --target
<triple>` checks the program as it is there. Desktop targets are `x86_64` or
`aarch64` with `unknown-linux-gnu`, `apple-darwin`, or `pc-windows-msvc`.
`target.os` and `target.arch` report the target, so a compile-time `if` on them
keeps the target's code.

```console
$ carrot build --target aarch64-unknown-linux-gnu --emit obj,asm -o hello hello.ct
$ CARROT_CC=clang CARROT_SYSROOT=/opt/aarch64-sysroot \
    carrot build --target aarch64-unknown-linux-gnu -o hello hello.ct
```

The link needs a clang driver and the target's system root, which you provide: `CARROT_CC_<TRIPLE>` or `CARROT_CC`
names the driver (`<TRIPLE>` is the triple in capitals with `_` for `-`, such as `CARROT_CC_AARCH64_UNKNOWN_LINUX_GNU`),
and `CARROT_SYSROOT_<TRIPLE>` or `CARROT_SYSROOT` names the root. The linker is lld unless `CARROT_LD` names another. A
Windows target links with `clang-cl` and the Windows SDK. Without a cross toolchain, `--emit obj` still writes the
object file. Native cross targets cannot be run, tested, or benchmarked by
Carrot; use `build` and `check` and run the output on the target.
Native cross targets do not combine with `--sanitize`, profile-guided
optimization, or a `[rust.crates]` package. WebAssembly has separate rules
for execution under WASI or a JavaScript host. See
[the cross-compilation specification](https://github.com/RicardoMilos7/carrot/blob/main/spec/cross-compilation.md)
for the exact rules.

### Mobile build targets

Android and iOS are native **build targets**, not hosts for the compiler.
A Carrot static archive is linked into an Android JNI or iOS UIKit host
by the matching SDK; an archive is not an installable app.

| `--target` | `target.os` | `target.arch` | `target.env` | Destination |
| --- | --- | --- | --- | --- |
| `aarch64-linux-android` | `Android` | `Aarch64` | `Android` | Android 10+ (API 29) arm64-v8a |
| `x86_64-linux-android` | `Android` | `X86_64` | `Android` | Android 10+ (API 29) x86-64 emulator |
| `aarch64-apple-ios` | `Ios` | `Aarch64` | `None` | iOS 15+ device |
| `aarch64-apple-ios-sim` | `Ios` | `Aarch64` | `Simulator` | iOS Simulator on Apple Silicon |

For a custom native host, put a C-callable function in `entry.ct`:

```carrot
c fn app_answer(): i32 { 42 }
```

```console
$ carrot check --target aarch64-linux-android entry.ct
$ carrot build --target aarch64-linux-android --lib -o libentry.a entry.ct
```

`check` needs no SDK. Archiving uses `llvm-ar` or `CARROT_AR`; link the
result with the NDK or Xcode for the destination. The iOS device and Simulator
objects are not interchangeable. Most apps should use
[`radish build` and `radish dev`](/radish/docs/mobile/) instead: those generate
the host entry, use the installed SDK, and package or launch the app.
A successful compiler cross-check does not verify signing, UI, or hardware.

### Selecting features

`build`, `run`, `check`, `test`, `bench`, and `fuzz` accept `--features <list>` (comma- or space-separated, repeatable),
`--no-default-features`, and `--all-features` to select `[features]` of the entry package (`watch` passes them through).
Single-file `.ct` targets have no manifest and reject feature flags. See [packages and modules](/guide/packages-and-modules/#features).

### Build timing reports

`carrot build -v` prints phase and codegen-unit times. It also reports `library inliner copies`: the number of
archive-owned function bodies lowered for potential inlining, counting each copy in each codegen unit. Optimized
builds import small bodies directly reached from the program and at most one more layer of smaller helpers. Calls
that remain out of line use the optimized library archive. The copy count is not a count of successful LLVM inline decisions.

`carrot build --timings` writes a per-unit timing report recording compilation phases (`dependencies`, `load`,
`build scripts`, `parse and check` with its sub-phases, `codegen` with per-unit times, and `link`), cache hits, and
generic monomorphization counts:

```console
$ carrot build --timings
$ carrot build --timings=chrome-trace --timings-out build.trace.json
```

By default, `--timings` (or `--timings=json`) writes `<target_dir>/carrot-timings.json`, and `--timings=chrome-trace`
writes `<target_dir>/carrot-timings.trace.json` in Chrome Trace Event Format (loadable in `chrome://tracing` and
Perfetto). `--timings-out <file>` overrides the output path. See `spec/build-tool.md` (BT12).

## Testing and measuring

| Command | What it does |
| --- | --- |
| `test` | Build and run the `test` blocks of a file or package. |
| `bench` | Build and measure the `bench` blocks, with statistics and baselines. |
| `fuzz` | Build a `fuzz` target with libFuzzer and AddressSanitizer, and fuzz it. |

```console
$ carrot test .
$ carrot test --list .
$ carrot test . --changed
```

## Code quality and changes

| Command | What it does |
| --- | --- |
| `fmt` | Format source files in the one style Carrot uses. There are no options to choose from. |
| `lint` | Report common mistakes and style issues, and with `--fix`, apply the safe fixes. `--target` and `--features` lint the program as that build sees it. |
| `fix` | Apply the machine-applicable fixes of the compiler and the linter across a package. |
| `ssr` | Structural search and replace: match a pattern written as Carrot code across a package. |
| `refactor` | Extract a function, inline one, change a signature, or move an item. |

`carrot fmt` replaces a changed file atomically where the platform supports it: it writes the formatted text to a
staging file beside the destination, preserves the file's permissions, and renames the staging file over the original.
Before publishing, it checks that the file still contains the text it formatted; if a newer save changed it,
`carrot fmt` reports an error and leaves the newer content alone instead of overwriting it. This check is best-effort:
`carrot fmt` does not lock files, so a save that lands in the small window between the check and the rename can still
be lost. Symlinks are followed, so the link's target is replaced and the link stays in place. A failed write or
replacement is reported with exit status 2 and leaves the original file untouched. `--check` and `--diff` remain
read-only and never create a staging file.

A package can declare its own lints in `lints/<name>.ct`; `carrot lint` runs them over the typed reflection model
from `std.lint` with the same levels and suppressions as the built-in lints. See the style guide's
[custom lints](/guide/style-guide/#custom-lints) section and the specification.

## Packages and dependencies

| Command | What it does |
| --- | --- |
| `new` | Create a new package in a new directory. |
| `init` | Create a package in an existing directory. |
| `add` | Add a path, git, or foreign registry dependency (`--foreign npm|pypi|crates|maven|swiftpm|nuget --version <req>`) to `carrot.toml`, for example `carrot add geo --path ../geo`; with `--git`, `--subdir <dir>` selects a monorepo subdirectory and `--branch`, `--tag`, or `--rev` pins the reference. `--dev`, `--target <platform>` (`windows`, `linux`, `macos`, `wasi`, `browser`, or `unix`), `--optional`, `--version <req>`, `--features <list>`, and `--no-default-features` choose the table and extras (with `--foreign`, `--target <platform>` selects `[target.<platform>.foreign.<registry>]` and `--target <triple>` prepares bindings for that build target). For a [crates.io dependency](/guide/rust-interop/#add-a-cratesio-dependency-from-the-terminal), pin `[rust] toolchain` first, then use `carrot add tnoodle --foreign crates --package tnoodle-rs --version "=0.1.1"`. On the native host this generates and publishes the selected crate's bindings for the editor immediately (Cargo build scripts and macros may execute); the application is not built or run. SwiftPM source packages on Linux use an exact `[swift] toolchain` plus `carrot add fixture --foreign swiftpm --version path --foreign-option 'path="fixture"'`; generation is confined and publishes typed bindings for the editor. A NuGet package uses `carrot add jsonnet --foreign nuget --package Newtonsoft.Json --version '[13.0.3]'` with an installed pinned .NET 8 SDK; static metadata generation and hash verification do not execute package code. Official packages are not added: `use json` loads one. |
| `remove` | Remove a dependency's line from `carrot.toml` and update `carrot.lock`, for example `carrot remove geo`. |
| `vendor` | Copy the git dependencies into `vendor/` for offline builds. |
| `update` | Update one or all dependencies in `carrot.lock` within their requirements. |
| `tree` | Print the dependency tree of a package (`--depth`, `--duplicates`, `--invert`, `--edges`, `--format <text|dot>`); `--format dot` writes deterministic Graphviz DOT with stable package IDs and keeps normal/dev edge kinds. |
| `metadata` | Emit machine-readable JSON metadata (`--format-version 1`, `--no-deps`) for editors and tooling. |
| `login` | Save a registry authentication token in `<CARROT_HOME>/credentials.toml`. |
| `logout` | Remove a saved registry token, or all saved tokens. |
| `publish` | Validate metadata, package, and publish a package to a registry (`--dry-run` lists the files it would upload, `--allow-dirty` publishes from a dirty tree, `--registry`, `--token`). A breaking API change under a patch or minor bump warns but still publishes. |
| `yank` | Mark a published package version as yanked (or unyanked with `--undo`). |
| `search` | Search the package registry (`--limit`, `--registry`). |
| `owner` | Add, remove, or list owners for a package in a local registry. |
| `info` | Show a package's latest non-yanked registry version, checksum, description, and owners. |
| `install` | Build and install a package's binary targets into `<root>/bin` and add `<root>/bin` to `PATH`. |
| `uninstall` | Remove a package's installed binaries and install record. |
| `package` | Write the package's reproducible archive to `target/package`. |
| `bindgen` | Generate a Carrot module from a C header (`--include-header`, `-I`, `-D`, `--wrappers`, `--ownership <manifest.toml>`) or a Rust crate, export a C header (`--export`), emit/diff target ABI reports (`--abi-report`, `--abi-diff`), or generate WebAssembly Component Model WIT + Canonical ABI adapters (`--wit`, `--wit-adapter`). |
| `interop` | Generate a typed local-process JSON dispatcher, `bindings.json` contract, and client bindings for annotated functions (`--lang python`, `javascript`, `csharp`, `swift`, or `kotlin`; `--module`, `--source`, `--out`). |

## Documentation and inspection

| Command | What it does |
| --- | --- |
| `doc` | Generate the documentation of a package as a site (including `README.md` and top-of-file module comments), with search, JSON, and a coverage report. `carrot doc . --serve` also serves the site on `127.0.0.1` (`--port <n>` picks the port, otherwise a free one; `--open` opens a browser). |
| `std` | Serve the standard library's documentation on `127.0.0.1` for offline lookup: `carrot std --open`. |
| `explain` | Print the reference entry for an error code or lint, such as `carrot explain E0100` or `carrot explain unused_variables`. |
| `expand` | Print the source after compile-time evaluation, derives, default arguments, and operators. |
| `asm` | Print the assembly or LLVM IR of one function, next to its source. |
| `bloat` | Report the size of each function, module, package, and generic in the executable. |

## Editors

| Command | What it does |
| --- | --- |
| `lsp` | Run the language server on standard input and output. The [editor setup](/getting-started/editors/) uses it. |
| `dap` | Run the debug adapter on standard input and output. |

## Shell completions and manual pages

`carrot completions <shell>` prints the completion script for `bash`, `zsh`, `fish`, or `powershell`. It completes
commands, their short aliases, every option, and the values of options with a fixed set of choices.

```console
$ carrot completions bash > ~/.local/share/bash-completion/completions/carrot
$ carrot completions zsh > "${fpath[1]}/_carrot"
$ carrot completions fish > ~/.config/fish/completions/carrot.fish
$ carrot completions powershell | Out-String | Invoke-Expression
```

`carrot man` prints the manual page of `carrot` in roff, and `carrot man build` the page of one command. `carrot man
--out <dir>` writes `carrot.1` and a `carrot-<command>.1` for every command, ready to copy into a `man1` directory.

```console
$ carrot man --out ~/.local/share/man/man1
$ man carrot-build
```

## Examples, integration tests, and benches

A package can place auxiliary targets under `examples/`, `tests/`, and `benches/` (`<name>.ct` or `<name>/main.ct`).
When the package has `src/lib.ct`, each target imports the package's public library API with `use <package>.<item>`,
and all auxiliary targets can import the package's `[dependencies]` and `[dev-dependencies]`. In a workspace, select
a member by path or with `-p <member>` alongside `--example`, `--test`, or `--bench`:

- `carrot build --example <name>` (or `--examples` for all) builds example executables into `target/carrot/<profile>/examples/`.
- `carrot run --example <name> [-- <args>...]` builds and runs the named example.
- `carrot test` discovers and runs integration tests under `tests/` alongside unit and doc tests; `carrot test --test <name>` runs one integration test target, `carrot test --doc` only the doc tests, and `carrot test --lib` only the library's own `test` blocks.
- `carrot bench` discovers and measures benchmark targets under `benches/`; `carrot bench --bench <name>` runs one benchmark target.
- `carrot build --bin <name>` (and `carrot run --bin <name>`, `carrot check --bin <name>`) acts on one binary target; `--bins` acts on every binary; `--all-targets` on every target a command builds or checks. With `--all-targets` every target is attempted and a closing line names those that failed.

## Deeply recursive generics

A program may have any number of functions, types, and generic instances. Only a generic that instantiates itself with
ever larger type arguments has a limit, 128 levels, as such a recursion often has no end. It is reported as `E0181`, with
the chain of instances. When yours does end, raise the limit for one command, or for the package and everything that
uses it:

```console
$ carrot build --instantiation-depth 256 .
```

```toml
[package]
name = "deep"
instantiation-depth = 256
```

The option comes before the manifest, and among packages the largest value applies. The rules are in
[`spec/monomorphization.md`](https://github.com/RicardoMilos7/carrot/blob/main/spec/monomorphization.md).

## Configuration and environment variables

Settings are read with the following precedence (highest to lowest):

1. CLI flags (`-j`, `--offline`, `--registry`, `--color` / `--no-color`, `--token`)
2. Environment variables (`CARROT_TARGET_DIR`, `CARROT_JOBS`, `CARROT_OFFLINE`, `CARROT_REGISTRY`, `CARROT_NICE`, `CARROT_COLOR` / `NO_COLOR`, `CARROT_PROGRESS`, `CARROT_REGISTRY_TOKEN`)
3. `CARROT_CONFIG` (explicit path to a `config.toml` file)
4. Project `.carrot/config.toml` (package or workspace root)
5. User `<CARROT_HOME>/config.toml`
6. Built-in defaults

Supported tables in `config.toml`: `[build]` (`target-dir`, `jobs`, `nice`), `[net]` (`offline`), `[term]` (`color`), `[registry]` (`default`, `token`), and `[source.*]`.

### Sharing the machine

A `carrot` command and the processes it starts, such as build scripts, `cargo`, and other `carrot` commands, share one
pool of job slots, so together they use at most `-j` threads (default: the number of CPUs). `carrot` also joins the pool of
a `make -j` or Cargo build it runs under. When memory is low, or the process is in a container or control group with a
small limit, fewer code generation units and doc tests are built at once.

Set `CARROT_NICE=10`, or `nice = 10` under `[build]`, to run builds and tests at a lower priority while you use the machine
for something else.

## Incremental builds

A command that checks a package keeps what it checked under `target/carrot/incremental/`. The next `carrot check`,
`build`, `run`, or `test` parses only the files that changed and checks only the functions that changed. There is nothing
to start or configure, and no background process. When you add or reorder an unrelated function, simple functions and their directly imported calls can retain
their checked bodies. A changed callee signature invalidates the callers that used it. Bodies that depend on
complex declarations, dynamic dispatch or borrowed return values are checked again when declarations change.

`carrot build -v` shows how many function bodies were checked and how many were kept. `carrot clean` removes the kept
files, and `CARROT_INCREMENTAL=0` turns them off for one command.

`carrot lint` and `carrot lint --fix` use the same incremental memo and keep the built-in lints' findings in
`target/carrot/incremental/*.ctlints`. A lint after an edit re-lints only the modules that changed and the modules
whose findings can depend on them (imports, types, `priv` items, and generic calls); its output is identical to a
full lint. A changed dependency, or lint level, a damaged cache, or `CARROT_INCREMENTAL=0` runs the
full lint again; `CARROT_INCREMENTAL=0` reads and writes neither cache.

`carrot check -v` shows how many built-in `Debug`, `Serialize` and `Deserialize` implementations
were parsed or replayed when a file needed a fresh parse. A changed field or serialization setting
that changes the generated code is a cache miss. An unchanged implementation still gets checked
against the current field types, and diagnostics still point at the current derive, even if it moved.

When an unrelated declaration changes, simple primitive-reference forwarding functions can also
reuse their type checks. A change to what a callee borrows or mutates still rechecks its callers.

## Choosing the linker

Carrot links with the fastest linker it finds:

| Platform | Default | Others |
| --- | --- | --- |
| Linux | `mold`, then `lld`, then the system linker | `CARROT_LD=wild` |
| macOS | Apple's `ld` | `CARROT_LD=lld` |
| Windows | `lld-link`, then MSVC `link.exe` | `CARROT_LD=link` |

To get `lld-link` on Windows, install LLVM and put its `bin` folder on `PATH`, or add the *C++ Clang tools for Windows*
component to Visual Studio.

`CARROT_LD` names a linker, and `CARROT_LD=platform` goes back to the platform's own. `CARROT_CC` names the C compiler
driver to link through (`cc` by default; Windows uses none unless you set it).

## Debugging individual tests

`carrot debug --test parser.parse .` selects an exact test path before considering longer paths.
If no full path matches, a unique substring is accepted; ambiguous substrings list the matching
qualified paths and indices without starting a debugger. Numeric selectors still name a zero-based
index. Add `--test-exact` to require the literal path, including a numeric test name. Grouped test
paths use the same qualifiers as `carrot test --list`. The editor's Debug test lens uses exact paths.

## All commands

Every subcommand listed by `carrot --help` (run `carrot help <command>` for its flags):

| Command | Alias | Summary |
| --- | --- | --- |
| `carrot build` | `b` | Compile a file or package into an executable |
| `carrot run` | `r` | Build a program and run it |
| `carrot test` | `t` | Build and run the `test` blocks of a file or package |
| `carrot check` | `c` | Type-check and run memory checks without generating code |
| `carrot new` | `n` | Create a new package directory |
| `carrot init` | `i` | Create a package in an existing directory |
| `carrot add` | `a` | Add a path or git dependency to `carrot.toml` |
| `carrot remove` | `rm` | Remove a dependency from `carrot.toml` and update `carrot.lock` |
| `carrot fmt` | `f` | Format source files |
| `carrot lint` | `l` | Report common mistakes and style issues, and fix them |
| `carrot fix` | `fx` | Apply machine-applicable compiler and lint fixes |
| `carrot doc` | `d` | Generate documentation for a package |
| `carrot std` | — | Serve the standard library's documentation on localhost |
| `carrot bench` | `bn` | Build and measure `bench` blocks |
| `carrot watch` | `w` | Rerun `check`, `build`, `test`, or `run` on source changes |
| `carrot repl` | `rp` | Start an interactive session |
| `carrot debug` | `dbg` | Build with debug info and launch a debugger |
| `carrot profile` | — | Sample CPU time and write a flame graph or profile |
| `carrot fuzz` | `fz` | Build and run a `fuzz` target with libFuzzer and ASan |
| `carrot clean` | `cl` | Remove build outputs (and caches with `--cache`) |
| `carrot ssr` | `s` | Structural search and replace across a package |
| `carrot refactor` | `rf` | Extract, inline, change a signature, or move an item |
| `carrot expand` | `xp` | Print source after constants, derives, defaults, and operators |
| `carrot asm` | `as` | Print assembly or LLVM IR of one function with its source |
| `carrot bloat` | `bl` | Report binary size by function, module, package, and generic |
| `carrot explain` | `ex` | Print the reference entry for an error code or lint |
| `carrot package` | `pk` | Write a reproducible package archive to `target/package` |
| `carrot release` | — | Build, smoke-test, package, and checksum a compiler release archive (`docs/releasing.md`) |
| `carrot vendor` | `v` | Copy git dependencies into `vendor/` for offline builds |
| `carrot install` | `in` | Build and install binary targets into `<root>/bin` |
| `carrot update` | `up` | Update dependencies in `carrot.lock` within requirements |
| `carrot tree` | `tr` | Print the dependency tree of a package |
| `carrot metadata` | `md` | Emit machine-readable JSON metadata for tooling |
| `carrot login` | `lg` | Save a registry authentication token |
| `carrot logout` | `lo` | Remove saved registry credentials |
| `carrot publish` | `pb` | Validate, package, and publish to a registry |
| `carrot yank` | `yk` | Mark a published version as yanked (or `--undo`) |
| `carrot search` | `sr` | Search the package registry |
| `carrot owner` | — | Manage owners of a local registry package |
| `carrot info` | — | Show registry package information |
| `carrot uninstall` | — | Remove installed package binaries |
| `carrot bindgen` | `bg` | Generate bindings from a C header or Rust crate, or export a C header |
| `carrot interop` | — | Generate a typed dispatcher and client bindings for annotated functions |
| `carrot lsp` | — | Run the language server on stdin/stdout |
| `carrot dap` | — | Run the debug adapter on stdin/stdout |
| `carrot commands` | — | List every command alphabetically |
| `carrot completions` | — | Print shell completion scripts (`bash`, `zsh`, `fish`, `powershell`) |
| `carrot man` | — | Print manual pages in roff format |
| `carrot help` | `h` | Print help for a command |

## Where to read more

The complete behavior of each command is in the repository's specification:
[build tool](https://github.com/RicardoMilos7/carrot/blob/main/spec/build-tool.md),
[check](https://github.com/RicardoMilos7/carrot/blob/main/spec/check.md),
[test runner](https://github.com/RicardoMilos7/carrot/blob/main/spec/test-runner.md),
[formatter](https://github.com/RicardoMilos7/carrot/blob/main/spec/fmt.md),
[lint](https://github.com/RicardoMilos7/carrot/blob/main/spec/lint.md), and
[packages](https://github.com/RicardoMilos7/carrot/blob/main/spec/packages.md). The
[language reference](/reference/language-spec/) lists every specification file.


## Smaller native or Wasm builds

Use `carrot build --release -Os` to favor smaller code, or `-Oz` for LLVM's stricter
minimum-size function policy. Neither flag changes overflow checks, debug assertions, or
the selected target. To keep a size build alongside a normal release:

```toml
[profile.compact]
inherits = "release"
opt-level = "z"
```

Build with `carrot build --profile compact`. Compare the stripped binaries on your
actual target: optimizing for size may trade throughput for bytes.

### Targeting a known machine

If every machine you deploy to supports x86-64-v3, set
`target-cpu = "x86-64-v3"` in the same profile table. Choose
`"generic"` (the default) for portable distributions. `"apple-m1"`
is a named AArch64 baseline. The compiler checks the target architecture
but does **not** check the CPU of the machine that eventually runs the binary.

For a known fleet you can also promise individual instructions:
`target-features = "+sse4.1,+pclmul,+sha"` on x86-64, or
`target-features = "+simd128"` for Wasm engines that all support SIMD.
The compiler rejects unknown names and options for the wrong destination. Leave
the string empty for portable deployments: a nonempty setting can place those
instructions anywhere in the program, not just inside runtime-dispatched kernels.
Features and CPU name are inherited independently. Different settings never reuse
incompatible objects or package code.

### Inspecting experimental codegen-unit reuse

For a native LLVM **package executable** compiled with library code inline, set
`CARROT_UNIT_IR_CACHE=1` and `CARROT_TRACE_UNIT_IR=1` to see which directly lowered
units reuse bitcode on a rebuild. A line such as `unit-ir hit 2` means unit 2
skipped lowering, not that every stage of the build was cached. For example, changing `x + 12`
to `x - 11` in a unit-local function with debug assertions off need not lower the other units. Release inlining,
changed source locations and changes to shared types or flags can invalidate
multiple units. Leave the feature unset for normal builds; archive/link builds
aren't opted in by this setting.


For a release profile, `cold-units = true` in its `[profile.<name>]` table opts into
placing one-shot initialization and functions that only panic in a separate O1 unit.
Multi-unit O2/O3 executable builds are eligible; other builds stay uniform.
Use `carrot build --profile <name> -v` to see the level used by each unit.

Package builds reuse unchanged codegen unit objects under `target/carrot/<profile>/objects/`.
A shared library also links cached dependency archives when the build settings allow it.
With `-g`, Carrot keeps separate objects with debug information and relinks on every build
so the debugger files match the output. On macOS the `<output>.dSYM` bundle is written beside the
output, including a shared library copied to `-o`, with its DWARF file named after the output.
Debug builds compile dependency code with source locations instead of using the ordinary archives.

A large release program is split into codegen units that compile in parallel. `codegen-units = 1` in a
`[profile.<name>]` table keeps it whole, which gives the optimizer the most to work with and takes longer to build.

At O0, an uninstrumented build can also combine a statically in-bounds loop comparing two
fixed byte arrays into a bulk comparison. The first two bytes still reject mismatches early,
and extra effects or a dynamic bound keep the original loop. This does not change the result
or skip return cleanup.

A plain counted loop assembling or scattering every byte of a little-endian
16/32/64-bit word can likewise become one unaligned operation at O0. The loop
must prove every access and shift in range, preserve a nonzero accumulator, and
not alias it with the bytes. A forward byte copy becomes a bulk move only when
the direction preserves its results: a rightward overlapping copy still propagates
bytes in source order. Debugger and sanitizer builds keep the original loops.

## Comparing remaining safety checks

Use `carrot profile --static app.ct --json -o checks.json` to see which compiled functions still contain
bounds, overflow, division or shift failure paths. This mode does **not** run the app. Add `--release` for the
release pipeline, or `--max-checks 12` to fail a CI step above twelve surviving panic/check sites.

Save a comparison point with `carrot profile --static app.ct --json -o before.json`. After your change,
`carrot profile --static app.ct --baseline before.json --max-extra-checks 0` allows fewer or the same
number of checks, but exits unsuccessfully if the total increased. Use the same entry point; mismatched
features, target or profile are rejected. Add `--json` to see which categories changed.

Zero sites in a function is not a proof of panic freedom:
indirect calls and platform runtime routines are not analyzed. Spills without backend evidence appear as null.


To guard a hot path without relying on wall-clock timing, run `carrot test --max-heap-allocs 0`, or
`carrot bench --metrics --save-baseline main` followed by `carrot bench --baseline main --fail-on-regression 5`.
A baseline is saved in the package's `target/carrot/bench/<name>.json`, or the workspace root's for a member.
Saving with `--bench <target>` updates that target's entries and keeps the others.
An allocation budget is per test or bench invocation, not the sum of the suite. `--max-heap-bytes` limits
requested bytes and `--max-buffer-copies` limits nonempty copy operations. For benches, counters come from
one invocation of a separate executable; they never include warmup or change the timed binary.
Use `--format json` for named metrics; a metric that could not be collected is `null`, not zero.

Native Linux x86-64/ARM64 can also report the measured thread’s retired user instructions in that probe.
It uses an ordinary unprivileged hardware counter when permitted. Denied or multiplexed counts stay
unavailable; there is no need to change system permissions to run a bench.

## Resident analysis service (experimental)

On Unix and Windows, start a local analysis process with `carrot daemon start`, inspect a program with
`carrot daemon check path/to/app.ct`, inspect a package's test declarations with `carrot daemon test-check path/to/package`,
and stop it with `carrot daemon stop`. JSON replies include diagnostics and body-reuse counts. The process refreshes source
files and the dependency graph before each analysis. It keeps two entry roots warm, so alternating between an
app and a library does not discard the other project's analysis. A third root evicts the least recently used
one; both roots share one checked-body budget. The daemon checkpoints successful revisions when switching
roots or shutting down. An erroneous or cancelled recheck cannot advertise an old success. The daemon
itself runs no build scripts, executable programs or tests.
`carrot daemon serve --stdio` is available for tools that embed the compiler.

To use the daemon for normal commands, set `CARROT_DAEMON=1` in the shell that runs Carrot:
```sh
carrot daemon start
export CARROT_DAEMON=1             # PowerShell: $env:CARROT_DAEMON = "1"
carrot check . --offline
carrot check . --tests
carrot watch check . --no-clear
carrot daemon stop
```

Source-only packages, including the current directory, and absolute standalone files can reuse warm
type and ownership checks. `--release`, named profiles, test mode and lockfile rules still apply. Cross
targets, nondefault features, build scripts, foreign generators and advanced reports fall back to
the regular compiler. `watch check` can ask the daemon without launching a new compiler for each edit.

When there is no up-to-date executable or normal package memo, `build`, `run` and `test` can start from an
already-checked program's memo. They still compile and link normally, and `run` and `test` still execute
locally. A clean check is **not** a passing test. The integrated `carrot lsp` can use the same startup hint
while keeping unsaved editor buffers authoritative. A missing or incompatible daemon, a damaged memo or a
different mode cannot make stale code pass. To see which path was used, set `CARROT_TRACE_DAEMON=1`.
See QL16 in the query specification for the protocol and its limits.

### Test verdicts

`carrot test --changed` skips tests whose previous pass and transitive inputs are proven unchanged.
With `CARROT_DAEMON=1`, eligible test results can be looked up in batches by the resident service. It verifies
the same receipts as the standalone runner; deleting a receipt or failing the test prevents replay, even
while the daemon stays up. Set `CARROT_NO_VERDICT_CACHE=1` to force execution. See
[Warm tests and changed-only runs](/guide/testing/#warm-tests-and-changed-only-runs).

After a declaration edit, the compiler can reuse small functions that call named functions, read scalar constants or project scalar fields from plain records. Adding a different record or moving a function does not by itself invalidate these bodies. Changing an imported function’s signature, a used field type or a used constant rechecks its consumers. Calls through traits, borrow summaries and other dependencies that cannot be proven unchanged still take the ordinary checking path.

### Choosing a development backend for tests

`carrot test --doc --backend llvm` forces LLVM. On a compiler built with the Cranelift feature,
`carrot test --doc --backend cranelift` builds eligible uninstrumented O0 examples on native Linux
(x86-64/ARM64), macOS (including Apple silicon), and Windows MSVC x64
and reports unsupported examples rather than silently using LLVM. Without an override, only native Linux x86-64
tries this backend automatically. Each runnable example still executes in its own child process with the usual output checks and timeout.

Use `carrot test --lib --backend cranelift -v` to exercise Cranelift on the ordinary test blocks in a package.
Cranelift builds the reachable pure 32/64-bit integer helpers it supports, and the standard LLVM dispatcher
calls those functions. Strings, structured test failures, timeouts, snapshots and leak checks keep the normal
runtime. The verbose report says how many helpers used Cranelift. If none qualify, an explicit request
reports that instead of silently passing with LLVM. Use `--backend llvm` as a comparison.

### Production-only library checks

A static or shared library artifact contains the library's production declarations and
dependencies, not its `test` blocks or development-only dependencies. This matters when
a library is portable but its tests use the filesystem or another host facility:

```sh
carrot check . --lib --no-tests --target wasm32-browser
# For a source library (no native static/shared [lib] kind):
carrot build . --lib --target wasm32-browser -o library.ctlib
carrot test . --lib
```

The first command checks the production library without linking, and the second builds
its supported source-library artifact. Native static/shared library artifact kinds remain
unsupported by the browser target: convert a portable Carrot dependency to a source library
and link it into the browser program instead. The last runs the library's tests on the host. A regular
`carrot check --lib` still checks the test declarations as before; adding `--no-tests`
does not permit native-only operations reached from a browser export or from a consuming
browser program. The ordinary reachability-based capability rules still apply.

## Optimize one package during development

Keep the game at the default development level and optimize an engine dependency in the same native binary or shared library.

```toml
[profile.dev.package.engine]
opt-level = 2
```

Choose 0 through 3, "s" or "z". A generic function follows the package defining it.
Overflow checks and debug assertions are independent. Use partitioned LLVM code generation.
Single-object output, LTO, static archives, instrumentation, Cranelift and WebAssembly do not support
this setting. For non-debug builds, `CARROT_UNIT_IR_CACHE=1` enables reuse of eligible unchanged units.

## Concurrent package edits

If `carrot add`, `remove` or `update` reports a concurrent save, inspect both `carrot.toml` and
`carrot.lock` before retrying. The command checks for changes since it read the files.
An editor should also verify its approved contents immediately before invoking the command.
The two file replacements are separate. A failed rollback requires manual review.
