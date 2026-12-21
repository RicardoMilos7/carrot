#!/usr/bin/env python3
"""Functional tests for the CI-only APT feed quarantine."""

import importlib.util
from pathlib import Path
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "ci_apt_scope", ROOT / ".github/scripts/disable-unused-microsoft-apt.py"
)
SCRIPT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SCRIPT)
MS = "https://packages.microsoft.com/ubuntu/24.04/prod"
UBUNTU = "http://archive.ubuntu.com/ubuntu/"
LLVM = "https://apt.llvm.org/noble/"


class ScopeTests(unittest.TestCase):
    def test_only_standalone_feed_moves(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "sources"
            source.mkdir()
            quarantine = root / "exclude"
            ms = f"deb [arch=amd64 signed-by=/usr/share/keyrings/microsoft.gpg] {MS} noble main\n"
            (source / "microsoft-prod.list").write_text(ms, encoding="utf-8")
            (source / "ubuntu.sources").write_text(f"Types: deb\nURIs: {UBUNTU}\n", encoding="utf-8")
            (source / "mixed.list").write_text(f"{ms}deb {LLVM} llvm-toolchain-noble-23 main\n")
            (source / "microsoft-link.list").symlink_to("microsoft-prod.list")
            SCRIPT.quarantine(source, quarantine)
            SCRIPT.quarantine(source, quarantine)
            self.assertEqual((quarantine / "microsoft-prod.list").read_text(), ms)
            self.assertTrue((source / "ubuntu.sources").is_file())
            self.assertTrue((source / "mixed.list").is_file())
            self.assertTrue((source / "microsoft-link.list").is_symlink())

    def test_deb822_never_moves_mixed_or_continued_uris(self):
        pure = f"Types: deb\nURIs: {MS}/\nSuites: noble\nComponents: main\n"
        self.assertTrue(SCRIPT.is_unused_feed("preinstalled.sources", pure))
        for contents in (
            f"{pure}\nTypes: deb\nURIs: {LLVM}",
            pure.replace(f"{MS}/", f"{MS} {UBUNTU}"),
            pure.replace(f"{MS}/", f"{MS}\n {UBUNTU}"),
            pure.replace("packages.microsoft.com", "packages.microsoft.com.example"),
        ):
            self.assertFalse(SCRIPT.is_unused_feed("preinstalled.sources", contents))


if __name__ == "__main__":
    unittest.main()
