"""Tests for the smoke harness's screenshot and accessibility assertions."""

from io import BytesIO
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import call, patch

from PIL import Image

from smoke import (
    android_bounds,
    android_landscape_window,
    android_rotation_commands,
    check_png,
    discover_android_rotation_commands,
    install_ios_fixture,
    rendered_changes,
)


MODERN_WM_HELP = (b"Window manager (window) commands:\r\n"
                  b"  user-rotation [-d DISPLAY_ID] [free|lock] [rotation]\r\n"
                  b"  fixed-to-user-rotation [-d DISPLAY_ID] [enabled|disabled|default\r\n"
                  b"      |enabled_if_no_auto_rotation]\r\n")
LEGACY_WM_HELP = (b"Window manager (window) commands:\n"
                  b"  set-user-rotation [free|lock] [-d DISPLAY_ID] [rotation]\n"
                  b"  set-fix-to-user-rotation [-d DISPLAY_ID] [enabled|disabled]\n")


def png(color=None, *, x=0, y=0, size=(240, 240)):
    canvas = Image.new("RGB", size)
    if color:
        canvas.putpixel((x, y), color)
    data = BytesIO()
    canvas.save(data, format="PNG")
    return data.getvalue()


class MobileSmokeAssertions(unittest.TestCase):
    def test_requires_size_checked_png(self):
        self.assertEqual(check_png(png(size=(240, 320))), (240, 320))
        with self.assertRaisesRegex(RuntimeError, "PNG screenshot"):
            check_png(b"error: no devices/emulators found")
        with self.assertRaisesRegex(RuntimeError, "dimensions"):
            check_png(png(size=(1, 1)))

    def test_compares_only_matching_region_of_same_size_frames(self):
        before = png()
        region = (20, 20, 80, 60)
        self.assertFalse(rendered_changes(before, before, region))
        self.assertFalse(rendered_changes(before, png((1, 2, 3), x=81, y=22), region))
        self.assertTrue(rendered_changes(before, png((1, 2, 3), x=50, y=30), region))
        self.assertFalse(rendered_changes(before, png(size=(320, 240)), region))
        self.assertFalse(rendered_changes(before, before, (20, 20, 241, 40)))

    def test_accessibility_matches_visible_bounds_and_uses_either_label(self):
        tree = b'''<hierarchy>
            <node text="Count: 1" bounds="[1,0][1,0]"/>
            <node text="Count: 1" bounds="[30,90][130,118]"/>
            <node class="android.widget.TextView" content-desc="Guest name" bounds="[20,145][180,189]"/>
            <node class="android.widget.EditText" text="Guest name" bounds="[20,190][180,234]"/>
            <node class="android.widget.EditText" text="Radish" bounds="[20,235][180,279]"/>
            <node text="bad" bounds="broken"/>
        </hierarchy>'''
        self.assertEqual(android_bounds(tree, "Count: 1"), (30, 90, 130, 118))
        self.assertEqual(android_bounds(tree, "Guest name"), (20, 145, 180, 189))
        self.assertEqual(android_bounds(tree, "Guest name", "android.widget.EditText"), (20, 190, 180, 234))
        self.assertEqual(android_bounds(tree, "Radish", "android.widget.EditText"), (20, 235, 180, 279))
        self.assertIsNone(android_bounds(tree, "Radish", "android.widget.TextView"))
        self.assertIsNone(android_bounds(tree, "Count: 0"))
        self.assertIsNone(android_bounds(tree, "bad"))

    def test_selects_api_appropriate_rotation_commands(self):
        self.assertEqual(android_rotation_commands(MODERN_WM_HELP.decode()),
                         ("user-rotation", "fixed-to-user-rotation"))
        self.assertEqual(android_rotation_commands(LEGACY_WM_HELP.decode()),
                         ("set-user-rotation", None))
        self.assertEqual(android_rotation_commands("  user-rotation [free|lock] [rotation]"),
                         ("user-rotation", None))
        with self.assertRaisesRegex(RuntimeError, "rotation command"):
            android_rotation_commands("  rotation-config ignored")

    def test_accepts_android_help_with_its_nonzero_shell_exit(self):
        command = ("adb", "-s", "emulator-5554", "shell", "wm", "help")
        for status, help_output, expected in (
            (255, MODERN_WM_HELP, ("user-rotation", "fixed-to-user-rotation")),
            (0, LEGACY_WM_HELP, ("set-user-rotation", None)),
        ):
            with self.subTest(status=status), patch("smoke.subprocess.run") as run:
                run.return_value = subprocess.CompletedProcess(command, status, stdout=help_output)
                self.assertEqual(discover_android_rotation_commands("emulator-5554"), expected)
                run.assert_called_once_with(command, stdout=subprocess.PIPE,
                                            stderr=subprocess.STDOUT, timeout=30)

    def test_does_not_swallow_adb_errors(self):
        with patch("smoke.subprocess.run") as run:
            run.return_value = subprocess.CompletedProcess((), 255, stdout=b"adb: device offline\n")
            with self.assertRaisesRegex(RuntimeError, r"wm help exit 255.*device offline"):
                discover_android_rotation_commands("emulator-5554")
            run.return_value = subprocess.CompletedProcess((), 1, stdout=MODERN_WM_HELP)
            with self.assertRaisesRegex(RuntimeError, r"help failed \(1\)"):
                discover_android_rotation_commands("emulator-5554")

    def test_requires_the_fixture_window_not_just_a_rotated_display(self):
        def window(package, bounds):
            return f'<node package="{package}" class="android.widget.FrameLayout" bounds="{bounds}"/>'

        wrong = window("android", "[0,0][2400,1080]")
        portrait_fixture = window("org.radish.mobilefixture", "[600,0][1800,2200]")
        valid = window("org.radish.mobilefixture", "[0,0][2400,1080]")
        self.assertFalse(android_landscape_window(f"<hierarchy>{wrong}{portrait_fixture}</hierarchy>", 2400, 1080))
        self.assertTrue(android_landscape_window(f"<hierarchy>{wrong}{valid}</hierarchy>", 2400, 1080))

    def test_builds_ios_fixture_before_booting_or_installing(self):
        sim = ("xcrun", "simctl")
        with TemporaryDirectory() as work:
            project = Path(work)
            app = project / "target/radish/aarch64-apple-ios-sim/debug/mobile-counter.app"
            args = SimpleNamespace(radish="radish", boot_ios=True, device="test-uuid")

            def build_bundle(*argv, **options):
                if argv[0] == "radish":
                    app.mkdir(parents=True, exist_ok=True)

            build = call("radish", "build", "--project", project, "--target", "ios-simulator", timeout=720)
            boot = call(*sim, "bootstatus", args.device, "-b", timeout=300)
            install = call(*sim, "install", args.device, app, timeout=300)
            with patch("smoke.run", side_effect=build_bundle) as run:
                install_ios_fixture(args, project, sim)
                self.assertEqual(run.call_args_list, [build, boot, install])
            args.boot_ios = False
            with patch("smoke.run", side_effect=build_bundle) as run:
                install_ios_fixture(args, project, sim)
                self.assertEqual(run.call_args_list, [build, install])

    def test_wont_boot_if_cli_does_not_emit_the_bundle(self):
        with TemporaryDirectory() as work, patch("smoke.run") as run:
            args = SimpleNamespace(radish="radish", boot_ios=True, device="test-uuid")
            with self.assertRaisesRegex(RuntimeError, "did not emit"):
                install_ios_fixture(args, Path(work), ("xcrun", "simctl"))
            run.assert_called_once_with("radish", "build", "--project", Path(work),
                                        "--target", "ios-simulator", timeout=720)


if __name__ == "__main__":
    unittest.main()
