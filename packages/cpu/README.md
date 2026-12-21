# cpu

Use `cpu.info()` to capture a process-visible snapshot, then query it repeatedly
with `info.has(cpu.Feature.Avx2)`. `cpu.compiled_with` describes the target
baseline independently of what the operating system reports.

Linux x86-64 uses kernel flags common to all reported CPUs; ARM64 also reads
the kernel's auxiliary-vector hardware capabilities. macOS uses the available
`hw.optional` queries and Windows uses `IsProcessorFeaturePresent`
([Win32 constants](https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-isprocessorfeaturepresent)).
Unreported optional capabilities are conservatively absent.

The #1349 checkpoint reports logical parallelism and Linux identity fields.
CPUID and XGETBV intrinsics, complete native identity/cache and heterogeneous
topology, and a process-wide cache are not included. Retain the snapshot to
avoid repeated OS queries. Local x86-64 Linux verification:

    carrot test packages/cpu
