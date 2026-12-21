# CPU feature and topology discovery (#1349)

The `cpu` official package reports conservative, OS-provided observations. A
result is a snapshot, not a promise that an independent unguarded machine
instruction is safe on every later host.

## CPU1. Compiled and detected capabilities

`compiled_with` reports SSE2 for x86-64 and NEON for AArch64: target
baselines, not interchangeable with OS observations. `info().has` queries
a snapshot without repeating detection. `features()` and `has()` enumerate
OS capability flags without probing cache topology. Keep a snapshot at
the caller if repeated probes are undesirable; there is no process-wide
feature cache here.

Linux x86 intersects kernel-reported flags, and Linux AArch64 reads
AT_HWCAP and AT_HWCAP2. Darwin uses its available sysctl capability selectors.
Windows calls `IsProcessorFeaturePresent`. Unreported optional capabilities
are absent. The native CPU package does not use CPUID or XGETBV intrinsics;
there is no independent XCR0 validation or cross-platform full x86 flag
decoder in this revision. WebAssembly does not reach host sysfs or native FFI.

## CPU2. Identity

Linux exposes the first kernel-reported identity and ordinary x86 fields.
AArch64 implementer and part values are parsed when present, as numbers
rather than guessed vendor marketing strings. Darwin exposes the optional
brand and native x86 sysctl vendor/family/model/stepping. Modern Windows
vendor/brand/model data are not inferred from architecture flags.

## CPU3. Host topology

`logical_cores` reports operating-system thread parallelism. The optional
host-online logical and physical counts in `topology` are independent of
process affinity, quotas and throttling. Linux uses sysfs online indexes
and per-core sibling lists (physical package, die and core IDs are a
fallback). Darwin uses physical/logical counts and perflevel selectors.
Win64 parses length-tagged `GetLogicalProcessorInformationEx` records,
counting each physical core record and the set logical processor mask
bits. Class numbers and labels are OS-specific.

Cache sizes and cache-line sizes are per reported cache. Linux sharing
masks, Darwin global/perflevel sizes and Win64 cache records are used
when present. Identifiable cache instances are deduplicated/counted;
unknown multiplicities are `None`. Linux limits topology scanning to
CPU IDs below 8192 and 16 cache slots per CPU; Win64 caps the buffer at
1 MiB and validates the whole record walk before returning a snapshot.

## CPU4. Verification

`carrot test --offline packages/cpu` exercises the running host, deterministic
Linux flag/cpu-list/SMT/cache fixtures, Darwin perflevel data, and valid
and malformed Win64 relationship records. `carrot test --offline --release
packages/cpu` repeats release verification. `carrot test --offline --doc
packages/cpu` compiles and runs the public examples.

Linux x86-64 native tests pass. Both Darwin and both Windows target
architectures pass `carrot check --offline --tests --target <triple>
packages/cpu`; this does not verify physical macOS/Windows/ARM hardware, their
native sysctl/Win32 calls, or independently decoded CPUID/XGETBV dumps.
The CPUID point remains open and has no compile-fail intrinsic fixture.
