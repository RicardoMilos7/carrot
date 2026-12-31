#!/usr/bin/env python3
"""Check the compatible GPU ABI, provider failure path and backend matrix (#1351)."""
import json
from pathlib import Path
import platform
import re
import sys
import tempfile

sys.dont_write_bytecode = True
from check_gpu import EXE, FIXTURES, PACKAGE, build_example, environment, matrix, options, run

PRESENTATION_TEST = "offscreen presentation converts BGRA and sRGB and keeps device loss sticky"
BACKENDS = ("Auto", "Vulkan", "Metal", "Dx12", "GL")
INTERNAL_SOURCES = {"ffi.ct", "wgpu_bindings.ct", "wgpu_procs.ct", "native_tests.ct", "shaders.ct"}


def check_sources(package=PACKAGE):
    for path in (package / "native").glob("*.c"):
        raise AssertionError(f"{path}: native C sources must not remain")
    fixtures = package / "tests"
    if fixtures.exists():
        for path in fixtures.glob("*.c"):
            raise AssertionError(f"{path}: C test fixtures must be ported to Carrot tests")
    for path in (package / "src").glob("*.ct"):
        if path.name in INTERNAL_SOURCES:
            continue
        text = path.read_text(encoding="utf-8")
        if re.search(r"\b(?:WGPU[A-Za-z]+|wgpu[A-Z]\w+)", text):
            raise AssertionError(f"{path}: leaked provider declaration")
    ffi_path = package / "src" / "ffi.ct"
    if ffi_path.exists():
        for number, line in enumerate(ffi_path.read_text(encoding="utf-8").splitlines(), 1):
            if re.search(r"\bfn cgp_", line) and not re.match(r"\s*priv (?:unsafe )?fn cgp_", line):
                raise AssertionError(f"{ffi_path}:{number}: cgp ABI functions must be package-private")


def bindings(args, env):
    check_sources()
    # Bindgen's layout diagnostics and macro spellings depend on the target
    # ABI. The checked-in generated modules use one canonical generator.
    if sys.platform == "linux" and platform.machine().lower() == "x86_64":
        run([sys.executable, PACKAGE / "tools/bindgen.py", "--carrot", args.carrot, "--check"], env)
        print("PASS checked-in headers and generated Carrot bindings and dispatch table")
    else:
        print("SKIP full bindgen golden: canonical target is Linux x86_64")


def presentation(tmp, args, env, available):
    if not available:
        print("SKIP presentation shader: no adapter")
        return
    mode = ["--release"] if args.release else []
    listed = run([args.carrot, "test", PACKAGE, "--lib", "--list", "--format", "json", *mode], env)
    names = [json.loads(line)["name"] for line in listed.splitlines() if line.startswith("{")]
    if PRESENTATION_TEST not in names:
        raise AssertionError("missing Carrot offscreen presentation test")
    index = str(names.index(PRESENTATION_TEST))
    exe = tmp / ("gpu_presentation_tests" + EXE)
    run([args.carrot, "build", "--tests", PACKAGE, "-o", exe, *mode], env)
    for backend_index, name in enumerate(BACKENDS):
        if name in available:
            case_env = {**env, "CARROT_GPU_PRESENTATION_BACKEND": str(backend_index)}
            run([exe, index], case_env, timeout=90)
            print(f"{name}: PASS offscreen presentation (BGRA/sRGB and straight alpha)")


def setup_callers(args, env, tmp, missing):
    mode = ["--release"] if args.release else []
    exe = tmp / ("setup_callers" + EXE)
    run([args.carrot, "build", FIXTURES / "setup_callers.ct", "-o", exe, *mode], env)
    run([exe, "missing"], missing)
    print("PASS Instance.new and Device.open report their caller and the failed setup stage")
    return exe


def check():
    args = options(__doc__)
    env = environment(args)
    bindings(args, env)
    with tempfile.TemporaryDirectory(prefix="carrot-gpu-abi-") as directory:
        tmp = Path(directory)
        exe = build_example(args, tmp, env)
        missing = {**env, "CARROT_WGPU_LIBRARY": str(tmp / "does-not-exist")}
        output = run([exe, "Auto"], missing, expect=1)
        required = (
            "Carrot's wgpu provider (carrot_gpu_provider) not found",
            "packages/gpu/tools/provider.py",
            "CARROT_WGPU_LIBRARY",
        )
        if any(part not in output for part in required) or "wgpu-native v29.0.1.1" in output:
            raise AssertionError(f"expected actionable missing-provider diagnostic\n{output}")
        print("PASS missing runtime library is a recoverable error")
        setup = setup_callers(args, env, tmp, missing)
        available = matrix(args, env, exe)
        if available:
            run([setup, "valid"], env)
            print("PASS Device.open succeeds and subsequent validation still reports its caller")
        presentation(tmp, args, env, available)


if __name__ == "__main__":
    check()
