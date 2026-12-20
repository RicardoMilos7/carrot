#!/usr/bin/env python3
"""Exercise the GPU source-layout checks without compiling C or launching a GPU."""
from pathlib import Path
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
import check_gpu_backends as backends


def write(root, relative, text=""):
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


class BindingPolicyTests(unittest.TestCase):
    def test_internal_bindings_and_private_cgp_functions_are_allowed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            write(root, "src/gpu.ct", "fn answer(): i32 { 42 }\n")
            write(root, "src/ffi.ct", "priv unsafe fn cgp_release(object: CPtr<CVoid>) {}\n")
            write(root, "src/wgpu_bindings.ct", "struct WGPUDeviceDescriptor: C {}\n")
            write(root, "native/wgpu.h")
            backends.check_sources(root)

    def test_provider_declaration_in_public_source_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            write(root, "src/gpu.ct", "struct WGPUDeviceDescriptor: C {}\n")
            with self.assertRaisesRegex(AssertionError, "leaked provider declaration"):
                backends.check_sources(root)

    def test_public_cgp_function_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            write(root, "src/ffi.ct", "unsafe fn cgp_release(object: CPtr<CVoid>) {}\n")
            with self.assertRaisesRegex(AssertionError, "package-private"):
                backends.check_sources(root)

    def test_remaining_native_or_fixture_c_file_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            write(root, "native/carrot_gpu.c", "int x;\n")
            with self.assertRaisesRegex(AssertionError, "native C sources"):
                backends.check_sources(root)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            write(root, "tests/presentation.c", "int main(void) { return 0; }\n")
            with self.assertRaisesRegex(AssertionError, "C test fixtures"):
                backends.check_sources(root)


if __name__ == "__main__":
    unittest.main()
