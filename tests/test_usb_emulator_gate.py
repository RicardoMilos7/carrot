"""Exercise virtual-device selection using only temporary fake sysfs files."""

from pathlib import Path
import tempfile
import unittest

from usb_emulator_gate import EmulatorMissing, Gadget, find_gadget


class UsbEmulatorSelectionTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.entries = self.root / "bus/usb/devices"
        self.entries.mkdir(parents=True)
        self.drivers = self.root / "bus/platform/drivers/dummy_hcd"
        self.drivers.mkdir(parents=True)

    def gadget(self, index, bus, address, *, bound=True, product="Gadget Zero", route=(1,)):
        names = [f"{bus}-" + ".".join(map(str, route[:i + 1])) for i in range(len(route))]
        name = names[-1]
        controller = f"dummy_hcd.{index}"
        parent = self.root / "devices/platform" / controller
        endpoint = parent / f"usb{bus}"
        for component in names:
            endpoint /= component
        endpoint.mkdir(parents=True)
        if bound:
            (self.drivers / controller).symlink_to(parent, target_is_directory=True)
        (self.entries / name).symlink_to(endpoint, target_is_directory=True)
        for key, value in {
            "idVendor": "0525", "idProduct": "a4a0", "product": product,
            "busnum": bus, "devnum": address,
        }.items():
            (endpoint / key).write_text(f"{value}\n", encoding="ascii")
        return Gadget(controller, name, bus, address)

    def test_selects_exactly_one_bound_virtual_gadget(self):
        expected = self.gadget(0, 7, 4)
        self.gadget(1, 8, 4, bound=False)
        self.gadget(2, 9, 4, product="Not Gadget Zero")
        self.assertEqual(find_gadget(self.root), expected)

    def test_rejects_an_identical_physical_device(self):
        fixture = self.gadget(1, 8, 4)
        virtual_path = (self.entries / fixture.device).resolve()
        physical_path = self.root / "devices/pci0000:00/usb8/8-1"
        physical_path.parent.mkdir(parents=True)
        virtual_path.rename(physical_path)
        (self.entries / fixture.device).unlink()
        (self.entries / fixture.device).symlink_to(physical_path)
        with self.assertRaises(EmulatorMissing):
            find_gadget(self.root)

    def test_identified_gadget_with_missing_metadata_fails(self):
        expected = self.gadget(0, 7, 4)
        (self.entries / expected.device / "busnum").unlink()
        with self.assertRaisesRegex(ValueError, "incomplete Gadget Zero metadata"):
            find_gadget(self.root)

    def test_ambiguity_fails_instead_of_choosing_an_arbitrary_gadget(self):
        self.gadget(0, 7, 4)
        self.gadget(1, 8, 4)
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            find_gadget(self.root)

    def test_selects_an_exact_nested_route(self):
        expected = self.gadget(0, 7, 4, route=(1, 2, 3))
        self.assertEqual(find_gadget(self.root), expected)

    def test_rejects_route_inconsistent_with_canonical_ancestry(self):
        expected = self.gadget(0, 7, 4, route=(1, 3))
        entry = self.entries / expected.device
        endpoint = entry.resolve()
        entry.unlink()
        entry = self.entries / "7-2.3"
        entry.symlink_to(endpoint)
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            find_gadget(self.root)

    def test_rejects_route_outside_usb_port_bounds(self):
        for bus, route in enumerate(((0,), (256,), tuple(range(1, 9))), 7):
            with self.subTest(route=route):
                expected = self.gadget(bus, bus, 4, route=route)
                with self.assertRaisesRegex(ValueError, "inconsistent"):
                    find_gadget(self.root)
                (self.entries / expected.device).unlink()


if __name__ == "__main__":
    unittest.main()
