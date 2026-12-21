#!/usr/bin/env python3
"""Verify owned io_uring operations and the platform boundary in both profiles."""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SUFFIX = ".exe" if os.name == "nt" else ""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / f"carrot{SUFFIX}")
    args = parser.parse_args()
    compiler = args.carrot.resolve()
    with tempfile.TemporaryDirectory(prefix="carrot-iouring-") as work:
        env = os.environ | {
            "CARROT_PACKAGES": str(ROOT / "packages"),
            "CARROT_TARGET_DIR": str(Path(work) / "target"),
        }
        for profile in ([], ["--release"]):
            subprocess.run(
                [str(compiler), "test", "--offline", "--lib", "-j1", "-v", *profile, "packages/iouring"],
                cwd=ROOT, env=env, check=True, timeout=300,
            )
        # A policy/OS skip is valid; unexpected setup or I/O errors are not.
        subprocess.run(
            [str(compiler), "run", "--offline", "--release", "benches/iouring/read.ct"],
            cwd=ROOT, env=env, check=True, timeout=120,
        )


if __name__ == "__main__":
    main()
