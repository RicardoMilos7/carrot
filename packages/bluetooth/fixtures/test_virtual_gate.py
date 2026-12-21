"""Test opt-in, topology and private socket guards without opening a radio."""

import os
from pathlib import Path
import stat
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from virtual_gate import EmulatorMissing, select_adapters, validate_socket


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

    @unittest.skipUnless(hasattr(os, "getuid"), "POSIX socket identity")
    def test_private_socket_identity_and_modes(self):
        bus = self.root / "bus.sock"
        mode = 0o700
        real_stat = Path.stat

        def fake_stat(path, *args, **kwargs):
            if path == bus:
                return SimpleNamespace(st_mode=stat.S_IFSOCK | 0o600, st_uid=os.getuid())
            if path == bus.parent:
                return SimpleNamespace(st_mode=stat.S_IFDIR | mode, st_uid=os.getuid())
            return real_stat(path, *args, **kwargs)

        with patch.object(Path, "stat", fake_stat):
            self.assertEqual(validate_socket(str(bus)), f"unix:path={bus}")
            mode = 0o755
            with self.assertRaisesRegex(ValueError, "private runner-owned"):
                validate_socket(str(bus))
        with self.assertRaisesRegex(ValueError, "absolute filesystem socket"):
            validate_socket("unix:path=/run/dbus/system_bus_socket;tcp:host=localhost")


if __name__ == "__main__":
    unittest.main()
