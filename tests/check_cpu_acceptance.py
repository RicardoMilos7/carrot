#!/usr/bin/env python3
"""Exercise the Intel macOS CPU comparison independently of hosted runners."""

import subprocess
import unittest
from unittest.mock import patch

from check_cpu import verify_intel_macos_features


class IntelMacEvidenceTest(unittest.TestCase):
    def compare(self, features, selectors):
        def read(argv, _env, *, checked):
            self.assertEqual(argv[:2], ["sysctl", "-n"])
            self.assertFalse(checked)
            key = argv[2].removeprefix("hw.optional.")
            return subprocess.CompletedProcess(argv, 0 if key in selectors else 1, selectors.get(key, "") + "\n")

        with patch("check_cpu.run", side_effect=read):
            return verify_intel_macos_features(features, {})

    def test_present_and_unavailable_capabilities(self):
        self.assertEqual(
            self.compare({"Sse3", "Bmi1"}, {"sse3": "1", "avx2_0": "0", "bmi1": "2"}),
            ["Sse3", "Avx2", "Bmi1"],
        )

    def test_missing_selector_is_not_evidence_a_feature_is_disabled(self):
        self.assertEqual(self.compare({"Sse3", "Fma"}, {"sse3": "1", "avx512f": "1"}), ["Sse3"])
        with self.assertRaisesRegex(AssertionError, "reported none"):
            self.compare({"Sse3"}, {})

    def test_rejects_features_reported_unavailable_by_the_os(self):
        with self.assertRaisesRegex(AssertionError, "avx1_0"):
            self.compare({"Avx"}, {"avx1_0": "0"})

    def test_rejects_missing_features_and_malformed_os_data(self):
        with self.assertRaisesRegex(AssertionError, "sse3"):
            self.compare(set(), {"sse3": "1"})
        with self.assertRaisesRegex(AssertionError, "sse3"):
            self.compare(set(), {"sse3": "\u0660"})


if __name__ == "__main__":
    unittest.main()
