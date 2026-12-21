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
    return tuple(adapter for adapter, _ in adapter_identities(value, sysfs))


def adapter_identities(value, sysfs=Path("/sys")):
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
    identities = {}
    for node in controllers:
        expected = sysfs / "devices/virtual/bluetooth" / node.name
        if node.resolve(strict=False) != expected:
            raise ValueError("refusing virtual BLE test while a non-virtual HCI controller is present")
        try:
            info = node.stat()
        except FileNotFoundError as why:
            raise EmulatorMissing("a virtual HCI controller disappeared") from why
        if not stat.S_ISDIR(info.st_mode):
            raise ValueError("the virtual HCI controller does not resolve to a directory")
        identities[node.name] = (info.st_dev, info.st_ino)
    if not {central, peripheral}.issubset(identities):
        raise EmulatorMissing("the selected virtual controllers are not present")
    if len(identities) != 2:
        raise ValueError("the isolated BLE fixture must contain only the selected virtual controllers")
    return ((central, identities[central]), (peripheral, identities[peripheral]))


def validate_socket(raw):
    return bus_identity(raw)[0]


def bus_identity(raw):
    if not raw:
        raise EmulatorMissing("CARROT_TEST_BLUETOOTH_VHCI_BUS is not set")
    if not re.fullmatch(r"/[A-Za-z0-9/_.-]+", raw) or len(raw) >= 104:
        raise ValueError("the private bus must be an absolute filesystem socket path, not a D-Bus address")
    socket = Path(raw)
    if socket.resolve(strict=False) != socket:
        raise ValueError("the private bus path must be canonical, without symlink aliases")
    if socket == Path("/run/dbus/system_bus_socket"):
        raise ValueError("refusing the system D-Bus socket for virtual BLE testing")
    try:
        info = socket.stat()
        directory = socket.parent.stat()
    except FileNotFoundError as why:
        raise EmulatorMissing("the private bluetoothd bus socket is absent") from why
    uid = os.getuid()
    if not stat.S_ISSOCK(info.st_mode) or info.st_uid != uid:
        raise ValueError("the private bus must be a socket owned by the runner user")
    if not stat.S_ISDIR(directory.st_mode) or directory.st_uid != uid or stat.S_IMODE(directory.st_mode) != 0o700:
        raise ValueError("the bus socket must be immediately inside a private runner-owned directory (0700)")
    return f"unix:path={socket}", (info.st_dev, info.st_ino)


def expected_daemon_pid(raw):
    if not raw:
        raise EmulatorMissing("CARROT_TEST_BLUETOOTH_VHCI_DAEMON_PID is not set")
    if not re.fullmatch(r"[1-9][0-9]{0,9}", raw) or not 1 < int(raw) <= 0x7fff_ffff:
        raise ValueError("the private bluetoothd must have an explicit process ID greater than 1")
    return int(raw)


def verify_bluez_owner(bus, daemon_pid):
    """Return the existing owner without activating an absent bluetoothd."""
    destination = "org.freedesktop.DBus"
    path = "/org/freedesktop/DBus"
    owner = bus.call_blocking(destination, path, destination, "GetNameOwner", "s", ["org.bluez"], timeout=5)
    pid = bus.call_blocking(destination, path, destination, "GetConnectionUnixProcessID", "s", [owner], timeout=5)
    if pid != daemon_pid:
        raise ValueError("org.bluez does not belong to the explicitly selected private bluetoothd process")
    return owner


def build_virtual(compiler, flags, work, env, fixture_dir):
    """Compile the Linux fixture without inspecting adapters, opening a bus, or launching it."""
    if sys.platform != "linux":
        raise EmulatorMissing("the btvirt fixture builds on Linux only")
    work = Path(work)
    shim = work / "vhci-bus.so"
    subprocess.run(
        ["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared",
         str(fixture_dir / "mock_open.c"), "-l:libsystemd.so.0", "-o", str(shim)],
        cwd=work, env=env, check=True, timeout=60,
    )
    native = work / "ble-virtual-central"
    subprocess.run(
        [compiler, "build", "--offline", *flags, str(fixture_dir / "virtual_central.ct"), "-o", str(native)],
        cwd=work, env=env, check=True, timeout=180,
    )
    return native, shim


def run_virtual(compiler, flags, work, env, fixture_dir):
    if sys.platform != "linux":
        raise EmulatorMissing("btvirt is Linux-only")
    requested = env.get("CARROT_TEST_BLUETOOTH_VHCI")
    raw_socket = env.get("CARROT_TEST_BLUETOOTH_VHCI_BUS")
    adapters = adapter_identities(requested)
    central, peripheral = (item[0] for item in adapters)
    endpoint = bus_identity(raw_socket)
    address = endpoint[0]
    daemon_pid = expected_daemon_pid(env.get("CARROT_TEST_BLUETOOTH_VHCI_DAEMON_PID"))
    missing = ["cc"] if shutil.which("cc") is None else []
    missing.extend(name for name in ("dbus", "gi") if importlib.util.find_spec(name) is None)
    if not ctypes.util.find_library("systemd"):
        missing.append("libsystemd")
    if missing:
        raise EmulatorMissing("missing emulator prerequisites: " + ", ".join(missing))
    import dbus

    def check_provisioning():
        try:
            if adapter_identities(requested) != adapters or bus_identity(raw_socket) != endpoint:
                raise RuntimeError("virtual controllers or private bus changed while preparing the fixture")
        except EmulatorMissing as why:
            raise RuntimeError("provisioned virtual HCI disappeared while preparing the fixture") from why
        try:
            bus = dbus.bus.BusConnection(address)
        except dbus.DBusException as why:
            raise RuntimeError(f"could not connect to the private fixture bus: {why}") from why
        try:
            return verify_bluez_owner(bus, daemon_pid)
        except dbus.DBusException as why:
            raise RuntimeError(f"could not confirm the private bluetoothd process: {why}") from why
        finally:
            bus.close()

    owner = check_provisioning()
    native, shim = build_virtual(compiler, flags, work, env, fixture_dir)
    work = Path(work)
    bus_env = env | {
        "CARROT_TEST_BLUEZ_BUS": address,
        "DBUS_SYSTEM_BUS_ADDRESS": address,
        "CARROT_TEST_BT_VHCI_ACTIVE": "1",
        "CARROT_TEST_BT_VHCI_OWNER": str(owner),
    }
    if check_provisioning() != owner:
        raise RuntimeError("org.bluez changed owners while compiling the fixture")
    log = work / "virtual-peripheral.log"
    with log.open("wb") as stream:
        peer = subprocess.Popen(
            [sys.executable, "-u", str(fixture_dir / "virtual_peripheral.py"), peripheral],
            cwd=work, env=bus_env, stdout=stream, stderr=subprocess.STDOUT,
        )
        try:
            # Registration and advertising each get an eight-second D-Bus
            # deadline. Leave time for the child to connect and report errors.
            until = time.monotonic() + 25
            while "READY" not in log.read_text(errors="replace").splitlines():
                if peer.poll() is not None or time.monotonic() >= until:
                    raise RuntimeError("virtual GATT peripheral failed to register:\n" + log.read_text(errors="replace"))
                time.sleep(0.05)
            # Guard again before the only client invocation that can scan/connect.
            if check_provisioning() != owner:
                raise RuntimeError("org.bluez changed owners before the central could start")
            subprocess.run([str(native), str(shim), central], cwd=work, env=bus_env, check=True, timeout=45)
            if check_provisioning() != owner:
                raise RuntimeError("org.bluez changed owners during the exchange")
        finally:
            if peer.poll() is None:
                peer.terminate()
                try:
                    peer.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    peer.kill()
                    peer.wait()
    print("PASS virtual HCI: portable GATT exchange completed on the verified private fixture", flush=True)
