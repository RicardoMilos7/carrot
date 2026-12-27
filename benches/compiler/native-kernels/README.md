# Native row shading and comparison sort

These are independently authored reproductions of the operations in [#2146](https://github.com/RicardoMilos7/carrot/issues/2146)
and [#2147](https://github.com/RicardoMilos7/carrot/issues/2147). The shader covers all 921,600 pixels in
a 1280×720 buffer; the sort covers 100,000 40-byte records, ordered by descending size and a captured
tie-breaker. Initialization and result checking are outside the timed interval. The sort checks every
ID, ordering and payload, not just the first element. Every run prints an output digest.

## Run a paired comparison

Build each file with its own compiler **and matching std/**. Use fresh target/home directories for
each compiler and identical target, optimization level and machine. For example, from this directory:

```sh
CARROT_STD="$BASE/std" CARROT_PACKAGES="$BASE/packages" CARROT_HOME=/tmp/carrot-base-home \
  "$BASE_DRIVER" build shade_rows.ct --release -o /tmp/base-shade
CARROT_STD="$NEW/std" CARROT_PACKAGES="$NEW/packages" CARROT_HOME=/tmp/carrot-new-home \
  "$NEW_DRIVER" build shade_rows.ct --release -o /tmp/new-shade
python3 compare.py /tmp/base-shade /tmp/new-shade --pairs 12 > shade.json
```

Repeat with `sort_records.ct`. Pin the comparison script to the same otherwise-idle CPU when possible.
It alternates fresh-process order, drops the first invocation of each kernel as warmup and rejects
missing trials or changing result digests (including warmup). Add `--process-cpu` on Unix to collect user +
system time for the **whole child process**, including setup, warmup and the oracle. The JSON contains all
raw elapsed samples, medians of process medians and the paired
percentage change. This is native application execution time, not compile time or the speed of sqrt alone.

## Strict f32 row workload

Linux x86-64, AMD EPYC 9V74, LLVM 23.1.8 generic target, native release, pinned to CPU 5:
baseline Carrot `5b62af03`, candidate `a112bfe8`. [Raw pairs](shade-linux-x64.json).

| Workload | Baseline median | Candidate median | Median paired change | Candidate faster |
| --- | ---: | ---: | ---: | ---: |
| 921,600 f32 pixels | 1.237 ms | 0.567 ms | −54.9% | 12/12 |
| 921,600 f64 pixels (control) | 1.884 ms | 1.879 ms | −1.3% | 7/12 |

Both builds already lower scalar square root to the native precision. The difference is the index
conversion: generic x86-64 has a packed signed-i32 → f32 conversion but no equivalent for unsigned
64-bit integers. On the common small-range path LLVM can now select `cvtdq2ps` followed by packed
float arithmetic/`sqrtps`. It still emits the wide-range path and evaluates both bounds exactly once.
No reciprocal-square-root estimate, reassociation or change to floating-point semantics is needed.
In the small exported row-loop probe, the emitted f32 body grew from 585 to 840 bytes; the f64
control remained 373 bytes. Code-size and debug profiles keep the original single path.
Build the standalone `row_codegen.ct` probe with `--release --emit=asm,llvm-ir-opt` and inspect
the `row32`, `row64`, `scalar32` and `scalar64` symbols to reproduce the comparison.

Windows x64 COFF archive/assembly emission also produced `cvtdq2ps` and `sqrtps`. Apple Silicon
Mach-O archive emission kept the ordinary AArch64 `fsqrt` and did not add an x86-specific variant.
These are cross-compiles, not native Windows/macOS timing or execution.

## Reproduce the actual FastDir workloads

Use an existing clone of [FastDir](https://github.com/RicardoMilos7/FastDir) containing
`b7c71d77f3acc35480121b45b365b76c76e27bc3`. The preparer exports that immutable
Git snapshot twice to a **new** directory. It does not fetch, edit or build your checkout.

```sh
python3 prepare_fastdir.py /path/to/FastDir /tmp/fastdir-kernels
for app in tree shade shade64; do
  CARROT_NO_LIBRARY_CODE=1 CARROT_HOME=/tmp/carrot-base-home \
    "$BASE_DRIVER" build "/tmp/fastdir-kernels/$app" --release --offline -o "/tmp/base-$app"
  CARROT_NO_LIBRARY_CODE=1 CARROT_HOME=/tmp/carrot-new-home \
    "$NEW_DRIVER" build "/tmp/fastdir-kernels/$app" --release --offline -o "/tmp/new-$app"
  python3 compare.py "/tmp/base-$app" "/tmp/new-$app" > "$app.json"
done
```

Set `CARROT_PACKAGES` to the corresponding checkout's official packages for each driver.
These native fixtures link **only reached code**: FastDir's full Windows scanner archive references
Win32 APIs even when this particular benchmark only sorts in-memory records. No Windows API stubs
or replacement sort/renderer are used.

* `tree`: upstream's seeded 100,000-entry directory builder and `DirBuilder.finish()`, including file
  name creation and aggregation. `fastdir_finish` isolates finalization (sorting plus aggregation),
  while `fastdir_tree` also counts creation/fill. After both timers stop it checks sorted sizes and names
  and digests every entry. This is intentionally different from the standalone sort-only benchmark.
* `shade`: upstream's 10,000-leaf tree and actual 1280×720 RGBA renderer, with the reported f32
  experiment confined to the cushion shader and its color normalization. Tree layout stays f64.
* `shade64`: the same renderer from the untouched snapshot. For each precision, the validator hashes
  every output byte outside the timer; it does not require the two precisions to round identically.

To repeat the upstream Windows report with native binaries, install both compilers and use their
matching official packages. This PowerShell example builds the real f32 variant with the two versions;
repeat for `shade64` (control) and `tree` (builder/finalization). Keep the fixture and target identical.

```powershell
py -3.12 prepare_fastdir.py C:\src\FastDir C:\temp\fastdir-kernels
$env:CARROT_NO_LIBRARY_CODE = '1'
foreach ($variant in 'base','new') {
    # Each install contains the corresponding compiler plus std/ and packages/.
    $install = "C:\tools\carrot-$variant"
    $env:CARROT_STD = "$install\std"
    $env:CARROT_PACKAGES = "$install\packages"
    $env:CARROT_HOME = "C:\temp\carrot-$variant-home"
    $env:CARROT_TARGET_DIR = "C:\temp\carrot-$variant-target"
    & "$install\bin\carrot.exe" build C:\temp\fastdir-kernels\shade --release --offline -o "C:\temp\$variant-shade.exe"
    if ($LASTEXITCODE -ne 0) { throw "build failed: $variant" }
}
py -3.12 compare.py C:\temp\base-shade.exe C:\temp\new-shade.exe --pairs 18
```

## Integrated candidate and downstream verification

Carrot `5b62af03` vs `a8ffeef4`, both LLVM 23.1.8 generic x86-64 release builds. The upstream
workloads run actual FastDir `b7c71d77` code. Here are all primary comparisons with the current
harness; [raw timings, digests and run conditions](final-linux-x64.json) include an earlier total-only
probe before the inner directory timer was added. Pinning to CPU 5 did not isolate this shared host
from scheduling noise. Each row uses 18 fresh process pairs; the percentage is the median of the
**paired** changes, not a division of the two summary medians.

| Timed workload | Baseline median | Candidate median | Paired change | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| FastDir 1280×720 full f32 renderer | 39.97 ms | 27.26 ms | −24.4% | 15/18 |
| FastDir 1280×720 full f64 renderer (control) | 37.34 ms | 39.21 ms | +2.4% | 8/18 |
| FastDir 100k children, construction + finish | 95.36 ms | 77.83 ms | −7.6% | 13/18 |
| Same directory, `finish()` only | 61.42 ms | 51.89 ms | −10.4% | 13/18 |
| Standalone 100k × 40-byte record sort | 43.22 ms | 39.24 ms | −20.2% | 11/18 |
| Standalone 921,600 f32 pixels | 2.227 ms | 0.827 ms | −63.1% | 17/18 |
| Standalone f64 pixels (control) | 6.563 ms | 4.414 ms | −10.4% | 14/18 |

* **Shader:** The optimized actual f32 `shade_leaf_into` contains packed `cvtdq2ps` and `sqrtps`,
  scalar `sqrtss` tails, and no `sqrtsd`/`sqrtpd`. The full f32 render's digest stayed
  `0x5e167faa5fa5206b` across compilers; the unmodified f64 render stayed `0x1a5ad1de2527db52`.
  The optimization specifically targets unsigned indices converted to f32; the inconsistent f64
  controls are not evidence of an f64 improvement.
* **Sort:** In the actual `Node` partition the baseline performs two indirect scan calls and calls
  `List.swap`. The candidate tests comparator code identity outside the scan, calls the known
  `cmp_builder_nodes` helper directly on that branch, and swaps the two initialized records in place.
  The fallback still executes unknown or large comparators and preserves captured `FnMut` state.
  The directory digest stayed `0xb7266ddbc37c244e`. No change to FastDir's public comparator, record
  format, sort order contract or tie-breaker was needed. This is not a comparison with Rust.
* **Correctness:** Native tests exercise empty/reversed ranges, the signed-i32 boundary, high-u64
  inclusive ranges, strict IEEE special values, drops, breaks and early returns; three distinct
  captured comparators exercise both promoted targets and a large unpromoted fallback. The latter
  checks the order, IDs, captured mutation and all payloads using one and four native codegen units,
  plus browser-target Wasm under Node. Real native Windows/macOS timings are not measured here.

A second independent 12-pair series repeated the directory `finish()` result (−19.0% paired,
11/12) and standalone sort (−35.8%, 11/12). The latter also used 33.1% less whole-process CPU
by the paired median (12/12). Standalone f32 rows repeated at −52.7% (11/12). **The full f32
renderer did not repeat its first speedup:** −0.5% elapsed, 6/12, and +13.4% whole-process CPU,
5/12 faster. Its whole-child CPU includes allocation, checksums and all setup, not just `render()`.
The current evidence establishes the faster generated row path, not a general application frame-rate
or Windows speedup. The JSON includes every sample from both series, including regressions.

**Measure CPU inside the full parallel renderer on Linux.** `render()` dispatches strip tasks;
measuring only the caller's thread would omit their work. To generate a separate, instrumented
copy of the fixtures, run `python3 prepare_fastdir.py /path/to/FastDir /tmp/fastdir-cpu --linux-render-cpu`.
Build `shade` and `shade64` from that directory with each driver as above. `fastdir_shade_process_cpu`
measures user+system CPU across the entire process (all renderer workers) **only while `render()` is
running**; `fastdir_shade` still measures elapsed time. The ordinary fixtures have no Linux dependency.
Here the scheduler reported nine workers even when the process tree was pinned to one logical CPU;
that limits what a single-core diagnostic can say about an ordinary multicore run.

| Process affinity | Full renderer | Elapsed paired change | All-worker render CPU paired change | Faster CPU pairs |
| --- | --- | ---: | ---: | ---: |
| 1 logical CPU | f32 | −15.3% | −15.2% | 16/24 |
| 1 logical CPU | f64 control | +15.4% | +15.4% | 10/24 |
| Default (9 logical CPUs) | f32 | −5.7% | +12.3% | 6/12 |
| Default (9 logical CPUs) | f64 control | +0.7% | +11.2% | 6/12 |

The default-affinity repeat used the same binaries on CPUs 0–8 with other builds active. Neither
precision showed a reliable default-affinity gain. The nine-worker real renderer varied more than
the isolated vectorizable rows; do not extrapolate the row speedup to full multicore rendering.
