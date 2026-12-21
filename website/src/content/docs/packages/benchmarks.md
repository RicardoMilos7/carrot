---
title: Package benchmarks
description: Reproduce Carrot package measurements and keep runtime results separate from build timings.
---

Use these results to choose what to measure on your own workload. The package benchmarks time code that has already compiled; the server examples below time builds. Neither tells you how many requests your app can serve or what frame rate it will reach.

[Browse packages](/packages/) · [Read the benchmark runner specification](https://github.com/RicardoMilos7/carrot/blob/main/spec/bench.md)

## Data formats: a 100-record snapshot

The [serialization fixture](https://github.com/RicardoMilos7/carrot/blob/main/packages/bincode/benches/bench.ct) compares encoding the same typed snapshot as compact JSON, variable-width bincode, and fixed-width bincode. It builds its input before timing and averages 500 iterations for each encode and decode path. These ranges span three release runs on the Linux host described below; all three runs produced identical sizes.

| Format | Encoded size | Encode | Decode |
| --- | ---: | ---: | ---: |
| `bincode`, variable-width integers | 6,187 B | 32–40 µs/op | 45–70 µs/op |
| `bincode`, fixed-width integers | 11,200 B | 36–46 µs/op | 44–64 µs/op |
| `json`, compact | 13,770 B | 178–209 µs/op | 137–174 µs/op |

Reproduce from the source checkout with its matching Carrot build:

```sh
carrot run --offline --release packages/bincode/benches/bench.ct
```

The fixture reports whole microseconds per operation, not a distribution. JSON and bincode have different wire formats: choose for compatibility first, then time representative input. The [JSON batch report](https://github.com/RicardoMilos7/carrot/blob/main/packages/json/README.md#benchmarks) and [CSV batch report](https://github.com/RicardoMilos7/carrot/blob/main/packages/csv/README.md#benchmarks) record separate 20,000-record parallel comparisons without the same timing harness.

## SIMD: dot product and byte search

The [SIMD suite](https://github.com/RicardoMilos7/carrot/tree/main/benches/simd) compares scalar and explicit SIMD implementations on the same inputs. Here are the ranges of the medians from two runs, in microseconds per operation:

| Workload | Scalar | Explicit SIMD |
| --- | ---: | ---: |
| Dot product, 4,096 `f32` values per input | 4.69–4.82 µs | 2.15–2.37 µs |
| Unsuccessful search, 4,096 bytes | 1.22–1.25 µs | 0.49–0.52 µs |

Both runs used Carrot 0.10.1 dev (`fe7c187af9d9`), LLVM 23.1.8 and the optimized bench profile on a shared Linux x86-64 host with an AMD EPYC 9V74. Each run took 20 samples per case after warmup. The figures include input setup and optimizer barriers; a search that finds a match early has a different cost, and arbitrary floating-point inputs can round differently when summed by lanes.

```sh
carrot test benches/simd --offline --locked
carrot bench benches/simd --offline --locked --warmup 300 --sample-count 20 --sample-time 50 --format json
```

## Graphics: repaint and submission costs

- **Radish software rendering.** The [baseline](https://github.com/RicardoMilos7/carrot/blob/main/docs/packages/radish-design.md#initial-software-measurement) on one Linux x86-64 cloud host measured a median of **2.61 ms** for the idle scenario and **2.88 ms** for the edit scenario (10 release samples each). Both include building the display list and painting the initial 640 × 480 scene of 300 tiles before processing 16 further frames. These are times for the whole trace, not individual frame times.
- **GPU batching and atlas uploads.** The [software-adapter baseline](https://github.com/RicardoMilos7/carrot/blob/main/docs/packages/radish-design.md#gpu-batching-and-atlas-uploads) compares four frames of 64 rounded quads: individual submissions took **33.41 ms** with Vulkan and **16.96 ms** with GL; one batch per frame took **2.44 ms** and **1.61 ms** respectively. On the same fixture, 16 full 512 × 512 atlas transfers took **3.79 ms** (Vulkan) and **7.79 ms** (GL); 16 dirty 16 × 16 transfers took **1.14 ms** and **0.12 ms**. The report used Mesa software adapters with LLVM 19.1.7, three runs of nine paired samples, two software rasterizer threads, output comparison, and queue completion waits. These are not measurements of a physical GPU, desktop presentation, or game frame rate.

```sh
carrot bench packages/radish software_300_tiles --release --sample-count 10 --warmup 150 --sample-time 100
LP_NUM_THREADS=2 carrot run packages/gpu/benchmarks/quad_batch.ct --release -- Vulkan
```

The GPU command needs a [working provider and compatible adapter](https://github.com/RicardoMilos7/carrot/blob/main/packages/gpu/README.md). Replace `Vulkan` with `GL` to measure the GL path, and record the actual adapter printed by the tool. A physical adapter won't reproduce the software-adapter baseline.

## Run your own package benchmarks

| What to measure | Checked-in fixture and command |
| --- | --- |
| Warm shaping and layout-cache reuse, without GPU work | [Fonts fixtures](https://github.com/RicardoMilos7/carrot/tree/main/packages/fonts/benchmarks): `carrot run --release packages/fonts/benchmarks/layout.ct` |
| GPU upload, submit and readback round-trip, not display latency | [GPU readback fixture](https://github.com/RicardoMilos7/carrot/blob/main/packages/gpu/benchmarks/readback.ct): `carrot run packages/gpu/benchmarks/readback.ct --release -- Vulkan` |
| Standard-library containers, sorting, encodings and I/O | [Standard-library suite](https://github.com/RicardoMilos7/carrot/tree/main/benches/std): `carrot bench benches/std` |

Use the same inputs, release profile, target, toolchain, hardware, and thread settings for both versions. Verify equivalent output first. Keep other work off the machine, then repeat measurements and keep the raw samples. For `bench` items, the runner warms up before sampling and reports the median and median absolute deviation. Changes near the normal run-to-run spread need another run, not a speedup claim. A smoke run checks the harness; it isn't a stable measurement.

For example, save raw samples and compare subsequent runs with a baseline on the same machine:

```sh
carrot bench benches/simd --save-baseline local --format json > simd-baseline.jsonl
carrot bench benches/simd --baseline local --format json > simd-repeat.jsonl
```

## Build times: six interop server examples

These are observed debug wall times on Linux x86-64, not package throughput. The [same small social-feed workload](/guide/language-interop/#serve-a-carrot-backed-feed-over-http) tests real HTTP routes. The hosts use different build pipelines, so the numbers aren't a ranking of frameworks.

| Host | First Carrot-side build | Same-directory rebuild | Separate host build |
| --- | ---: | ---: | --- |
| ASP.NET Core (.NET 8.0.419) | 12.10 s | 0.03 s | 3.24 s first, 2.98 s repeat |
| Hummingbird 2.17.0 (Swift 6.4.4) | 12.33 s | 0.03 s | 6.92 s, with dependencies already compiled |
| Express 5.1.0 (Node 24.24 / Bun 1.3.8) | 4.21 s | Not measured | None |
| FastAPI 0.115.12 / Uvicorn 0.34.3 (CPython 3.12.16) | 7.73 s | Not measured | None |
| Axum 0.8.6 (Rust 1.100.0) | 27.89 s, with verified archives cached | 2.24 s | Included in Carrot-side build (Rust shim and native link) |
| Ktor CIO 3.3.3 (Kotlin 2.2.21, JDK 21) | 12.78 s | 0.03 s | 5.45 s |

Use the [server check scripts](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social) and `--work-dir` to retain artifacts between runs. Record dependency downloads and preparation, Carrot compilation, and host compilation separately. For compiler work unrelated to these examples, see the [compiler comparison harness](https://github.com/RicardoMilos7/carrot/tree/main/crates/carrot_bench), which reports cold and warm builds, compiler phases, and peak memory rather than runtime throughput.

## Checked-library cache writes

In a Linux measurement with the same 74 MiB Radish fixture, streaming the
checked-library cache reduced median serialization/write time from 76.44 ms
to 21.34 ms. Peak process RSS for that phase went from 239 MiB to 97 MiB.
The old and new artifacts were byte-identical across the nine alternating
samples. This measures the cache-write phase, not total compile time.

Release packaging also overlaps independent package profiles on Linux and
Windows. A small fixture produced identical serial and parallel staged
artifacts. macOS remains serial by default to stay within the hosted
runner's memory budget. No production release timing is claimed.
