# Borrowed UTF-8 validation (#2033)

Compare the same public `str.from_utf8` call on two compilers with their own standard libraries. This Linux
harness uses LLVM release mode, the portable CPU profile, offline resolution and separate, fresh compiler
caches. It runs each compiled program against 1 MiB of ASCII and 1 MiB of a repeating mix of 1/2/3/4-byte
UTF-8 characters. Each sample validates the buffer 96 times, black-boxes its size and its result, and checks
the printed byte total. The initial text construction and process startup are included; this is **not**
an isolated SIMD-instruction timing or a measure of whole-program speedup.

```sh
python3 benches/ascii-dispatch/measure.py --baseline /path/to/old/carrot \
  --candidate /path/to/new/carrot --samples 21 > scan.csv
```

These standalone fixtures use the compiler’s default generic CPU baseline (the native target CPU is a manifest profile setting). One warm-up per compiler and case is discarded. Compiler order alternates in each pair. The CSV keeps every
sample's monotonic wall time and process CPU time (user + system); compare medians and ranges on the same host.

Pass `--matrix` to add three more 1 MiB cases with the same checked byte count: all four-byte scalars,
alternating ASCII/three-byte scalars, and fourteen ASCII bytes followed by a two-byte scalar.

**Measured on x86-64 Linux, AMD EPYC 9V45, LLVM 23, generic release; [all samples](results/utf8-main-to-branch.csv).**
On a shared host, both release executables were pinned to the same logical CPU. Each pair alternated order.
Against main `e2687c6`, the long ASCII case used **41.68 → 4.19 ms** median process CPU (about 10×), with
all 21 pairs favoring the tuned build. This is the borrowed validator on the specified corpus, not generic
compiler/runtime speed. Here are all five cases, not only the strongest result:

| 96 × 1 MiB corpus | Main median CPU (ms) | Branch median CPU (ms) | Median paired ratio (branch/main) |
| --- | ---: | ---: | ---: |
| ASCII | 41.68 | 4.19 | 0.100 |
| Mixed 1/2/3/4-byte scalars | 51.05 | 50.30 | 0.903 |
| Four-byte scalars only | 60.50 | 64.44 | 0.997 |
| Alternating ASCII and three-byte scalars | 61.35 | 59.14 | 0.977 |
| Mostly ASCII (14 of each 16 bytes) | 31.85 | 28.74 | 0.885 |

A median of per-pair ratios need not equal a ratio of two independent medians. The four-byte-only measurements
were noisy: the branch median was higher, but its paired median was essentially level. We do not claim a
Unicode-only win. An earlier scan-per-run implementation slowed dense text and was discarded. The shipped path
probes an initial prefix once, then decodes the remainder without re-entering the dispatcher.

## JSON reader

The JSON fixture exercises the public `json.from_str` API. It reads a 1 MiB multilingual string 48 times,
24 arrays of 8,192 short strings, or 48 strings with 8,192 escaped newlines each. The harness verifies a
distinct decoded-value checksum for each workload. Choose the **matching package tree for each compiler**:

```sh
python3 benches/ascii-dispatch/measure.py --fixture json --samples 21 \
  --baseline /path/to/old/carrot --baseline-packages /old-checkout/packages \
  --candidate /path/to/new/carrot --candidate-packages /new-checkout/packages > json.csv
```

To isolate the parser change from unrelated code generation and std changes, pass the **same new compiler**
for both and still use the old/new package trees. CPU times include JSON decoding and allocations, not just
quoted-string scans. Short strings and escaped inputs exercise the scalar prefix so a long-string improvement
cannot conceal costs on more typical tokens.

**Measured on x86-64 Linux, AMD EPYC 9V45, LLVM 23, generic release; raw samples:**
[scanner-only](results/json-scanner-only.csv) · [main-to-branch](results/json-main-to-branch.csv).
The scanner-only run pinned both executables to the same logical CPU and used the same compiler, standard
library, and `json` sources except for `Parser.skip_plain`. In 21 alternating samples, median process CPU
for 48 long multilingual strings fell from **54.97 to 24.89 ms**. Short tokens measured **9.14 vs 9.19 ms**;
escape-heavy strings **5.74 vs 5.67 ms**. Those small differences are not evidence of a speedup or a slowdown.
The 13-pair comparison against main `e2687c6` includes other compiler and parser improvements: long strings
**55.58 → 23.16 ms**, short **15.11 → 10.06 ms**, escaped **6.32 → 3.67 ms**. Do not attribute the full
main-to-branch delta to this one change. These measurements do not establish native performance on ARM or Wasm.

## Correctness oracle

```sh
python3 benches/ascii-dispatch/verify_utf8.py --compiler /path/to/carrot
```

This offline differential check builds the public `str.from_utf8` reader for generic debug and release and
compares both acceptance and the exact first-invalid-sequence offset with an independent strict UTF-8 decoder.
The 89,393 cases include all one- and two-byte inputs, shifted prefixes, truncated sequences, overlongs, UTF-16
surrogates, the Unicode limit, and 2,000 deterministic valid/mutated/truncated samples. This is not exhaustive
over arbitrarily long buffers. Representative vector-alignment and scalar-mask behavior is tested separately by
`cargo test -p carrot_codegen --lib asciirt::`.
