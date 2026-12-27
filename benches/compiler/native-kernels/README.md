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
mismatched result digests. The JSON contains all raw samples, medians of process medians and the paired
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
  name creation and aggregation. After the timer it checks sorted sizes and names and digests every
  entry. This is intentionally different from the standalone sort-only benchmark above.
* `shade`: upstream's 10,000-leaf tree and actual 1280×720 RGBA renderer, with the reported f32
  experiment confined to the cushion shader and its color normalization. Tree layout stays f64.
* `shade64`: the same renderer from the untouched snapshot. For each precision, the validator hashes
  every output byte outside the timer; it does not require the two precisions to round identically.
