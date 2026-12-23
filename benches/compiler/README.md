# Blood-inspired compiler and runtime measurements

This index records the measurements for the #2013 / #2015–#2036 work. The baseline is the existing Carrot compiler,
not Blood. Unless noted otherwise, before/after binaries use the same Rust build profile, LLVM 23.1.9 and Linux x86-64
host. Separate measurements use separate compiler/library snapshots; percentages below **must not be multiplied or
added** to estimate total improvement. Correctness is checked independently of timing, and results from a shared
host need reproduction on an idle machine before making general performance promises.

| Workload | Scope | Before | After | Evidence |
| --- | --- | ---: | ---: | --- |
| Recheck after unrelated edit, constant-heavy program | CTFE phase | 86.40 ms | 0.49 ms | [CTFE raw pairs](ctfe/README.md) |
| Same constant-heavy program | Whole CLI wall | 166.24 ms | 72.78 ms | [CTFE raw pairs](ctfe/README.md) |
| Add/remove unrelated declaration | Body checks | 130/129 | 1/0 | [Declaration raw pairs](declaration_edits/README.md) |
| Same declaration fixture | Whole CLI wall | 69.62 ms | 56.69 ms | [Declaration raw pairs](declaration_edits/README.md) |
| Alternating two live roots, unchanged | Warm check wall | 77.44 ms | 44.44 ms | [Daemon raw samples and RSS tradeoff](daemon/README.md#recorded-run-warm-alternating-roots) |
| Same roots after one edited body | Warm check wall | 83.45 ms | 47.74 ms | [Daemon raw samples](daemon/README.md#recorded-run-warm-alternating-roots) |
| Retain 400,000 short labels | Peak RSS | 22,400 KiB | 11,648 KiB | [SSO benchmark](../../crates/carrot_bench/README.md#retained-short-strings) |
| Same retained strings | Runtime CPU | 22.75 ms | 11.94 ms | [SSO benchmark](../../crates/carrot_bench/README.md#retained-short-strings) |
| 12M small Global allocation/free requests | Runtime CPU | 55.70 ms | 47.01 ms | [Allocator benchmark](../../crates/carrot_bench/README.md#native-small-block-churn-2035) |
| IPv4 TCP fresh connection + echo | Runtime per round-trip | 19.720 µs | 23.150 µs (slower) | [21 loopback pairs](ipv4/README.md#recorded-run-ipv4-after-adding-ipv6-and-cooperative-deadlines) |
| IPv4 UDP bound socket pair | Runtime per datagram | 1.256 µs | 1.391 µs (slower) | [21 loopback pairs](ipv4/README.md#recorded-run-ipv4-after-adding-ipv6-and-cooperative-deadlines) |
| Parse 4.25 MB INI document (Turnip source baseline) | Peak RSS | 24,732 KiB | 19,100 KiB | [INI raw pairs](ini/README.md) |
| Parse 4.25 MB TOML document | Peak RSS | 9,660 KiB | 8,960 KiB | [TOML raw pairs](toml/README.md) |
| Same TOML document | Runtime CPU | 8.235 ms | 7.478 ms | [TOML raw pairs](toml/README.md) |
| Retain 750,000 ordinary padded records | Peak RSS | 18,328 KiB | 12,444 KiB | [Record storage benchmark](../../crates/carrot_bench/README.md#packed-native-records-2035) |
| Same padded records | Runtime CPU | 19.97 ms | 16.55 ms | [Record storage benchmark](../../crates/carrot_bench/README.md#packed-native-records-2035) |
| Parse 16 MB JSON configuration input | Peak RSS | 32,280 KiB | 16,552 KiB | [Config raw pairs and fixed-compiler control](config/README.md) |
| Same configuration fixture | Runtime CPU | 49.432 ms | 25.695 ms | [Config raw pairs and fixed-compiler control](config/README.md) |
| Decode 48 long multilingual JSON strings (same-compiler scanner-only control) | Runtime CPU | 54.97 ms | 24.89 ms | [JSON raw pairs](../ascii-dispatch/README.md#json-reader) |
| Same JSON workload vs main (combined changes) | Runtime CPU | 55.58 ms | 23.16 ms | [JSON raw pairs](../ascii-dispatch/README.md#json-reader) |
| Edit one of 64 scalar helpers (optional Cranelift AOT backing on/off) | Codegen phase | 233.36 ms | 82.48 ms | [AOT fixture](../../docs/compiler-performance-1486.md#optional-aot-per-function-backing-2031) |
| Same Cranelift edit/run | Whole CLI wall | 405.25 ms | 272.88 ms | [AOT fixture](../../docs/compiler-performance-1486.md#optional-aot-per-function-backing-2031) |
| Reparse 126 generated built-in derives after an unrelated declaration edit | Parse phase | 42.58 ms | 27.00 ms | [Derive raw pairs](derive_cache/README.md) |
| Validate 96 MiB of ASCII (main-to-branch) | Runtime CPU | 41.68 ms | 4.19 ms | [UTF-8 raw pairs](../ascii-dispatch/README.md) |
| Validate 96 MiB of mixed UTF-8 (main-to-branch) | Runtime CPU | 51.05 ms | 50.30 ms | [UTF-8 raw pairs](../ascii-dispatch/README.md) |
| Release size profile (stripped sum fixture O2 main → Os) | Executable size | 17,512 B | 15,504 B | [Code generation measurements](../../docs/codegen-2030-2034-measurements.md#size-profiles-2030) |
| Proved fixed-array byte fill, O0 | Runtime wall | 435.30 ms | 141.20 ms | [Bounded fill](../../docs/codegen-2030-2034-measurements.md#bounded-byte-fills-at-o0) |
| Proved disjoint fixed-array byte copy, O0 | Runtime wall | 765.99 ms | 246.40 ms | [Bounded copy](../../docs/codegen-2030-2034-measurements.md#disjoint-byte-array-copy-at-o0) |
| Six eligible native runnable doc tests | Whole test-loop wall | 1381.73 ms | 1036.18 ms | [Doc test backend](../../docs/codegen-2030-2034-measurements.md#six-runnable-documentation-examples-2031) |

[Stored-view and official package integration checks](ownership-acceptance.md) document separate native correctness
and package type-check evidence.

**Limits and negative results:** CTFE cold interpretation is not proven faster; the declaration fixture's body-check
phase itself was 2.51 → 2.83 ms although far fewer bodies ran. The derive-cache sample improves parsing but did not improve total wall time versus its immediate pre-derive checkpoint. The small allocation benchmark had unchanged measured
RSS. The IPv4 compatibility fixture is provided [here](ipv4/README.md); do not infer Internet or IPv6 throughput from
it. Retention and cache hits are not a speedup unless the corresponding elapsed or CPU benchmark supports that claim.
The IR and native backend experiments remain guarded where a parity proof is unavailable; see the [four-unit IR cache comparisons](../../docs/codegen-2030-2034-measurements.md#editing-a-package-with-cached-unit-ir-2029) for the phase timings, hits and end-to-end tradeoff.

To compare a final integrated compiler with main end to end, use the existing
[Linux build comparison harness](../../crates/carrot_bench/compare_driver.py) and the
[runtime comparison harness](../../crates/carrot_bench/compare_programs.py). Run with matched profiles and flags,
independent caches, verified stdout/exit status, alternating order, and report raw samples and medians separately.
