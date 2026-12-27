# #1486: Experimental Cranelift development backend

The optional `cranelift` Cargo feature adds native Linux scalar compilation to
`carrot build --backend cranelift` and `carrot run --backend cranelift`. `carrot run --jit`
uses Cranelift in a child process without producing an object or invoking the system linker.
LLVM remains the only release backend. On x86-64 Linux, a feature-enabled driver tries Cranelift
AOT automatically for a conservative subset of standalone dev programs. `--backend llvm`
always selects LLVM; JIT is never automatic.

This is a checkpoint, not a backend parity claim. It supports a single source file, scalar data and
references, control flow, direct calls and literal output. Explicit selection also supports nonempty local
arrays of plain scalar elements initialized with list literals, with constant in-range reads and writes.
The limit is 4 KiB per array and 16 KiB per function. Whole-array copies and assignments are supported
between same-type named locals; they do not alias. Dynamic indices are limited to the separate
canonical-runtime AOT probe described below. Repeat syntax, aggregate expressions, array parameters
and returns still require LLVM. An element can be borrowed as a scalar place. Explicit
Cranelift rejects programs outside the checked subset. Automatic selection falls back
within the same checked frontend and uses a separate executable cache key. It is narrower than
explicit mode: local arrays, potentially trapping integer operations, assertions, early or repeated
output, and deep or recursive calls use LLVM to preserve runtime behaviour. The original bare program prototype did not cover package builds, the full runtime, FFI or test JIT.
For the subsequent package/test implementation see [mixed native tests](#mixed-native-tests-2031) below. See the native macOS preview below and the
[Windows MSVC x64 preview](cranelift-windows-preview.md) for bare AOT on other hosts.

## Explicit-mode measurements

These measurements predate automatic selection and use checked arithmetic and assertions.
The conservative automatic policy does not select Cranelift for these exact fixtures.

Linux x86_64, AMD EPYC 9V74, LLVM 23.1.8, Cranelift 0.125.4, Rust 1.100.0. All modes ran on
the same feature-enabled driver, built in Rust's `ci` profile with CI debug info disabled.
Each case used one job, nine rotating trials, warmed compiler caches and a source edit per trial.
Every run checked the same expected stdout. Measured wall time includes compilation and the small
program's execution. Values below are medians, with no samples removed.

| Fixture | LLVM | Cranelift AOT | Cranelift JIT |
| --- | ---: | ---: | ---: |
| 8 scalar functions | 84.17 ms | 48.42 ms | 47.40 ms |
| 120 scalar functions | 117.68 ms | 77.08 ms | 78.67 ms |
| Peak RSS, 8 functions | 86.98 MiB | 77.99 MiB | 77.90 MiB |
| Peak RSS, 120 functions | 92.06 MiB | 80.91 MiB | 80.84 MiB |

Median paired wall-time changes against LLVM were -42.0% and -31.2% for AOT, and -49.8% and -33.7%
for JIT, on the 8- and 120-function fixtures respectively. Individual startup samples varied;
this does not show a consistent JIT advantage over Cranelift AOT. It also does not measure large
package builds, cached runs of an unchanged executable, or the execution speed of larger programs.
A three-trial confirmation on the integrated branch's 120-function build measured 114.29 ms
for LLVM, 78.77 ms for AOT, and 75.33 ms for JIT, with the same checked output.

```sh
cargo build --locked --profile ci -p carrot_driver --features cranelift
python3 crates/carrot_bench/compare_development.py target/ci/carrot /tmp/carrot-clif-small.json --functions 8
python3 crates/carrot_bench/compare_development.py target/ci/carrot /tmp/carrot-clif-large.json --functions 120
```

Seven focused backend tests and three driver integration tests exercised codegen parity, computed
reference evaluation order, short writes, unsupported program rejection, and execution of actual
JIT output without a system C compiler. Full conformance and release-backend replacement were
not part of this checkpoint.

## Automatic selection on x86-64 Linux

The x86-64 GNU/Linux release packager enables the backend; source builds can enable the same
behavior with `--features cranelift`. Eligible standalone dev builds then use Cranelift AOT
automatically. The automatic subset is narrower than the explicit preview: it excludes
potentially trapping arithmetic, recursion, nonterminal output and other cases with different
runtime behavior. The ordinary checked front end runs once; a declined program continues
through LLVM. Use `--backend llvm` to override selection. Release builds and tests still use
LLVM, and JIT is never automatic.

An eligible workload of 120 bounded bitwise functions and a String/formatting workload that
must fall back were tested against explicit LLVM in the same binary. Every run matched stdout,
and the verbose runs confirmed which backend was actually selected. The stronger repeat ran
nine alternating pairs on one pinned Linux CPU with warm libraries, and two alternating cold
pairs with fresh Carrot caches. These fixtures differ from the explicit-preview fixtures above.

| Workload and cache state | Explicit LLVM | Automatic mode | Median paired change |
| --- | ---: | ---: | ---: |
| Eligible scalar, warm edit-and-run | 84.83 ms | 50.39 ms | -41.4% |
| Eligible scalar, unchanged file | 11.01 ms | 10.95 ms | -0.2% |
| LLVM fallback, warm edit-and-run | 79.82 ms | 79.65 ms | -0.2% |
| LLVM fallback, unchanged file | 11.94 ms | 11.18 ms | -4.7% |
| Eligible scalar, cold | 10.45 s | 1.23 s | -88.2% |
| LLVM fallback, cold | 10.11 s | 10.19 s | +0.8% |

All nine eligible warm edited runs improved. The unchanged and fallback timings vary at these
scales; these tests check that the existing warm cache and LLVM fallback still work, not that
the fallback got faster. The eligible cold result avoids building the native std archive; it is
not an isolated codegen comparison. Drivers using a bundled archive won't have the same baseline.

```sh
taskset -c 2 python3 crates/carrot_bench/compare_automatic_backend.py   target/ci/carrot /tmp/carrot-auto-warm.json --rounds 9
taskset -c 2 python3 crates/carrot_bench/compare_automatic_backend.py   target/ci/carrot /tmp/carrot-auto-cold.json --rounds 2 --cold-only
```

All seven focused backend tests and five CLI tests passed, including automatic selection,
explicit LLVM, same-output fallback, and unchanged-file cache reuse without invoking a
linker. JIT for `carrot test` and full backend parity remain open.
The release packager was compiled, the CI and required all-feature offline dependency audits passed,
and the explicit AOT/JIT smoke source ran on the feature-enabled driver. A complete packaged
archive and cross-platform release reproducibility run were not performed in this check.

## Local Copy arrays and CI parity

Explicit Cranelift AOT and JIT now run the same bounded local-array fixture as LLVM,
checking initialization order, scalar mutation and element borrows. On one pinned Linux
x86-64 CPU, with one compiler job and nine rotating warm edit-and-run trials, median
wall time was **77.21 ms for LLVM, 41.78 ms for Cranelift AOT, and 37.13 ms for JIT**.
The median paired changes were −44.7% and −52.0% respectively. Median peak RSS
was 87.0, 77.9, and 77.5 MiB. All trials checked the same stdout and the expected
backend trace. This is compile-and-run latency for one small fixture, not a standalone
program throughput measurement or a reason to enable array support automatically.

```sh
taskset -c 2 python3 crates/carrot_bench/compare_development.py \
  target/ci/carrot /tmp/carrot-clif-arrays.json --jobs 1 --rounds 9 \
  --source crates/carrot_driver/tests/dev_backend_cases/local_arrays.ct \
  --expected-line 'array parity'
```

The existing Linux x86-64 CI step now exercises exact output, status, and backend
selection for six positive fixtures, plus explicit rejection of two checked programs
still outside the preview. All nine focused backend tests and twelve CLI tests passed
locally. The hosted CI job was not run for this checkpoint.

Named local array copies and assignments add independent stack storage, not borrowed
aliases or an aggregate calling convention. The copy fixture checks small and larger
snapshots, assignment and self-assignment, and preservation of floating-point bits.
In the same nine-trial warm edit-and-run comparison, medians were **78.88 ms LLVM,
42.94 ms Cranelift AOT, and 37.63 ms Cranelift JIT** (paired changes −46.6% and −52.9%).
The exact-output and backend checks passed; all 11 backend tests and the added
end-to-end array-copy case passed locally. This is coverage of a new source fixture,
not a speedup over the previous Cranelift version, which could not compile it.

## Canonical process runtime probe

On native x86-64 GNU/Linux, an internal AOT-only experiment
(`CARROT_CRANELIFT_RUNTIME_EXPERIMENT=1` with explicit `--backend cranelift`)
links typed helpers from Carrot's existing process runtime. User code is still
generated by Cranelift; the small separate runtime object currently uses the LLVM emitter.
The probe matches ordinary stdout and stderr buffering/flush behavior and the literal
panic header, source snippet, and exit status in the focused fixtures. It does not provide
full frame walking or panic diagnostics for checked arithmetic. Automatic AOT and JIT
do not select the canonical runtime experiment.

Nine rotating warm edit-and-run trials on one pinned Linux x86-64 CPU, one compiler
job, one feature-enabled driver, and the same checked output per backend:

| Fixture | LLVM | Bare Cranelift AOT | Canonical-runtime Cranelift AOT |
| --- | ---: | ---: | ---: |
| Repeated literal output | 77.30 ms | 41.91 ms | 45.99 ms |
| 120 bitwise functions and literal output | 86.31 ms | 47.87 ms | 52.08 ms |

The canonical path was about 39–40% faster than LLVM by paired wall time, but
about 9% slower than bare AOT. Median peak RSS increased about 10 MiB over bare
AOT, close to the LLVM build. Neither comparison is compiled-program throughput
or a general backend parity claim. Runtime support is generated afresh in these
measurements; the cost is why this remains an explicit experiment.

```sh
taskset -c 2 python3 -B crates/carrot_bench/compare_canonical_runtime.py \
  target/ci/carrot /tmp/carrot-canonical-runtime.json
```

The canonical probe also supports dynamic `usize` indices into directly named local
scalar arrays. It evaluates the index once, performs the unsigned extent check before
forming the address, and uses the existing runtime bounds error on failure. Tests
compare read, write, compound assignment, and element borrowing; out-of-range diagnostics
preserve the complete index, including the full-width 64-bit value. Bare AOT, automatic
selection, and JIT still do not accept dynamic indices.

On the exact dynamic array parity fixture, nine alternating warm edit-and-run trials
measured **80.07 ms LLVM versus 49.73 ms canonical Cranelift AOT** (median paired
−39.8%, with exact output and backend checks). Median peak RSS was 87.5 and 88.3 MiB
respectively. This measures the new coverage of a small program, not the throughput
of heavier array workloads. The benchmark command above includes this fixture.

## Native macOS bare AOT preview

A feature-enabled source build accepts explicit `--backend cranelift` for a
standalone dev source on native x86-64 or ARM64 macOS. It emits Mach-O using the
host Darwin calling convention and uses the existing native linker. The bare
preview has the same restricted source coverage as the Linux bare AOT path.
Cranelift JIT remains Linux-only, and automatic selection and release packaging are
unchanged. The separate canonical-runtime AOT probe can be selected explicitly on
these Mac targets as well. It uses the existing Darwin process runtime for buffered
output and bounds panics; this does not add native unwind/frame parity.

The existing macOS CI unit job checks that LLVM and explicit Cranelift both
produce linked native Mach-O executables with equal outputs. The Linux object
test is not a native macOS run; it checks serialized x86-64 Mach-O object headers,
entry ABI, imports and relocations. Native Apple linking and execution are
pending the CI run.

## Literal-backed immutable string views

The canonical-runtime AOT path supports a local immutable `str` backed by a literal,
including copies to other immutable locals and forwarding to `print`, `println`,
`eprint`, and `eprintln`. It keeps a view as a pointer plus byte length, without
allocation. Mutable views, arbitrary argument/return types, and owned strings
still require LLVM. The Linux differential test checks shadowing, UTF-8 bytes,
embedded NULs, and stdout/stderr output. The same fixture is wired into the
existing native Mac and Windows parity tests.

Nine rotating warm edit-and-run trials on one pinned Linux x64 CPU gave
**80.80 ms LLVM vs. 47.94 ms canonical Cranelift AOT** (−41.2% paired).
Peak RSS was 87.3 vs. 88.0 MiB. This is coverage of a new source fixture,
not a new speedup for programs previously supported by Cranelift.

## Small checked Result values

The explicit canonical-runtime AOT path supports the standard Copy
`Result<(), i32>` as an owned immutable local or a private Cranelift return
value. Construction evaluates each payload once. An exhaustive unguarded
`Ok`/`Err` match preserves the tag even for `Err(0)` and keeps signed payloads
intact. This private representation is not the LLVM or C aggregate ABI.
Owned immutable parameters in direct Cranelift-to-Cranelift calls now use the
same private encoding and the callee initializes its own storage. Borrowed
or mutable parameters, mutable storage, foreign ABI calls, drop glue, and
`AnyError` are outside this preview; `carrot test --jit` is not part of that early AOT-only measurement.

The Linux differential checks compare both outcomes with LLVM, including the
Unit payload's side effect, and reject larger and borrowed Result forms before
execution. The same positive fixture is in the existing native Mac and Windows
CI harnesses; no native result is claimed here.

Nine alternating warm edit-and-run pairs on a pinned Linux x64 CPU gave medians
**81.91 ms LLVM vs. 47.18 ms canonical Cranelift AOT** (−41.0% paired).
Peak RSS was 87.8 vs. 88.2 MiB. This is coverage of a new source fixture, not a
general aggregate-memory or runtime speedup. The benchmark command above now
includes the small Result case.

The identical private encoding also supports standard Copy `Option<i32>`. The
zero-field `None` and `Some(0)` stay distinct, and the Some payload preserves every
bit of the signed integer. The same ownership and ABI restrictions as for the
small Result apply. Linux checks compare exact LLVM output and verify that bare
AOT and JIT reject the fixture; the Mac and Windows CI harnesses reuse it.

Across nine alternating warm edit-and-run trials on one pinned Linux x64 CPU,
the Option fixture measured **82.51 ms LLVM vs. 48.80 ms canonical Cranelift AOT**
(−39.9% median paired), with similar peak process RSS (88.1 vs. 88.3 MiB).

The direct-call fixture also passes copies of named values and temporary
Result/Option values. Nine pinned Linux x64 warm edit-and-run pairs measured
**79.16 ms LLVM vs. 47.04 ms canonical Cranelift AOT** (−39.9% median paired),
with similar peak process RSS. Native Mac and Windows fixtures use the same
source, but native execution remains pending CI.

For the same exact small Result, `?` now propagates the checked error without
running subsequent statements. The compiler-generated match can bind the Unit
success payload without allocating storage for it. The error branch returns the
original signed payload. This early propagation measurement did not exercise owned `AnyError` or the later test JIT.

The propagation fixture measured **77.60 ms LLVM vs. 47.21 ms canonical
Cranelift AOT** across nine alternating pinned Linux x64 warm edit-and-run pairs
(−40.0% median paired), with similar peak process RSS. Both success and early
return stdout matched LLVM exactly. Native macOS and Windows test sources
reuse the fixture; execution awaits CI.

### Optional AOT per-function backing (#2031)

`python3 crates/carrot_bench/compare_cranelift_leaves.py /path/to/feature-enabled/carrot --pairs 5` edits one of 64 scalar helpers on every pair. Each helper contains ten bitwise branches, all 64 calls contribute to the asserted result, and both configurations must actually run codegen and the final linked executable. The two configurations alternate order; the cache receipt must show at least 63 reused leaves after each edit.

On one shared Linux x86-64 host with a development compiler build (five pairs), the uncached/cache-on medians were **233.36/82.48 ms** for Cranelift codegen and **405.25/272.88 ms** for the whole edit/run. This is a deliberately leaf-heavy workload, not evidence that every package benefits. Relocation-bearing functions still compile and link normally; the cache stays off by default.

### Mixed native tests (#2031)

Earlier standalone Cranelift executables had a strong `main` and local user functions; appending them to a test executable was not a valid backend. The test-specific sidecar now exports distinct, ABI-checked leaf symbols and no entry point. The LLVM harness owns process initialization, its checking allocator, test errors, callbacks and ordinary platform runtime. Word parameters honor their checked passing convention, including legacy by-address parameters. An explicit `test --backend cranelift` requires at least one reachable supported function. Duplicate or externally reserved symbols, fallible operations, unsupported argument shapes and unknown representations stay on the canonical backend.

`carrot test --jit` on native Linux is a separate implementation, not a relabelled AOT binary: the child lowers checked TIR into a live Cranelift JIT module; ordinary tests dispatch through its bounds-checked O(1) callback table even when there are no eligible extracted functions. LLVM ORC materializes the canonical runtime and remaining code inside that process. The CLI writes neither a linked test executable nor a native sidecar object. Each case gets fresh JIT memory and the usual isolated cwd and environment. Checked source recipes are limited to 256 MiB and sealed before launching user code. The reduced startup benefit from avoiding a linker must be weighed against per-child compilation; opt in for now. External build products, instrumented profiles and cross-target testing stay on the AOT path. `run --jit` can also execute a mixed program with native argv, stdout/stderr and the canonical runtime when it has an eligible entry-package function.

To cover the complete edit/check/compile/test loop rather than only code generation:

```sh
cargo build --locked -p carrot_driver --features cranelift
python3 crates/carrot_bench/compare_development_tests.py target/debug/carrot --rounds 7 --sizes 4 128
cargo test --locked -p carrot_driver --features cranelift --test dev_backend
```

The benchmark changes one helper on every iteration, runs all helpers in one genuine test, verifies its computed result and output, disables verdict replay, warms each backend and rotates the order. Results are workload- and host-specific. There is no persistent cache of JIT machine code or mutable executable pages across projects, daemons or watch invocations. Such a cache needs a separate lifetime and invalidation design; it is not required for this per-process JIT.

A pinned-CPU, five-pair run of that harness, with the unoptimized 0.13.1 driver, LLVM
23.1.8 and native Linux x86-64, gave these whole edit/test medians (milliseconds):

| Reachable changed-package helpers | LLVM | Mixed Cranelift AOT | Process-isolated JIT |
|---:|---:|---:|---:|
| 4 | 1,328 | 1,148 | 1,895 |
| 128 | 2,479 | 2,374 | 3,357 |

[All 30 timed samples](../benches/compiler/development-tests/linux-x64-debug.json) include frontend,
code generation, invocation and the actual test. The changed helper and expected test result are
recompiled every round. AOT won three of five pairs at each size; process-isolated JIT won two.
These noisy medians do **not** establish a general test speedup. Avoiding an external linker is
useful on its own, but paying for an in-process canonical runtime for each isolated test was
more expensive here. This is why JIT remains explicit rather than becoming a slower default.
The package edit/run and leaf-cache measurements above exercise separate workloads.


#### Runnable documentation in the same edit/test loop

`python3 crates/carrot_bench/compare_development_tests.py target/debug/carrot --shape doc --rounds 7 --sizes 4 128`
uses the same generated and changed helpers, this time in a standalone **runnable doc example**.
The example prints its success marker only if the result of calling every helper is correct.
The JIT process is given an intentionally missing system linker. Entries below are median
whole-command wall times in milliseconds; the first round was discarded. Each run was
pinned to one logical CPU on a shared Linux x86-64 host, not a dedicated performance machine.

| Paired run | Helpers | LLVM O0 | Cranelift AOT | Process-isolated JIT |
|---|---:|---:|---:|---:|
| [7 pairs, CPU 8](../benches/compiler/development-tests/linux-x64-debug-doc-1.json) | 4 | 833 | 506 | 372 |
| same | 128 | 1,641 | 703 | 965 |
| [11 pairs, CPU 5](../benches/compiler/development-tests/linux-x64-debug-doc-2.json) | 4 | 3,087 | 1,178 | 1,443 |
| same | 128 | 2,095 | 1,678 | 1,143 |

Across the two separate runs, both Cranelift modes beat LLVM in all 18 small-doc pairs.
At 128 helpers, AOT won 14/18 versus LLVM and JIT won 16/18. Which Cranelift mode won
by median changed between repeats at *both* sizes. The results support native Cranelift
for eligible documentation tests, but not a threshold that silently switches AOT to JIT.
Unlike ordinary test blocks, this verified standalone doc subset needs no LLVM runtime
materialization in the JIT child. These times concern compiler/dev iteration, not the
runtime speed of an application or performance on another platform.
