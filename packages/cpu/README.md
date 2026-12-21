# cpu

Use `cpu.info()` to capture a CPU snapshot, then query it repeatedly with
`info.has(cpu.Feature.Avx2)`. `cpu.compiled_with` describes the target
baseline independently of what the operating system reports.

`logical_cores` is the available-parallelism value for the caller. The
optional counts in `topology` are system or guest online counts and may
not reflect process affinity or container quotas. Cache size and line
size are reported per instance; multiplicity is unknown if the OS does
not identify sharing. Core classes are OS-local, not comparable across
machines. Missing identity fields or selectors remain `Option.None`.

- **Linux:** intersects kernel CPU flags across reported CPUs, with ARM64
  aux-vector capabilities. Reads the first reported identity, including ARM
  implementer and part, and reads processor/cache sharing from
  `/sys/devices/system/cpu`.
- **macOS:** uses `sysctl` for available feature flags, CPU identity,
  core counts, performance classes and caches. Missing Darwin selectors
  are normal on other architectures and OS versions.
- **Windows:** uses `IsProcessorFeaturePresent` and
  [GetLogicalProcessorInformationEx](https://learn.microsoft.com/windows/win32/api/sysinfoapi/nf-sysinfoapi-getlogicalprocessorinformationex)
  for flags, physical and online logical core counts, efficiency classes and
  caches. Windows vendor/brand/part identity is not yet reported.
- **WebAssembly:** only the target baseline, with no native topology.

Unreported optional capabilities are conservatively absent. The package
does not yet use CPUID or XGETBV intrinsics and does not infer unavailable
flags or model details. Keep a snapshot for repeated work instead of
redetecting after every operation. Standalone `has` and `features` do
not enumerate caches.

Verification: `carrot test packages/cpu` exercises the running host and
deterministic Linux sysfs, Darwin sysctl and Win64 record fixtures.
