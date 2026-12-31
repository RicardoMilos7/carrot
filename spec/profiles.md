# Build profiles

A profile is the set of settings a build compiles with: the optimization level, whether debug information is
emitted, whether debug assertions and integer-overflow checks are on, and the panic strategy. The switch used to be
one `--release` flag; issue #339 replaced it with named profiles that a package can define and customize. The
behavior is `spec/profiles.md`; the tests are `carrot_test_driver check_profiles`, plus the unit tests in
`crates/carrot_driver/src/profile.rs`.

## BP1. The built-in profiles

Five profiles exist without a manifest:

| Profile | `opt-level` | `debug` | `debug-assertions` | `overflow-checks` | `panic` | Default for |
| --- | --- | --- | --- | --- | --- | --- |
| `dev` | 0 | false | true | true | abort | `build`, `run`, `check`, `fuzz`, `debug` |
| `release` | 2 | false | false | false | abort | `--release` |
| `test` | 0 | false | true | true | abort | `carrot test` |
| `bench` | 2 | false | false | false | abort | `carrot bench` |
| `profiling` | 2 | true | false | false | abort | `carrot profile` |

`test` inherits `dev`; `bench` and `profiling` inherit `release` (`profiling` turns `debug` on and forces frame
pointers, `spec/profile.md`, PF2). A package customizes a built-in by writing a `[profile.<name>]` table; it may
change every setting but not `inherits` (BP2).

`debug` is the source-level debug information `-g` also turns on. It is off in every built-in profile, so a normal
build is byte-for-byte what it was before profiles existed; `-g` and a profile's `debug = true` both turn it on.
`debug-assertions` keeps `debug_assert*` calls and error trace frames (`spec/errors.md`, ERR7). `overflow-checks` makes `+`, `-`, `*`, negation, and `MIN / -1`
panic on overflow; when it is off they wrap, and compile-time evaluation follows the same rule
(`spec/const-eval.md`, CE1).

Source reads the profile through constants of the standard library's `build` module: `build.profile` (`Dev`,
`Release`, `Test`, `Bench`, or `Custom`), `build.profile_name`, and `build.debug`, the `debug-assertions` setting
(`spec/const-eval.md`, CE4a; issue #398).

`panic = "abort"` is the only strategy: a Carrot panic writes its message and ends the process, so `unwind` is
rejected with an explanation rather than accepted and ignored.

## BP2. Custom profiles

A package defines a profile in its `carrot.toml`:

```toml
[profile.fast]
inherits = "release"
opt-level = 3
overflow-checks = true
```

- `inherits` is required, and names a built-in profile or another custom one. A custom profile that inherits
  `dev` starts with every `dev` setting and changes only the keys it names.
- The inheritance graph is acyclic; a cycle is an error that prints the chain.
- A profile setting the parent does not name is inherited unchanged.
- Only the entry package's `[profile...]` tables are read. A dependency's tables are ignored, as in Cargo, so a
  dependency cannot change the build it is part of.

## BP3. Settings

A `[profile.<name>]` table accepts exactly these keys:

| Key | Values | Default |
| --- | --- | --- |
| `inherits` | a profile name (custom profiles only) | required for a custom profile |
| `opt-level` | `0`, `1`, `2`, `3`, `"s"`, `"z"` | inherited |
| `cold-units` | `true` or `false`: split one-shot initialization and panic-only leaves into a separate O1 unit | inherited; false by default |
| `codegen-units` | a number from 1 to 256: into how many units the program is split and compiled in parallel | inherited; by the program's size |
| `target-cpu` | `"generic"` or a supported named baseline (see [SIMD](simd.md)) | inherited; built-ins use `"generic"` |
| `target-features` | comma-separated additional instructions (see [SIMD](simd.md#whole-program-cpu-baseline)); an empty string clears inherited features | inherited; empty by default |
| `debug` | `true`, `false` | inherited |
| `debug-assertions` | `true`, `false` | inherited |
| `overflow-checks` | `true`, `false` | inherited |
| `panic` | `"abort"` | `abort` |

`opt-level` maps to LLVM's default pipelines. Numeric levels are O0–O3; the strings `"s"` and `"z"`
select Os (optimize for size) and Oz (optimize more aggressively for size). LLVM 23 uses its
O2 pipeline plus function-level `optsize`/`minsize` to implement these modes. An unknown key, a value of the wrong type, an unsupported `opt-level`, and
`panic = "unwind"` are errors reported at the entry's line. Every profile table the entry manifest writes is
validated, not only the selected one, so a typo cannot hide in an unused profile; the first error in file order is
reported. A package that names a profile that does not exist sees a usage error that lists the profiles available
(the built-ins and the ones the manifest defines).

On x86-64, levels 1 to 3 start innermost loops at a multiple of 32 bytes. LLVM's own 16 let the speed of a loop
depend on the size of unrelated code before it. Level 0 and the size levels add no such padding. Test:
`an_inner_loop_starts_a_block_unless_the_code_is_for_size` (`crates/carrot_codegen/src/lib.rs`).

The `opt-level` of a `[profile.<name>]` table is the level a build with that profile uses. The command line can
replace it for one invocation with `-O` (BP4). A profile with no `opt-level` keeps its built-in level: 0 for `dev`
and `test`, 2 for `release` and `bench`.

## BP4. The command line

`--profile <name>` selects a profile on `build`, `run`, `test`, `bench`, `check`, `fuzz`, and `debug`.
`--release` is exactly `--profile release`; giving both is an error unless the name is `release`.

The default is the profile the command's name suggests (BP1): `build` and `run` use `dev`, `test` uses `test`,
`bench` uses `bench`, and the others use `dev`. `carrot watch` passes the arguments through, so it selects the
same profile as the command it reruns.

`-O<n>` sets the optimization level of one invocation: `-O0`, `-O1`, `-O2`, `-O3`, `-Os`, or `-Oz`, or `-O <n>` (issue #289).
It takes the commands `--profile` takes, and `carrot watch` passes it through. It replaces the `opt-level` of the
selected profile, however the profile was chosen, and changes nothing else (BP5). `-O2` is the level `release` and
`bench` use; it does not select them. An unknown level is a usage error, as is an `-O` with no level, and two
`-O` options that name different levels, as `--release` with another `--profile` is. A repeated `-O` with the same
level is accepted.

`carrot asm` and `carrot bloat` keep their `--debug` switch, which selects `dev` instead of their `release`
default; `carrot repl` keeps `--release`. They do not take `--profile` or `-O`.

## BP5. What a profile changes

A profile changes code generation deterministically:

- `opt-level` sets the target machine's optimization level and the LLVM pass pipeline.
- `codegen-units` replaces the number of units the compiler picks. `1` lets the optimizer see the whole program at once,
  for the fastest code and the slowest build. `CARROT_CODEGEN_UNITS` overrides it for one build. A unit no
  function falls into is left out (issue #2078).
- `debug` adds DWARF/CodeView metadata, the same as `-g`.
- `debug-assertions` removes or keeps `debug_assert*` calls and error trace frames.
- `overflow-checks` emits or removes the overflow checks of arithmetic.
- `panic` is fixed to `abort`.

The optimization level and the checks are independent (issue #289). `opt-level` and `-O<n>` choose the LLVM pipeline
and the target machine, and nothing else: `overflow-checks` and `debug-assertions` keep the value the profile gives
them at every level. So `dev -O3` still panics on overflow, `--release -O0` still wraps, and an optimized build has
exactly the checks its profile asks for. The built-in `release` and `bench` profiles turn both checks off, as they
always have; a profile that wants them in an optimized build sets `overflow-checks = true`, as the `fast` example in
BP2 does. No check is removed or added by a level.

Two builds of one program with two profiles that differ only in a setting that does not affect it (for example,
`debug` with optimization off) differ only in the metadata. The generated code of a program whose source has no
overflow, assertion, or debug-information consequence is otherwise the same.

## BP6. Output directories and caches

The directory under `target/carrot/` names the profile's *output*, not its settings: `dev` and `test` write
`debug`, `release` and `bench` write `release`, and a custom profile writes its own name.

- A build script's cache key contains the settings (`opt-level`, `debug`, `debug-assertions`,
  `overflow-checks`, `panic`), not the profile name (`spec/build-scripts.md`, BS5). `dev` and `test` therefore
  share a script run while they have the same settings, and a custom profile that changes a setting gets its own.
- `CARROT_PROFILE` and a script's `argv[2]` name the same directory (`spec/build-scripts.md`, BS3).
- `carrot test --failed` keeps `test-failed.txt` in `<package>/target/carrot/<profile>/`, so the default `test`
  profile keeps it in `debug/`, as it always has.

## BP7. Per-package overrides

The program is compiled and linked as one binary, so `opt-level`, `codegen-units`, `debug`, and `panic` are properties of the whole
build. Two settings can differ per package, because they are decided at each operation:

```toml
[profile.release.package.crypto]
overflow-checks = true
debug-assertions = false
```

A `[profile.<name>.package.<package>]` table accepts `overflow-checks`, `debug-assertions` and
`opt-level` (0, 1, 2, 3, "s" or "z"). Profiles inherit these keys independently. Optimization overrides
must name a source package present at code generation. The deepest containing package directory wins.
Generic instances follow their definition. Local closures and glue follow the unit using them. Runtime
code and functions without a matching package use the build level, including any command-line override.
No function body is imported across levels for inlining. The standard library retains the build level.

Use partitioned native LLVM executables or shared libraries. A build requiring one module (including
LTO, instrumentation or single-object output), static archives, WebAssembly and Cranelift cannot honor
the override and must report an error. Rebuild source bodies instead of linking prebuilt package code.
Effective levels and target CPU enter cache identity. Debug builds emit line information per unit.
With `CARROT_UNIT_IR_CACHE=1`, eligible non-debug shared builds can reuse verified dependency objects
when a private entry body changes. Changing declarations, shared compiler inputs or exported bodies
can invalidate multiple units. See `tests/check_package_profiles.py` for the shared-library reload test.

The compile-time interpreter evaluates the whole program with the profile's settings, not the per-package overrides;
those affect generated code only. This is the one place where a per-package setting is not observable in a
compile-time result.

## BP8. What is not a profile setting yet

`lto`, `strip`, `incremental`, `panic = "unwind"`, are not profile
settings. `--lto`, `--strip`, and `-j` stay command-line options, because they change the link or the build's
parallelism rather than the meaning of the code.

## Tests

`carrot_test_driver check_profiles` runs fixture packages and checks:

| Check | Covers |
| --- | --- |
| the default `dev` build panics on overflow, and `--profile release` wraps | BP1, BP5 |
| a custom profile that inherits `dev` and sets `overflow-checks = false` wraps | BP2, BP3 |
| `--release` and `--profile release` produce the same outcome | BP4 |
| `codegen-units = 3` splits a small program, and `0` is an error | BP3, BP5 |
| `debug-assertions` decides whether `debug_assert` runs in a build and in a test | BP1, BP5 |
| `[profile.test] overflow-checks = false` changes `carrot test` | BP4 |
| a per-package override turns checks on for a dependency's function only | BP7 |
| a package optimization override naming a missing package fails at build time | BP7 |
| an unknown profile, an unknown setting, a bad value, `panic = "unwind"`, and an inheritance cycle fail with stable messages | BP3, BP4 |
| the `--help` of `build` lists `--profile` and `-O` | BP4 |
| `-O0` is the default `dev` IR, `-O2` and `-O 2` match each other and differ from `-O0` | BP4, BP5 |
| `[profile.dev] opt-level = 2` builds the level the manifest names, and `-O0` replaces it | BP3, BP4 |
| `dev -O3` still panics on overflow, and `--release -O0` still wraps | BP4, BP5 |
| `-O4`, `-O` with no level, and `-O1 -O2` are usage errors (exit 2) with stable messages | BP4 |

The unit tests in `crates/carrot_driver/src/profile.rs` cover the built-in table, inheritance, cycles, and the
`opt-level` mapping without a compiler run.

## Checked arithmetic and local range proofs

A checked profile can omit a guard only if the compiler proves it cannot fail. For example,
multiplying two `i8` values after widening both to `i32` cannot overflow `i32`. Similarly,
`table[i & 7]` needs no dynamic bounds check when `table` is a fixed array of eight
elements. The proof uses the target's integer widths and a bounded analysis of already
evaluated expressions; it does not guess ranges for mutable locals. Division by zero,
signed minimum divided by -1, invalid shifts, and out-of-range indices retain their
normal checks whenever the corresponding condition cannot be ruled out.

The load of an enum's tag carries LLVM `!range` metadata with the number of variants, in every profile: safe code can
store no other tag. `check_codegen_opt` checks it on a 64-variant enum.


### Opting into cold units

```toml
[profile.compact-build]
inherits = "release"
cold-units = true
```

A multi-unit O2/O3 executable groups its non-exported static initializer and functions whose
only expression is a panic into one O1 unit. Main, exported functions and all other definitions
keep the requested level; a name like `cold` alone does not classify anything. The stable
partition depends on symbols, not worker count. Verbose output reports the actual level per
unit. Single-module, LTO, archive, O0/O1 and size-oriented builds stay uniform. Leave this option
off unless measuring your application shows a worthwhile compile-time / runtime tradeoff.

At O0 without debugger instrumentation, an exclusive literal range filling a fixed byte array with a literal can lower to a bounded memset, including an empty or partial range. The same bounds proof can turn a same-index byte copy between two distinct local array allocations into a single memcpy. Unknown aliases, out-of-bounds, and effectful loops retain their original ordering and guards. Neither rewrite skips a source effect, a debugger step or a scheduler poll. A widened signed negation omits the overflow guard only when the operand excludes the signed minimum.

When an `if` edge proves `i < xs.len()`, checked indexing into that array or slice can omit a
second check on that edge. This covers either operand order and the complementary `else` after
`i >= xs.len()`. A mutable index, reference indirection or reassignable slice keeps the check.


An uninstrumented O0 build can also recognize the specific loop
`for i in lo..hi { if a[i] != b[i] { return false } }` over two fixed byte arrays.
Both bounds must be integer literals, the full exclusive range must fit both arrays,
and the loop must not lose a scheduler poll. For ranges of at least 16 bytes the first
two comparisons still reject mismatches immediately; the suffix uses the target's
existing `memcmp` ABI. Early return retains the original destruction order. Slices,
offsets that differ, extra effects and unproved bounds retain ordinary code.

O0 can collapse a counted little-endian gather or scatter into an unaligned
16/32/64-bit operation only if its exclusive constant bounds prove one access to
each consecutive byte, in range, with a matching shift of 0, 8, … on every lane.
Every intermediate cast and integer operation is checked on the actual induction
interval. The accumulator is ORed with the loaded word (not overwritten). The
array and scalar must have demonstrably independent storage. This is not a
rewrite of arbitrary unrolled byte expressions; a debugger, sanitizer, extra
side effect, skip/partial/repeated lane, or possible wrap retains original code.

The same affine proof recognizes fixed-array forward copies, including through a
direct array reference. Disjoint spans use memcpy; a leftward overlap uses
memmove. Rightward overlaps **retain sequential propagation**, not memmove.
