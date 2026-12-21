#!/usr/bin/env python3
"""Verify BLE without using a host radio unless a peripheral is explicitly supplied."""
import argparse
import ctypes.util
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile

FIXTURES = Path(__file__).resolve().parent
ROOT = FIXTURES.parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default="carrot", help="Carrot compiler executable")
    parser.add_argument("--release", action="store_true", help="check the release profile")
    parser.add_argument("--require-private-bus", action="store_true", help="fail rather than skip Linux's mock bus")
    args = parser.parse_args()
    tool = shutil.which(args.carrot)
    if tool is None:
        parser.error(f"Carrot executable not found: {args.carrot}")
    tool = str(Path(tool).resolve())
    env = os.environ.copy()
    env.setdefault("CARROT_PACKAGES", str(ROOT / "packages"))
    env.setdefault("CARROT_JOBS", "1")
    env["CARROT_OFFLINE"] = "1"
    if args.release:
        env["CARROT_BT_MOCK_RELEASE"] = "1"
    profile = ["--release"] if args.release else []
    # All generated files inherit the caller's temp-directory choice.
    with tempfile.TemporaryDirectory(prefix="carrot-ble-validate-") as work:
        subprocess.run(
            [tool, "run", "--offline", *profile, str(FIXTURES / "platform_probe.ct")],
            cwd=work, env=env, check=True,
        )
        if platform.system() == "Linux":
            missing = [exe for exe in ("bash", "cc", "dbus-daemon") if not shutil.which(exe)]
            if not ctypes.util.find_library("systemd"):
                missing.append("libsystemd")
            if missing:
                why = "missing " + ", ".join(missing)
                if args.require_private_bus:
                    raise SystemExit("Required private-bus BlueZ check cannot run: " + why)
                print("SKIP private-bus BlueZ: " + why, flush=True)
            else:
                subprocess.run(
                    ["bash", str(FIXTURES / "check_mock.sh"), tool], cwd=work, env=env, check=True
                )
        else:
            print("SKIP private-bus BlueZ: Linux-only fixture", flush=True)

        print("SKIP virtual HCI: this check uses a private D-Bus service, not btvirt or a radio", flush=True)
        address = env.get("CARROT_TEST_BLUETOOTH") or env.get("BURDIN_TEST_BLUETOOTH")
        if not address:
            print("SKIP radio: no explicit CARROT_TEST_BLUETOOTH peripheral", flush=True)
        elif platform.system() != "Linux":
            print("SKIP radio: no non-Linux BLE provider", flush=True)
        else:
            if not re.fullmatch(r"[a-fA-F0-9]{2}(?::[a-fA-F0-9]{2}){5}", address):
                parser.error("CARROT_TEST_BLUETOOTH must be an explicit six-octet device address")
            subprocess.run(
                [tool, "run", "--offline", *profile, str(FIXTURES / "live_central.ct"), "--", address],
                cwd=work, env=env, check=True, timeout=120,
            )


if __name__ == "__main__":
    main()
