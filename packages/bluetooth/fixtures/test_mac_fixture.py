"""Verify the explicit Mac fixture gate without launching, signing, or using radios."""

import os
from pathlib import Path
import plistlib
from subprocess import CalledProcessError
import tempfile
import unittest
from unittest.mock import patch

from mac_fixture import BUNDLE_ID, EXECUTABLE, INFO, checked_executable, peripheral_uuid, prepare_app, run_app


PEER = "436F6D6D-6974-4D61-8C46-697874757265"


@unittest.skipUnless(hasattr(os, "getuid"), "POSIX ownership")
class MacFixtureTest(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name).resolve()
        self.app = self.root / "Carrot Bluetooth.app"
        self.native = self.app / "Contents" / "MacOS" / EXECUTABLE
        self.info = self.app / "Contents" / "Info.plist"

    def install_fixture_stub(self):
        self.native.parent.mkdir(parents=True)
        self.info.write_bytes(plistlib.dumps(INFO))
        self.native.write_bytes(b"fixture bytes")
        self.native.chmod(0o700)

    def test_requires_full_non_nil_uuid(self):
        self.assertEqual(peripheral_uuid(PEER), PEER.lower())
        for value in (None, "", "00:00:00:00:00:00", "00000000-0000-0000-0000-000000000000", PEER + "\n"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                peripheral_uuid(value)

    def test_rejects_replaced_or_untrusted_bundle_entries(self):
        self.install_fixture_stub()
        self.assertEqual(checked_executable(self.app), (self.app, self.native))
        self.assertEqual(INFO["CFBundleIdentifier"], BUNDLE_ID)
        self.native.chmod(0o772)
        with self.assertRaisesRegex(ValueError, "writable"):
            checked_executable(self.app)
        self.native.unlink()
        self.native.symlink_to(self.info)
        with self.assertRaisesRegex(ValueError, "symlink"):
            checked_executable(self.app)
        self.info.write_bytes(plistlib.dumps(INFO | {"CFBundleExecutable": "not-the-fixture"}))
        with self.assertRaisesRegex(ValueError, "original Bluetooth usage description"):
            checked_executable(self.app)

    def test_checks_signature_before_executing_without_loader_overrides(self):
        self.install_fixture_stub()
        with patch("mac_fixture.platform.system", return_value="Darwin"), patch("mac_fixture.subprocess.run") as run:
            run.side_effect = CalledProcessError(1, ["codesign"])
            with self.assertRaises(CalledProcessError):
                run_app(self.app, PEER, None, {}, self.root)
            self.assertEqual(run.call_count, 1)
            self.assertEqual(run.call_args.args[0][0], "/usr/bin/codesign")
            run.reset_mock(side_effect=True)
            run_app(self.app, PEER, None, {"DYLD_INSERT_LIBRARIES": "override", "KEEP": "1"}, self.root)
            self.assertEqual(run.call_count, 2)
            self.assertEqual(run.call_args.args[0], [str(self.native), PEER.lower()])
            self.assertEqual(run.call_args.kwargs["env"], {"KEEP": "1"})

    def test_ci_and_invalid_inputs_cannot_launch(self):
        with patch("mac_fixture.platform.system", return_value="Darwin"), patch("mac_fixture.subprocess.run") as run:
            with self.assertRaisesRegex(ValueError, "not allowed in CI"):
                run_app(self.app, PEER, None, {"GITHUB_ACTIONS": "true"}, self.root)
            with self.assertRaisesRegex(ValueError, "peripheral UUID"):
                run_app(self.app, None, None, {}, self.root)
            with self.assertRaisesRegex(ValueError, "printable advertised name"):
                run_app(self.app, None, "sensor\0", {}, self.root)
            run.assert_not_called()
        with patch("mac_fixture.platform.system", return_value="Linux"), patch("mac_fixture.subprocess.run") as run:
            with self.assertRaisesRegex(ValueError, "macOS"):
                run_app(self.app, PEER, None, {}, self.root)
            run.assert_not_called()

    def test_explicit_name_only_requests_identification(self):
        self.install_fixture_stub()
        with patch("mac_fixture.platform.system", return_value="Darwin"), patch("mac_fixture.subprocess.run") as run:
            run_app(self.app, None, "Battery fixture", {}, self.root)
            self.assertEqual(run.call_args.args[0], [str(self.native), "--identify-exact-name", "Battery fixture"])

    def test_prepares_only_new_app_and_cleans_failed_build(self):
        with patch("mac_fixture.platform.system", return_value="Darwin"), patch("mac_fixture.subprocess.run") as run:
            run.side_effect = CalledProcessError(1, ["carrot", "build"])
            with self.assertRaises(CalledProcessError):
                prepare_app(self.app, "carrot", [], self.root, {}, self.root)
            self.assertFalse(self.app.exists())
            run.reset_mock(side_effect=True)
            self.assertEqual(prepare_app(self.app, "carrot", ["--release"], self.root, {}, self.root), self.app)
            self.assertEqual(plistlib.loads(self.info.read_bytes()), INFO)
            run.assert_called_once()
            self.assertEqual(run.call_args.args[0][:4], ["carrot", "build", "--offline", "--release"])
            with self.assertRaises(FileExistsError):
                prepare_app(self.app, "carrot", [], self.root, {}, self.root)
            run.assert_called_once()


if __name__ == "__main__":
    unittest.main()
