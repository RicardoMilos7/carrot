#!/usr/bin/env python3
"""Exercise the Linux NativeRunner AccessKit bridge without a desktop.

Builds only the controlled C mock provider in a temporary directory, then runs
the gated Carrot bridge tests. No C bridge fixture or window shim is compiled
into the package: the bridge is pure Carrot and links the Carrot window package.
"""
from pathlib import Path
import os
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
import radish_accesskit_mock as mock  # noqa: E402

cc = shlex.split(os.environ.get("CC", "cc"))
flags = ["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror"]
compiler = Path(os.environ.get("CARROT", ROOT / "target" / "ci" / ("carrot" + (".exe" if os.name == "nt" else ""))))
if not compiler.is_file():
    raise SystemExit(f"missing compiler: {compiler}")

if not sys.platform.startswith("linux"):
    print("NativeRunner AccessKit mock-adapter smoke runs on Linux; package tests still cover discovery states on this OS")
    raise SystemExit(0)

with tempfile.TemporaryDirectory(prefix="carrot-radish-access-") as temporary:
    directory = Path(temporary)
    source = directory / "mock_provider.c"
    mock.write_source(source)
    provider = directory / "libaccesskit-test.so"
    subprocess.run(
        cc + flags + [
            "-DCARROT_TEST_ACCESSKIT_PROVIDER", "-fPIC", "-shared",
            str(source), "-I", str(ROOT / "packages" / "radish" / "native"),
            "-o", str(provider), "-lm",
        ],
        check=True,
    )
    base_env = {**os.environ, "CARROT_PACKAGES": str(ROOT / "packages")}

    env = {**base_env, "CARROT_ACCESSKIT_LIBRARY": str(provider),
           "CARROT_RADISH_NATIVE_ACCESS_TEST": "1"}
    subprocess.run(
        [str(compiler), "test", "packages/radish", "native AccessKit owner handles"],
        cwd=ROOT, env=env, check=True,
    )

    env = {**base_env, "CARROT_ACCESSKIT_LIBRARY": str(directory / "missing.so"),
           "CARROT_RADISH_NATIVE_ACCESS_MISSING": "1"}
    subprocess.run(
        [str(compiler), "test", "packages/radish", "native access unavailable without provider"],
        cwd=ROOT, env=env, check=True,
    )

print("Native AccessKit Carrot bridge: owner-only handles, worker activation/action, geometry, projection and retirement passed")
