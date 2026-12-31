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


def check(library: Path) -> None:
    check_install_name(library)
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
