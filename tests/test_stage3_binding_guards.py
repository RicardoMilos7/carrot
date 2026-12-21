#!/usr/bin/env python3
"""Host and sanitizer controls for the native binding acceptance runner."""

from contextlib import redirect_stderr, redirect_stdout
import ctypes
import errno
from io import StringIO
from pathlib import Path
from subprocess import CompletedProcess
import tempfile
import unittest
from unittest.mock import Mock, patch

from check_stage3_bindings import (
    assert_native_darwin,
    assert_native_windows,
    c_link,
    pe_machine,
    run_raylib_display_checks,
    run_raylib_softpipe,
    runtime_env,
    sanitizer_settings,
    verify_raylib_image_leak_detection,
)
from check_stage3_headless_bindings import provider_files


class DarwinHostGuard(unittest.TestCase):
    def sysctl(self, *, status=0, error=0, value=0, size=ctypes.sizeof(ctypes.c_int)):
        def fake(name, output, output_size, new, new_size):
            self.assertEqual(name, b"sysctl.proc_translated")
            self.assertEqual((new, new_size), (None, 0))
            ctypes.cast(output, ctypes.POINTER(ctypes.c_int)).contents.value = value
            ctypes.cast(output_size, ctypes.POINTER(ctypes.c_size_t)).contents.value = size
            ctypes.set_errno(error)
            return status

        return patch("check_stage3_bindings.ctypes.CDLL", return_value=Mock(sysctlbyname=Mock(side_effect=fake)))

    def test_native_macos_allows_zero_or_an_absent_rosetta_key(self):
        with self.sysctl():
            assert_native_darwin()
        with self.sysctl(status=-1, error=errno.ENOENT):
            assert_native_darwin()

    def test_rosetta_and_unexpected_sysctl_results_fail(self):
        with self.sysctl(value=1), self.assertRaisesRegex(ValueError, "Rosetta"):
            assert_native_darwin()
        with self.sysctl(value=2), self.assertRaisesRegex(ValueError, "unexpected data"):
            assert_native_darwin()
        with self.sysctl(size=1), self.assertRaisesRegex(ValueError, "unexpected data"):
            assert_native_darwin()
        with self.sysctl(status=-1, error=errno.EACCES), self.assertRaisesRegex(ValueError, "could not confirm"):
            assert_native_darwin()


class WindowsHostGuard(unittest.TestCase):
    def machine_api(self, *, status=True, native=0xAA64, guest=0):
        def fake(handle, process_machine, native_machine):
            self.assertEqual(handle, -1)
            ctypes.cast(process_machine, ctypes.POINTER(ctypes.c_ushort)).contents.value = guest
            ctypes.cast(native_machine, ctypes.POINTER(ctypes.c_ushort)).contents.value = native
            return status

        kernel32 = Mock(GetCurrentProcess=Mock(return_value=-1), IsWow64Process2=Mock(side_effect=fake))
        return patch("check_stage3_bindings.ctypes.WinDLL", return_value=kernel32, create=True)

    def test_native_windows_compares_the_requested_os_and_python_machine(self):
        for arch, machine in (("x86_64", 0x8664), ("aarch64", 0xAA64)):
            with self.subTest(arch=arch), self.machine_api(native=machine), patch(
                "check_stage3_bindings.pe_machine", return_value=machine
            ):
                assert_native_windows(arch)

    def test_emulated_or_mismatched_images_do_not_count_as_native(self):
        for native, guest, python in ((0xAA64, 0x8664, 0x8664), (0xAA64, 0, 0x8664), (0x8664, 0, 0xAA64)):
            with self.subTest(native=native, guest=guest, python=python), self.machine_api(
                native=native, guest=guest
            ), patch("check_stage3_bindings.pe_machine", return_value=python), self.assertRaisesRegex(
                ValueError, "native Windows aarch64 required"
            ):
                assert_native_windows("aarch64")

    def test_machine_probe_failure_is_not_treated_as_a_native_pass(self):
        with self.machine_api(status=False), patch(
            "check_stage3_bindings.ctypes.get_last_error", return_value=5, create=True
        ), self.assertRaisesRegex(ValueError, "Win32 error 5"):
            assert_native_windows("aarch64")

    def test_pe_reader_checks_the_header_and_signature(self):
        dos = b"MZ" + bytes(58) + (64).to_bytes(4, "little")
        with tempfile.TemporaryDirectory() as work:
            exe = Path(work) / "probe.exe"
            exe.write_bytes(dos + b"PE\0\0\x64\x86")
            self.assertEqual(pe_machine(exe), 0x8664)
            for image in (b"MZ", dos + b"ELF\0\x64\x86", dos + b"PE\0\0\x64"):
                exe.write_bytes(image)
                with self.assertRaisesRegex(ValueError, "cannot identify PE architecture"):
                    pe_machine(exe)


class ProviderOriginGuard(unittest.TestCase):
    def test_manifest_paths_must_exist_inside_the_fresh_build(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work).resolve()
            build = root / "build"
            build.mkdir()
            sdl = build / "sdl"
            box = build / "box2d"
            glfw = build / "glfw"
            outside = root / "system-glfw"
            for provider in (sdl, box, glfw, outside):
                provider.touch()
            manifest = build / "providers-Release.txt"

            def write(entries):
                manifest.write_text("".join(f"{path}\n" for path in entries), encoding="utf-8")

            expected = [sdl, sdl, box, box, glfw, glfw]
            write(expected)
            self.assertEqual(provider_files(manifest, build), expected)
            for bad in ([sdl, sdl, box, box, outside, glfw], [sdl, sdl, box, box, glfw, build], expected[:-1]):
                write(bad)
                with self.assertRaisesRegex(ValueError, "6 runtime/link entries"):
                    provider_files(manifest, build)


class SdlProviderGuard(unittest.TestCase):
    def test_sdl_runtime_is_not_redirected_and_only_uses_dummy_drivers(self):
        inherited = {
            "SDL_DYNAMIC_API": "external",
            "SDL_VIDEO_DRIVER": "DISPLAY",
            "SDL_AUDIO_DRIVER": "hardware",
        }
        library = Path("pinned/libSDL3")
        with patch("check_stage3_bindings.platform.system", return_value="Linux"):
            configured = runtime_env(inherited, library, "sdl3")
            self.assertEqual(configured, {
                "LD_LIBRARY_PATH": str(library.parent),
                "SDL_VIDEO_DRIVER": "dummy",
                "SDL_AUDIO_DRIVER": "dummy",
            })
            unrelated = runtime_env(inherited, library, "box2d")
            self.assertEqual(unrelated["SDL_DYNAMIC_API"], "external")
        self.assertEqual(inherited["SDL_VIDEO_DRIVER"], "DISPLAY")


class NativeLinkGuard(unittest.TestCase):
    def test_msvc_types_only_the_c_source_and_passes_import_library_to_linker(self):
        work = Path("native workspace")
        cc = work / "Visual Studio" / "cl.exe"
        sdk = work / "pinned SDK"
        source = work / "reference fixture.c"
        library = sdk / "box2d import.lib"
        output = work / "reference oracle.exe"
        with patch("check_stage3_bindings.run") as run:
            c_link(cc, True, ["/W4"], source, sdk, library, output, work)
        run.assert_called_once_with(
            [cc, "/nologo", "/std:c17", "/I", sdk, "/W4", "/UNDEBUG",
             f"/Tc{source}", f"/Fe:{output}", "/link", library],
            cwd=work,
        )


class RaylibRendererGuard(unittest.TestCase):
    def run_with_output(self, renderers, status=0, stderr="", retentions=2):
        argv = [Path("raylib-window-reference")]
        log = "".join(f"INFO:     > Renderer: {renderer}\n" for renderer in renderers)
        stderr += "Mesa software driver retained after window initialization\n" * retentions
        completed = CompletedProcess(argv, status, log, stderr)
        with patch("check_stage3_bindings.run", return_value=completed) as run:
            run_raylib_softpipe(argv, cwd=Path("."), env={}, contexts=2)
        run.assert_called_once_with(argv, cwd=Path("."), env={}, capture=True, check=False)

    def test_exact_software_renderer_required_for_each_context(self):
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()):
            self.run_with_output(["softpipe", "softpipe"])
            for renderers in ([], ["softpipe"], ["softpipe", "llvmpipe (LLVM)"]):
                with self.subTest(renderers=renderers), self.assertRaisesRegex(ValueError, "expected 2 softpipe"):
                    self.run_with_output(renderers)

    def test_every_rendered_context_must_retain_mesa_after_initialization(self):
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()):
            with self.assertRaisesRegex(ValueError, "expected 2 post-init Mesa retentions, got 1"):
                self.run_with_output(["softpipe", "softpipe"], retentions=1)

    def test_real_upstream_leak_output_still_fails_with_expected_renderer(self):
        report = "LeakSanitizer: detected memory leaks\n"
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()) as errors:
            with self.assertRaisesRegex(ValueError, "failed with status 23"):
                self.run_with_output(["softpipe", "softpipe"], 23, report)
        self.assertIn(report, errors.getvalue())

class RaylibDisplayCheckGuard(unittest.TestCase):
    def test_c_and_carrot_failures_are_reported_without_hiding_other_checks(self):
        c = Mock(side_effect=ValueError("native leak"))
        hidden = Mock()
        scene = Mock(side_effect=ValueError("scene leak"))
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()) as errors:
            with self.assertRaisesRegex(ValueError, "C control, Carrot scene"):
                run_raylib_display_checks([("C control", c), ("Carrot hidden", hidden), ("Carrot scene", scene)])
        for check in (c, hidden, scene):
            check.assert_called_once_with()
        self.assertIn("native leak", errors.getvalue())
        self.assertIn("scene leak", errors.getvalue())


class RaylibImageLeakGuard(unittest.TestCase):
    def test_pinned_process_must_report_the_expected_package_allocation(self):
        oracle = Path("raylib-window-reference")
        work = Path("raylib-test")
        argv = [oracle, "--leak-image"]
        leak = ("LeakSanitizer: detected memory leaks\n"
                "Direct leak of 1156 byte(s) in 1 object(s) allocated from:\n"
                "    #1 0x7f0000 in GenImageColor (/test/libraylib.so+0x1000)\n"
                "SUMMARY: LeakSanitizer: 1156 byte(s) leaked in 1 allocation(s).\n")
        for code, report, passes in (
            (23, leak, True), (0, leak, False), (23, "", False),
            (23, leak.replace("GenImageColor", "glXCreateContext"), False),
            (23, leak.replace("1156", "224"), False),
            (23, leak.replace("1156 byte(s) leaked", "1380 byte(s) leaked"), False),
        ):
            with self.subTest(code=code, report=report), patch(
                "check_stage3_bindings.run", return_value=CompletedProcess(argv, code, "", report)
            ) as run:
                if passes:
                    with redirect_stdout(StringIO()):
                        verify_raylib_image_leak_detection(oracle, cwd=work, env={})
                else:
                    with self.assertRaisesRegex(ValueError, "expected native raylib image leak"):
                        verify_raylib_image_leak_detection(oracle, cwd=work, env={})
                run.assert_called_once_with(argv, cwd=work, env={}, capture=True, check=False)

class SanitizerGuard(unittest.TestCase):
    def test_undefined_behavior_is_fatal_with_or_without_leak_detection(self):
        for mode, detect_leaks in (("address", "1"), ("address-no-leaks", "0")):
            with self.subTest(mode=mode):
                flags, env = sanitizer_settings(mode, {"UBSAN_OPTIONS": "halt_on_error=0"})
                self.assertEqual(flags, ["--sanitize=address,undefined"])
                self.assertEqual(env["UBSAN_OPTIONS"], "halt_on_error=1")
                self.assertEqual(env["ASAN_OPTIONS"], f"detect_leaks={detect_leaks}:halt_on_error=1")


if __name__ == "__main__":
    unittest.main()
