#!/usr/bin/env python3
"""Verify the native serial package and optionally a user-selected loopback."""

import argparse
import os
from pathlib import Path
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
    port = os.environ.get("CARROT_TEST_SERIAL") or os.environ.get("BURDIN_TEST_SERIAL")
    receiver = os.environ.get("CARROT_TEST_SERIAL_RX")
    if receiver and not port:
        parser.error("CARROT_TEST_SERIAL_RX requires CARROT_TEST_SERIAL")
    if sys.platform == "darwin":
        # Verify the hand-written request number against the actual runner SDK.
        subprocess.run(
            ["clang", "-Werror", "-fsyntax-only", "-x", "c", "-"],
            input=(
                "#include <termios.h>\n"
                "#include <sys/ioctl.h>\n"
                "#include <IOKit/serial/ioss.h>\n"
                '_Static_assert(IOSSIOSPEED == 0x80085402UL, "Darwin serial ioctl ABI");\n'
            ),
            text=True, check=True, timeout=30,
        )
    with tempfile.TemporaryDirectory(prefix="carrot-serial-check-") as directory:
        work = Path(directory)
        env = os.environ | {"CARROT_PACKAGES": str(ROOT / "packages"), "CARROT_TARGET_DIR": str(work / "target")}
        for profile in ("debug", "release"):
            flags = ["--release"] if profile == "release" else []
            subprocess.run(
                [carrot, "test", "--offline", "--lib", "-j1", *flags, "packages/serial"],
                cwd=ROOT, env=env, check=True, timeout=300,
            )
            if port:
                binary = work / f"serial-{profile}{SUFFIX}"
                subprocess.run(
                    [carrot, "build", "--offline", *flags, "packages/serial/examples/loopback.ct", "-o", str(binary)],
                    cwd=ROOT, env=env, check=True, timeout=180,
                )
                subprocess.run([str(binary), port, *([receiver] if receiver else [])], check=True, timeout=15)
        if not port:
            print("SKIP hardware/Windows virtual pair: CARROT_TEST_SERIAL was not set")
    return 0


if __name__ == "__main__":
    sys.exit(main())
