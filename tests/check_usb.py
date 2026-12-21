#!/usr/bin/env python3
"""Check USB descriptors, synthetic transport, and an explicitly provisioned emulator."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from usb_emulator_gate import EmulatorMissing, find_gadget

ROOT = Path(__file__).resolve().parents[1]
SUFFIX = ".exe" if os.name == "nt" else ""


def check_emulator(carrot, work, env, required, release=False):
    try:
        if sys.platform != "linux":
            raise EmulatorMissing("dummy_hcd/g_zero is Linux-only")
        if env.get("CARROT_TEST_USB_EMULATOR") != "1":
            raise EmulatorMissing("CARROT_TEST_USB_EMULATOR=1 is not set")
        gadget = find_gadget()
    except EmulatorMissing as why:
        if required:
            raise SystemExit(f"FAIL required USB emulator: {why}") from why
        print(f"SKIP USB emulator: {why}", flush=True)
        return
    except ValueError as why:
        raise SystemExit(f"FAIL USB emulator setup: {why}") from why

    fixture = Path(work) / "usb-virtual-gadget"
    profile = ["--release"] if release else []
    subprocess.run(
        [carrot, "build", "--offline", *profile,
         str(ROOT / "packages" / "usb" / "fixtures" / "virtual_gadget.ct"), "-o", str(fixture)],
        cwd=work, env=env, check=True, timeout=180,
    )
    subprocess.run(
        [str(fixture), gadget.controller, gadget.device, str(gadget.bus), str(gadget.address)],
        cwd=work, env=env, check=True, timeout=30,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / f"carrot{SUFFIX}")
    parser.add_argument("--require-emulator", action="store_true", help="fail if g_zero emulation cannot run")
    parser.add_argument("--emulator-only", action="store_true", help="run only the Linux emulation gate")
    parser.add_argument("--release", action="store_true", help="build the emulator-only fixture in release mode")
    args = parser.parse_args()
    if args.release and not args.emulator_only:
        parser.error("--release applies only with --emulator-only")
    carrot = str(args.carrot.resolve())
    selected = os.environ.get("CARROT_TEST_USB") or os.environ.get("BURDIN_TEST_USB")
    if selected and not re.fullmatch(r"[a-fA-F0-9]{4}:[a-fA-F0-9]{4}", selected):
        parser.error("CARROT_TEST_USB must be a four-digit VID:PID")
    with tempfile.TemporaryDirectory(prefix="carrot-usb-check-") as work:
        env = os.environ | {
            "CARROT_PACKAGES": str(ROOT / "packages"),
            "CARROT_TARGET_DIR": str(Path(work) / "target"),
        }
        if args.emulator_only:
            check_emulator(carrot, work, env, args.require_emulator, args.release)
            return
        if sys.platform == "linux":
            subprocess.run(
                [sys.executable, str(ROOT / "tests" / "test_usb_emulator_gate.py")],
                cwd=work, env=env, check=True, timeout=10,
            )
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
        check_emulator(carrot, work, env, args.require_emulator)
    print("USB descriptor and selected transport checks passed.")


if __name__ == "__main__":
    main()
