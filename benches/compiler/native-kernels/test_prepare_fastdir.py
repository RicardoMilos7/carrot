import unittest
from unittest.mock import patch

from prepare_fastdir import shader_probe


class FastDirProbeTests(unittest.TestCase):
    def test_default_source_has_no_platform_clock(self):
        body = shader_probe(False)
        self.assertNotIn("use linux.", body)
        self.assertNotIn("fastdir_shade_process_cpu", body)

    def test_linux_clock_times_only_the_actual_renderer(self):
        body = shader_probe(True)
        markers = ("let cpu_start =", "let rgba = render(", "let cpu_elapsed =",
                   "let elapsed =", "assert_eq(rgba.len()", "let mut digest:", "fastdir_shade_process_cpu {")
        positions = [body.index(marker) for marker in markers]
        self.assertEqual(positions, sorted(positions))
        self.assertIn("clock_gettime(CLOCK_PROCESS_CPUTIME_ID", body)

    @patch("prepare_fastdir.Path.read_text", return_value="fn main() {}")
    def test_changed_probe_boundaries_fail_closed(self, _source):
        with self.assertRaisesRegex(ValueError, "probe boundary"):
            shader_probe(True)


if __name__ == "__main__":
    unittest.main()
