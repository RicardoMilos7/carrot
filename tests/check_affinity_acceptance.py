#!/usr/bin/env python3
"""Verify the strict native affinity gate's adjudication without hardware."""

import unittest
from check_affinity import EVIDENCE, missing_evidence


class NativeEvidenceTest(unittest.TestCase):
    def event(self, capability, stdout, result="test_passed", name=None):
        return {"event": result, "name": name or EVIDENCE[capability][1], "stdout": stdout}

    def test_skip_and_unmarked_pass_do_not_satisfy_hardware_acceptance(self):
        capability = "linux-numa-observed-two-nodes"
        events = [self.event(capability, "SKIP only one node"), self.event(capability, "")]
        self.assertEqual(missing_evidence([capability], events), [capability])

    def test_exact_signal_must_come_from_the_correct_successful_test(self):
        capability = "windows-numa-residency"
        evidence = f"VERIFY {capability}"
        events = [
            self.event(capability, evidence, result="test_failed"),
            self.event(capability, evidence, name="different test"),
            self.event(capability, f"{evidence}-guess"),
        ]
        self.assertEqual(missing_evidence([capability], events), [capability])
        events.append(self.event(capability, evidence))
        self.assertEqual(missing_evidence([capability], events), [])


if __name__ == "__main__":
    unittest.main()
