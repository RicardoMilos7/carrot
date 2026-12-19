#!/usr/bin/env python3
"""Run the pure Carrot AppKit transport/ownership helper tests.

The former C11 fixture tests/window/native/cocoa_transport.c was ported to
packages/window/src/native_cocoa_tests.ct. This does not validate AppKit,
WindowServer, Metal, hardware DPI, IME or VoiceOver. Run the separate
cocoa_appkit smoke on a Mac with a graphical login session for that.
"""
from pathlib import Path
import os
import subprocess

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
subprocess.run([compiler, "test", str(ROOT / "packages/window"), "--lib", "native cocoa"], check=True, timeout=600)
print("AppKit pure Carrot transport checks passed; native desktop checks remain separate")
