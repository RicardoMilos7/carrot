# Warm checks across two entry roots (#2025)

Run this on an idle host with matched Rust compiler profiles and toolchains:

```sh
python3 benches/compiler/daemon/measure.py BASE_CARROT CANDIDATE_CARROT > daemon.csv
```

By default the before compiler is the ordinary standalone CLI, so it need not implement a daemon. To isolate
the change from a single resident root to a bounded two-root LRU, pass a previous daemon-capable binary as
`BASE_CARROT` and add `--baseline-mode resident`.

The fixture alternates between two distinct roots of 128 small functions each. It takes two warm-up rounds,
then measures unchanged and one-body-edit checks in each root; before/after execution order alternates.
Both compilers must reject a type error introduced into a parked root, continue accepting the other root, and
accept the repair. Output is per-request wall time (milliseconds), not a whole-project clean-build speedup.
Resident counters distinguish an already-live graph from one restored from its durable memo. Group measured
rows by compiler and change, and compare medians; the warm-up rows include service/cache startup and are excluded.
The benchmark uses stdio so Unix-socket and Windows-named-pipe connection overhead are not measured.

The `--retain-bodies N` option sets the resident checked-body budget (0–40000). When the daemon exposes
aggregate counters the harness checks the limit after every request. On Linux the RSS column records process
high-water memory: one CLI invocation for standalone, and the daemon lifetime so far for resident. macOS
reports the standalone child's peak; unavailable measurements are blank. This includes syntax trees and the
runtime, so it is **not** a byte interpretation of the checked-body limit.

## Recorded run: warm, alternating roots

[Raw measurements](linux-x86_64-sample.csv) compare main `e2687c6c04ce` (a new `carrot check`
process per invocation) with `b9e06beb9f58` (one resident process) on the same Linux x86-64
host, LLVM 23.1.9, Rust debug builds, one compiler job. The harness and children were pinned to
one logical CPU on an AMD EPYC 9V45. Two warm-up rounds were followed by nine measured rounds,
each checking both roots (18 observations per cell). Other work was running on the host.

| Request | Main median (middle 50%) | Resident median (middle 50%) | Resident bodies checked |
| --- | ---: | ---: | ---: |
| Unchanged source | 77.44 ms (66.27–83.59) | 44.44 ms (38.95–46.36) | 0 |
| One edited body | 83.45 ms (72.48–86.53) | 47.74 ms (37.59–49.24) | 1 |

Both compilers rejected the parked root's type error, still accepted the other root, and accepted
its repair. All 36 measured resident requests reused a warm workspace; together the two workspaces
retained 258 checked bodies. The resident process reached **244,716 KiB** peak RSS over its lifetime
(including initialization), versus a maximum of **89,548 KiB** per warm main invocation and
**230,548 KiB** including cold startup. This trades retained memory for lower latency on this fixture;
it is not evidence that clean builds, socket transport or arbitrary applications get the same speedup,
or that LRU policy alone accounts for the difference between compilers.

## Generated query-library check

`cargo bench --profile ci --locked --offline -p carrot_bench --bench compiler -- query` exercises the
query library *without* the CLI or transport. The optimized Rust `ci` profile matches the build used
for the other native integration checks. At `9e77200fd270` the [nine generated size/case results](generated-query-linux-x86_64.tsv)
passed, including the assertion that editing a body checks **exactly one body** at each size.
The warm small/medium/large medians were 4.931, 16.574 and 33.805 ms respectively; the cold
single observations were 8.585, 38.901 and 478.954 ms. These are one revision's diagnostic
measurements on a shared Linux host, not additional before/after speedups. The paired CLI run
above answers the separate question of end-to-end warm request latency.
