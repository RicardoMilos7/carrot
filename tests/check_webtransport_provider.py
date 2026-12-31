#!/usr/bin/env python3
"""Build the pinned optional HTTP/3 WebTransport provider and run real peers.

The Rust crate is deliberately standalone. Its target directory lives outside
all official packages, so the build does not change their source checksums.
All test trust roots and server state are temporary; no system CA changes.
"""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
PROVIDER = ROOT / "packages/quic/native/webtransport"


def run(command, *, env=None, timeout=600):
    subprocess.run([os.fspath(arg) for arg in command], cwd=ROOT, env=env, check=True, timeout=timeout)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--carrot", type=Path, required=True)
    p.add_argument("--target-dir", type=Path, default=ROOT / "target/webtransport-provider")
    p.add_argument("--chromium", type=Path, help="also run the actual Linux browser fixture")
    p.add_argument("--debug", action="store_true", help="reuse an existing debug provider build for local verification")
    a = p.parse_args()
    suffix = ".exe" if os.name == "nt" else ""
    carrot = a.carrot
    if suffix and not carrot.exists():
        carrot = carrot.with_suffix(suffix)
    carrot = carrot.resolve(strict=True)
    target = a.target_dir.resolve()
    if target.is_relative_to(ROOT / "packages"):
        p.error("--target-dir must not be inside an official package")
    extension = {"win32": "carrot_webtransport_provider.dll", "darwin": "libcarrot_webtransport_provider.dylib", "linux": "libcarrot_webtransport_provider.so"}.get(sys.platform)
    if extension is None:
        p.error(f"unsupported host {sys.platform}")
    if a.chromium and sys.platform != "linux":
        p.error("the browser fixture requires Linux's private NSS trust database")
    cargo = os.environ.get("CARGO", "cargo")
    base = ["--locked", "--manifest-path", PROVIDER / "Cargo.toml", "--target-dir", target]
    if not a.debug:
        base.append("--release")
    profile = "debug" if a.debug else "release"
    run([cargo, "test", *base], timeout=900)
    run([cargo, "build", *base, "--lib", "--example", "native_probe"], timeout=900)
    library = (target / profile / extension).resolve(strict=True)
    client = (target / profile / "examples" / f"native_probe{suffix}").resolve(strict=True)
    env = dict(os.environ, CARROT_PACKAGES=str(ROOT / "packages"), PYTHONDONTWRITEBYTECODE="1")
    with tempfile.TemporaryDirectory(prefix="carrot-webtransport-ci-") as temp:
        server = Path(temp) / f"webtransport_echo{suffix}"
        run([carrot, "build", ROOT / "packages/quic/examples/webtransport_echo.ct", "--release", "--offline", "-j1", "-o", server], env=env)
        common = ["--provider", library, "--server", server]
        run([sys.executable, PROVIDER / "tests/native_loopback.py", *common, "--client", client], env=env, timeout=180)
        print(f"PASS secure native WebTransport with trusted CA on {sys.platform}", flush=True)
        if a.chromium:
            run([sys.executable, PROVIDER / "tests/browser_loopback.py", *common, "--chromium", a.chromium.resolve(strict=True)], env=env, timeout=180)
            print("PASS actual Chromium WebTransport with pinned leaf and rejected wrong hash", flush=True)


if __name__ == "__main__":
    main()
