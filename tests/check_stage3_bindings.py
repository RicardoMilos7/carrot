#!/usr/bin/env python3
"""Verify the Stage 3 game bindings against explicit native upstream SDKs."""

import argparse
import ctypes
import errno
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
EXE = ".exe" if os.name == "nt" else ""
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


def assert_native_darwin():
    # platform.machine() and the compiled probe can both say x86_64 under
    # Rosetta. Ask libc from this process, not a separately launched sysctl.
    sysctl = ctypes.CDLL(None, use_errno=True).sysctlbyname
    sysctl.argtypes = [ctypes.c_char_p, ctypes.c_void_p, ctypes.POINTER(ctypes.c_size_t),
                       ctypes.c_void_p, ctypes.c_size_t]
    sysctl.restype = ctypes.c_int
    translated = ctypes.c_int()
    size = ctypes.c_size_t(ctypes.sizeof(translated))
    result = sysctl(b"sysctl.proc_translated", ctypes.byref(translated), ctypes.byref(size), None, 0)
    if result != 0:
        # Older systems and Intel Macs can omit this Rosetta-specific key.
        if ctypes.get_errno() == errno.ENOENT:
            return
        raise ValueError(f"could not confirm native macOS execution: {os.strerror(ctypes.get_errno())}")
    if size.value != ctypes.sizeof(translated) or translated.value not in (0, 1):
        raise ValueError("unexpected data from sysctl.proc_translated")
    if translated.value == 1:
        raise ValueError("a Rosetta process cannot serve as a native macOS binding check")


WINDOWS_MACHINE = {"x86_64": 0x8664, "aarch64": 0xAA64}


def pe_machine(executable_path):
    """Read the executable's COFF machine without trusting environment variables."""
    with executable_path.open("rb") as image:
        dos_header = image.read(64)
        if len(dos_header) == 64 and dos_header[:2] == b"MZ":
            offset = int.from_bytes(dos_header[60:64], "little")
            if offset >= len(dos_header):
                image.seek(offset)
                coff = image.read(6)
                if len(coff) == 6 and coff[:4] == b"PE\0\0":
                    return int.from_bytes(coff[4:], "little")
    raise ValueError(f"cannot identify PE architecture of {executable_path}")


def assert_native_windows(arch):
    # Windows may expose the host architecture to an emulated Python. Check
    # both the native OS and Python's PE image (the machine API alone can miss
    # x64 emulation). See Microsoft IsWow64Process2 and PE Format.
    expected = WINDOWS_MACHINE[arch]
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    current_process = kernel32.GetCurrentProcess
    current_process.argtypes = []
    current_process.restype = ctypes.c_void_p
    machine_info = kernel32.IsWow64Process2
    machine_info.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_ushort), ctypes.POINTER(ctypes.c_ushort)]
    machine_info.restype = ctypes.c_int
    process_machine = ctypes.c_ushort()
    native_machine = ctypes.c_ushort()
    if not machine_info(current_process(), ctypes.byref(process_machine), ctypes.byref(native_machine)):
        raise ValueError(f"could not confirm native Windows execution: Win32 error {ctypes.get_last_error()}")
    python_machine = pe_machine(Path(sys.executable))
    if process_machine.value or native_machine.value != expected or python_machine != expected:
        raise ValueError(
            f"native Windows {arch} required: OS machine 0x{native_machine.value:04x}, "
            f"emulation machine 0x{process_machine.value:04x}, Python PE machine 0x{python_machine:04x}"
        )


def run(argv, *, cwd, env=None, capture=False, timeout=300, check=True):
    argv = [os.fspath(arg) for arg in argv]
    print("+", subprocess.list2cmdline(argv) if os.name == "nt" else shlex.join(argv), flush=True)
    return subprocess.run(argv, cwd=cwd, env=env, text=True, check=check, timeout=timeout, capture_output=capture)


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



def c_link(cc, msvc, cflags, source, include, library, output, work):
    if msvc:
        # /TC would classify the import library as C source. Type only the
        # fixture itself and pass the pinned .lib directly to the linker.
        flags = ["/nologo", "/std:c17", "/I", include, *cflags, "/UNDEBUG",
                 f"/Tc{source}", f"/Fe:{output}", "/link", library]
    else:
        flags = ["-std=c17", "-I", include, *cflags, "-UNDEBUG", source, library]
        if os.name != "nt":
            flags += ["-lm", f"-Wl,-rpath,{library.parent}"]
        flags += ["-o", output]
    run([cc, *flags], cwd=work)


def runtime_env(env, library, provider):
    variable = {"Linux": "LD_LIBRARY_PATH", "Darwin": "DYLD_LIBRARY_PATH", "Windows": "PATH"}[platform.system()]
    search = str(library.parent)
    if env.get(variable):
        search += os.pathsep + env[variable]
    process_env = env | {variable: search}
    if provider == "sdl3":
        # SDL's own loader can otherwise forward calls to a different DLL.
        # Start both the version probe and the test with the same dummy drivers.
        process_env.pop("SDL_DYNAMIC_API", None)
        process_env.update(SDL_VIDEO_DRIVER="dummy", SDL_AUDIO_DRIVER="dummy")
    return process_env

def sanitizer_settings(mode, env):
    if mode is None:
        return [], env
    # Keep leak detection explicit. A "leak" invocation must never report
    # success for a sandbox where LeakSanitizer could not start.
    if mode == "leak":
        return ["--sanitize=leak"], env | {
            "LSAN_OPTIONS": "exitcode=23",
        }
    if mode == "address-no-leaks":
        return ["--sanitize=address,undefined"], env | {
            "ASAN_OPTIONS": "detect_leaks=0:halt_on_error=1",
            "UBSAN_OPTIONS": "halt_on_error=1",
        }
    return ["--sanitize=address,undefined"], env | {
        "ASAN_OPTIONS": "detect_leaks=1:halt_on_error=1",
        "LSAN_OPTIONS": "exitcode=23",
        "UBSAN_OPTIONS": "halt_on_error=1",
    }


def verify_leak_detection(work, env):
    sentinel = work / ("leak-sentinel" + EXE)
    result = run([sentinel], cwd=work, env=env, capture=True, check=False)
    if result.returncode != 23 or "LeakSanitizer: detected memory leaks" not in result.stderr:
        raise ValueError(f"LeakSanitizer did not detect the expected test leak: {result.stderr.strip()}")


def raylib_mesa_env(cc, cflags, driver, work, env):
    launcher = work / "mesa-dri-pin.so"
    run([cc, "-std=c17", "-shared", "-fPIC", *cflags,
         ROOT / "tests/stage3_bindings/mesa_dri_pin.c", "-ldl", "-o", launcher], cwd=work)
    preload = str(launcher)
    if env.get("LD_PRELOAD"):
        preload += ":" + env["LD_PRELOAD"]
    return env | {
        "LD_PRELOAD": preload,
        "LIBGL_ALWAYS_SOFTWARE": "true",
        # Use Mesa's non-LLVM software pipeline for the strict leak check.
        "GALLIUM_DRIVER": "softpipe",
        "LIBGL_DRIVERS_PATH": str(driver.parent),
        "CARROT_TEST_MESA_DRI": str(driver),
    }


def verify_raylib_image_leak_detection(oracle, *, cwd, env):
    result = run([oracle, "--leak-image"], cwd=cwd, env=env, capture=True, check=False)
    report = result.stderr
    if (result.returncode != 23 or "LeakSanitizer: detected memory leaks" not in report
            or "Direct leak of 1156 byte(s) in 1 object(s)" not in report
            or "in GenImageColor" not in report
            or "SUMMARY: LeakSanitizer: 1156 byte(s) leaked in 1 allocation(s)." not in report):
        raise ValueError(f"LeakSanitizer did not detect the expected native raylib image leak:\n{report}")
    print("PASS raylib: strict leak check detected the deliberately unfreed native image pixels", flush=True)


def run_raylib_softpipe(argv, *, cwd, env, contexts):
    result = run(argv, cwd=cwd, env=env, capture=True, check=False)
    # Keep both the renderer evidence and any complete upstream LSan report
    # in the CI log, even if the native C control fails before the wrapper.
    print(result.stdout, end="", flush=True)
    print(result.stderr, end="", file=sys.stderr, flush=True)
    if result.returncode:
        raise ValueError(f"{Path(argv[0]).name} failed with status {result.returncode}")
    renderers = []
    for line in result.stdout.splitlines():
        if line.startswith("INFO:") and line[5:].lstrip().startswith("> Renderer:"):
            renderers.append(line.split("Renderer:", 1)[1].strip())
    if renderers != ["softpipe"] * contexts:
        raise ValueError(f"{Path(argv[0]).name} expected {contexts} softpipe contexts, got {renderers!r}")
    retained = result.stderr.splitlines().count("Mesa software driver retained after window initialization")
    if retained != contexts:
        raise ValueError(f"{Path(argv[0]).name} expected {contexts} post-init Mesa retentions, got {retained}")


def run_raylib_display_checks(checks):
    failures = []
    for label, check in checks:
        try:
            print(f"Raylib display check: {label}", flush=True)
            check()
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            print(f"Raylib display check failed ({label}): {error}", file=sys.stderr, flush=True)
            failures.append(label)
    if failures:
        raise ValueError("raylib display checks failed: " + ", ".join(failures))


def destructor_provider(cc, cflags, tag, library, include, work):
    output = work / (tag.lower() + ".so")
    # Keep counters alive until process exit, even when the example drops
    # every native session before opening a fresh one.
    run([cc, "-std=c17", "-shared", "-fPIC", "-I", include, *cflags,
         f"-DAUDIT_{tag}", ROOT / "tests/stage3_bindings/destructors.c",
         "-Wl,-z,nodelete", "-Wl,--no-as-needed", library,
         f"-Wl,-rpath,{library.parent}", "-ldl", "-o", output], cwd=work)
    return output

def verify_runtime(name, include, library, link_lib, cc, msvc, args, carrot, work, env, flags):
    process_env = runtime_env(env, library, name)
    if name != "raylib":
        version_probe = work / ("runtime-version" + EXE)
        if not version_probe.exists():
            run([carrot, "build", "--offline", "-j1", *flags,
                 ROOT / "tests/stage3_bindings/runtime_version.ct", "-o", version_probe],
                cwd=work, env=process_env)
        run([version_probe, name, library], cwd=work, env=process_env)
    else:
        print("NOTE raylib does not expose a runtime version query; use the library that matches the pinned 5.5 SDK.")

    package = ROOT / "packages" / name
    profile = ["--release"] if args.release else []

    def fixture(example, *fixture_args, audit=None, expected_output=None, run_env=None, softpipe_contexts=None):
        provider = library
        if args.audit_destructors and audit is not None:
            provider = destructor_provider(cc, args.cflag, audit, library, include, work)
        elif softpipe_contexts is not None:
            provider = destructor_provider(cc, args.cflag, "RAYLIB_MESA", library, include, work)
        binary = work / (name + "-" + example + EXE)
        run([carrot, "build", "--offline", "-j1", *profile, *flags,
             package / "examples" / (example + ".ct"), "-o", binary], cwd=work, env=process_env)
        argv = [binary, provider, *fixture_args]
        child_env = process_env if run_env is None else run_env
        if softpipe_contexts is not None:
            run_raylib_softpipe(argv, cwd=work, env=child_env, contexts=softpipe_contexts)
            return
        result = run(argv, cwd=work, env=child_env, capture=expected_output is not None)
        if expected_output is not None:
            print(result.stdout, end="")
            if result.stderr:
                print(result.stderr, end="", file=sys.stderr)
            if result.stdout != expected_output:
                raise ValueError(
                    f"{name} {example} stdout {result.stdout!r} differs from native C {expected_output!r}"
                )

    def reference(test, *test_args):
        binary = work / (name + "-" + test + EXE)
        c_link(cc, msvc, args.cflag, package / "tests" / (test + ".c"), include, link_lib, binary, work)
        return run([binary, *test_args], cwd=work, env=process_env, capture=True).stdout

    if name == "raylib":
        output = work / "raylib-reference.png"
        crop = work / "raylib-crop-reference.png"
        reference("write_reference", output, crop)
        for actual, expected in ((output, "fixture.png"), (crop, "crop.png")):
            if actual.read_bytes() != (package / "tests" / expected).read_bytes():
                raise ValueError(f"the upstream raylib {expected} differs from the committed fixture")
        fixture("headless", output, crop, audit="RAYLIB_HEADLESS")
        if args.raylib_display:
            checks = []
            display_env = process_env
            strict = args.raylib_mesa_dri is not None
            if strict:
                display_env = raylib_mesa_env(cc, args.cflag, args.raylib_mesa_dri, work, process_env)

                def c_display_check():
                    # Independently linked upstream C; no Carrot or destructor
                    # interposer. The control explicitly retains loaded Mesa.
                    sanitizer_cc = executable(env.get("CARROT_CC", "clang"))
                    oracle = work / "raylib-window-reference"
                    c_link(sanitizer_cc, False, [*args.cflag, "-g", "-fsanitize=leak"],
                           package / "tests/window_reference.c", include, link_lib, oracle, work)
                    run_raylib_display_checks([
                        ("intentional native image leak", lambda: verify_raylib_image_leak_detection(
                            oracle, cwd=work, env=display_env)),
                        ("independent C windows", lambda: run_raylib_softpipe(
                            [oracle], cwd=work, env=display_env, contexts=2)),
                    ])

                checks += [
                    ("intentional Carrot allocation leak", lambda: verify_leak_detection(work, display_env)),
                    ("native C control", c_display_check),
                ]
            checks += [
                ("Carrot hidden windows", lambda: fixture(
                    "hidden", audit="RAYLIB_WINDOW", run_env=display_env, softpipe_contexts=2 if strict else None)),
                ("Carrot 3D scene", lambda: fixture(
                    "scene", package / "tests/triangle.obj", run_env=display_env,
                    softpipe_contexts=1 if strict else None)),
            ]
            run_raylib_display_checks(checks)
        else:
            print("NOT RUN raylib window/texture ownership: supply --raylib-display on an authorized display.")
    elif name == "sdl3":
        fixture("dummy", audit="SDL3")
    elif name == "box2d":
        for example, oracle in (
            ("falling_box", "reference"), ("joints", "joints_reference"),
            ("contact_hits", "contact_hits_reference"), ("shapes", "shapes_reference"),
        ):
            output = work / (example + ".txt")
            output.write_text(reference(oracle), encoding="utf-8")
            fixture(example, output)
        fixture("sensors")
    else:
        fixture("null_platform", audit="GLFW", expected_output=reference("null_reference"))
    scope = "headless native fixtures only" if name == "raylib" and not args.raylib_display else "native fixtures"
    print(f"PASS {name}: {scope} ({args.sanitize or 'no sanitizer'})", flush=True)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", action="append", required=True, metavar="NAME=INCLUDE",
                        help="absolute or relative include root; repeat for each binding tested")
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    parser.add_argument("--cc", default=os.environ.get("CC", "cl" if os.name == "nt" else "cc"))
    parser.add_argument("--cc-style", choices=("auto", "gnu", "msvc"), default="auto")
    parser.add_argument("--cflag", action="append", default=[], metavar="FLAG",
                        help="repeat to pass an argument to the C compiler; use --cflag=-arg for leading dashes")
    parser.add_argument("--expect-platform", choices=NATIVE_TRIPLES,
                        help="fail unless this is the requested native OS")
    parser.add_argument("--expect-arch", choices=ARCH_GUARD,
                        help="require this native architecture instead of taking it from Python")
    parser.add_argument("--release", action="store_true", help="run the Carrot tests in release mode")
    parser.add_argument("--library", action="append", default=[], metavar="NAME=SHARED",
                        help="also run conformance with this exact trusted native library; repeat as needed")
    parser.add_argument("--link-lib", action="append", default=[], metavar="NAME=IMPORT_LIB",
                        help="native import library for C fixtures; required with a Windows DLL for raylib, GLFW or Box2D")
    parser.add_argument("--raylib-display", action="store_true",
                        help="also run hidden raylib window/texture checks on your preconfigured display")
    parser.add_argument("--raylib-mesa-dri", type=Path, metavar="SWRAST_DRI_SO",
                        help="pin the given Mesa DRI module and require softpipe for Linux raylib display leak checks")
    parser.add_argument("--audit-destructors", action="store_true",
                        help="count actual native releases on Linux; Box2D checks its own allocation counter")
    parser.add_argument("--require-runtime", action="store_true",
                        help="fail if any selected SDK lacks its runtime library")
    parser.add_argument("--sanitize", choices=("leak", "address", "address-no-leaks"),
                        help="run Linux conformance with explicit LeakSanitizer or AddressSanitizer")
    args = parser.parse_args()
    system = platform.system()
    host_arch = platform.machine().lower()
    arch = args.expect_arch or {"amd64": "x86_64", "arm64": "aarch64"}.get(host_arch, host_arch)
    if args.expect_platform and system != args.expect_platform:
        parser.error(f"host OS is {system}; expected {args.expect_platform}")
    if system not in NATIVE_TRIPLES or arch not in ARCH_GUARD:
        parser.error(f"unsupported native OS or architecture: {system} {arch}")
    try:
        if system == "Darwin":
            assert_native_darwin()
        elif system == "Windows":
            assert_native_windows(arch)
        includes = named_paths(args.sdk, directory=True)
        libraries = named_paths(args.library, directory=False)
        import_libs = named_paths(args.link_lib, directory=False)
        if libraries.keys() - includes.keys() or import_libs.keys() - libraries.keys():
            raise ValueError("each --library needs the matching --sdk; each --link-lib needs --library")
        missing_libraries = includes.keys() - libraries.keys()
        if args.require_runtime and missing_libraries:
            raise ValueError("missing required runtime(s): " + ", ".join(sorted(missing_libraries)))
        if args.raylib_display and "raylib" not in libraries:
            raise ValueError("--raylib-display needs --library raylib=SHARED")
        if args.raylib_mesa_dri is not None:
            if system != "Linux" or not args.raylib_display or args.sanitize != "leak":
                raise ValueError("--raylib-mesa-dri requires Linux, --raylib-display, and --sanitize leak")
            # Mesa may ship swrast_dri.so as a symlink to a shared driver.
            # Keep its basename and directory so GLX selects the same module.
            args.raylib_mesa_dri = args.raylib_mesa_dri.expanduser().absolute()
            if args.raylib_mesa_dri.name != "swrast_dri.so" or not args.raylib_mesa_dri.is_file():
                raise ValueError("--raylib-mesa-dri must point to an existing swrast_dri.so")
        if args.audit_destructors and (system != "Linux" or not libraries):
            raise ValueError("--audit-destructors requires Linux and at least one --library NAME=SHARED")
        if args.sanitize and (system != "Linux" or not libraries):
            raise ValueError("--sanitize requires Linux and at least one --library NAME=SHARED")
        if os.name == "nt" and (libraries.keys() - {"sdl3"} - import_libs.keys()):
            raise ValueError("provide --link-lib NAME=IMPORT_LIB for each raylib, Box2D or GLFW DLL")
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
        flags, env = sanitizer_settings(args.sanitize, env)
        if args.sanitize in ("leak", "address"):
            run([carrot, "build", "--offline", "-j1", *flags, ROOT / "tests/sanitize/leak.ct",
                 "-o", work / ("leak-sentinel" + EXE)], cwd=work, env=env)
            verify_leak_detection(work, env)
        for name, include in includes.items():
            verify_sdk(name, include, arch, system, cc, msvc, args.cflag, work)
            run([carrot, "test", "--offline", ROOT / "packages" / name, "--lib", "-j1",
                 *(["--release"] if args.release else [])], cwd=work, env=env)
            print(f"PASS {name}: pinned native C headers and Carrot ABI checks on {expected}", flush=True)
            if name in libraries:
                library = libraries[name]
                verify_runtime(name, include, library, import_libs.get(name, library),
                               cc, msvc, args, carrot, work, env, flags)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        if isinstance(error, subprocess.CalledProcessError) and error.stderr:
            print(error.stderr.rstrip(), file=sys.stderr)
        print(f"binding verification failed: {error}", file=sys.stderr)
        sys.exit(1)
