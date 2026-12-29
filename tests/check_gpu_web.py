#!/usr/bin/env python3
"""Real browser WebGPU conformance for Carrot's gpu package (#1529)."""

import argparse
import os
from pathlib import Path
import shutil
import sys
import tempfile

from check_wasm import Case, ROOT, build, executable, require
from check_wasm_browser_compiler import TARGET, in_browser
from gpu_web_lifetimes import check_lifetimes


FIXTURES = ROOT / "tests" / "gpu_web"


def compiled_page(carrot, engine, browser, label, test, cwd, env):
    source_name, module, script, expected = test
    profile = ("--release",) if label == "release" else ()
    folder = cwd / f"{label}-{source_name}"
    folder.mkdir()
    source = FIXTURES / f"{source_name}.ct"
    build(carrot, Case(source, source), profile, folder / module, TARGET, cwd, env)
    shutil.copyfile(FIXTURES / script, folder / script)
    if source_name == "main":
        for image in ("triangle.rgba.hex", "quad.rgba.hex"):
            shutil.copyfile(ROOT / "tests" / "gpu" / image, folder / image)
    observed = in_browser(engine, browser, folder, script, expected, cwd, env, chromium_gpu=True)
    print(f"{label}: {observed}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", ROOT / "target/ci/carrot"))
    parser.add_argument("--profile", choices=("debug", "release"), action="append", help="default: both")
    browsers = parser.add_mutually_exclusive_group()
    browsers.add_argument("--chromium", help="Path to Chrome/Chromium; default: CHROMIUM or chromium")
    browsers.add_argument("--firefox", help="Path to a WebGPU-enabled Firefox build")
    browsers.add_argument("--manual-browser", action="store_true", help="Print loopback URLs for an installed browser")
    parser.add_argument("--require-webgpu", action="store_true", help="Fail rather than skip if WebGPU is unavailable (CI)")
    subset = parser.add_mutually_exclusive_group()
    subset.add_argument("--probe-only", action="store_true", help="Check GPU capability without needing a compiler")
    subset.add_argument("--host-only", action="store_true", help="Check the real browser host without needing a compiler")
    args = parser.parse_args()
    if args.manual_browser:
        engine, browser = "manual", None
    elif args.firefox:
        engine, browser = "firefox", executable(args.firefox)
    else:
        engine, browser = "chromium", executable(args.chromium or os.environ.get("CHROMIUM", "chromium"))
    env = dict(os.environ, CARROT_JOBS=os.environ.get("CARROT_JOBS", "2"),
               CARROT_PACKAGES=os.environ.get("CARROT_PACKAGES", os.fspath(ROOT / "packages")), NO_COLOR="1")
    carrot = None if args.probe_only or args.host_only else executable(args.carrot)
    with tempfile.TemporaryDirectory(prefix="carrot-gpu-web-") as temp:
        cwd = Path(temp).resolve()
        env["CARROT_TARGET_DIR"] = os.fspath(cwd / "target")
        env["CARROT_HOME"] = os.fspath(cwd / "carrot-home")
        if carrot is not None:
            check_lifetimes(carrot, cwd, env)
        probe = cwd / "probe"
        probe.mkdir()
        shutil.copyfile(FIXTURES / "probe.mjs", probe / "probe.mjs")
        result = in_browser(engine, browser, probe, "probe.mjs", None, cwd, env, chromium_gpu=True)
        if result.startswith("SKIP:"):
            require(not args.require_webgpu, result)
            print(result)
            return 0
        require(result == "WebGPU adapter available", f"unexpected browser probe response: {result!r}")
        print(result, flush=True)
        if args.probe_only:
            return 0
        host = cwd / "host"
        host.mkdir()
        shutil.copyfile(FIXTURES / "host.mjs", host / "host.mjs")
        shutil.copyfile(ROOT / "packages/gpu/browser/webgpu.mjs", host / "webgpu.mjs")
        print(in_browser(engine, browser, host, "host.mjs", "WebGPU host compute, depth, canvas, validation, cancellation and ownership passed",
                         cwd, env, chromium_gpu=True), flush=True)
        if args.host_only:
            return 0
        labels = args.profile or ("debug", "release")
        for label in labels:
            compiled_page(carrot, engine, browser, label,
                          ("main", "gpu.wasm", "browser.mjs",
                           "Carrot WebGPU matrix, golden renders and canvas passed under WebGPU and Auto"),
                          cwd, env)
        for test in (
            ("extended", "gpu.wasm", "extended.mjs", "Explicit layouts and mapped upload round-trip passed"),
            ("texture_io", "texture_gpu.wasm", "texture_io.mjs", "WebGPU large texture roundtrip and alpha conversion passed"),
            ("multisample", "gpu.wasm", "multisample.mjs", "WebGPU multisampled depth and HDR coverage passed"),
        ):
            compiled_page(carrot, engine, browser, labels[0], test, cwd, env)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except RuntimeError as error:
        print(error, file=sys.stderr)
        sys.exit(1)
