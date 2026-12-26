"""Host-side tests of smoke.py: they need neither an SDK nor a device."""

from pathlib import Path
import struct
import sys
import unittest
import zlib

HERE = Path(__file__).resolve().parent
# A cache directory in packages/gpu would change the checksum that lockfiles record for the package.
sys.dont_write_bytecode = True
sys.path[:0] = [str(HERE), str(HERE.parents[1] / "packages/gpu/tools")]
import provider
import smoke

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
    def test_every_triple_has_a_pinned_archive(self):
        for triple, (target, library) in provider.TRIPLE_TO_TARGET.items():
            self.assertRegex(provider.SHA256[target], r"^[0-9a-f]{64}$", triple)
            self.assertEqual(provider.resolve_target(triple), (target, library))
        self.assertEqual(set(provider.SHA256), {target for target, _ in provider.TRIPLE_TO_TARGET.values()})

    def test_mobile_triples_get_what_their_apps_can_carry(self):
        for triple in smoke.ANDROID:
            self.assertEqual(provider.resolve_target(triple)[1], "libwgpu_native.so")
        for triple in smoke.IOS:
            self.assertEqual(provider.resolve_target(triple)[1], "libwgpu_native.a")

    def test_an_unknown_triple_is_refused(self):
        with self.assertRaises(SystemExit):
            provider.resolve_target("riscv64-unknown-linux-gnu")


if __name__ == "__main__":
    unittest.main()
