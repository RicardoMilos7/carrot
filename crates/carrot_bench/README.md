# Compiler performance benchmarks

Use `cargo bench -p carrot_bench` for generated frontend, codegen, incremental-query, and standard-library
linting (`lint/std`) workloads; `-- --smoke` enforces the time budgets, including `std-lint`.
Use `compare_driver.py` for end-to-end comparisons of two built Carrot drivers on the same Linux machine:

```sh
CARROT_PACKAGES="$PWD/packages" python3 crates/carrot_bench/compare_driver.py \
  --baseline /path/to/baseline/carrot --candidate /path/to/candidate/carrot \
  --profile release --jobs 6 --pairs 5 --output /tmp/carrot-performance.json
```

The default source imports `http`, `json`, and `regex`, parses a URL without contacting a server, and prints
a fixed result. Both drivers must produce the exact expected stdout with a successful exit and no stderr.
Use `--source` and `--expected` for a different deterministic file fixture. Use the same LLVM, Rust profile,
package sources, link toolchain, and thread count for both drivers; record the exact revisions separately.
The script is a Linux helper for local comparisons, not a required dependency to build or run Carrot.

Each sample builds once with a fresh `CARROT_HOME` and target directory, then repeats the build with
those caches available. These are **Carrot** cold and warm runs; the OS page cache is not cleared. The
warm run still enters the compiler if the executable is not cacheable. Samples run serially and the
order alternates baseline/candidate and candidate/baseline. The JSON reports raw verbose logs, elapsed and
CPU time, maximum RSS in KiB, and phase timings. RSS is Linux's per-build high-water mark, not a sum
of the concurrent memory of all processes. A missing phase is not a zero-duration phase.

Do at least one baseline-versus-baseline run to assess noise, then compare paired medians and ranges rather
than the fastest individual run. Phase timings can overlap when compilation runs in parallel. Do not treat
a codegen-phase speedup as a runtime improvement; use `carrot bench benches/std` for runtime checks,
and the matching conformance suites to check behavior.

### Retained short strings

`fixtures/short_string_retained.ct` keeps 400,000 separately owned short labels alive and reads them
in a fixed permutation; neither compiler may skip storage or free each label inside the construction
loop. Compile the same file with each compiler's release profile. On Linux, compare the prebuilt
executables (CPU/wall time and peak resident memory) without including compilation:

```sh
python3 crates/carrot_bench/compare_programs.py ./old ./new \
  crates/carrot_bench/fixtures/short_string_retained.stdout paired.json --rounds 9
```

On one shared x86-64 Linux runner (LLVM 23.1.9; main `e2687c6` versus the inline-string change),
the medians for nine interleaved pairs were 22,400 → 11,648 KiB peak RSS and 22.75 → 11.94 ms CPU.
The wall medians were 29.63 → 12.27 ms, but individual paired wall deltas ranged from −65.7% to
+4.6% under contention. These are measurements of this retained-short-label workload, not of all
strings, generated programs or compiler throughput.

### Native small-block churn (#2035)

Build `fixtures/global_small_churn.ct` with both compilers in `--release`, then use
`compare_programs.py MAIN NEW fixtures/global_small_churn.stdout results.json --rounds 9`.
Each process performs 12 million black-boxed `Global` requests and matching sized releases
across four size classes. The compiler-generated program, not compilation or a C approximation,
is timed. On x86-64 Linux against main e2687c6, the medians were 55.70 → 47.01 ms CPU and
55.99 → 47.55 ms elapsed; the median paired CPU change was −18.5% (range −26.1% to +30.1%).
Median measured peak RSS was unchanged (11,648 KiB). This is a short, controlled churn
fixture, not a general application speedup. `CARROT_RT_NOCACHE=1` allows comparisons on one
binary too. The native object tests separately verify actual system calls avoided, per-bin limits,
thread-exit cleanup, transfers, realloc compatibility and guard/scrub behavior.

### Packed native records (#2035)

`fixtures/packed_records.ct` fills and reads 750,000 records, each with a wide field between two
bytes. Link it with `--release` using each compiler and compare the binaries with
`compare_programs.py` and `fixtures/packed_records.stdout`. Against main e2687c6 on the same
Linux x86-64 runner, each row occupied 24 → 16 bytes, while the equivalent explicitly `: C` row
stayed 24 bytes. Over nine alternating pairs, peak RSS was 18,328 → 12,444 KiB (−32.1%); CPU
medians were 19.97 → 16.55 ms (median paired change −18.3%, range −24.6% to −8.9%).
The checksum was identical throughout. Already dense structs have no comparable space saving.

### First build with shipped std/official archives (#2032)

`python3 crates/carrot_bench/compare_shipped_archives.py /path/to/carrot results.json --rounds 5`
compares two installations of the exact same compiler and real `semver` sources. Both have the
same prechecked libraries; only one has the native archives. Each observation starts with a
new, empty user and target cache, validates the SemVer result, requires a real codegen miss/hit
for *both* std and semver in the expected mode, and verifies that the installed files did not
change. On reproducible native linkers the executable must also match the source build byte for
byte. Use `--release` for the Carrot release profile or `--direct` for the alternate archive policy.
The output records all paired wall-clock samples, archive size, binary identity, and whether
direct lowering actually ran. Do not compare a cold source build with an executable-cache hit.

### Pure compile-time dependency graphs (#2027)

Run `cargo bench -p carrot_bench -- query-ctfe` for the focused pair, or
`cargo bench -p carrot_bench -- query` to include the ordinary incremental workloads.
The input in `fixtures/ctfe_forward.ct` initializes two later constants and runs a
stateful, locally captured closure 25,000 times at compile time. After one cold analysis
the harness changes an unrelated function nine times. Every analysis must still produce
150,014, 75,007 and 75,000 for the outer, intermediate and innermost constants.
`query-ctfe/forward-closure` records median whole-query elapsed time;
`query-ctfe-eval/forward-closure` records just its compile-time evaluation phase.
Cold timings and the per-edit hit counts are printed separately. These benchmarks
measure compilation, not execution speed of the resulting Carrot program.

Against main `5b62af03`, the dependency-graph replay reduced median CTFE time for
this fixture from **31.45 ms to 0.129 ms** and whole-query time from **48.44 ms
to 21.21 ms** (56% less). The baseline reinterpreted the root on every edit;
the candidate reused it on all 36 edits. Both checked all three initializer
values on every run. This does not measure a cold build, generated program speed,
or packages without expensive constants.

The [raw paired samples](results/ctfe-forward-closure.tsv) compare the same
fixture and benchmark code linked to each revision's query library, both built
with Rust 1.100.0's release profile on Linux x86-64. Four processes per
revision each measured nine edits after an unmeasured initial analysis. Runs
alternated in `ABBA ABBA` order, pinned to the same CPU with one query worker;
the machine was shared (one-minute load 13.35–14.08). Candidate per-process
medians ranged from 16.89 to 37.10 ms for the whole query. To repeat the
comparison on this historical main, backport the benchmark-only change
`1ad58063` before running the focused command above on both revisions.
