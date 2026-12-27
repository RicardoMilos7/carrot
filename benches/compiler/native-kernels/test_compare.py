import unittest
from unittest.mock import patch

import compare


def report(ns, digest=31):
    return f"work 0 999 {digest}\nwork 1 {ns} {digest}\n"


class ComparisonTests(unittest.TestCase):
    @patch("compare.subprocess.check_output")
    def test_alternates_roles_even_for_one_executable(self, output):
        output.side_effect = [report(100), report(80), report(70), report(101)]
        runs = compare.compare("same", "same", 2)
        self.assertEqual([[r["work"]["baseline_ns"], r["work"]["candidate_ns"]]
                          for r in runs["runs"]], [[[100], [80]], [[101], [70]]])
        self.assertEqual(runs["summary"]["work"]["faster_pairs"], 2)

    @patch("compare.subprocess.check_output")
    def test_accounts_whole_child_cpu_separately_from_kernel_elapsed(self, output):
        output.side_effect = [report(100), report(70), report(80), report(90)]
        ticks = iter([0, 1000, 1000, 1800, 1800, 2500, 2500, 3500])
        result = compare.compare("base", "new", 2, child_cpu_clock=lambda: next(ticks))
        self.assertEqual(result["whole_process_cpu"]["runs_ns"], [
            {"baseline": 1000, "candidate": 800}, {"candidate": 700, "baseline": 1000}])
        self.assertEqual(result["whole_process_cpu"]["summary"]["candidate_median_ns"], 750)
        self.assertEqual(result["summary"]["work"]["candidate_median_ns"], 75)

    @patch("compare.subprocess.check_output")
    def test_rejects_determinism_changes_across_pairs(self, output):
        output.side_effect = [report(10), report(11), report(9, 100), report(8, 100)]
        with self.assertRaisesRegex(ValueError, "result or trial count mismatch"):
            compare.compare("base", "new", 2)

    @patch("compare.subprocess.check_output")
    def test_rejects_invalid_warmup_and_time_series(self, output):
        for malformed in ("", "work 0 9 31", "work 1 4 31", "work 0 8 31\nwork 2 7 31",
                          "work 0 8 31\nwork 1 0 31", "work 0 8 32\nwork 1 8 31"):
            with self.subTest(malformed=malformed), self.assertRaises(ValueError):
                output.return_value = malformed
                compare.sample("program")


if __name__ == "__main__":
    unittest.main()
