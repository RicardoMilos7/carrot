#!/usr/bin/env python3
"""Verify the Stage 3 game bindings against explicit native upstream SDKs."""

import argparse
import hashlib
import os
from pathlib import Path
import platform
import shlex
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
PACKAGE_LAYOUT = {
    "raylib": "write_reference.c",
    "sdl3": "layout.c",
    "box2d": "reference.c",
    "glfw": "null_reference.c",
}
HEADER_CHECK = {
    "raylib": ("raylib.h", "RAYLIB_VERSION_MAJOR == 5 && RAYLIB_VERSION_MINOR == 5 && RAYLIB_VERSION_PATCH == 0"),
    "sdl3": ("SDL3/SDL_version.h", "SDL_MAJOR_VERSION == 3 && SDL_MINOR_VERSION == 2 && SDL_MICRO_VERSION == 10"),
    "box2d": ("box2d/box2d.h", "1"),  # The upstream headers have no version macro.
    "glfw": ("GLFW/glfw3.h", "GLFW_VERSION_MAJOR == 3 && GLFW_VERSION_MINOR == 4 && GLFW_VERSION_REVISION == 0"),
}
BOX2D_311_HEADERS = {
    "base.h": "20180151e976cce32d493614d4fe47e15f3aca982b97a7baf8c23f80eb843479",
    "box2d.h": "f84e07c7a7dd049acd734c9cb355f9d91e5eccca39aebfd4510b13dc7b48eb6f",
    "collision.h": "ee1995ff2460e036c7dabedddd028d6d2f40b8fe3976b4405d611aa6c6ca8cc9",
    "id.h": "19ae35f2b248951bc40e0bb56e23e0768063930d3a74bbfb4d433d219a0c1b27",
    "math_functions.h": "334eab5cd04b8e7bcdb6d4d2575aa17f5e07bee63fd92084e9759d57b6bcae89",
    "types.h": "ea3da532cb49978123dca81bb3c76d66d912f89486ba1fca9ac9c9d54d28cf60",
}
NATIVE_TRIPLES = {
    "Linux": "unknown-linux-gnu",
    "Darwin": "apple-darwin",
    "Windows": "pc-windows-msvc",
}
OS_GUARD = {"Linux": "defined(__linux__)", "Darwin": "defined(__APPLE__)", "Windows": "defined(_WIN32)"}
ARCH_GUARD = {
    "x86_64": "defined(__x86_64__) || defined(_M_X64)",
    "aarch64": "defined(__aarch64__) || defined(_M_ARM64)",
}


def run(argv, *, cwd, env=None, capture=False, timeout=300):
    argv = [os.fspath(arg) for arg in argv]
    print("+", subprocess.list2cmdline(argv) if os.name == "nt" else shlex.join(argv), flush=True)
    return subprocess.run(argv, cwd=cwd, env=env, text=True, check=True, timeout=timeout, capture_output=capture)


def executable(spec):
    located = shutil.which(os.fspath(spec))
    if located is None:
        raise ValueError(f"executable not found: {spec}")
    return Path(located).resolve()


def named_paths(values, *, directory):
    paths = {}
    kind = "SDK include directory" if directory else "shared library"
    for entry in values:
        name, sep, path = entry.partition("=")
        if not sep or name not in PACKAGE_LAYOUT or not path or name in paths:
            raise ValueError(f"expected a unique NAME=PATH for each {kind}; got {entry!r}")
        candidate = Path(path).expanduser().resolve()
        if not (candidate.is_dir() if directory else candidate.is_file()):
            raise ValueError(f"{kind} for {name} does not exist: {candidate}")
        paths[name] = candidate
    return paths


def c_syntax(cc, msvc, cflags, source, include, work):
    flags = ["/nologo", "/TC", "/std:c17", "/Zs", "/I", include] if msvc else [
        "-std=c17", "-fsyntax-only", "-I", include,
    ]
    run([cc, *flags, *cflags, source], cwd=work)


def verify_sdk(name, include, arch, system, cc, msvc, cflags, work):
    header, version = HEADER_CHECK[name]
    if not (include / header).is_file():
        raise ValueError(f"{name} SDK does not contain {header}: {include}")
    if name == "box2d":
        for path, digest in BOX2D_311_HEADERS.items():
            body = (include / "box2d" / path).read_bytes().replace(b"\r\n", b"\n")
            if hashlib.sha256(body).hexdigest() != digest:
                raise ValueError(f"Box2D header {path} is not the pinned upstream 3.1.1 header")
    probe = work / f"{name}_sdk.c"
    probe.write_text(
        f"#if !({OS_GUARD[system]}) || !({ARCH_GUARD[arch]})\n"
        '#error "C compiler target does not match the requested native OS and architecture"\n'
        "#endif\n"
        "#define GLFW_INCLUDE_NONE\n"
        f"#include <{header}>\n"
        '_Static_assert(sizeof(void *) == 8, "a 64-bit C ABI is required");\n'
        f'_Static_assert(({version}), "{name} SDK version does not match the pinned headers");\n',
        encoding="utf-8",
    )
    c_syntax(cc, msvc, cflags, probe, include, work)
    c_syntax(cc, msvc, cflags, ROOT / "packages" / name / "tests" / PACKAGE_LAYOUT[name], include, work)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", action="append", required=True, metavar="NAME=INCLUDE",
                        help="absolute or relative include root; repeat for each binding tested")
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    parser.add_argument("--cc", default=os.environ.get("CC", "cl" if os.name == "nt" else "cc"))
    parser.add_argument("--cc-style", choices=("auto", "gnu", "msvc"), default="auto")
    parser.add_argument("--cflag", action="append", default=[], metavar="FLAG",
                        help="repeat to pass an argument to the C compiler; use --cflag=-arg for leading dashes")
    parser.add_argument("--expect-arch", choices=ARCH_GUARD,
                        help="require this native architecture instead of taking it from Python")
    parser.add_argument("--release", action="store_true", help="run the Carrot tests in release mode")
    args = parser.parse_args()
    system = platform.system()
    host_arch = platform.machine().lower()
    arch = args.expect_arch or {"amd64": "x86_64", "arm64": "aarch64"}.get(host_arch, host_arch)
    if system not in NATIVE_TRIPLES or arch not in ARCH_GUARD:
        parser.error(f"unsupported native OS or architecture: {system} {arch}")
    try:
        includes = named_paths(args.sdk, directory=True)
        carrot = executable(args.carrot)
        # Keep the C compiler executable's name to preserve clang-cl mode.
        cc = shutil.which(args.cc)
        if cc is None:
            raise ValueError(f"C compiler not found: {args.cc}")
        cc = Path(cc).absolute()
    except ValueError as error:
        parser.error(str(error))
    msvc = args.cc_style == "msvc" or (
        args.cc_style == "auto" and cc.stem.lower() in ("cl", "clang-cl")
    )
    expected = f"{arch}-{NATIVE_TRIPLES[system]}"
    with tempfile.TemporaryDirectory(prefix="carrot-bindings-") as temp:
        work = Path(temp)
        env = os.environ | {
            "CARROT_PACKAGES": str(ROOT / "packages"),
            "CARROT_TARGET_DIR": str(work / "target"),
        }
        probe = work / "native_target.ct"
        probe.write_text("fn main() { println(std.target.triple) }\n", encoding="utf-8")
        actual = run([carrot, "run", "--offline", probe], cwd=work, env=env, capture=True).stdout.strip()
        if actual != expected:
            raise ValueError(f"Carrot target {actual!r} is not the requested native target {expected!r}")
        for name, include in includes.items():
            verify_sdk(name, include, arch, system, cc, msvc, args.cflag, work)
            run([carrot, "test", "--offline", ROOT / "packages" / name, "--lib", "-j1",
                 *(["--release"] if args.release else [])], cwd=work, env=env)
            print(f"PASS {name}: pinned native C headers and Carrot ABI checks on {expected}", flush=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"binding verification failed: {error}", file=sys.stderr)
        sys.exit(1)
