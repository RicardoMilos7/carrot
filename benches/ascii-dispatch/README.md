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
