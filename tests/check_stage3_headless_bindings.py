#!/usr/bin/env python3
"""Build pinned SDL3, Box2D and GLFW sources and run native headless oracles."""

import argparse
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile

from check_stage3_bindings import ROOT, executable, run


# CMake's runtime/link manifest follows this order.
PROVIDERS = (
    ("sdl3", "sdl", "SDL3-shared"),
    ("box2d", "box2d", "box2d"),
    ("glfw", "glfw", "glfw"),
)
ARCHITECTURES = {"x86_64": "x64", "aarch64": "ARM64"}


def provider_files(record, build):
    """Require each runtime and import library to be from the fresh build."""
    paths = [Path(line).resolve(strict=True) for line in record.read_text(encoding="utf-8").splitlines()]
    expected = 2 * len(PROVIDERS)
    if len(paths) != expected or any(not path.is_file() or not path.is_relative_to(build) for path in paths):
        raise ValueError(f"expected exactly {expected} runtime/link entries under {build}")
    return paths


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk-root", type=Path, required=True, help="directory with the trusted sdl, box2d and glfw sources")
    parser.add_argument("--carrot", type=Path, required=True, help="path to the native Carrot executable")
    parser.add_argument("--expect-arch", choices=ARCHITECTURES, help="require a particular native architecture")
    args = parser.parse_args()
    args.sdk_root = args.sdk_root.resolve(strict=True)
    args.carrot = executable(args.carrot)
    system = platform.system()
    host = platform.machine().lower()
    arch = args.expect_arch or {"amd64": "x86_64", "arm64": "aarch64"}.get(host, host)
    if system not in ("Linux", "Darwin", "Windows") or arch not in ARCHITECTURES:
        parser.error(f"unsupported native OS or architecture: {system} {arch}")
    for _, source, _ in PROVIDERS:
        if not (args.sdk_root / source / "CMakeLists.txt").is_file():
            raise ValueError(f"expected CMake source in {args.sdk_root / source}")
    with tempfile.TemporaryDirectory(prefix="carrot-bind-") as directory:
        work = Path(directory).resolve()
        build = work / "b"
        # MSVC accepts the architecture explicitly. The native C and Carrot
        # probes in the runner still reject a cross-compiled or emulated run.
        target_args = ("-A", ARCHITECTURES[arch]) if system == "Windows" else ()
        run(["cmake", "-S", ROOT / "tests/stage3_bindings/providers", "-B", build,
             "-DCMAKE_BUILD_TYPE=Release", f"-DSTAGE3_SDK_ROOT={args.sdk_root}", *target_args], cwd=work)
        targets = [target for _, _, target in PROVIDERS]
        run(["cmake", "--build", build, "--config", "Release", "--target", *targets, "--parallel", "2"],
            cwd=work, timeout=600)
        paths = provider_files(build / "providers-Release.txt", build)
        verify = [sys.executable, ROOT / "tests/check_stage3_bindings.py", "--carrot", args.carrot,
                  "--expect-arch", arch, "--expect-platform", system, "--require-runtime"]
        for (name, source, _), library, linker in zip(PROVIDERS, paths[::2], paths[1::2]):
            verify += ["--sdk", f"{name}={args.sdk_root / source / 'include'}",
                       "--library", f"{name}={library}"]
            if os.name == "nt":
                verify += ["--link-lib", f"{name}={linker}"]
        run(verify, cwd=work, timeout=900)
        run([*verify, "--release"], cwd=work, timeout=900)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"headless binding verification failed: {error}", file=sys.stderr)
        sys.exit(1)
