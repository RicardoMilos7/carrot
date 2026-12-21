#!/usr/bin/env python3
"""Compare the miniaudio bindings to a digest-locked upstream C header."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
HEADER = ("https://raw.githubusercontent.com/mackron/miniaudio/"
          "f40cf03f80cdb7e741d43e53b7e706e8c1394bcf/miniaudio.h")
SHA256 = "7e4f3f13c8fe66df2080ac3dd12a89193e3c2463cb7f067c798abd7331cd8ee6"
LIMIT = 8 * 1024 * 1024


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / ("carrot.exe" if os.name == "nt" else "carrot"))
    parser.add_argument("--header", type=Path, help="use a local copy of the exact upstream header instead of downloading")
    parser.add_argument("--sanitize", choices=("address", "address-leak"),
                        help="also instrument the real Null teardown on Linux (address-leak requires both runtimes)")
    args = parser.parse_args()
    if args.sanitize and sys.platform != "linux":
        parser.error("--sanitize requires a Linux host with Clang and compiler-rt")
    carrot = str(args.carrot.resolve())
    with tempfile.TemporaryDirectory(prefix="carrot-miniaudio-") as work:
        scratch = Path(work)
        if args.header:
            with args.header.open("rb") as source:
                data = source.read(LIMIT + 1)
        else:
            with urllib.request.urlopen(HEADER, timeout=30) as source:
                data = source.read(LIMIT + 1)
        if len(data) > LIMIT or hashlib.sha256(data).hexdigest() != SHA256:
            raise SystemExit("miniaudio upstream header digest mismatch")
        header = scratch / "miniaudio.h"
        header.write_bytes(data)
        env = os.environ | {"CARROT": carrot, "CARROT_PACKAGES": str(ROOT / "packages"),
                            "CARROT_TARGET_DIR": str(scratch / "target")}
        if os.name != "nt":
            command = ["bash", "packages/miniaudio/tests/verify_native.sh", "--upstream"]
            if args.sanitize:
                command += ["--sanitize", args.sanitize]
            subprocess.run([*command, str(header)], cwd=ROOT, env=env, check=True, timeout=500)
            return
        compiler = shutil.which("clang") or r"C:\llvm\bin\clang.exe"
        native = scratch / "layout-c.exe"
        subprocess.run(
            [compiler, "-std=c17", "-O2", "-Werror", "-I", str(scratch),
             "packages/miniaudio/tests/config_layout.c", "-o", str(native)],
            cwd=ROOT, env=env, check=True, timeout=120,
        )
        expected = subprocess.check_output([str(native)], text=True, timeout=20)
        for profile in ("debug", "release"):
            flags = ["--release"] if profile == "release" else []
            observed = subprocess.check_output(
                [carrot, "run", "--offline", *flags, "packages/miniaudio/tests/layout_probe"],
                cwd=ROOT, env=env, text=True, timeout=180,
            )
            if expected != observed:
                raise RuntimeError(f"{profile}: native Windows miniaudio configuration layouts differ")
            print(f"{profile}: {len(expected.splitlines())} native Windows miniaudio layout entries match")


if __name__ == "__main__":
    main()
