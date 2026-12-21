# cpu

Use `cpu.info()` to capture a CPU snapshot, then query it repeatedly with
`info.has(cpu.Feature.Avx2)`. `cpu.compiled_with` describes the target
baseline independently of what the operating system reports.

`logical_cores` is the available-parallelism value for the caller. The
optional counts in `topology` are system or guest online counts and may
not reflect process affinity or container quotas. Cache size and line
size are reported per instance; multiplicity is unknown if the OS does
not identify sharing. Use `CacheInfo.total_size_bytes()` for the total capacity
of its reported instances. It returns `None` instead of guessing or wrapping.
Core classes are OS-local, not comparable across machines. Missing identity fields or selectors remain `Option.None`.

- **x86-64 on Linux, macOS and Windows:** reads CPUID for identity and
  instruction features. AVX, FMA, AVX2 and AVX-512 require both the relevant
  CPUID bits and operating-system register support in XCR0. Linux intersects
  the native result with the common kernel flags when present.
- **Linux AArch64:** decodes the process's ELF HWCAP/HWCAP2 bits, and reports
  Arm implementer and part IDs from the kernel where available.
  `info().arm_cores` lists individual logical CPUs, so heterogeneous
  machines retain each reported identity. The report-wide fields remain
  absent when the cores disagree. Linux topology comes from
  `/sys/devices/system/cpu`.
- **macOS AArch64:** uses optional `hw.optional.arm.FEAT_*` selectors and the
  OS-reported brand. CRC32 uses Apple's documented selector; equivalent
  legacy aliases are consulted only when the modern selector is absent.
  Both macOS architectures use sysctl topology data.
  Apple silicon can identify one L2 cache when an entire enabled performance
  tier shares it. A single reported width is not enough to count additional
  clusters with unknown widths.
- **Windows ARM64:** uses `IsProcessorFeaturePresent` including newer feature
  selectors when the OS recognizes them. Both Windows architectures use
  [GetLogicalProcessorInformationEx](https://learn.microsoft.com/windows/win32/api/sysinfoapi/nf-sysinfoapi-getlogicalprocessorinformationex)
  for topology. Windows optionally reads processor vendor and brand from
  its hardware registry when CPUID does not supply them. ARM implementer/
  part and instruction features without a documented OS selector are not guessed.
- **WebAssembly:** not currently supported by this native package.

Unreported optional capabilities are conservatively absent. Standalone `has`
and `features` share a process-wide capability snapshot; the first native call
that needs it detects features without walking cache topology. `info()` still
reads a fresh host snapshot when you need current topology or identity.

`carrot test --offline packages/cpu` exercises the running host, deterministic
Linux sysfs, Darwin sysctl and Win64 records, real AMD and Intel x86 CPUID
dumps, captured Apple M1 Pro and AWS Graviton3 OS reports, and synthetic
AArch64 HWCAP and OS-state combinations.

```sh
python3 tests/check_cpu.py --carrot /absolute/path/to/carrot
```

The host check compares detected identity, flags and topology against its OS
and checks that an ARM64 target rejects unguarded x86 instructions. For an
acceptance run pin `--expect-platform` and `--expect-arch`, and use
`--require-topology` to require independent physical counts. Pass `--release`
to check an optimized executable as well. On native ARM64
Linux, `--write-arm-hwcap PATH` records the exact capability words after the
checks pass. The bundled AWS generation fixture instead replays the subset
covered by AWS's measured HWCAP table. The `linux-arm64-native` CI job runs
both probe profiles and records the real release-probe words in the job summary.
