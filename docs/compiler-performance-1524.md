# #1524: Avoid one-member archive bitcode round trips

A library with only one codegen unit still applies the existing split policy for naming, linkage and
per-function sections, but it no longer serializes and reads its own bitcode just to reach another LLVM
context. The optimizer, object cache input, object path and library manifest policy are retained.
Multi-unit archives still use the legacy path by default. An opt-in Linux experiment is described below.

## Measured result

Linux x86_64, AMD EPYC 9V74, LLVM 23.1.8, Rust 1.100.0. Compiler drivers built with the Rust `ci`
profile and `CARGO_PROFILE_CI_DEBUG=0`. Control: the #1526 checkpoint; candidate: the same driver
with this one-member path. Three alternating pairs used release mode, one worker, the same source
and a fresh Carrot cache per sample. A standard-library-only build ran **before** timing each sample.
Every timed build produced 24 new local archives, verified to have exactly one member each, and did
not rebuild `std`. Every executable printed the expected `27613`.

| Build metric | Control median | Candidate median | Median paired change |
| --- | ---: | ---: | ---: |
| Elapsed time, new local archives | 4.401 s | 4.144 s | -5.4% |
| CPU time, new local archives | 4.395 s | 4.136 s | -5.7% |
| Peak RSS, new local archives | 354.82 MiB | 353.84 MiB | -0.02% |

All three paired builds took less elapsed time (5.2%–6.4%). Peak memory was effectively unchanged.
The repeated, fully cached build is a no-op control, not a measure of this change. This result is for
many **small** libraries, not large archives, fresh standard-library builds, or every Carrot program.

See [the reproducible fixture and command](../crates/carrot_bench/fixtures/small-archives.md).
Five split tests passed, including a comparison of the pre-optimization bitcode cache input between
the original-context and round-trip paths at O0, O1 and O3, for both ordinary and archive builds.
An earlier attempt to clone and prune each multi-unit module serially passed its split tests but was
rejected: on the separate HTTP/JSON/regex workload it roughly doubled cold build time and used more RAM.

## Experimental direct lowering of large archives

Set `CARROT_EXPERIMENTAL_DIRECT_ARCHIVES=1` to let eligible native desktop, Wasm, Android and iOS library archives lower each member
straight from the typed program. There is no full LLVM module to serialize or parse per worker. Archive member
counts are estimated from TIR, not from already-emitted LLVM instructions; layout and archive keys intentionally
differ from the legacy route. Archive-owned symbols and the linked dependency manifest are still collected in
program order, and the first `std` member alone defines the runtime and context switch. This does not change how
final-program library inliner copies are selected.

This mode is off by default pending full Linux, Windows and Apple release/SDK parity. Desktop-to-desktop
cross targets, `CARROT_WHOLE_MODULE`, internal C function-pointer wrappers, and one-member estimates retain
the existing path. Public `c fn` definitions stay in the final executable, not in every archive member. The estimate
can leave some small archives on the unchanged path. `-v` reports each archive actually lowered with the experiment, for example
``direct archive `std`: 16 unit(s)``. A packaged compiler may already have the needed archives; use a development
compiler without a bundled library cache to measure fresh archives.

`python3 tests/check_portable_archives.py --carrot <driver> --target wasm32-browser` runs the same
owned aggregate/closure program through Node in dev/release with fresh and reused real archives. Use
`--target wasm32-wasi --wasmtime <runner>` with the WASI SDK for the matching Wasmtime check.
`python3 tests/check_mobile_archives.py --carrot <driver> --llvm-bin <llvm-bin>` checks every member
of the Android arm64/x86-64 and iOS device/Simulator arm64 archives and resolves their Carrot symbols.
Without an SDK this last command performs relocatable or dynamic links, not device execution. With
`--ndk-bin <NDK-bin>` or `--xcode` it requires real SDK executable links for the selected platform.

On the native Linux x86_64 benchmark machine above, three alternating release pairs built the same
HTTP/JSON/regex fixture from a clean Carrot cache, six workers per build, using one compiler binary with the
experiment off and on. Each linked executable printed the expected output. The logs show that `std` and seven
other archives used direct lowering. These results are from the experimental revision `adcb1847f09a`, before
combining it with the earlier one-member and inliner changes; do not add their percentages together.

| Cold build metric | Legacy median | Direct median | Median paired change |
| --- | ---: | ---: | ---: |
| Elapsed | 8.311 s | 6.674 s | -21.0% |
| CPU | 36.676 s | 25.911 s | -29.4% |
| Peak RSS | 753.7 MiB | 614.6 MiB | -18.5% |
| Reported `std` archive phase | 6.172 s | 2.036 s | -67.2% |

All three cold elapsed comparisons improved (19.7%–27.2%). Warm elapsed medians were both about 398 ms.
Some reported phases increased (including `http` by 5.4%); archive and program phase timings include time queued
in the shared pool, so phase elapsed is not isolated CPU time. These measurements do not establish a general
speedup for warm builds, every archive, native runtime speed, or other platforms. Full conformance and
reproducible cross-platform archive checks remain gates for enabling the experiment by default.

For paired runs with the same compiler, give [the timing harness](../crates/carrot_bench/compare_driver.py) two
small launchers: the first runs `env -u CARROT_EXPERIMENTAL_DIRECT_ARCHIVES /path/to/carrot "$@"`, and the second
runs `env CARROT_EXPERIMENTAL_DIRECT_ARCHIVES=1 /path/to/carrot "$@"`. Run from the repository root with
`CARROT_PACKAGES="$PWD/packages"`, `--profile release --jobs 6 --pairs 3`, and an unused `--output` path.

### Integrated confirmation

After combining the earlier optimizations and the Cranelift preview, two alternating pairs repeated
the same release fixture on the integrated branch. The optional Cranelift feature was not enabled for
this driver. Both pairs used direct lowering for the same eight archives and produced the exact
expected executable output.

| Cold build metric | Legacy median | Direct median | Median paired change |
| --- | ---: | ---: | ---: |
| Elapsed | 8.505 s | 6.550 s | -22.9% |
| CPU | 35.718 s | 25.957 s | -27.3% |
| Peak RSS | 750.47 MiB | 610.47 MiB | -18.7% |
| Reported `std` archive phase | 6.139 s | 1.970 s | -67.9% |

Both integrated cold builds improved (21.3%–24.5%). The `http` phase remained slower even though
the complete build was faster. Two integrated warm builds improved, but the prior three-pair test
was flat; fresh archive generation is the demonstrated benefit. The linked-output, one-vs-many-job
check, and default-driver archive-linked release smoke passed.

The opt-in is a compile-time trade-off, not a runtime optimization. Four release-mode std benchmark
probes completed in each arm. Byte indexing was close to flat and the ASCII comparison improved in
this sample; a focused repeat found `path.extension` took 3.4%–5.8% longer (about 1.6–2.8 ns per
operation), and radix parsing took 0.8%–3.1% longer, with overlapping measurements for radix parsing.
The default build behavior is unchanged. Check workloads sensitive to runtime performance before
using this experiment for shipping applications.

### Target-safe archive roots

`wasm32-browser` and `wasm32-wasi` no longer attempt to pack the native thread scheduler/process/socket runtime into `std.a`. Both legacy and direct codegen seed the archive with closed, checked scalar library functions; the final app still instantiates everything else it needs from checked TIR, preserving its normal compile-time capability restrictions. All members of these archives are target-specific Wasm objects, never host machine code. A missing, damaged or stale archive recompiles; there is no new runtime dependency. For a live check, run `python3 tests/check_portable_archives.py --carrot /absolute/path/to/carrot --target wasm32-browser` with Node and `llvm-ar`, or select `wasm32-wasi` with the WASI SDK and Wasmtime. The test requires real archives, exact program output, and a verified warm reuse following a source edit.

Hosted native Linux, Apple silicon and Windows compiled-library equivalence lanes request direct lowering; the normal archive integration tests still compare explicit legacy and direct across both profiles. Other cross targets and unsupported ABI cases retain the stable path. Universal default promotion requires these target/ABI gates, not just a fast Linux cold-build number.
