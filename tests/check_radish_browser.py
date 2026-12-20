#!/usr/bin/env python3
"""Build a real Radish app for wasm32-browser and verify it in a real browser."""

import argparse
import os
from pathlib import Path
import shutil
import sys
import tempfile

from check_wasm import Case, ROOT, build, executable, require
from check_wasm_browser_compiler import TARGET, in_browser


FIXTURES = ROOT / "tests" / "radish_browser"
JS_PACKAGES = ("radish", "javascript")
GPU_PASSED = "Radish browser conformance passed: WebGPU, Canvas 2D, GPU absence and live device-loss fallback"
CPU_PASSED = "Radish browser conformance passed: Canvas 2D, WebGPU unavailable (no GPU pass)"


def copy_browser_packages(folder):
    for package in JS_PACKAGES:
        source = ROOT / "packages" / package / "browser"
        require(source.is_dir(), f"missing browser modules in {source}")
        shutil.copytree(source, folder / "packages" / package / "browser")


def run_profile(carrot, engine, browser, mode, root, env, require_webgpu):
    folder = root / mode
    folder.mkdir()
    program = FIXTURES / "main.ct"
    profile = ("--release",) if mode == "release" else ()
    artifact = folder / "app.wasm"
    elapsed = build(carrot, Case(program, program), profile, artifact, TARGET, root, env)
    require(artifact.with_suffix(".mjs").is_file(), f"no ES module emitted for {mode}")
    shutil.copyfile(FIXTURES / "browser.mjs", folder / "browser.mjs")
    copy_browser_packages(folder)
    (folder / "test-config.mjs").write_text(
        f"export const requireWebGpu = {str(require_webgpu).lower()};\n"
        f"export const requireHighDpi = {str(engine == 'chromium').lower()};\n",
        encoding="utf-8",
    )
    observed = in_browser(engine, browser, folder, "browser.mjs",
                          GPU_PASSED if require_webgpu else None, root, env,
                          chromium_gpu=True, chromium_args=("--force-device-scale-factor=2",))
    require(observed in (GPU_PASSED, CPU_PASSED), f"unexpected {mode} conformance output: {observed}")
    print(f"{mode} ({elapsed:.1f} s compile): {observed}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", ROOT / "target/ci/carrot"))
    parser.add_argument("--profile", choices=("debug", "release"), action="append", help="default: both")
    browser = parser.add_mutually_exclusive_group()
    browser.add_argument("--chromium", help="Chrome or Chromium; default: CHROMIUM or chromium")
    browser.add_argument("--firefox", help="Path to installed Firefox; Canvas 2D still tested without WebGPU")
    browser.add_argument("--manual-browser", action="store_true", help="Open the ephemeral loopback URLs in a real browser")
    parser.add_argument("--require-webgpu", action="store_true", help="Fail if any profile does not use real WebGPU (CI)")
    args = parser.parse_args()
    if args.manual_browser:
        engine, browser = "manual", None
    elif args.firefox:
        engine, browser = "firefox", executable(args.firefox)
    else:
        engine, browser = "chromium", executable(args.chromium or os.environ.get("CHROMIUM", "chromium"))
    carrot = executable(args.carrot)
    env = dict(os.environ, CARROT_JOBS=os.environ.get("CARROT_JOBS", "2"),
               CARROT_PACKAGES=os.environ.get("CARROT_PACKAGES", os.fspath(ROOT / "packages")), NO_COLOR="1")
    with tempfile.TemporaryDirectory(prefix="carrot-radish-browser-") as directory:
        root = Path(directory).resolve()
        env["CARROT_TARGET_DIR"] = os.fspath(root / "target")
        env["CARROT_HOME"] = os.fspath(root / "carrot-home")
        for mode in args.profile or ("debug", "release"):
            run_profile(carrot, engine, browser, mode, root, env, args.require_webgpu)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except RuntimeError as error:
        print(error, file=sys.stderr)
        sys.exit(1)
