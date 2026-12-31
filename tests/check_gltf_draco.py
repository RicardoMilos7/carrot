#!/usr/bin/env python3
"""Exercise the actual native provider, refusing skipped or zero-test receipts."""
import argparse
import os
from pathlib import Path
import platform
import re
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, required=True)
    parser.add_argument("--provider", type=Path, required=True)
    args = parser.parse_args()
    provider = args.provider
    if provider.is_dir():
        name = {"Windows": "carrot_draco.dll", "Darwin": "libcarrot_draco.dylib"}.get(
            platform.system(), "libcarrot_draco.so"
        )
        provider = provider / name
    provider = provider.resolve(strict=True)
    compiler = args.carrot.resolve()
    if sys.platform == "win32" and not compiler.is_file():
        compiler = compiler.with_suffix(".exe")
    compiler = compiler.resolve(strict=True)
    env = dict(os.environ, CARROT_GLTF_DRACO_LIBRARY=str(provider), CARROT_NO_VERDICT_CACHE="1",
               NO_COLOR="1")
    for profile in ([], ["--release"]):
        result = subprocess.run(
            [str(compiler), "test", "packages/gltf", "--offline", "-j1", "--filter", "Draco", *profile],
            env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            encoding="utf-8", errors="replace", timeout=600, check=False,
        )
        print(result.stdout)
        if result.returncode or not re.search(r"test result: 7 passed, 0 failed", result.stdout):
            raise SystemExit("Draco native gate did not execute all seven tests")


if __name__ == "__main__":
    main()
