import unittest

from wasm_types import WASM_V1, function_arities


class WasmArityTests(unittest.TestCase):
    def test_reads_function_types_after_a_custom_section(self):
        # A custom section named "x", then types () -> i32 and
        # (i32, f64) -> (i64, f32). Results must not count as parameters.
        data = bytes.fromhex("00 02 01 78 01 0c 02 60 00 01 7f 60 02 7f 7c 02 7e 7d")
        self.assertEqual(function_arities(WASM_V1 + data), [0, 2])

    def test_reads_multibyte_counts_and_section_lengths(self):
        # One function with 1002 i32 parameters and no results.
        data = bytes.fromhex("01 ef 07 01 60 ea 07") + b"\x7f" * 1002 + b"\x00"
        self.assertEqual(function_arities(WASM_V1 + data), [1002])

    def test_rejects_bad_or_truncated_encodings(self):
        for sections in (
            "",
            "01 80",
            "01 ff ff ff ff 10",
            "01 08 01 60 00 00",
            "01 01 01",
            "01 04 01 60 02 7f",
            "01 05 01 60 01 42 00",
            "01 05 01 60 00 00 00",
        ):
            with self.subTest(sections=sections), self.assertRaises(ValueError):
                function_arities(WASM_V1 + bytes.fromhex(sections))

    def test_rejects_non_wasm(self):
        with self.assertRaises(ValueError):
            function_arities(b"not wasm")
