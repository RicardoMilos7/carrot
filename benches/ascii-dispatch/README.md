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

One warm-up per compiler and case is discarded. Compiler order alternates in each pair. The CSV keeps every
sample's monotonic wall time and process CPU time (user + system); compare medians and ranges on the same host.

Pass `--matrix` to add three more 1 MiB cases with the same checked byte count: all four-byte scalars,
alternating ASCII/three-byte scalars, and fourteen ASCII bytes followed by a two-byte scalar.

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
