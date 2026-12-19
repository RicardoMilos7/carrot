#!/usr/bin/env python3
"""Deterministic native transport checks in pure Carrot; never shows a window or opens a clipboard.

The former C fixtures under packages/window/native/tests and packages/window/tests/native_transport.c
were ported to Carrot tests in packages/window/src. This script runs those tests through the Carrot
compiler. Actual OS smoke commands live in the examples; portable tests are not desktop readiness.
"""
from pathlib import Path
import os
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
EXE = ".exe" if os.name == "nt" else ""


def find_compiler():
    configured = os.environ.get("CARROT")
    if configured:
        return configured
    for relative in (
        Path("target") / "ci" / ("carrot" + EXE),
        Path("target") / "debug" / ("carrot" + EXE),
        Path("target") / "release" / ("carrot" + EXE),
    ):
        candidate = ROOT / relative
        if candidate.exists():
            return str(candidate)
    return "carrot"


compiler = find_compiler()
subprocess.run([compiler, "test", str(ROOT / "packages/window"), "--lib", "native"], check=True, timeout=600)
if sys.platform != "win32":
    cocoa = ROOT / "tests" / "check_cocoa_native_transport.py"
    if cocoa.exists():
        subprocess.run([sys.executable, str(cocoa)], check=True, timeout=600)
print("Native transport checks passed; no window was shown and the clipboard was left alone")
