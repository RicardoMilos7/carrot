#!/usr/bin/env python3
"""Run the cross-platform file-range and loopback contract tests."""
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
    with tempfile.TemporaryDirectory(prefix="carrot-zerocopy-") as work:
        env = os.environ | {"CARROT_PACKAGES": str(ROOT / "packages"), "CARROT_TARGET_DIR": str(Path(work) / "target")}
        for profile in ("debug", "release"):
            flags = ["--release"] if profile == "release" else []
            subprocess.run(
                [str(args.carrot.resolve()), "test", "--offline", "--lib", "-j1", *flags, "packages/zerocopy"],
                cwd=ROOT, env=env, check=True, timeout=300,
            )
            # Exercise the official-package archive as a user would. A
            # package-local `carrot test` links source and can miss incorrectly
            # retained foreign-platform symbols in the compiled library.
            subprocess.run(
                [str(args.carrot.resolve()), "run", "--offline", *flags,
                 "packages/zerocopy/fixtures/public_send.ct"],
                cwd=ROOT, env=env, check=True, timeout=300,
            )

if __name__ == "__main__":
    main()
