#!/usr/bin/env python3
"""Check recorded USB descriptors and, on Unix, the synthetic libusb transport."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SUFFIX = ".exe" if os.name == "nt" else ""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / f"carrot{SUFFIX}")
    args = parser.parse_args()
    carrot = str(args.carrot.resolve())
    selected = os.environ.get("CARROT_TEST_USB") or os.environ.get("BURDIN_TEST_USB")
    if selected and not re.fullmatch(r"[a-fA-F0-9]{4}:[a-fA-F0-9]{4}", selected):
        parser.error("CARROT_TEST_USB must be a four-digit VID:PID")
    with tempfile.TemporaryDirectory(prefix="carrot-usb-check-") as work:
        env = os.environ | {
            "CARROT_PACKAGES": str(ROOT / "packages"),
            "CARROT_TARGET_DIR": str(Path(work) / "target"),
        }
        for flags in ([], ["--release"]):
            subprocess.run(
                [carrot, "test", "--offline", "--lib", "-j1", *flags, "packages/usb"],
                cwd=ROOT, env=env, check=True, timeout=120,
            )
        if sys.platform in ("linux", "darwin"):
            subprocess.run(
                ["bash", str(ROOT / "packages/usb/fixtures/check_mock.sh"), carrot],
                cwd=ROOT, env=env, check=True, timeout=240,
            )
        else:
            print("SKIP: the synthetic libusb backend build needs Linux or macOS")
        fixture = Path(work) / f"usb-live{SUFFIX}"
        subprocess.run(
            [carrot, "build", "--offline", str(ROOT / "packages" / "usb" / "fixtures" / "live_descriptor.ct"),
             "-o", str(fixture)],
            cwd=ROOT, env=env, check=True, timeout=180,
        )
        if selected:
            subprocess.run([str(fixture), selected], cwd=work, env=env, check=True, timeout=20)
        else:
            print("SKIP hardware: CARROT_TEST_USB was not set.")
    print("USB descriptor and selected transport checks passed.")


if __name__ == "__main__":
    main()
