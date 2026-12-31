#!/usr/bin/env python3
"""Real Carrot/browser Draco codec fixture parity with an offline provider artifact."""
import argparse
import os
from pathlib import Path
import shutil
import tempfile

from check_wasm import ROOT, run, success, executable, require
from check_wasm_browser_compiler import in_browser


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, required=True)
    parser.add_argument("--provider", type=Path, required=True, help="locally built bounded carrot_draco.wasm")
    parser.add_argument("--chromium", default=os.environ.get("CHROMIUM", "chromium"))
    args = parser.parse_args()
    carrot = args.carrot.resolve(strict=True)
    provider = args.provider.resolve(strict=True)
    chromium = executable(args.chromium)
    node = executable(os.environ.get("CARROT_BROWSER_NODE", "node"))
    with tempfile.TemporaryDirectory(prefix="carrot-draco-browser-") as tmp:
        folder = Path(tmp)
        env = dict(os.environ, CARROT_PACKAGES=str(ROOT / "packages"), CARROT_NO_VERDICT_CACHE="1",
                   CARROT_TARGET_DIR=str(folder / "target"), CARROT_HOME=str(folder / "home"))
        for source in (ROOT / "packages/gltf/src/fixtures").glob("draco*.glb"):
            shutil.copyfile(source, folder / source.name)
        shutil.copyfile(ROOT / "packages/gltf/browser/draco.mjs", folder / "draco.mjs")
        shutil.copyfile(ROOT / "tests/wasm_browser_compiler/draco_browser.mjs", folder / "draco_browser.mjs")
        shutil.copyfile(provider, folder / "carrot_draco.wasm")
        success(run([carrot, "build", "--release", "--offline", "-j1", "--target", "wasm32-browser",
                     ROOT / "tests/wasm_browser_compiler/draco.ct", "-o", folder / "draco-guest.wasm"], cwd=folder, env=env))
        expected = "Draco configured and fallback geometry parity passed"
        result = run([node, "--input-type=module", "-e",
                      'import {verify} from "./draco_browser.mjs"; console.log(await verify());'], cwd=folder, env=env)
        success(result)
        require(expected.encode() in result.stdout, result.stdout.decode())
        print(result.stdout.decode(), flush=True)
        in_browser("chromium", chromium, folder, "draco_browser.mjs", expected, folder, env)
        print("PASS real Chromium: " + expected, flush=True)


if __name__ == "__main__":
    main()
