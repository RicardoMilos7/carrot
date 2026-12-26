#!/usr/bin/env python3
"""Check miniaudio layouts and Null playback against the digest-locked upstream header."""
import argparse
import hashlib
import http.client
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
HEADER = ("https://raw.githubusercontent.com/mackron/miniaudio/"
          "f40cf03f80cdb7e741d43e53b7e706e8c1394bcf/miniaudio.h")
SHA256 = "7e4f3f13c8fe66df2080ac3dd12a89193e3c2463cb7f067c798abd7331cd8ee6"
LIMIT = 8 * 1024 * 1024
PACKAGE = Path("packages/miniaudio")


def download_header(attempts=4):
    """A slow or dropped connection is retried; the digest is checked by the caller."""
    for attempt in range(1, attempts + 1):
        try:
            with urllib.request.urlopen(HEADER, timeout=30) as source:
                return source.read(LIMIT + 1)
        except (OSError, http.client.HTTPException) as error:
            if attempt == attempts:
                raise
            print(f"miniaudio header download failed ({error}); retrying", file=sys.stderr)
            time.sleep(2 ** attempt)


def verify_windows(carrot, scratch, env):
    host = platform.machine().lower()
    arch = {"amd64": "x86_64", "x86_64": "x86_64", "arm64": "aarch64", "aarch64": "aarch64"}.get(host)
    if not arch:
        raise RuntimeError(f"unsupported Windows miniaudio test architecture: {host}")
    llvm = env.get("LLVM_SYS_231_PREFIX")
    pinned_clang = Path(llvm) / "bin" / "clang.exe" if llvm else None
    if pinned_clang and pinned_clang.is_file():
        compiler = pinned_clang
    else:
        compiler = shutil.which("clang") or r"C:\llvm\bin\clang.exe"
    include = scratch
    if arch == "aarch64":
        include = scratch / "arm64-header"
        include.mkdir()
        subprocess.run(
            [sys.executable, ROOT / PACKAGE / "bindings/prepare_windows_arm64.py",
             scratch / "miniaudio.h", include / "miniaudio.h"],
            cwd=scratch, env=env, check=True, timeout=20,
        )
    cflags = [compiler, f"--target={arch}-pc-windows-msvc", "-std=c17", "-O2", "-Werror", "-I", include]
    # Match the native C and Carrot fixtures to the same MSVC architecture.
    # Do not let an x64 Clang executable silently emit an x64 DLL on ARM64.
    windows_libs = ["-lkernel32", "-luser32", "-lole32", "-lwinmm"]
    layout = scratch / "layout-c.exe"
    bridge = scratch / "carrot_miniaudio.dll"
    projected = scratch / "projected-c.exe"
    for flags, source, libraries, output in (
        ([], "tests/config_layout.c", [], layout),
        (["-shared", "-DCMA_BUILD_SHARED", "-DCMA_TEST_LIFETIMES", "-D_CRT_SECURE_NO_WARNINGS"],
         "native/bridge.c", windows_libs, bridge),
        (["-D_CRT_SECURE_NO_WARNINGS"], "tests/projected_stream.c", windows_libs, projected),
    ):
        subprocess.run(
            [*cflags, *flags, ROOT / PACKAGE / source, *libraries, "-o", output],
            # Keep link-generated objects, import libraries and PDBs off the source tree.
            cwd=scratch, env=env, check=True, timeout=120,
        )
    expected = subprocess.check_output([layout], cwd=scratch, env=env, text=True, timeout=20)
    subprocess.run([projected], cwd=scratch, env=env, check=True, timeout=20)
    fixtures = [ROOT / PACKAGE / "tests" / name for name in ("fixture.wav", "fixture.flac")]
    checks = (
        ("lifetimes", fixtures, "miniaudio native teardown: every decoder, device and context closed exactly once"),
        ("decode_blocks", fixtures, "miniaudio decoded and rewound exact WAV/FLAC blocks without a device"),
        ("stream_null", [], "miniaudio Null streaming playback: refill, underrun and teardown"),
        ("stream_projected", [], "miniaudio Null projected playback: verified literal, refill, underrun and teardown"),
        ("stream_routed", [], "miniaudio Null routed playback: verified multichannel routing, refill, underrun and teardown"),
    )
    for profile in ("debug", "release"):
        flags = ["--release"] if profile == "release" else []
        command = [carrot, "run", "--offline", *flags]
        observed = subprocess.check_output(
            [*command, PACKAGE / "tests/layout_probe"], cwd=ROOT, env=env, text=True, timeout=180,
        )
        if expected != observed:
            raise RuntimeError(f"{profile}: native Windows miniaudio configuration layouts differ")
        print(f"{profile}: {len(expected.splitlines())} native Windows miniaudio layout entries match")
        for example, extra, marker in checks:
            observed = subprocess.check_output(
                [*command, PACKAGE / "examples" / f"{example}.ct", "--", bridge, *extra],
                cwd=ROOT, env=env, text=True, timeout=180,
            )
            if observed != marker + "\n":
                raise RuntimeError(f"{profile}: Windows {example} did not complete its native checks: {observed!r}")
            print(f"{profile}: {marker}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / ("carrot.exe" if os.name == "nt" else "carrot"))
    parser.add_argument("--header", type=Path, help="use a local copy of the exact upstream header instead of downloading")
    parser.add_argument("--sanitize", choices=("address", "address-leak"),
                        help="also instrument the real Null teardown on Linux (address-leak requires both runtimes)")
    args = parser.parse_args()
    if args.sanitize and sys.platform != "linux":
        parser.error("--sanitize requires a Linux host with Clang and compiler-rt")
    carrot = str(args.carrot.resolve())
    with tempfile.TemporaryDirectory(prefix="carrot-miniaudio-") as work:
        scratch = Path(work)
        if args.header:
            with args.header.open("rb") as source:
                data = source.read(LIMIT + 1)
        else:
            data = download_header()
        if len(data) > LIMIT or hashlib.sha256(data).hexdigest() != SHA256:
            raise SystemExit("miniaudio upstream header digest mismatch")
        header = scratch / "miniaudio.h"
        header.write_bytes(data)
        env = os.environ | {"CARROT": carrot, "CARROT_PACKAGES": str(ROOT / "packages"),
                            "CARROT_TARGET_DIR": str(scratch / "target")}
        if os.name != "nt":
            command = ["bash", "packages/miniaudio/tests/verify_native.sh", "--upstream"]
            if args.sanitize:
                command += ["--sanitize", args.sanitize]
            subprocess.run([*command, str(header)], cwd=ROOT, env=env, check=True, timeout=500)
            return
        verify_windows(carrot, scratch, env)


if __name__ == "__main__":
    main()
