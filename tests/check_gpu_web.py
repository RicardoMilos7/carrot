#!/usr/bin/env python3
"""Real browser WebGPU conformance for Carrot's gpu package (#1529)."""

import argparse
import os
from pathlib import Path
import shutil
import sys
import tempfile

from check_wasm import ROOT, executable, require
from check_wasm_browser_compiler import in_browser


FIXTURES = ROOT / "tests" / "gpu_web"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    browsers = parser.add_mutually_exclusive_group()
    browsers.add_argument("--chromium", help="Path to Chrome/Chromium; default: CHROMIUM or chromium")
    browsers.add_argument("--firefox", help="Path to a WebGPU-enabled Firefox build")
    browsers.add_argument("--manual-browser", action="store_true", help="Print loopback URLs for an installed browser")
    parser.add_argument("--require-webgpu", action="store_true", help="Fail rather than skip if WebGPU is unavailable (CI)")
    parser.add_argument("--probe-only", action="store_true", help="Check GPU capability without needing a compiler")
    args = parser.parse_args()
    if args.manual_browser:
        engine, browser = "manual", None
    elif args.firefox:
        engine, browser = "firefox", executable(args.firefox)
    else:
        engine, browser = "chromium", executable(args.chromium or os.environ.get("CHROMIUM", "chromium"))
    env = dict(os.environ)
    with tempfile.TemporaryDirectory(prefix="carrot-gpu-web-") as temp:
        cwd = Path(temp).resolve()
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
        require(args.probe_only, "WebGPU backend fixtures are not available yet; run with --probe-only")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except RuntimeError as error:
        print(error, file=sys.stderr)
        sys.exit(1)
