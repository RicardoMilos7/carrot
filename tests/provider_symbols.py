"""Private provider ABI additions that must survive native/mobile linking."""

PIPELINE_CACHE_SYMBOLS = (
    "carrotGpuPipelineCacheCreate",
    "carrotGpuPipelineCacheRelease",
    "carrotGpuPipelineCacheExport",
    "carrotGpuPipelineCacheIdentity",
    "carrotGpuCreateComputePipelineCached",
    "carrotGpuCreateRenderPipelineCached",
)


def missing_exports(nm_output: str, prefix: str = "") -> list[str]:
    """An exact defined external name, not a local symbol/prefix substring.

    Callers use nm's global/defined-only flags before passing the output.
    Apple Mach-O prepends an underscore to C ABI symbols.
    """
    names = {line.split()[-1] for line in nm_output.splitlines() if line.split()}
    return [name for name in ("wgpuCreateInstance", *PIPELINE_CACHE_SYMBOLS) if prefix + name not in names]
