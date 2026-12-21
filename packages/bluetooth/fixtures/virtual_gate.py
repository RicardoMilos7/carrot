"""Run GATT against preprovisioned virtual controllers and a private BlueZ bus."""

import ctypes.util
import importlib.util
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import time


class EmulatorMissing(Exception):
    """The isolated BlueZ fixture was not provisioned."""


def select_adapters(value, sysfs=Path("/sys")):
    if not value:
        raise EmulatorMissing("CARROT_TEST_BLUETOOTH_VHCI is not set")
    if not re.fullmatch(r"hci[0-9]+:hci[0-9]+", value):
        raise ValueError("CARROT_TEST_BLUETOOTH_VHCI must be central:peripheral, for example hci0:hci1")
    central, peripheral = value.split(":")
    if central == peripheral:
        raise ValueError("the virtual central and peripheral must be distinct adapters")
    class_dir = sysfs / "class/bluetooth"
    if not class_dir.is_dir():
        raise EmulatorMissing("Linux Bluetooth sysfs is unavailable")
    controllers = [node for node in class_dir.iterdir() if re.fullmatch(r"hci[0-9]+", node.name)]
    for node in controllers:
        expected = sysfs / "devices/virtual/bluetooth" / node.name
        if node.resolve(strict=False) != expected:
            raise ValueError("refusing virtual BLE test while a non-virtual HCI controller is present")
    names = {node.name for node in controllers}
    if not {central, peripheral}.issubset(names):
        raise EmulatorMissing("the selected virtual controllers are not present")
    if len(names) != 2:
        raise ValueError("the isolated BLE fixture must contain only the selected virtual controllers")
    return central, peripheral


def validate_socket(raw):
    if not raw:
        raise EmulatorMissing("CARROT_TEST_BLUETOOTH_VHCI_BUS is not set")
    if not re.fullmatch(r"/[A-Za-z0-9/_.-]+", raw) or len(raw) >= 104:
        raise ValueError("the private bus must be an absolute filesystem socket path, not a D-Bus address")
    socket = Path(raw)
    if socket.resolve(strict=False) != socket:
        raise ValueError("the private bus path must be canonical, without symlink aliases")
    try:
        info = socket.stat()
        directory = socket.parent.stat()
    except FileNotFoundError as why:
        raise EmulatorMissing("the private bluetoothd bus socket is absent") from why
    uid = os.getuid()
    if not stat.S_ISSOCK(info.st_mode) or info.st_uid != uid:
        raise ValueError("the private bus must be a socket owned by the runner user")
    if not stat.S_ISDIR(directory.st_mode) or directory.st_uid != uid or directory.st_mode & 0o077:
        raise ValueError("the bus socket must be immediately inside a private runner-owned directory (0700)")
    return f"unix:path={socket}"


def run_virtual(compiler, flags, work, env, fixture_dir):
    if sys.platform != "linux":
        raise EmulatorMissing("btvirt is Linux-only")
    central, peripheral = select_adapters(env.get("CARROT_TEST_BLUETOOTH_VHCI"))
    address = validate_socket(env.get("CARROT_TEST_BLUETOOTH_VHCI_BUS"))
    missing = [exe for exe in ("btvirt", "cc") if shutil.which(exe) is None]
    missing.extend(name for name in ("dbus", "gi") if importlib.util.find_spec(name) is None)
    if not ctypes.util.find_library("systemd"):
        missing.append("libsystemd")
    if missing:
        raise EmulatorMissing("missing emulator prerequisites: " + ", ".join(missing))
    work = Path(work)
    bus_env = env | {
        "CARROT_TEST_BLUEZ_BUS": address,
        "DBUS_SYSTEM_BUS_ADDRESS": address,
        "CARROT_TEST_BT_VHCI_ACTIVE": "1",
    }
    shim = work / "vhci-bus.so"
    subprocess.run(
        ["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared",
         str(fixture_dir / "mock_open.c"), "-l:libsystemd.so.0", "-o", str(shim)],
        cwd=work, env=bus_env, check=True, timeout=60,
    )
    native = work / "ble-virtual-central"
    subprocess.run(
        [compiler, "build", "--offline", *flags, str(fixture_dir / "virtual_central.ct"), "-o", str(native)],
        cwd=work, env=bus_env, check=True, timeout=180,
    )
    log = work / "virtual-peripheral.log"
    with log.open("wb") as stream:
        peer = subprocess.Popen(
            [sys.executable, "-u", str(fixture_dir / "virtual_peripheral.py"), peripheral],
            cwd=work, env=bus_env, stdout=stream, stderr=subprocess.STDOUT,
        )
        try:
            until = time.monotonic() + 15
            while "READY" not in log.read_text(errors="replace").splitlines():
                if peer.poll() is not None or time.monotonic() >= until:
                    raise RuntimeError("virtual GATT peripheral failed to register:\n" + log.read_text(errors="replace"))
                time.sleep(0.05)
            # Guard again before the only client invocation that can scan/connect.
            try:
                select_adapters(f"{central}:{peripheral}")
                if validate_socket(env.get("CARROT_TEST_BLUETOOTH_VHCI_BUS")) != address:
                    raise RuntimeError("private bus path changed while preparing the fixture")
            except EmulatorMissing as why:
                raise RuntimeError("provisioned virtual HCI disappeared while preparing the fixture") from why
            subprocess.run([str(native), str(shim), central], cwd=work, env=bus_env, check=True, timeout=45)
        finally:
            if peer.poll() is None:
                peer.terminate()
                try:
                    peer.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    peer.kill()
                    peer.wait()
