# Toolchain, Packages, and Testing

Docs: the [CLI reference](https://ricardomilos7.github.io/carrot/reference/cli/) and the
[testing guide](https://ricardomilos7.github.io/carrot/guide/testing/); `carrot help <command>` lists every flag.

## Package Layout and Modules

```text
my_app/
  carrot.toml
  carrot.lock          (created when dependencies or official packages are used)
  src/
    main.ct            (binary entry point; or lib.ct for a library)
    util.ct            (module `util`)
    net/
      client.ct        (module `net.client`)
```

- Every `.ct` file under `src/` is a module; its path from `src/` is its
  module name (`src/net/client.ct` -> `net.client`).
- `use util` imports the module (`util.helper()`); `use util.{helper}` imports
  the symbol directly; `use net.client as c` aliases it.
- Items are public within their package by default; `priv` hides an item from
  other packages.
- There is no `pub`. A library's modules are reachable by path
  (`use mylib.net.client.Client`), and a `use` in `src/lib.ct` re-exports what it
  imports (`use net.client.{Client}` makes `use mylib.Client` work); `priv use`
  there does not re-export.

### `carrot.toml`

```toml
[package]
name = "my_app"
version = "0.1.0"
edition = "2027"            # the default; `carrot new` writes it

[dependencies]
geo = { path = "../geo" }
```

- Add dependencies with `carrot add <name> --path <path>` or
  `carrot add <name> --git <url>`.
- **Never** add official packages (`json`, `http`, `turnip`, `radish`, ...) to
  `carrot.toml`, and do not `carrot add` them; just write `use json`.
- `[target.windows.dependencies]` (or `linux`, `macos`, `unix`, `wasi`,
  `browser`, `android`, `ios`) limits a dependency to a platform. `[patch]`
  replaces one, and `[features]` makes one optional.
- Registry packages of other languages: `carrot add <alias> --foreign npm`
  (or `pypi`, `crates`, `maven`), then `carrot fetch`.
- Commit `carrot.lock`; use `--locked` in CI.

## Essential CLI Commands

| Command | Alias | Purpose |
| --- | --- | --- |
| `carrot check .` | `c` | Type-check and memory-check without codegen (fastest) |
| `carrot build .` | `b` | Compile executable (`-o <out>`, `--release`, `--target <triple>`) |
| `carrot run .` | `r` | Build and run (`carrot run file.ct -- arg1`) |
| `carrot test .` | `t` | Compile and run `test` blocks (`--list`, `-j 1`, filter arg) |
| `carrot bench .` | `bn` | Run `bench` blocks (`--save-baseline`, `--baseline`) |
| `carrot fmt .` | `f` | Format code in Carrot's single canonical style (`--check`) |
| `carrot lint .` | `l` | Run lints (`--fix` to apply safe fixes, `--explain <lint>`) |
| `carrot fix .` | `fx` | Apply machine-applicable compiler + linter fixes |
| `carrot doc .` | `d` | Generate HTML + JSON documentation site (`--serve [--port <n>]` to serve it on localhost) |
| `carrot std` | — | Serve the standard library docs on `127.0.0.1` (a free port unless `--port`), offline; also `carrot doc --std --output-format json` for machine-readable API |
| `carrot watch test .` | `w` | Rerun `check`, `build`, `test`, or `run` when sources change |
| `carrot debug .` | `dbg` | Build with debug information and start the debugger |
| `carrot profile .` | — | Sample CPU time and write a flame graph |
| `carrot fuzz . <name>` | `fz` | Fuzz a `fuzz` item with libFuzzer |
| `carrot repl` | `rp` | Interactive session |
| `carrot tree`, `update`, `remove` | `tr`, `up`, `rm` | Inspect and change dependencies |
| `carrot audit`, `carrot deny` | — | Vulnerabilities; license and source policy |
| `carrot ssr`, `carrot refactor` | `s`, `rf` | Structural search and replace; extract, inline, move |
| `carrot install --path <dir>` | `in` | Build and install a package's commands |
| `carrot bindgen`, `carrot interop` | `bg`, — | Bindings from C or Rust; bindings for other languages |
| `carrot expand .` | `xp` | Show source after comptime, derives, defaults, and operators |
| `carrot explain <code>` | `ex` | Print reference entry for an error code (e.g. `E0100`) |
| `carrot lsp` | — | Start the Language Server Protocol server on stdio |

Use `carrot help <command>` for full flags.

### Targets and Optimization

- `--release` optimizes for speed; `-Os` and `-Oz` optimize for size. A custom
  `[profile.<name>]` in `carrot.toml` is chosen with `--profile <name>`.
- `--target <triple>` cross-compiles: Linux, macOS, and Windows on x86-64 and
  arm64, WASI, `wasm32-browser`, `aarch64-linux-android`, `aarch64-apple-ios`,
  and `aarch64-apple-ios-sim`. The linker and SDK of that platform are needed.

### Lints

Set levels in `[lint]`, and list the lints with `carrot lint --list`. For one
place, put a comment on the line above. Prefer `expect`, which reports when the
lint no longer fires:

```carrot fragment
// lint: expect(unused_mut, reason = "the next change writes to it")
let mut total = 0
```

A package can have its own lints in `lints/<name>.ct`, written against
`std.lint`.

## Testing and Leak Checking

- `carrot test` compiles tests with a **checking allocator**: any memory leaked
  during a passing test fails the test and reports the allocation site.
- Doc comments (`///`) containing ` ```carrot ` blocks are compiled and run as
  doctests.

```carrot
fn add(a: i32, b: i32): i32 {
    a + b
}

fn fail_now() {
    panic("boom")
}

test "addition works" {
    assert_eq(add(2, 3), 5)?
    assert_ne(add(2, 3), 6)?
    assert(add(0, 0) == 0)?
}

#[should_panic("boom")]
test "expected panic" {
    fail_now()
}

test "zero extra allocations after reserve" {
    let mut s = String.with_capacity(16)
    let before = __alloc_count()
    s.push_str("carrot")
    assert_eq(__alloc_count() - before, 0)?
}
```

Test attributes go before the test, as `#[...]`:
- `#[should_panic]` or `#[should_panic("substring")]`
- `#[ignore]` (run with `carrot test --include-ignored`)
- `#[timeout(ms)]`

`carrot check . --tests` type-checks the `test` blocks without running them; a
plain `carrot check .` or `carrot build .` skips them.

### Performance budgets

Use `carrot test . --metrics` to discover an existing test's allocation count, requested bytes
(not peak memory), and nonempty buffer-copy count. `--max-heap-allocs N`, `--max-heap-bytes N`,
and `--max-buffer-copies N` each enforce an **inclusive limit per test**, not a suite-wide total.

For an ongoing comparison run these in a package directory, not on a single `.ct` file:

```sh
carrot bench . --metrics --save-baseline before
carrot bench . --baseline before --fail-on-regression 5 --format json
```

The baseline enables the counter probe automatically. It measures **one body invocation** in a
separate executable, not the timed loop; hardware instruction counts are `null` when unavailable.
Never treat `null` as zero or publish a timing change without a representative workload.

## Testing and Fixtures

Each test runs in **its own process, in a fresh, empty temporary directory**
that is removed afterwards. It is **not** the package root, so a test cannot
read `carrot.toml`, `src/`, or a `testdata/` folder by a relative path, and two
tests never see each other's files. `TMPDIR`, `TMP`, and `TEMP` point at the
same directory, and `env.args()` belongs to the runner.

Build the files a test needs inside the test:

```carrot
fn count_lines(path: str): Result<usize> {
    let text = io.read_to_string(path)?
    Result.Ok(text.lines().count())
}

fn main() {
    println("ok")
}

test "counts the lines of a fixture" {
    fs.create_dir_all("fixture/sub")?
    io.write_file("fixture/sub/a.txt", "one\ntwo\n")?
    fs.write("fixture/raw.bin", "x".as_bytes())?
    assert_eq(count_lines("fixture/sub/a.txt")?, 2)?
    fs.remove_dir_all("fixture")?
}

test "each test starts empty" {
    assert(!fs.exists("fixture"))?
}
```

- Cleaning up (`fs.remove_dir_all`) is optional, since the runner removes the
  directory, but it keeps a test honest when it is run another way.
- For fixed input data, keep it in the test as a string literal, or `embed` it
  from a file beside the source file (`const INPUT: str = embed("input.txt")`
  in `src/`); `embed` reads at compile time, so the working directory does not
  matter.
- Test the logic, not the process: have `main` call a function that takes the
  arguments and the input text (`fn run(args: &List<String>, input: str):
  Result<String>`), and test that function. For `args`, use
  `Cli.try_parse(&split_args("..."))` (see [Command-Line Programs](./cli-programs.md)).

## Formatting Workflow

`carrot fmt` has one style and no options. It writes `struct P : Copy {`,
puts each field on its own line ending in `,`, sorts `use` lists, and expands
one-line `if`/`else` bodies, so code that compiles is often not yet formatted.

1. After editing, run `carrot fmt .` (or `carrot fmt <file.ct>`). It rewrites
   files in place.
2. Then `carrot fmt --check .` writes nothing, prints each file that is not
   formatted, and exits non-zero when there is one. Use it in CI, not as the
   first step: running `--check` right after an edit reports the edited files
   even when they are correct. `carrot fmt --diff .` shows what would change.
3. Run `carrot check .` (or `carrot test .`) after formatting; the formatter
   never changes meaning, but a syntax error stops it.

## Build Scripts (`build.ct`)

A `build.ct` next to `carrot.toml` is a separate program run before the
package compiles, with the package directory as `env.args()[1]` and the output
directory as `env.args()[2]`. Every `.ct` file it writes under
`<out>/src/` becomes a module of the package. Use it to turn manifest data or
other files outside `src/` into constants (`embed` cannot reach `..`):

```carrot fragment
// build.ct
fn main(): Result<()> {
    let args = env.args()
    let manifest = io.read_to_string("{args[1]}/carrot.toml")?
    let mut version = String.from("0.0.0")
    for line in manifest.lines() {
        if let Option.Some(rest) = line.trim().strip_prefix("version = ") {
            version = rest.replace("\"", "")
        }
    }
    io.write_file("{args[2]}/src/manifest.ct", "const VERSION: str = \"{version}\"\n")?
    Result.Ok(())
}
```

```carrot fragment
// src/main.ct
use manifest.VERSION

fn main() {
    println("lines {VERSION}")
}
```

The driver reruns the script only when `build.ct`, `carrot.toml`, the
compiler, or an input listed in `<out>/inputs` changes. A dependency's build
script runs only when the entry package grants it (`[build] allow = ["dep"]`).
