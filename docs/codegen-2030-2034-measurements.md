# Code generation: reproducible initial measurements

These are **artifact and code-shape measurements**, not claims about application runtime or
compiler wall time. Both executables were built on x86-64 Linux, using LLVM 23.1.9 and the
same toolchain, link policy, and target. The baseline is main at `e2687c6`; the size-profile
candidate is `369ff5d4`. Size depends on the platform and linker.

## Size profiles (#2030)

The `prof_ir.txt` compiler fixture sums 0 through 9 and prints `45`. All four builds
produced that output. Stripped executable length (first column) includes file headers and
data; `size`'s text count is reported separately. Smaller is better.

| Build | File bytes | Text bytes | File size vs. main O2 |
|---|---:|---:|---:|
| main, release O2 | 17,512 | 13,593 | baseline |
| candidate, release O2 | 17,512 | 13,593 | unchanged |
| candidate, release Os | 15,504 | 11,786 | −11.47% |
| candidate, release Oz | 15,512 | 11,809 | −11.42% |

On this fixture Os beat Oz by eight file bytes. A more aggressive size heuristic is not a
guarantee that every individual binary will be smaller. These numbers include the linked
runtime, not just machine code for the loop. They do not justify changing the default.

From a checkout, with `BASE` and `CANDIDATE` pointing to the appropriate compiler executables:

```sh
d=$(mktemp -d)
cp tests/driver/src/programs/prof_ir.txt "$d/sum.ct"
export CARROT_PACKAGES="$PWD/packages"
CARROT_HOME="$d/base-home" "$BASE" build --release --strip -O2 "$d/sum.ct" -o "$d/main-O2"
for opt in O2 Os Oz; do
  CARROT_HOME="$d/new-home" "$CANDIDATE" build --release --strip "-$opt" "$d/sum.ct" -o "$d/new-$opt"
done
for exe in "$d/main-O2" "$d/new-O2" "$d/new-Os" "$d/new-Oz"; do
  "$exe"; wc -c < "$exe"; size "$exe"
done
```

## Explicitly proved checks (#2034)

The `range_proofs` fixture in `tests/driver/src/checks41.ct` enables overflow checks.
On main, `widened(a: i8, b: i8)` widens both operands to i32 and invokes the
LLVM signed multiply-with-overflow intrinsic once. On the candidate it emits one
plain `mul nsw i32` and no overflow intrinsic: all products fit. The fixed-array
index `n & 7` no longer emits a bounds-failure block for an array of eight entries.
Both binaries printed `-16256` then `7`. This is a count of the guard removed in
each *named function*, not a claim that the rest of the program's guards went away.
The tests also exercise cases that still must trap.

## Editing a package with cached unit IR (#2029)

`crates/carrot_bench/compare_unit_ir.py` times a native debug-profile compiler and checked,
unoptimized Carrot code (inline libraries; four units, one compiler worker). It changes one literal
per build, keeps source spans fixed, alternates baseline/candidate order and verifies stdout.
After two warmups, the following are medians of seven builds on the same shared Linux host;
the run was not isolated from other compilation. The fixture has 16 or 128 additional arithmetic
functions. For each of 14 measured cache-enabled builds, **three units skipped lowering and one
was lowered**, with identical program output for all modes.

| Functions | Compiler/mode | Codegen phase (ms) | End to end (ms) |
|---:|---|---:|---:|
|16| main |51.77|156.07|
|16| candidate, cache off |58.69|174.74|
|16| candidate, cache on |53.39|155.48|
|128| main |119.36|272.01|
|128| candidate, cache off |127.09|258.03|
|128| candidate, cache on |114.03|264.63|

The cache reduced codegen time versus the disabled candidate in both fixtures, but the
128-function program took slightly *longer end to end* with the cache than without. These
noisy results don't establish a general wall-time gain, so the feature remains opt-in.

## Bounded byte fills at O0

`crates/carrot_bench/fixtures/bounded_byte_fill.ct` fills bytes 1..255 of a
256-byte local array and reads a varying byte 800,000 times. Both main
(`e2687c6`) and the candidate printed `67487500`. On x86-64 Linux, seven
alternating executable runs after one warm-up had a median of **435.3 ms on
main vs 141.2 ms on the candidate (-67.6%)** at O0. This is a microbenchmark
on a shared host, not a general application speedup. O2 was already lowering
the loop: an experimental unconditional transform timed 4.7 vs 6.5 ms on
these short runs and showed no reliable gain, so the explicit idiom is disabled
for optimized builds. The usual range loop and all its checks remain for an
effectful body, an unproved bound, or a loop that would poll.

To reproduce, build the fixture with each driver using `build --backend llvm
--offline -j1 ... -o ...` (and separately `--release`); alternate the produced
executables, checking stdout on every sample.

### Disjoint byte-array copy at O0

The checked O0 backend copies a proved exclusive constant range between distinct local
`[u8; N]` stack allocations with one LLVM memcpy. It leaves an offset or possibly
aliasing copy alone; a forward overlapping copy is **not** equivalent to a memmove.
On Linux x86-64, building `crates/carrot_bench/fixtures/bounded_byte_copy.ct` with
`build --backend llvm -j1` on main (`e2687c6`) and the candidate produced the same
`13487500` checksum over 800,000 calls. After one warmup, seven alternating-order runs
had medians **765.99 ms** (main) and **246.40 ms** (candidate), **67.8% less time**.
All candidate samples were faster, but this is an O0 fixed-array loop measurement
on a shared worker, not a release or compiler-wide claim. `check_codegen_opt` checks
the emitted IR and exact output of partial, empty and self-overlapping loops.

### Fixed byte-range comparisons at O0 (#2034)

The [fixture](../crates/carrot_bench/fixtures/bounded_byte_compare.ct) compares an unaligned
256-byte span one million times. Both executable outputs were checked on every run: `1000000`
for equal spans, `0` for each mismatch. Native x86-64 Linux, LLVM 23.1.9, explicitly selected
LLVM O0; one warm-up, 15 runs per binary per case, alternating order and pinned to one logical
CPU on a shared host. These are medians, in milliseconds, not end-to-end compiler or application
speedups. [Raw per-run samples](../benches/compiler/byte-compare/samples.csv) include CPU time.

| First difference | Main (`e2687c6`) | Candidate |
|---|---:|---:|
| None | 545.88 | 9.01 |
| First byte | 7.35 | 3.36 |
| Second byte | 11.43 | 4.85 |
| Third byte | 11.52 | 7.07 |
| Middle | 379.27 | 8.39 |
| Last byte | 746.93 | 10.35 |

The implementation preserves the first two cheap scalar rejections and uses the existing target
`memcmp` for the remaining proven span. An earlier unconditional runtime call regressed the first
byte case and was not retained. The permanent checks cover all mismatch positions in a smaller
span, short/shifted/effectful/dynamic bounds, a later out-of-bounds index not reached after an
early return, and destruction on both the equal and unequal paths.

To reproduce, build `bounded_byte_compare.ct` with each compiler using
`build --backend llvm -o <binary>`, write `1000000\n` to an expected-output file for `equal` (or
`0\n` for mismatches), then run:

```sh
python3 crates/carrot_bench/compare_programs.py ./main-exe ./candidate-exe expected.txt result.json --rounds 15 --arg equal
```

The counted loops that read or write a little-endian 16, 32, or 64-bit word byte by byte become one unaligned load
or store (`emit/idiom.rs`). The same lowering for an already unrolled expression was tried and **not shipped**.
Its 64-bit O0 fixture improved for immutable input (22.50 to 17.07 ms), but a one-byte update
immediately before each load regressed from 21.77 to 47.37 ms, measured over 15 alternating runs
against the previous working compiler. That experiment is not a reported branch speedup.

### Six runnable documentation examples (#2031)

Six independent documented functions each printed a different literal from a fenced example.
With `carrot test --doc -v -j1 case.ct` on native Linux x86-64, both drivers reported six passes
and all six expected outputs. Five pairs after a warmup alternated invocation order and used
a private cache per driver. Complete test-loop medians: main **1381.73 ms**, candidate's
automatic Cranelift **1036.18 ms** (**25.0% lower**); all five pairs improved. Candidate
verbose logs showed six Cranelift executables per run. This measures docs that qualify for its
uninstrumented scalar subset, not ordinary test blocks or all official package documentation.

## Filtered test dispatcher (#2294)

The same native Linux x86-64 dev compiler (integration `c93b232c`, LLVM 23.1.9)
compiled a synthetic package with 601 tests and selected one by exact name.
Compared with `CARROT_FULL_TEST_DISPATCH=1`, both lanes used LLVM, -j1,
complete semantic checking, a fresh package target and warm shared archives.
All six alternating-order measurements reported 1 passed and 600 filtered out;
the excluded body's marker was absent only in the projected dispatchers.

| Median of 3 samples | Complete dispatcher | Projected dispatcher | Reduction |
|---|---:|---:|---:|
| End-to-end wall | 4.179 s | 0.397 s | 90.5% |
| Peak RSS (Linux `wait4`, KiB) | 174,840 | 156,920 | 10.2% |
| Linked executable bytes | 5,145,456 | 226,816 | 95.6% |

These are build/test-run measurements on a shared cloud host, not application
runtime gains or a claim that checking unselected tests is free. The compiler
still checks excluded bodies; the memory retained by the front end explains
why the RSS reduction is smaller than the wall-time reduction. To reproduce,
run `python3 crates/carrot_bench/compare_test_dispatch.py --carrot /path/to/carrot
--output /path/to/new-empty-directory` on Linux with the matching compiler SDK.
