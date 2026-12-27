# CPU feature and topology discovery (#1349)

The `cpu` official package reports conservative native and OS observations.
A result is a snapshot, not a promise that an independent unguarded machine
instruction is safe on every later host.

## CPU1. Compiled and detected capabilities

`compiled_with` reports SSE2 for x86-64 and NEON for AArch64: target
baselines, not interchangeable with OS observations. `info().has` queries
a snapshot without repeating detection. This public system-information API describes the architecture's portable minimum
and observations; it is not a query for every optional instruction enabled by a custom profile. In particular, a
CPU feature observed now is not proof that a cached specialized function is safe after hotplug or migration. The
standard-library dispatchers below use a stricter, shared execution mask. `features()` and `has()` share a
process-wide capability mask that is discovered once without probing cache
topology. `info()` snapshots the current host state independently. Concurrent
callers cannot see an incomplete mask, and `features()` returns an independent
list, not a mutable view of that cache. The compiled baseline needs no probe.

Native x86 discovery uses `__cpuid(leaf, subleaf): (u32, u32, u32, u32)`
in EAX, EBX, ECX, EDX order. It reads optional leaves only when advertised.
`unsafe __xgetbv(index): u64` reads an extended control register. For
index 0, the package requires both hardware XSAVE and OSXSAVE bits on
CPUID leaf 1 before calling it. AVX/FMA/AVX2 additionally require XCR0 bits
1–2 and AVX-512 additionally requires bits 5–7. The compiler does not infer
whether a raw XGETBV is safe from its arguments. The compile-time interpreter
never executes either instruction; non-x86-64 targets report E0317 for calls
remaining after CE4 folds target-conditional code. Linux x86 also intersects
native capabilities with the kernel's common CPU flag set when available.

Linux AArch64 decodes AT_HWCAP and AT_HWCAP2; Darwin ARM64 uses available
[sysctl capability selectors](https://developer.apple.com/documentation/kernel/1387446-sysctlbyname/determining_instruction_set_characteristics),
including the documented CRC32 selector and equivalent legacy aliases when a
modern selector is absent. Windows ARM64 calls IsProcessorFeaturePresent.
All report a feature absent if there is no confirmation. This native package
is not currently available on the WebAssembly targets.

## CPU2. Identity

CPUID vendor and brand, and base/extended family and model plus stepping,
identify x86 CPUs across the native operating systems. Linux Arm64 uses
numeric implementer and part values from the kernel's
[per-CPU report](https://github.com/torvalds/linux/blob/master/arch/arm64/kernel/cpuinfo.c).
`CpuInfo.arm_cores` reports up to 8,192 indexed logical CPUs in ascending ID
order. IDs can be sparse; a duplicate or invalid index rejects the identity
snapshot. A missing, repeated or malformed field is `None`. Each
report-wide Arm field is present only if all indexed CPUs agree on its value.
An unindexed report may supply a summary but does not invent an indexed CPU.
Other platforms return an empty `arm_cores` list. These identities are not
instruction capabilities; Linux Arm64 dispatch reads the ELF capability words. Darwin's machdep vendor and brand selectors and
Windows' read-only hardware-description vendor and brand are used when present;
the latter are bounded, decoded UTF-16 strings, not dispatch flags or ARM
part numbers. Other identity fields remain unknown unless explicitly
reported by the OS.

## CPU3. Host topology

`logical_cores` reports operating-system thread parallelism. The optional
host-online logical and physical counts in `topology` are independent of
process affinity, quotas and throttling. Linux uses sysfs online indexes
and per-core sibling lists (physical package, die and core IDs are a
fallback). When each online CPU has a consistent
[`cpu_capacity`](https://docs.kernel.org/scheduler/sched-capacity.html),
the package groups heterogeneous Linux cores by that scheduler metric without
inferring model or branded P/E labels. Darwin uses physical/logical counts and
perflevel selectors.
Win64 parses length-tagged `GetLogicalProcessorInformationEx` records,
counting each physical core record and the set logical processor mask
bits. A core must have exactly one group affinity. Overlapping masks in
one group invalidate the snapshot instead of counting a logical CPU twice.
Class numbers and labels are OS-specific.

Cache sizes and cache-line sizes are per reported cache. Linux sharing
masks, Darwin global/perflevel sizes and Win64 cache records are used when
present. Darwin's [global selectors](https://developer.apple.com/documentation/kernel/1387446-sysctlbyname/determining_system_capabilities)
describe the least performant tier. When tier counts are unavailable those
selectors report sizes, not instance counts. Apple silicon counts one L2
instance when the reported sharing width covers an entire enabled physical
tier. A width from the first cluster is not enough to count additional
clusters or partially enabled tiers. Unknown multiplicities remain `None`.
`CacheInfo.total_size_bytes()` checks the product of observed multiplicity
and per-instance size, returning `None` for unknown counts or overflow. Linux limits topology scanning to
CPU IDs below 8192 and 16 cache slots per CPU; Win64 caps the buffer at
1 MiB and validates the whole record walk before returning a snapshot.

## CPU4. Verification

`carrot test --offline packages/cpu` covers the running host, Linux flag and
topology fixtures, Darwin perflevels (including incomplete or unknown L2 sharing) and malformed
or overlapping Win64 relationship records.
It verifies real x86 register samples: the AMD guest in
`tests/cpu/amd-epyc-9v74-guest.txt` and Intel Coffee Lake in
`packages/cpu/src/fixtures/intel-coffee-lake.txt`. The Intel fixture does not
record XCR0; synthetic OS state tests AVX dispatch separately. Separate
synthetic cases test incomplete XCR0, missing CPUID leaves, and AArch64
HWCAP/HWCAP2 logic. A second fixture reconstructs just the bits Carrot consumes
from the [AWS measured Graviton table](https://aws.github.io/graviton/runtime-feature-detection.html#hwcap-by-generation);
it is not a capture of the complete raw words.

`python3 tests/check_cpu.py --carrot /absolute/path/to/carrot` compares the
native package against its host OS and checks the E0317 cross-target fixture.
On Linux AArch64 it compares the reported capability set with the host's
ELF auxiliary vector. The test can run on Linux, macOS and Windows on either
native architecture. Separate target checks prove portable source/object
generation, not execution on foreign CPUs. The public Apple M1 Pro sysctl
and AWS Graviton3 CPU-information fixtures replay actual OS reports, not
raw ARM register dumps or native execution in this run. Linux AArch64 also
compares the ordered per-CPU identities and shared implementer/part fields
against the host. A synthetic mixed-core fixture verifies that a first
processor's part ID is not misreported as a machine-wide value.

For an acceptance run with an explicit OS and ABI, pass `--expect-platform`
and `--expect-arch`; the script also checks that the produced executable reports
the matching target. Add `--require-topology` to require an independent
physical-count source (Linux sysfs, macOS sysctl, or Windows CIM). Add
`--release` to build and execute the optimized probe. For example,
on a native Linux ARM64 runner:

```sh
python3 tests/check_cpu.py --carrot /absolute/path/to/carrot \
  --expect-platform Linux --expect-arch aarch64 --require-topology \
  --write-arm-hwcap /tmp/carrot-native-hwcap.json
```

The optional file contains the raw words returned by the AArch64 verification
process after its native checks pass. No raw addressing or environment
data from the auxiliary vector is included, and an existing capture is
never overwritten.

The public-repository CI job `linux-arm64-native` builds Carrot and runs the
strict CPU host check and package tests on an Ubuntu ARM64 VM in both build
profiles. Its release probe's HWCAP JSON is recorded in the job summary.
The same runner requires positive Linux thread-affinity and NUMA-topology
signals from the affinity suite. A one-node guest does not verify physical
multi-node placement; consult the native job logs for host-policy skips.
The existing macOS ARM64 CI job pins the Darwin ABI and requires complete
online/physical counts, while the existing public Windows ARM64 release
job verifies native features and online counts in both profiles. Windows
physical-count verification remains an explicit `--require-topology` run.

For a dispatch microbenchmark, build `tests/cpu/dispatch.ct` in release using
the same compiler against each checkout's `CARROT_PACKAGES`. Time the built
executables rather than invoking the compiler for each run. On the Linux x86-64
runner, seven alternating process launches with 200 AVX2 queries per process
returned identical results; median elapsed time including process startup was
34.1 ms without caching and 1.53 ms with caching.

## CPU5. Guarded standard-library text scanning

`std.slice.bytes_ascii_prefix(bytes)` returns the count of leading ASCII bytes. The compile-time interpreter and
Wasm use a scalar scan. Native code links small private kernels on demand. The generic scalar tail handles short
inputs and reads no byte outside the view. Text validation skips ASCII runs using the same operation; its
Unicode rules and reported error offsets do not change.

The official `json` reader uses the same process mask to scan a long JSON string literal for the earliest ASCII
control (`0x00..0x1f`), `"`, or `\`. These bytes cannot occur inside a multibyte UTF-8 scalar. Raw non-ASCII
UTF-8 remains ordinary content; escape decoding and error locations stay in the package parser. Short tokens
stay on its small scalar path. The interpreter and Wasm use exactly the same predicates without optional ISA
instructions. See the [paired validation and parsing workloads](../benches/ascii-dispatch/README.md).

Both guards share one atomic feature mask across the code units in a linked program. An independently
loaded dynamic library may probe once for its own linked image. A concurrent or reentrant caller during
initialization uses the scalar path without waiting. x86-64 always permits its architectural SSE2 baseline. AVX2 is only a
candidate with an explicit x86-64-v3/v4 or `+avx2` deployment promise, or the system-wide Windows/macOS processor-feature indication.
It additionally requires CPUID XSAVE, OSXSAVE, AVX, XCR0 XMM/YMM state and AVX2. A CPUID sample from one core
is **not** enough to certify an entire heterogeneous Linux machine; a generic Linux build therefore stays
with SSE2 regardless of the build machine. ARM64 uses the system's Advanced SIMD indication (Linux/Android
HWCAP, Windows processor-feature query, or Apple's arm64 ABI). Each vector kernel has a local LLVM feature
attribute and is not inlined into the dispatcher. Missing evidence always selects the narrower path.

## CPU6. Guarded hash kernels

`crypto`'s SHA-256 (and SHA-224) and the CRC-32 and CRC-32C of `checksum` and `compress` give the start of their data to
the CPU's own instructions when it has them. The kernel hashes whole blocks and returns how many bytes it took; the
package's portable code hashes the rest, and all of it when the kernel took none. The result is the same either way.

| kernel | x86-64 | arm64 | smallest length |
| --- | --- | --- | ---: |
| SHA-256 | SHA extensions and SSE4.1 | SHA-2 instructions | 64 bytes |
| CRC-32 (IEEE) | PCLMULQDQ and SSE4.1 | CRC32 instructions | 64 bytes |
| CRC-32C (Castagnoli) | SSE4.2 | CRC32 instructions | 16 bytes |

- A program contains a kernel only when it uses that hash. Wasm and the compile-time interpreter always use the portable
  code.
- The first eligible native text, JSON or hash call publishes a **single shared mask per linked image**;
  subsequent calls use an atomic load. Short or disabled calls do not initialize it. A concurrent or reentrant
  caller during initialization takes its portable path without spinning. The caller's mask can disable a lane,
  never enable one missing from the shared mask.
- x86-64 intersects CPUID with instructions promised on *every* deployment CPU. CRC32C may use the x86-64-v2
  (or later) baseline, `+sse4.2`, or just the narrower `+crc32` instruction promise. The SHA kernel needs SHA plus SSSE3/SSE4.1; the IEEE CRC kernel needs PCLMULQDQ plus
  SSE4.1. Neither SHA nor PCLMULQDQ is implied by x86-64-v3/v4. The [Android x86-64 ABI](https://developer.android.com/ndk/guides/abis#86-64) guarantees SSE4.1 and SSE4.2.
  On Windows the [processor-feature flags](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-isprocessorfeaturepresent) and on Intel macOS the OS `hw.optional` queries may certify SSE4.1,
  SSE4.2 and AVX2, but not SHA/PCLMUL. Other x86 systems without a process-wide guarantee default to the portable
  hash path. To retain acceleration in a known homogeneous fleet, set the exact [profile features](profiles.md#bp3-settings)
  (for example `target-features = "+sse4.2,+pclmul,+sha"`); do **not** make this promise for generic distributions.
  Unlike the old single-core CPUID cache, this remains safe if a thread moves to another core. An ineligible x86
  kernel is not emitted. Text scanning still uses its x86-64 SSE2 baseline.
- arm64 asks the operating system: HWCAP on Linux and Android, `IsProcessorFeaturePresent` on Windows. Apple Silicon macOS permits both. iOS permits SHA-2, and checks the [system CRC selector](https://developer.apple.com/documentation/kernel/1387446-sysctlbyname/determining_instruction_set_characteristics);
  missing selectors, sysctl errors, and malformed results keep CRC on the portable path.
- Each kernel has its own LLVM feature attribute and is not inlined, so the rest of the program keeps the profile's
  baseline.

Witnessed by the tests of `crates/carrot_codegen/src/hashrt/`, which check each kernel against known answers and the cleared
mask, and by the tests in `packages/crypto/src/sha256.ct` and `packages/checksum/src/crc.ct`, which compare it with
the portable code at many lengths and alignments. See the [measurements](../benches/hash-dispatch/README.md).
