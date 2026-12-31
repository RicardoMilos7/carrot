#!/usr/bin/env python3
"""Smoke-load a built native wgpu provider and create and release an instance."""
import argparse
import ctypes
from pathlib import Path
import subprocess
import sys

APPLE_INSTALL_NAME = "@rpath/libwgpu_native.dylib"


def check_install_name(library: Path) -> None:
    if sys.platform != "darwin" or library.suffix != ".dylib":
        return
    table = subprocess.check_output(["otool", "-D", library], text=True, timeout=30)
    names = [line.strip() for line in table.splitlines()[1:] if line.strip()]
    if names != [APPLE_INSTALL_NAME]:
        raise SystemExit(
            f"{library} has install name {names or ['none']}; expected {APPLE_INSTALL_NAME} "
            "(a build-folder path is not relocatable)"
        )

from provider_symbols import PIPELINE_CACHE_SYMBOLS

def check(library: Path, require_cache_extension: bool = False) -> None:
    check_install_name(library)
    lib = ctypes.CDLL(str(library))
    if require_cache_extension:
        missing = [name for name in PIPELINE_CACHE_SYMBOLS if not hasattr(lib, name)]
        if missing:
            raise SystemExit(f"native provider is missing cache ABI symbols: {missing}")
        # These private C ABI entry points must be present even on backends
        # where persistent cache creation is unsupported. Null inputs are safe
        # refusal paths and need no physical adapter or driver feature.
        create = lib.carrotGpuPipelineCacheCreate
        create.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.POINTER(ctypes.c_uint32)]
        create.restype = ctypes.c_void_p
        accepted = ctypes.c_uint32(99)
        if create(None, None, 0, ctypes.byref(accepted)) or accepted.value != 0:
            raise SystemExit("cache creation did not refuse a null device")
        identity = lib.carrotGpuPipelineCacheIdentity
        identity.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
        identity.restype = ctypes.c_uint32
        if identity(None, None) != 0:
            raise SystemExit("cache identity did not refuse a null device")
        export = lib.carrotGpuPipelineCacheExport
        export.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t]
        export.restype = ctypes.c_size_t
        if export(None, None, 0) != 0:
            raise SystemExit("cache export did not refuse a null cache")
        release = lib.carrotGpuPipelineCacheRelease
        release.argtypes = [ctypes.c_void_p]
        release.restype = None
        release(None)
        for name in ("carrotGpuCreateComputePipelineCached", "carrotGpuCreateRenderPipelineCached"):
            pipeline = getattr(lib, name)
            pipeline.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p]
            pipeline.restype = ctypes.c_void_p
            if pipeline(None, None, None):
                raise SystemExit(f"{name} did not refuse a null device")
    lib.wgpuCreateInstance.argtypes = [ctypes.c_void_p]
    lib.wgpuCreateInstance.restype = ctypes.c_void_p
    lib.wgpuInstanceProcessEvents.argtypes = [ctypes.c_void_p]
    lib.wgpuInstanceProcessEvents.restype = None
    lib.wgpuInstanceRelease.argtypes = [ctypes.c_void_p]
    lib.wgpuInstanceRelease.restype = None
    instance = lib.wgpuCreateInstance(None)
    if not instance:
        raise SystemExit(f"wgpuCreateInstance returned null from {library}")
    lib.wgpuInstanceProcessEvents(instance)
    lib.wgpuInstanceRelease(instance)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--library", type=Path, required=True, help="built wgpu_native provider library")
    parser.add_argument("--require-cache-extension", action="store_true", help="require the repository-built private cache ABI (not legacy providers)")
    args = parser.parse_args()
    library = args.library.resolve(strict=True)
    check(library, args.require_cache_extension)
    print(f"PASS provider smoke: {library}")


if __name__ == "__main__":
    main()
