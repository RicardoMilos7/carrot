#!/usr/bin/env python3
"""Smoke-load a built native wgpu provider and create and release an instance."""
import argparse
import ctypes
from pathlib import Path


def check(library: Path) -> None:
    lib = ctypes.CDLL(str(library))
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
    args = parser.parse_args()
    library = args.library.resolve(strict=True)
    check(library)
    print(f"PASS provider smoke: {library}")


if __name__ == "__main__":
    main()
