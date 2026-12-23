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
