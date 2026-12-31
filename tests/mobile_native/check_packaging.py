#!/usr/bin/env python3
"""Check that `radish build` puts the pinned GPU provider into an app that names it in `[mobile].wgpu`."""

import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from provider_symbols import missing_exports

FIXTURE = Path(__file__).resolve().parents[2] / "packages/radish/examples/mobile-counter"
# `radish build --target`, the compiler's triple, and the Android ABI.
TARGETS = {
    "android": [("android", "aarch64-linux-android", "arm64-v8a"),
                ("android-emulator", "x86_64-linux-android", "x86_64")],
    "ios": [("ios-simulator", "aarch64-apple-ios-sim", None)],
}


def copy_fixture(root, providers):
    shutil.copytree(FIXTURE / "src", root / "src")
    shutil.copyfile(FIXTURE / "carrot.toml", root / "carrot.toml")
    manifest = (FIXTURE / "radish.toml").read_text(encoding="utf-8")
    (root / "radish.toml").write_text(manifest + '\n[mobile]\nwgpu = "vendor/wgpu"\n', encoding="utf-8")
    shutil.copytree(providers, root / "vendor/wgpu")


def build(radish, root, target, expect=0):
    done = subprocess.run([radish, "build", "--project", root, "--target", target], timeout=900,
                          text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if (done.returncode != 0) != (expect != 0):
        raise SystemExit(f"radish build --target {target}: exit {done.returncode}\n{done.stdout}")
    return done.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=TARGETS)
    parser.add_argument("--radish", required=True)
    parser.add_argument("--providers", required=True, type=Path, help="holds <triple>/libwgpu_native.{so,a}")
    parser.add_argument("--llvm-nm", type=Path, help="Android NDK llvm-nm (for checking the packaged shared provider's exported ABI)")
    args = parser.parse_args()
    if args.platform == "android" and args.llvm_nm is None:
        parser.error("--llvm-nm is required for the Android provider symbol check")
    with tempfile.TemporaryDirectory(prefix="carrot-gpu-packaging-") as directory:
        root = Path(directory).resolve() / "app"
        root.mkdir()
        copy_fixture(root, args.providers)
        for target, triple, abi in TARGETS[args.platform]:
            build(args.radish, root, target)
            output = root / "target/radish" / triple / "debug"
            if abi:
                with zipfile.ZipFile(output / "mobile-counter.apk") as apk:
                    packaged = apk.read(f"lib/{abi}/libwgpu_native.so")
                provider = root / "vendor/wgpu" / triple / "libwgpu_native.so"
                if packaged != provider.read_bytes():
                    raise SystemExit(f"{triple}: the APK's provider is not the installed one")
                symbols = subprocess.run([args.llvm_nm, "--dynamic", "--defined-only", provider],
                                         check=True, text=True, stdout=subprocess.PIPE).stdout
                missing = missing_exports(symbols)
                if missing:
                    raise SystemExit(f"{triple}: the packaged provider is missing ABI symbols: {missing}")
            else:
                symbols = subprocess.run(["xcrun", "nm", "-gU", output / "mobile-counter.app/mobile-counter"],
                                         check=True, text=True, stdout=subprocess.PIPE).stdout
                missing = missing_exports(symbols, "_")
                if missing:
                    raise SystemExit(f"{triple}: static provider ABI symbols were lost linking the app: {missing}")
            print(f"PASS {triple}: radish packaged the pinned provider")
        # A project that asks for a provider it does not have must not build a broken app.
        target, triple, _ = TARGETS[args.platform][0]
        shutil.rmtree(root / "vendor/wgpu" / triple)
        if "provider.py --target" not in build(args.radish, root, target, expect=1):
            raise SystemExit("a missing provider must say how to install it")
        print("PASS a missing provider is an error that names the installer")


if __name__ == "__main__":
    main()
