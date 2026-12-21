"""Exercise virtual-device selection using only temporary fake sysfs files."""

from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from check_usb import check_emulator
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


class UsbEmulatorRunnerTest(unittest.TestCase):
    """Prove that a failed or missing selection cannot start native I/O."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.enabled = {"CARROT_TEST_USB_EMULATOR": "1"}
        self.carrot = str(self.root / "carrot")
        # A fake backend does not depend on the OS running the Python tests.
        with_platform = patch("check_usb.sys.platform", "linux")
        self.addCleanup(with_platform.stop)
        with_platform.start()
        finder = patch("check_usb.find_gadget")
        self.addCleanup(finder.stop)
        self.select = finder.start()
        runner = patch("check_usb.subprocess.run")
        self.addCleanup(runner.stop)
        self.execute = runner.start()

    def test_not_enabled_does_not_inspect_or_execute(self):
        output = StringIO()
        with redirect_stdout(output):
            check_emulator(self.carrot, self.root, {}, False)
        self.assertIn("CARROT_TEST_USB_EMULATOR=1 is not set", output.getvalue())
        self.select.assert_not_called()
        self.execute.assert_not_called()

    def test_missing_provisioning_has_a_reason_and_strict_mode_fails(self):
        self.select.side_effect = EmulatorMissing("no provisioned dummy_hcd driver")
        output = StringIO()
        with redirect_stdout(output):
            check_emulator(self.carrot, self.root, self.enabled, False)
        self.assertIn("SKIP USB emulator: no provisioned dummy_hcd driver", output.getvalue())
        with self.assertRaisesRegex(SystemExit, "FAIL required USB emulator"):
            check_emulator(self.carrot, self.root, self.enabled, True)
        self.execute.assert_not_called()

    def test_ambiguous_provisioning_is_not_a_skip(self):
        self.select.side_effect = ValueError("ambiguous emulation fixture")
        with self.assertRaisesRegex(SystemExit, "FAIL USB emulator setup"):
            check_emulator(self.carrot, self.root, self.enabled, False)
        self.execute.assert_not_called()

    def test_valid_selection_invokes_only_the_expected_virtual_identity(self):
        self.select.return_value = Gadget("dummy_hcd.1", "7-2.3", 7, 4)
        check_emulator(self.carrot, self.root, self.enabled, True)
        build, execute = self.execute.call_args_list
        self.assertEqual(build.args[0][:3], [self.carrot, "build", "--offline"])
        self.assertEqual(execute.args[0], [
            str(self.root / "usb-virtual-gadget"), "dummy_hcd.1", "7-2.3", "7", "4",
        ])
        self.assertTrue(execute.kwargs["check"])
        self.assertEqual(execute.kwargs["timeout"], 30)

    def test_execution_failure_is_not_reported_as_a_skip(self):
        self.select.return_value = Gadget("dummy_hcd.1", "7-2.3", 7, 4)
        failure = subprocess.CalledProcessError(1, ["usb-virtual-gadget"])
        self.execute.side_effect = [None, failure]
        with self.assertRaises(subprocess.CalledProcessError):
            check_emulator(self.carrot, self.root, self.enabled, False)

    def test_release_build_uses_the_same_verified_virtual_identity(self):
        self.select.return_value = Gadget("dummy_hcd.1", "7-2.3", 7, 4)
        check_emulator(self.carrot, self.root, self.enabled, True, release=True)
        build, execute = self.execute.call_args_list
        self.assertEqual(build.args[0][:4], [self.carrot, "build", "--offline", "--release"])
        self.assertEqual(execute.args[0][1:], ["dummy_hcd.1", "7-2.3", "7", "4"])


if __name__ == "__main__":
    unittest.main()
