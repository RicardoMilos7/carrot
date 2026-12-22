"""Tests for the smoke harness's screenshot and accessibility assertions."""

from io import BytesIO
import unittest

from PIL import Image

from smoke import android_bounds, check_png, rendered_changes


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


if __name__ == "__main__":
    unittest.main()
