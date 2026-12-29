"""Build the Rust wgpu-native compatible provider and install it into a directory.

Not a build hook. Invoked manually, for example:
  python3 packages/gpu/tools/provider.py target/wgpu
  python3 packages/gpu/tools/provider.py --target aarch64-linux-android target/wgpu-android

The provider is the workspace's `carrot_gpu_provider` crate, which implements
the Carrot-compatible WebGPU C ABI directly on the Rust `wgpu` crate. The
runtime library keeps the historical `wgpu_native` basename so the package
loader and existing deployment layouts are unchanged.

Android gets the shared library to package under lib/<abi>. iOS gets the static
library to link into the app, because an app may not carry a loose dylib.
"""
import os
from pathlib import Path
import platform
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]

TRIPLE_TO_TARGET = {
    "x86_64-unknown-linux-gnu": ("linux-x86_64", "libwgpu_native.so"),
    "aarch64-unknown-linux-gnu": ("linux-aarch64", "libwgpu_native.so"),
    "aarch64-apple-darwin": ("macos-aarch64", "libwgpu_native.dylib"),
    "x86_64-apple-darwin": ("macos-x86_64", "libwgpu_native.dylib"),
    "x86_64-pc-windows-msvc": ("windows-x86_64-msvc", "wgpu_native.dll"),
    "aarch64-pc-windows-msvc": ("windows-aarch64-msvc", "wgpu_native.dll"),
    "aarch64-linux-android": ("android-aarch64", "libwgpu_native.so"),
    "x86_64-linux-android": ("android-x86_64", "libwgpu_native.so"),
    "aarch64-apple-ios": ("ios-aarch64", "libwgpu_native.a"),
    "aarch64-apple-ios-sim": ("ios-aarch64-simulator", "libwgpu_native.a"),
}


def resolve_target(triple: str | None = None) -> tuple[str, str]:
    if triple:
        if triple not in TRIPLE_TO_TARGET:
            raise SystemExit(f"No wgpu provider build for target triple {triple}")
        return TRIPLE_TO_TARGET[triple]
    machine = platform.machine().lower()
    arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(machine, machine)
    os_name = {"darwin": "macos", "win32": "windows"}.get(sys.platform, sys.platform)
    target = f"{os_name}-{arch}" + ("-msvc" if os_name == "windows" else "")
    lib = {
        "windows": "wgpu_native.dll",
        "macos": "libwgpu_native.dylib",
        "linux": "libwgpu_native.so",
    }.get(os_name)
    if lib is None:
        raise SystemExit(f"No wgpu provider build for {target}")
    return target, lib


def build(triple: str | None, lib: str) -> Path:
    cargo = os.environ.get("CARGO", "cargo")
    crate_type = "staticlib" if lib.endswith(".a") else "cdylib"
    command = [
        cargo,
        "rustc",
        "--lib",
        "--release",
        "-p",
        "carrot_gpu_provider",
        "--crate-type",
        crate_type,
    ]
    if triple:
        command += ["--target", triple]
    result = subprocess.run(command, cwd=ROOT)
    if result.returncode:
        raise SystemExit(f"cargo failed to build carrot_gpu_provider ({result.returncode})")
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    if not target_dir.is_absolute():
        target_dir = ROOT / target_dir
    artifact = target_dir / (triple + "/" if triple else "") / "release" / lib
    if not artifact.is_file():
        raise SystemExit(f"cargo did not produce {artifact}")
    return artifact


def install(directory: Path, triple: str | None = None) -> Path:
    _target, lib = resolve_target(triple)
    artifact = build(triple, lib)
    data = artifact.read_bytes()
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / lib
    if path.exists() and path.read_bytes() != data:
        raise SystemExit(f"Refusing to overwrite {path} (choose an empty directory)")
    if not path.exists():
        with path.open("xb") as out:
            out.write(data)
    return path.resolve()


if __name__ == "__main__":
    args = sys.argv[1:]
    triple = None
    if len(args) == 3 and args[0] == "--target":
        triple = args[1]
        out_dir = args[2]
    elif len(args) == 1 and not args[0].startswith("-"):
        out_dir = args[0]
    else:
        raise SystemExit("usage: provider.py [--target TRIPLE] OUTPUT_DIRECTORY")
    print(install(Path(out_dir), triple=triple))
