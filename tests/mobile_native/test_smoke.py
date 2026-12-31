"""Host-side tests of smoke.py: they need neither an SDK nor a device."""

import os
from pathlib import Path
import struct
import sys
import tempfile
import types
import unittest
from unittest import mock
import zlib

HERE = Path(__file__).resolve().parent
# A cache directory in packages/gpu would change the checksum that lockfiles record for the package.
sys.dont_write_bytecode = True
sys.path[:0] = [str(HERE), str(HERE.parents[1] / "packages/gpu/tools")]
import provider
import smoke
sys.path.insert(0, str(HERE.parent))
from provider_symbols import PIPELINE_CACHE_SYMBOLS, missing_exports

BLUE, ORANGE = (16, 48, 96), (240, 161, 33)


def png(width, height, color, depth=8, filters=(0,)):
    """An image whose pixels are color(x, y), with its rows filtered by `filters` in turn."""
    step = 4 * depth // 8
    rows, above = bytearray(), bytes(width * step)
    for y in range(height):
        row = b"".join(bytes(c for c in (*color(x, y), 255) for _ in range(depth // 8)) for x in range(width))
        kind = filters[y % len(filters)]
        rows.append(kind)
        for x, value in enumerate(row):
            left = row[x - step] if x >= step else 0
            corner = above[x - step] if x >= step else 0
            p = left + above[x] - corner
            paeth = min((left, above[x], corner), key=lambda c: abs(p - c))
            guess = (0, left, above[x], (left + above[x]) // 2, paeth)[kind]
            rows.append((value - guess) & 255)
        above = row
    chunk = lambda kind, body: struct.pack(">I4s", len(body), kind) + body + struct.pack(">I", zlib.crc32(kind + body))
    header = struct.pack(">IIBBBBB", width, height, depth, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b"")


def scene(width, height):
    def color(x, y):
        up = 1 - 2 * (y + 0.5) / height
        across = abs(2 * (x + 0.5) / width - 1)
        return ORANGE if -0.6 < up < 0.7 and across < 0.8 * (0.7 - up) / 1.3 else BLUE

    return color


class Pixels(unittest.TestCase):
    def test_every_filter_and_depth_decodes(self):
        color = lambda x, y: ((x * 40) & 255, (y * 50) & 255, (x * y * 7) & 255)
        for depth in (8, 16):
            width, height, pixel = smoke.png_pixels(png(7, 6, color, depth, (0, 1, 2, 3, 4)))
            self.assertEqual((width, height), (7, 6))
            for y in range(height):
                for x in range(width):
                    self.assertEqual(pixel(x, y), color(x, y), (depth, x, y))

    def test_only_the_triangle_passes(self):
        self.assertTrue(smoke.shows_triangle(png(60, 120, scene(60, 120))))
        self.assertTrue(smoke.shows_triangle(png(120, 60, scene(120, 60))))
        for color in (BLUE, ORANGE, (0, 0, 0), (255, 255, 255)):
            self.assertFalse(smoke.shows_triangle(png(60, 120, lambda x, y: color)), color)

    def test_other_files_are_refused(self):
        with self.assertRaises(ValueError):
            smoke.png_pixels(b"GIF89a")


class Reports(unittest.TestCase):
    START = ["gpu open backend=Vulkan software=true adapter=SwiftShader", "audio open backend=AAudio",
             "capture refused: no permission"]

    def test_sizes_and_order(self):
        lines = smoke.smoke_lines("SMOKE presented surface=1 size=10x20\n\nresized surface=1 size=20x10\n")
        self.assertEqual(smoke.sizes(lines, "presented"), [(1, 10, 20)])
        self.assertEqual(smoke.after(lines, "presented"), ["resized surface=1 size=20x10"])
        self.assertEqual(smoke.after(lines, "rebuilt"), [])

    def test_the_start_must_be_the_real_backends(self):
        self.assertEqual(smoke.check_start(self.START, ("Vulkan",), "AAudio"), "Vulkan")
        silent = [line.replace("AAudio", "Null") for line in self.START]
        open_microphone = [*self.START[:2], "capture open backend=AAudio"]
        for lines, backends in ((self.START, ("Metal",)), (silent, ("Vulkan",)), (open_microphone, ("Vulkan",)), ([], ())):
            with self.assertRaises(SystemExit):
                smoke.check_start(lines, backends, "AAudio")

    def test_a_reported_failure_ends_the_check(self):
        smoke.fail_on_report(["presented surface=1 size=1x1"])
        with self.assertRaises(SystemExit):
            smoke.fail_on_report(["FAIL frame: lost"])


class Provider(unittest.TestCase):
    def test_mobile_cache_extension_checks_exact_export_names(self):
        all_symbols = ("wgpuCreateInstance", *PIPELINE_CACHE_SYMBOLS)
        for prefix in ("", "_"):
            output = "\n".join(f"00000000 T {prefix}{sym}" for sym in all_symbols)
            self.assertEqual(missing_exports(output, prefix), [])
            target = PIPELINE_CACHE_SYMBOLS[0]
            wrong = output.replace(prefix + target, prefix + target + "Legacy")
            self.assertEqual(missing_exports(wrong, prefix), [target])

    def test_every_triple_maps_to_a_provider_artifact(self):
        for triple, (target, library) in provider.TRIPLE_TO_TARGET.items():
            self.assertEqual(provider.resolve_target(triple), (target, library))
            self.assertIn(library, {"wgpu_native.dll", "libwgpu_native.so",
                                    "libwgpu_native.dylib", "libwgpu_native.a"})

    def test_mobile_triples_get_what_their_apps_can_carry(self):
        for triple in smoke.ANDROID:
            self.assertEqual(provider.resolve_target(triple)[1], "libwgpu_native.so")
        for triple in smoke.IOS:
            self.assertEqual(provider.resolve_target(triple)[1], "libwgpu_native.a")

    def test_an_unknown_triple_is_refused(self):
        with self.assertRaises(SystemExit):
            provider.resolve_target("riscv64-unknown-linux-gnu")

    def test_host_triples_pick_the_platform_artifact(self):
        cases = [
            ("win32", "AMD64", "windows-x86_64-msvc", "wgpu_native.dll"),
            ("win32", "ARM64", "windows-aarch64-msvc", "wgpu_native.dll"),
            ("linux", "x86_64", "linux-x86_64", "libwgpu_native.so"),
            ("linux", "aarch64", "linux-aarch64", "libwgpu_native.so"),
            ("darwin", "arm64", "macos-aarch64", "libwgpu_native.dylib"),
            ("darwin", "x86_64", "macos-x86_64", "libwgpu_native.dylib"),
        ]
        for system, machine, target, library in cases:
            with (self.subTest(system=system, machine=machine),
                  mock.patch.object(provider, "platform", types.SimpleNamespace(machine=lambda machine=machine: machine)),
                  mock.patch.object(provider, "sys", types.SimpleNamespace(platform=system))):
                self.assertEqual(provider.resolve_target(), (target, library))
        with (mock.patch.object(provider, "platform", types.SimpleNamespace(machine=lambda: "x86_64")),
              mock.patch.object(provider, "sys", types.SimpleNamespace(platform="freebsd"))):
            with self.assertRaises(SystemExit) as error:
                provider.resolve_target()
            self.assertIn("No wgpu provider build", str(error.exception))

    def test_build_forwards_every_target_and_chooses_the_crate_type(self):
        for triple, (_target, library) in provider.TRIPLE_TO_TARGET.items():
            with self.subTest(triple=triple), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                calls = []

                def fake_run(command, cwd=None, **options):
                    calls.append((command, cwd, options))
                    if "--target" in command:
                        artifact = root / command[command.index("--target") + 1] / "release" / library
                    else:
                        artifact = root / "release" / library
                    artifact.parent.mkdir(parents=True, exist_ok=True)
                    artifact.write_bytes(b"provider:" + library.encode())
                    return types.SimpleNamespace(returncode=0)

                with (mock.patch.dict(os.environ, {"CARGO": "cargo-test", "CARGO_TARGET_DIR": str(root)}, clear=False),
                      mock.patch.object(provider.subprocess, "run", side_effect=fake_run)):
                    artifact = provider.build(triple, library)
                self.assertEqual(len(calls), 1)
                command, cwd, options = calls[0]
                self.assertEqual(cwd, provider.ROOT)
                self.assertEqual(options, {})
                self.assertEqual(command[:7], [
                    "cargo-test", "rustc", "--lib", "--release", "-p", "carrot_gpu_provider", "--crate-type",
                ])
                self.assertEqual(command[7], "staticlib" if library.endswith(".a") else "cdylib")
                self.assertEqual(command[8:], ["--target", triple])
                self.assertEqual(artifact, root / triple / "release" / library)
                self.assertEqual(artifact.read_bytes(), b"provider:" + library.encode())

    def test_host_build_has_no_target_flag(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            calls = []

            def fake_run(command, cwd=None, **options):
                calls.append(command)
                artifact = root / "release" / "wgpu_native.dll"
                artifact.parent.mkdir(parents=True, exist_ok=True)
                artifact.write_bytes(b"host")
                return types.SimpleNamespace(returncode=0)

            with (mock.patch.dict(os.environ, {"CARGO_TARGET_DIR": str(root)}, clear=False),
                  mock.patch.object(provider.subprocess, "run", side_effect=fake_run)):
                artifact = provider.build(None, "wgpu_native.dll")
            self.assertEqual(artifact, root / "release" / "wgpu_native.dll")
            self.assertEqual(calls[0][:8], [
                os.environ.get("CARGO", "cargo"), "rustc", "--lib", "--release", "-p",
                "carrot_gpu_provider", "--crate-type", "cdylib",
            ])
            self.assertNotIn("--target", calls[0])

    def test_build_failure_and_missing_artifact_are_errors(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with (mock.patch.dict(os.environ, {"CARGO_TARGET_DIR": str(root)}, clear=False),
                  mock.patch.object(provider.subprocess, "run", return_value=types.SimpleNamespace(returncode=7))):
                with self.assertRaises(SystemExit) as error:
                    provider.build("aarch64-linux-android", "libwgpu_native.so")
                self.assertIn("(7)", str(error.exception))
            with (mock.patch.dict(os.environ, {"CARGO_TARGET_DIR": str(root)}, clear=False),
                  mock.patch.object(provider.subprocess, "run", return_value=types.SimpleNamespace(returncode=0))):
                with self.assertRaises(SystemExit) as error:
                    provider.build("aarch64-linux-android", "libwgpu_native.so")
                self.assertIn("cargo did not produce", str(error.exception))
                self.assertIn(str(root / "aarch64-linux-android" / "release" / "libwgpu_native.so"),
                              str(error.exception))

    def test_install_writes_each_artifact_name_and_refuses_overwrite(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            artifact = root / "built"
            artifact.write_bytes(b"provider bytes")
            seen = []

            def fake_build(triple, library):
                seen.append((triple, library))
                return artifact

            for triple, (_target, library) in provider.TRIPLE_TO_TARGET.items():
                with self.subTest(triple=triple):
                    out = root / "out" / triple
                    with mock.patch.object(provider, "build", side_effect=fake_build):
                        installed = provider.install(out, triple)
                    self.assertEqual(installed, (out / library).resolve())
                    self.assertEqual(installed.read_bytes(), b"provider bytes")
                    self.assertEqual(seen[-1], (triple, library))

            out = root / "refused"
            with mock.patch.object(provider, "build", return_value=artifact):
                first = provider.install(out, "x86_64-pc-windows-msvc")
            self.assertEqual(first.read_bytes(), b"provider bytes")
            with mock.patch.object(provider, "build", return_value=artifact):
                self.assertEqual(provider.install(out, "x86_64-pc-windows-msvc"), first)
            artifact.write_bytes(b"different provider")
            with mock.patch.object(provider, "build", return_value=artifact):
                with self.assertRaises(SystemExit) as error:
                    provider.install(out, "x86_64-pc-windows-msvc")
            self.assertIn("Refusing to overwrite", str(error.exception))
            self.assertEqual(first.read_bytes(), b"provider bytes")


if __name__ == "__main__":
    unittest.main()
