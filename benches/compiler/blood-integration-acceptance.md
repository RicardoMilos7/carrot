# Blood-inspired compiler and standard-library integration acceptance

This work covers #2013 and #2015–#2036 (including the existing #2020 Turnip PR). It was compared against main `e2687c6c04cef8fbd9a0744fd4899bea32b783c2`. The measurements in the individual benchmark receipts are specific to their fixtures and snapshots, not a single combined application speedup. See [the benchmark index](README.md) and [code generation measurements](../../docs/codegen-2030-2034-measurements.md).

## Verification boundaries

The full native debug conformance suite used the optimized CI-profile compiler at `9e77200f` (LLVM 23.1.9; SHA-256 `13cd42e930e96039a6e845ece1c228194ae432910eddfae7c71b7cee5a4131b1`), with verdict caching disabled: **1,129 passed, 0 failed, 10 skipped**. This pins what was actually executed; later changes are not retroactively included in that result. The full native release suite is a separate run. Earlier integrated runtime coverage included **496 standard-library tests in each profile**, and all **117 official packages** passed source checking including test declarations; those package checks are not a claim that every package's native tests executed.

The follow-up integrated compiler at `07a05336` independently passed both complete WASI debug/release suites with WASI SDK 35.0 and Wasmtime 51.0.2. Each profile included 25 native/WASI program pairs, 12 selected unit runs, 3 capability/target cases, 2 error paths, one allocation leak check and 4 CLI runs. All 12 unsupported CLI/config combinations and 11 WASI diagnostic fixtures, native manifest linkage and a shared frontend failure were checked. There were also 16 direct and legacy archive check/build refusal cases across both Wasm targets and four actual Wasmtime runs of a dead-native-branch fixture. The guard correction allows a real unsupported `mmap` call to report E0313, without disabling E0222 for invalid user-owned layout assertions.

The code-generation follow-up at `d66f429a` passed workspace formatting and strict Clippy for codegen and driver all targets with Cranelift enabled. The guarded byte comparison passed 38 focused checks, including early and late mismatches, output parity and emitted browser Wasm under Node. The integrated compiler at `53337d75` reproduced debug/release output, all 34 mismatch placements, four destructor paths, counted short-circuit and negative examples retaining loops. Direct/legacy WASI refusals still passed. Linux local-stdlib A/B at `ae0d9a59` verified six IPv4/IPv6 socket and DNS cases after the UDP optimization, including malformed ports. The A/B is not a new final embedded compiler vs main benchmark.

## Retained limitations

- Native Windows/macOS/mobile execution and real device/accessibility/hardware acceptance require hosted CI or physical devices. Cross-emitted COFF/Mach-O/ELF objects and relocatable links are not native OS runs.
- Native Unix-domain socket binding is denied by the local cloud policy. The corresponding stdio and fallback paths were exercised; the strict socket tests are retained for CI.
- Ordinary tests still use LLVM. Cranelift was extended for eligible doc tests and optional per-function AOT backing; the existing AOT object is not a linkable sidecar for the ordinary LLVM harness. See [the actual ELF probe](../../docs/compiler-performance-1486.md#ordinary-test-blocks-current-mixed-backend-boundary).
- Direct archive emission and unit IR reuse remain guarded rather than silently forcing defaults without sufficient target/ownership and whole-command evidence.
- The unprofitable little-endian wide-load experiment was excluded. IPv4 compatibility costs and the controlled UDP mitigation are recorded in [the IPv4 receipt](ipv4/README.md); the mitigation does not establish a TCP gain.
