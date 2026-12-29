# Checked-library cache writes

These measurements are from before a snapshot was split into layers (`spec/ctlib.md`, CL12). A file now holds only
what its package added, so the snapshot of a package on top of others is smaller than in the tables below.

The compiler uses checked snapshots of official packages and dependencies to avoid
checking them again. A snapshot can be tens of MiB when it includes a large
dependency chain. The old cache path cloned the snapshot into `LibraryData` and
assembled a second complete copy of the `.ctlib` before writing. The new path
borrows the snapshot and streams each section into the existing staged write.
The cache key, checked-state lifetime, checksums, section order and alignment,
and atomic publish behavior are unchanged.

## Measurements

Linux x86-64, AMD EPYC 9V74, Rust 1.100.0. The release Carrot 0.11.0 compiler
produced cold cache fixtures from the repository's Radish native counter. The
two writers were built with the same `rustc -O` and given the same existing
artifacts. After a warm-up pair, nine pairs alternated writer order. The
benchmark checks byte-for-byte output equality before timing.

| Checked cache file | File size | Old write | Streamed write | Old peak RSS | Streamed peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| JSON | 9.59 MiB | 9.99 ms | 2.41 ms | 30.6 MiB | 11.9 MiB |
| Graphics | 24.87 MiB | 31.58 ms | 4.51 ms | 76.6 MiB | 27.3 MiB |
| Radish | 74.02 MiB | 76.44 ms | 21.34 ms | 239.0 MiB | 97.0 MiB |

Write time includes assembly and writes through the destination's ordinary
buffered I/O, not input reading, cache rename, or durable disk synchronization.
Peak RSS is for the isolated process, including fixture loading. These are
phase measurements, not end-to-end compile speedups. Type resolution,
snapshot generation, and code generation still have separate costs.

To reproduce, use a Carrot driver without a bundled library cache, or reuse
existing checked cache files that have both `INPT` and `CHCK` sections:

```sh
cache="$(mktemp -d)"
CARROT_HOME="$cache/home" CARROT_STD_CACHE_DIR="$cache" CARROT_PACKAGES="$PWD/packages" \
  target/ci/carrot build --offline -j 1 packages/radish/examples/native_counter.ct -o "$cache/counter"
python3 crates/carrot_bench/compare_ctlib_writes.py --baseline 221d57f --temp-dir "$cache" \
  "$cache"/libraries/json-*.ctlib "$cache"/libraries/graphics-*.ctlib "$cache"/libraries/radish-*.ctlib
```

The CTLIB crate tests cover the existing reader behavior, borrowed extra
sections, exact padding, and propagation of destination write failures.

## Release profile-cache comparison

The release packager used to build the development, release, and test profiles of `std` and the official packages and
merge their caches, comparing shared files byte for byte while doing so. The packager now builds only the release
profile once (`crates/carrot_release`), so the merge and its comparison benchmark are gone. The measurements above
remain a record of the checked-cache write improvements.
