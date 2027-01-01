# Pure-Carrot DEFLATE vs. C zlib (#2178)

The fixture calls the public one-shot `compress.deflate`, `compress.gzip`, and `compress.zlib` encoders at levels
1, 6, and 9. `measure.py` compares each result with the C zlib linked into Python, using identical input bytes,
DEFLATE windows and wrapping formats. All streams are independently decoded to completion with zlib; a truncated
stream, trailing bytes, bad checksum, wrong output, or nondeterministic encoding fails the run. With a baseline,
the old and new **Carrot** stream bytes must also be identical. Reference zlib need not emit those same bytes.

```sh
python3 benches/deflate/measure.py --carrot target/debug/carrot > deflate.csv
python3 benches/deflate/measure.py --carrot target/debug/carrot \
  --baseline-packages /previous-checkout/packages --candidate-packages packages --samples 9 > paired.csv
python3 benches/deflate/measure.py --carrot target/debug/carrot --smoke
```

Both packages use the same release compiler and generic target CPU configuration, with separate caches and offline
resolution. The default 256 KiB workload contains four independent corpora: the committed text fixture, actual std
source, the committed mixed/x86-like binary fixtures, and deterministic SHA-256 counter bytes (incompressible).
Text and binary are repeated to reach the size; the x86-like bytes are synthetic, not a measured native object.
The CSV records the exact input and output SHA-256s, raw nanoseconds, bytes, throughput (MiB/s), and output/input
ratio for every sample. The Carrot timer begins after reading the input and stops before writing the result.
Reference zlib timing includes constructing/finalizing the encoder and joining its output. Neither includes
verification. On POSIX, the extra Carrot `cpu_ns` column measures the entire child process including startup/file
I/O/exit; reference `cpu_ns` measures only the reference compression call. Compare the Carrot CPU column between
Carrot revisions, not against the reference column. The reported throughput uses the internal compression timers.

Each case discards a warm-up and alternates implementation order on every sample. Pin the process to one CPU on
Linux (`taskset -c N python3 ...`) when possible, and use the paired median rather than a single timing. Other
work on a shared runner can distort wall-clock results. The CI smoke command uses every format, level and corpus
at 64 KiB, also including the synthetic near-match hash-chain stress case, with one measured sample plus a warm-up. It allows up to **2 seconds per compression** and **1 KiB of
output expansion** per input, and checks deterministic complete reference-decoded output. These loose guards catch
pathological work or malformed output, not minute cross-machine timing variation. No runtime zlib dependency was
added to the pure-Carrot package: zlib is used by this test harness only.

To reproduce the near-match case alone, use `--corpus near-match --samples 15`. This deliberately synthetic corpus
is composed of almost-identical records with a changing field at the end of a shared prefix; it exercises candidates
that collide in a hash chain but cannot beat the existing best match. It is not representative of all source or binary data.

## Native Linux results

AMD EPYC 9V74 cloud guest, x86-64 Linux, LLVM 23.1.9; Carrot 0.14.0-dev at `145e3e8bde7b`, same compiler in both
builds, generic release target, C zlib runtime 1.4. The paired native measurements pinned the process to logical CPU 8;
other work on the shared machine can still introduce timing variation. Rebuilding both benchmark executables with a
single pinned compiler reproduced their SHA-256s exactly (baseline `394854a87fe7dce6febe44e3b2695140df459772a600196508e1918660550b2a`,
optimized `321eaf916a7137a199201d0cacedfc1862aaf6626679193613b212667494d86f`).

[All 972 samples: four corpora, nine pairs per case](results/linux-epyc9v74.csv) ·
[All 405 samples: near-match stress, fifteen pairs per case](results/linux-epyc9v74-near-match.csv).
Every candidate stream matched the old Carrot stream **byte for byte**, and every stream, including C zlib's,
independently decoded to the original input. The first four corpora show modest, often noisy improvements rather
than a universal throughput speedup. The targeted near-match level 9 case is the reproducible win: **45/45** paired
compression times were lower, median paired wall-time ratio **0.370** (2.70×), and all 45 whole-process CPU times
were lower, median paired CPU ratio **0.431** (2.32×). The optimized case remains slower than C zlib here. The data
does not establish performance on ARM, Windows, Wasm, or another machine.

The table reports median compression throughput (MiB/s, higher is better) and compressed size as a percentage of the
original (lower is better). Before/after Carrot ratios are equal, and the final two columns report native byte ratios.
`after/before time` is the median of paired wall-time ratios, not the ratio of independent medians.

| Corpus | Wrapper | Level | Before MiB/s | After MiB/s | C zlib MiB/s | After/before time | Carrot bytes % | C zlib bytes % |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| text | deflate | 1 | 46.42 | 39.97 | 87.75 | 1.097 | 38.42 | 38.54 |
| text | deflate | 6 | 7.94 | 8.08 | 10.84 | 0.975 | 33.46 | 33.49 |
| text | deflate | 9 | 5.93 | 5.44 | 6.78 | 0.982 | 33.31 | 33.34 |
| text | gzip | 1 | 41.29 | 41.41 | 81.90 | 1.010 | 38.43 | 38.55 |
| text | gzip | 6 | 7.77 | 8.02 | 10.79 | 0.969 | 33.47 | 33.50 |
| text | gzip | 9 | 6.05 | 6.07 | 8.43 | 0.988 | 33.32 | 33.34 |
| text | zlib | 1 | 39.12 | 38.27 | 77.06 | 1.021 | 38.42 | 38.54 |
| text | zlib | 6 | 7.65 | 7.96 | 10.58 | 0.962 | 33.46 | 33.49 |
| text | zlib | 9 | 6.10 | 6.03 | 8.21 | 0.981 | 33.32 | 33.34 |
| source | deflate | 1 | 63.21 | 68.23 | 128.16 | 0.987 | 24.44 | 24.89 |
| source | deflate | 6 | 24.78 | 24.54 | 35.24 | 1.010 | 19.88 | 19.90 |
| source | deflate | 9 | 8.35 | 7.72 | 10.15 | 1.057 | 19.69 | 19.70 |
| source | gzip | 1 | 65.88 | 66.91 | 126.87 | 1.024 | 24.44 | 24.89 |
| source | gzip | 6 | 23.54 | 23.46 | 34.93 | 1.002 | 19.89 | 19.90 |
| source | gzip | 9 | 8.55 | 8.89 | 12.64 | 0.962 | 19.70 | 19.70 |
| source | zlib | 1 | 75.98 | 54.40 | 134.53 | 1.093 | 24.44 | 24.89 |
| source | zlib | 6 | 27.01 | 28.00 | 38.77 | 0.973 | 19.89 | 19.90 |
| source | zlib | 9 | 8.75 | 8.93 | 12.65 | 1.073 | 19.69 | 19.70 |
| binary | deflate | 1 | 37.45 | 37.49 | 78.07 | 1.010 | 45.31 | 45.42 |
| binary | deflate | 6 | 14.08 | 12.35 | 17.51 | 1.182 | 42.59 | 42.59 |
| binary | deflate | 9 | 7.34 | 7.96 | 9.66 | 1.029 | 42.58 | 42.58 |
| binary | gzip | 1 | 14.15 | 17.45 | 39.49 | 0.942 | 45.32 | 45.43 |
| binary | gzip | 6 | 6.56 | 12.23 | 17.73 | 0.940 | 42.59 | 42.60 |
| binary | gzip | 9 | 8.19 | 8.34 | 12.35 | 0.982 | 42.59 | 42.59 |
| binary | zlib | 1 | 37.84 | 38.48 | 73.94 | 0.963 | 45.31 | 45.43 |
| binary | zlib | 6 | 11.91 | 12.57 | 19.83 | 0.987 | 42.59 | 42.60 |
| binary | zlib | 9 | 8.07 | 8.16 | 11.96 | 0.963 | 42.58 | 42.59 |
| random | deflate | 1 | 19.60 | 19.91 | 39.29 | 1.024 | 100.03 | 100.03 |
| random | deflate | 6 | 24.84 | 24.43 | 46.14 | 1.038 | 100.03 | 100.03 |
| random | deflate | 9 | 18.37 | 17.77 | 34.47 | 1.026 | 100.03 | 100.03 |
| random | gzip | 1 | 21.25 | 21.94 | 40.19 | 0.979 | 100.04 | 100.04 |
| random | gzip | 6 | 18.39 | 19.00 | 41.58 | 0.980 | 100.04 | 100.04 |
| random | gzip | 9 | 18.64 | 19.66 | 37.84 | 0.948 | 100.04 | 100.04 |
| random | zlib | 1 | 19.15 | 19.94 | 40.95 | 0.959 | 100.03 | 100.03 |
| random | zlib | 6 | 20.09 | 19.75 | 37.22 | 1.028 | 100.03 | 100.03 |
| random | zlib | 9 | 19.44 | 20.78 | 38.44 | 0.972 | 100.03 | 100.03 |
| near-match | deflate | 1 | 49.52 | 47.37 | 112.85 | 1.011 | 36.64 | 36.67 |
| near-match | deflate | 6 | 38.70 | 37.24 | 77.25 | 1.021 | 36.46 | 36.46 |
| near-match | deflate | 9 | 7.20 | 21.06 | 34.07 | 0.345 | 35.58 | 35.58 |
| near-match | gzip | 1 | 45.59 | 45.88 | 105.95 | 1.000 | 36.64 | 36.68 |
| near-match | gzip | 6 | 37.20 | 37.13 | 74.28 | 0.997 | 36.47 | 36.47 |
| near-match | gzip | 9 | 7.31 | 21.25 | 34.17 | 0.337 | 35.59 | 35.59 |
| near-match | zlib | 1 | 18.30 | 18.33 | 107.12 | 0.990 | 36.64 | 36.67 |
| near-match | zlib | 6 | 16.64 | 16.33 | 68.20 | 1.044 | 36.47 | 36.46 |
| near-match | zlib | 9 | 3.46 | 8.79 | 15.98 | 0.400 | 35.58 | 35.59 |

## Allocation/copy receipts

The fixture `alloc.ct` holds 65,536 deterministic pseudo-random bytes in a compile-time array (no measured input
allocation). Run `CARROT_PACKAGES=/old/packages carrot test benches/deflate/alloc.ct --backend llvm --release --metrics
--format json` and repeat with the new packages, using separate caches. The release test runner reports successful
heap allocation requests, **requested bytes**, and nonempty copy events; these are not RSS or elapsed time.
All three probes passed in both versions.

| Encoder at level 6 | Old allocations | New allocations | Old requested bytes | New requested bytes | Old copies | New copies |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| deflate | 124 | 123 | 602,714 | 537,158 | 160 | 163 |
| gzip | 126 | 123 | 733,866 | 537,246 | 165 | 164 |
| zlib | 126 | 123 | 733,836 | 537,172 | 165 | 164 |

Raw DEFLATE requested 10.9% fewer heap bytes; gzip and zlib each requested 26.8% fewer. The raw path's measured
copy count increased by three, despite removing the full compressed-output copy: the metric counts copy events, not
copy sizes. Wrapper paths reduced copy events by one. [Raw metrics](results/allocation-metrics.csv).

The chosen changes cache the current match's probe bytes, reject a candidate using both bytes around the current
best length (avoiding a repeated check for a three-byte match), and avoid searching when no longer match can exist.
One-shot encoders take ownership of the bit writer's completed buffer; gzip and zlib put their small headers in it
before compression. No unsafely loaded words, C calls, new dependencies or altered match limits are introduced.
Earlier experiments with wide-word comparisons, hoisted rolling hash insertion, and a packed Huffman sort/fixed-table
path were rejected: initial timing gains were not reproducible across the representative matrix or they regressed
other cases. All existing stream decisions and the deterministic bytes on these inputs remain unchanged.
