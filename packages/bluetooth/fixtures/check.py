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
import sys
import tempfile

from virtual_gate import EmulatorMissing, build_virtual, run_virtual
from mac_fixture import checked_executable, prepare_app, run_app

FIXTURES = Path(__file__).resolve().parent
ROOT = FIXTURES.parents[2]


def check_virtual(tool, profile, work, env, required):
    try:
        run_virtual(tool, profile, work, env, FIXTURES)
    except EmulatorMissing as why:
        if required:
            raise SystemExit(f"FAIL required virtual HCI: {why}") from why
        print(f"SKIP virtual HCI: {why}", flush=True)
    except (ValueError, RuntimeError) as why:
        raise SystemExit(f"FAIL virtual HCI fixture: {why}") from why


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default="carrot", help="Carrot compiler executable")
    parser.add_argument("--release", action="store_true", help="check the release profile")
    parser.add_argument("--require-private-bus", action="store_true", help="fail rather than skip Linux's mock bus")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--virtual-hci-only", action="store_true", help="run only the Linux btvirt fixture")
    mode.add_argument(
        "--build-virtual-hci-only", action="store_true",
        help="compile and link the Linux btvirt fixture without opening a bus or using controllers",
    )
    mode.add_argument("--prepare-macos-app", metavar="NEW.app", help="build an unsigned Mac hardware fixture, without opening a radio")
    mode.add_argument("--macos-app", metavar="SIGNED.app", help="run a trusted, already authorized Mac fixture on the explicitly selected peripheral")
    peer_mode = parser.add_mutually_exclusive_group()
    peer_mode.add_argument("--macos-peripheral", metavar="UUID", help="CoreBluetooth UUID used with --macos-app")
    peer_mode.add_argument("--macos-name", metavar="NAME", help="find the UUID for one exact advertised name, without connecting")
    parser.add_argument("--require-virtual-hci", action="store_true", help="fail instead of skipping missing btvirt provisioning")
    args = parser.parse_args()
    if args.build_virtual_hci_only and (args.require_virtual_hci or args.require_private_bus):
        parser.error("--build-virtual-hci-only does not run either live check")
    if (args.macos_peripheral is not None or args.macos_name is not None) and not args.macos_app:
        parser.error("--macos-peripheral and --macos-name require --macos-app")
    if (args.macos_app or args.prepare_macos_app) and (args.require_virtual_hci or args.require_private_bus):
        parser.error("Mac app modes do not run a Linux bus fixture")
    if args.macos_app and args.release:
        parser.error("select the profile when building with --prepare-macos-app")
    if args.macos_app:
        env = os.environ.copy()
        peer = (
            args.macos_peripheral if args.macos_peripheral is not None
            else env.get("CARROT_TEST_BLUETOOTH") or env.get("BURDIN_TEST_BLUETOOTH")
        )
        try:
            with tempfile.TemporaryDirectory(prefix="carrot-ble-mac-") as work:
                run_app(args.macos_app, peer, args.macos_name, env, work)
        except (OSError, ValueError, subprocess.SubprocessError) as why:
            raise SystemExit(f"FAIL macOS Bluetooth fixture: {why}") from why
        return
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
        if args.prepare_macos_app:
            try:
                app = prepare_app(args.prepare_macos_app, tool, profile, work, env, FIXTURES)
            except (OSError, ValueError, subprocess.SubprocessError) as why:
                raise SystemExit(f"FAIL preparing macOS Bluetooth fixture: {why}") from why
            print(f"Built unsigned fixture: {app}. Sign and authorize it on your Mac; no radio was opened.", flush=True)
            return
        if args.build_virtual_hci_only:
            try:
                build_virtual(tool, profile, work, env, FIXTURES)
            except EmulatorMissing as why:
                raise SystemExit(f"Cannot build virtual HCI fixture: {why}") from why
            print("Built Linux virtual HCI fixture; no Bluetooth controller or D-Bus service was used", flush=True)
            return
        if args.virtual_hci_only:
            check_virtual(tool, profile, work, env, args.require_virtual_hci)
            return
        subprocess.run(
            [tool, "run", "--offline", *profile, str(FIXTURES / "platform_probe.ct")],
            cwd=work, env=env, check=True,
        )
        subprocess.run(
            [tool, "test", "--offline", "--lib", "-j1", *profile, str(ROOT / "packages" / "bluetooth"), "portable scan"],
            cwd=work, env=env, check=True, timeout=180,
        )
        if platform.system() in {"Linux", "Darwin"}:
            subprocess.run(
                [sys.executable, str(FIXTURES / "test_mac_fixture.py")], cwd=work, env=env, check=True, timeout=10,
            )
        if platform.system() == "Linux":
            subprocess.run(
                [sys.executable, str(FIXTURES / "test_virtual_gate.py")], cwd=work, env=env, check=True, timeout=10,
            )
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

        host = platform.system()
        native = Path(work) / "ble-probe.exe"
        if host == "Windows":
            subprocess.run(
                [tool, "build", "--offline", *profile, str(FIXTURES / "live_winrt.ct"), "-o", str(native)],
                cwd=work, env=env, check=True, timeout=180,
            )
            print("Windows: native WinRT scan and GATT fixture built without opening a radio", flush=True)
        elif host == "Darwin":
            subprocess.run(
                [tool, "build", "--offline", *profile, str(FIXTURES / "live_corebluetooth.ct"),
                 "-o", str(Path(work) / "live_corebluetooth")],
                cwd=work, env=env, check=True, timeout=180,
            )
            app = prepare_app(Path(work).resolve() / "CarrotBluetoothFixture.app", tool, profile, work, env, FIXTURES)
            checked_executable(app)
            subprocess.run(
                [tool, "test", "--offline", "--lib", "-j1", *profile, str(ROOT / "packages" / "bluetooth"), "CoreBluetooth"],
                cwd=work, env=env, check=True, timeout=180,
            )
            print("macOS: CoreBluetooth fixtures linked and delegate tests ran without opening a radio", flush=True)

        check_virtual(tool, profile, work, env, args.require_virtual_hci)
        address = env.get("CARROT_TEST_BLUETOOTH") or env.get("BURDIN_TEST_BLUETOOTH")
        if not address:
            print("SKIP radio: no explicit CARROT_TEST_BLUETOOTH peripheral", flush=True)
        elif host in {"Linux", "Windows"}:
            if not re.fullmatch(r"[a-fA-F0-9]{2}(?::[a-fA-F0-9]{2}){5}", address):
                parser.error("CARROT_TEST_BLUETOOTH must be an explicit six-octet device address")
            command = (
                [str(native), address]
                if host == "Windows"
                else [tool, "run", "--offline", *profile, str(FIXTURES / "live_central.ct"), "--", address]
            )
            subprocess.run(command, cwd=work, env=env, check=True, timeout=120)
        elif host == "Darwin":
            print("SKIP radio: use --macos-app and a CoreBluetooth UUID for an explicit signed app run", flush=True)
        else:
            print("SKIP radio: no fixture for this platform", flush=True)


if __name__ == "__main__":
    main()
