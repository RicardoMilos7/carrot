"""Test opt-in, topology and private socket guards without opening a radio."""

import os
from pathlib import Path
import stat
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, call, patch

from virtual_gate import (
    EmulatorMissing, adapter_identities, bus_identity, expected_daemon_pid, select_adapters,
    validate_socket, verify_bluez_owner,
)


class BluetoothVirtualSelectionTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.controllers = self.root / "class/bluetooth"
        self.controllers.mkdir(parents=True)

    def controller(self, name, virtual):
        path = self.root / (
            f"devices/virtual/bluetooth/{name}" if virtual else f"devices/pci0000:00/bluetooth/{name}"
        )
        path.mkdir(parents=True)
        (self.controllers / name).symlink_to(path, target_is_directory=True)

    def test_selects_distinct_virtual_controllers(self):
        self.controller("hci0", True)
        self.controller("hci1", True)
        self.assertEqual(select_adapters("hci0:hci1", self.root), ("hci0", "hci1"))
        with self.assertRaisesRegex(ValueError, "distinct"):
            select_adapters("hci0:hci0", self.root)

    def test_rejects_all_physical_controllers_even_when_not_selected(self):
        self.controller("hci0", True)
        self.controller("hci1", True)
        self.controller("hci2", False)
        with self.assertRaisesRegex(ValueError, "non-virtual"):
            select_adapters("hci0:hci1", self.root)

    def test_rejects_an_extra_virtual_adapter(self):
        for name in ("hci0", "hci1", "hci2"):
            self.controller(name, True)
        with self.assertRaisesRegex(ValueError, "only the selected"):
            select_adapters("hci0:hci1", self.root)

    def test_missing_provisioning_is_not_a_test_pass(self):
        with self.assertRaises(EmulatorMissing):
            select_adapters("", self.root)
        self.controller("hci0", True)
        with self.assertRaisesRegex(EmulatorMissing, "not present"):
            select_adapters("hci0:hci1", self.root)

    def test_virtual_controller_must_exist_and_cannot_reuse_same_name(self):
        self.controller("hci0", True)
        self.controller("hci1", True)
        initial = adapter_identities("hci0:hci1", self.root)
        previous = self.root / "devices/virtual/bluetooth/hci1"
        previous.rename(self.root / "old-hci1")
        with self.assertRaisesRegex(EmulatorMissing, "disappeared"):
            select_adapters("hci0:hci1", self.root)
        previous.mkdir()
        self.assertNotEqual(adapter_identities("hci0:hci1", self.root), initial)

    @unittest.skipUnless(hasattr(os, "getuid"), "POSIX socket identity")
    def test_private_socket_identity_and_modes(self):
        bus = self.root / "bus.sock"
        mode = 0o700
        inode = 31
        real_stat = Path.stat

        def fake_stat(path, *args, **kwargs):
            if path == bus:
                return SimpleNamespace(
                    st_mode=stat.S_IFSOCK | 0o600, st_uid=os.getuid(), st_dev=41, st_ino=inode,
                )
            if path == bus.parent:
                return SimpleNamespace(st_mode=stat.S_IFDIR | mode, st_uid=os.getuid())
            return real_stat(path, *args, **kwargs)

        with patch.object(Path, "stat", fake_stat):
            self.assertEqual(validate_socket(str(bus)), f"unix:path={bus}")
            before = bus_identity(str(bus))
            inode += 1
            self.assertNotEqual(bus_identity(str(bus)), before)
            mode = 0o755
            with self.assertRaisesRegex(ValueError, "private runner-owned"):
                validate_socket(str(bus))
        with self.assertRaisesRegex(ValueError, "absolute filesystem socket"):
            validate_socket("unix:path=/run/dbus/system_bus_socket;tcp:host=localhost")
        # Refuse the default system path without looking at or connecting to
        # the actual host socket, even if a test is running as root.
        with patch.object(Path, "resolve", lambda path, **_: path):
            with self.assertRaisesRegex(ValueError, "system D-Bus socket"):
                validate_socket("/run/dbus/system_bus_socket")

    def test_private_daemon_pid_validation(self):
        self.assertEqual(expected_daemon_pid("12345"), 12345)
        with self.assertRaises(EmulatorMissing):
            expected_daemon_pid("")
        for value in ("0", "1", "+50", "50\n", "2147483648", "0000050"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                expected_daemon_pid(value)

    def test_private_daemon_owner_lookup_uses_unique_name_without_activation(self):
        bus = Mock()
        bus.call_blocking.side_effect = [":1.20", 12345]
        self.assertEqual(verify_bluez_owner(bus, 12345), ":1.20")
        bus_id = "org.freedesktop.DBus"
        path = "/org/freedesktop/DBus"
        self.assertEqual(bus.mock_calls, [
            call.call_blocking(bus_id, path, bus_id, "GetNameOwner", "s", ["org.bluez"], timeout=5),
            call.call_blocking(bus_id, path, bus_id, "GetConnectionUnixProcessID", "s", [":1.20"], timeout=5),
        ])
        bus.call_blocking.side_effect = [":1.21", 12346]
        with self.assertRaisesRegex(ValueError, "explicitly selected private bluetoothd"):
            verify_bluez_owner(bus, 12345)
        bus.call_blocking.side_effect = RuntimeError("no owner")
        with self.assertRaisesRegex(RuntimeError, "no owner"):
            verify_bluez_owner(bus, 12345)


if __name__ == "__main__":
    unittest.main()
