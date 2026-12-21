#!/usr/bin/env python3
"""Exercise committed BLAS oracles and window contracts against a real provider."""

import argparse
import ctypes
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]

# Keep exact outcome names: a native job must not pass if a focused fixture
# was skipped, renamed, undiscovered, or substituted by a different test.
CBLAS = {
    "NumPy SciPy CBLAS oracle f32",
    "NumPy SciPy CBLAS oracle f64",
    "native BLAS IAMAX obeys the selected provider ABI and first-index ties",
    "native CBLAS agrees with portable math vector and matrix arithmetic",
    "native GEMM writes only borrowed row-major or column-major cells",
    "GEMM rejects mixed orders and incompatible shapes before touching a window",
    "shape panic policy reports effective GEMM dimensions before FFI",
    "shape panic policy uses the checked LAPACK square precondition",
    "shape panic policy also validates single-precision vectors",
    "default shape error keeps the mismatched dimensions and does not write output",
    "native level 2 and 3 operations preserve neighboring elements of borrowed windows",
    "native GEMM writes into a fixed stack array window without moving it",
}
LAPACK = {
    "native BLAS reports the complete LAPACK provider without running a calculation",
    "NumPy SciPy LAPACK oracle f32",
    "NumPy SciPy LAPACK oracle f64",
    "native LAPACK thin SVD reconstructs tall and wide matrices",
    "native LAPACK factorizations leave borrowed padding and exterior intact",
    "native LAPACK eigenvalue routines cover symmetric and conjugate pairs",
    "native LAPACK dense and least-squares solves honor borrowed offsets",
    "native LAPACK least squares and transposed minimum norm have known solutions",
    "native LAPACK QR returns checked Householder storage",
    "borrowed LAPACK inverse and determinant distinguish empty invalid and singular inputs",
    "borrowed LAPACK inverse and determinant match both precisions and orders",
    "native borrowed Cholesky solves preserve factors and offset buffers",
    "native LAPACK agrees with portable math solves inverse and determinant",
    "native LAPACK inverse and determinant handle pivots and singular inputs",
    "native LAPACK f32 LU with column padding and Cholesky reuse",
    "native LAPACK pivoted LU solves both orientations and preserves padding",
    "native LAPACK Cholesky and pivoted solve preserve padded f32 windows",
    "native LAPACK Cholesky and pivoted solve preserve padded f64 windows",
    "shape panic policy still returns LAPACK numerical errors",
}
OPENBLAS = "pinned native OpenBLAS round trips the actual provider thread setting"


def library_path(value):
    path = Path(value)
    if not path.is_absolute() or not path.is_file():
        raise argparse.ArgumentTypeError("pass an existing, absolute path to a trusted LP64 library")
    return str(path)


def verify(config, environment, release):
    command = [config.carrot, "test", "--lib", "--offline", "--format", "json", "-j1"]
    if release:
        command.append("--release")
    expected = set(CBLAS)
    if not config.cblas_only:
        expected |= LAPACK
    if config.provider == "openblas" or (config.provider == "linked" and sys.platform in {"darwin", "win32"}):
        expected.add(OPENBLAS)
    if config.feature_default:
        command += ["--features", config.provider]
    if config.provider == "linked-accelerate":
        command += ["--features", "linked_accelerate", "--link-lib", config.accelerate_bridge]
    if config.provider == "linked":
        command += ["--features", "linked_lp64"]
        if sys.platform == "win32":
            command += ["--link-lib", config.import_lib]
        else:
            command += ["--link-lib", config.cblas, "--link-lib", config.lapacke]
    command += ["packages/blas", *sorted(expected)]
    mode = "release" if release else "debug"
    completed = subprocess.run(
        command, cwd=ROOT, env=environment, stdout=subprocess.PIPE,
        encoding="utf-8", errors="replace", timeout=300, check=False,
    )
    if completed.returncode:
        print(completed.stdout, file=sys.stderr, end="")
        raise RuntimeError(f"{mode}: Carrot exited with status {completed.returncode}")

    outcomes = {}
    for line in completed.stdout.splitlines():
        event = json.loads(line)
        if event.get("event") in {"test_passed", "test_failed", "test_skipped", "test_ignored"}:
            name = event["name"]
            if name in outcomes:
                raise RuntimeError(f"{mode}: duplicate outcome for {name}")
            outcomes[name] = event

    bad = [name for name in sorted(expected) if outcomes.get(name, {}).get("event") != "test_passed"]
    if bad or set(outcomes) - expected:
        for name in bad:
            event = outcomes.get(name, {})
            print(f"{mode}: {name}: {event.get('reason') or event.get('event') or 'not run'}", file=sys.stderr)
        extra = sorted(set(outcomes) - expected)
        if extra:
            print(f"{mode}: unexpected tests: {extra}", file=sys.stderr)
        raise RuntimeError(f"{mode}: did not record exactly {len(expected)} passing native fixture tests")
    print(f"{mode}: {config.provider}: {len(expected)} native fixture tests passed, zero skipped")


def prepend_path(environment, key, *directories):
    parts = [str(directory) for directory in directories]
    if environment.get(key):
        parts.append(environment[key])
    return environment | {key: os.pathsep.join(parts)}


def verify_link_manifest(config, environment, release):
    # The consumer supplies no --link-lib arguments. Conventional linker
    # search paths resolve the names in its dependency's [target.*.link].
    with tempfile.TemporaryDirectory(prefix="carrot-linked-blas-") as directory:
        root = Path(directory)
        environment = environment | {"CARROT_TARGET_DIR": str(root / "target")}
        exe_suffix = ""
        linked_path = ["packages/blas/linked/examples/smoke"]
        linked_output = "linked LP64 BLAS: CBLAS and LAPACKE\n"
        if config.provider == "linked-accelerate":
            (root / "libcarrot_accelerate.dylib").symlink_to(config.accelerate_bridge)
            environment = prepend_path(environment, "LIBRARY_PATH", root)
            providers = {macho_install_name(config.accelerate_bridge)}
            linked_path = ["packages/blas/accelerate_linked/examples/smoke"]
            linked_output = "linked Accelerate: CBLAS and LAPACK\n"
        elif sys.platform == "win32":
            environment = prepend_path(environment, "LIB", Path(config.import_lib).parent)
            providers = {Path(config.cblas).name.lower()}
            exe_suffix = ".exe"
        elif sys.platform == "darwin":
            (root / "libopenblas.dylib").symlink_to(config.cblas)
            (root / "liblapacke.dylib").symlink_to(config.lapacke)
            environment = prepend_path(environment, "LIBRARY_PATH", root)
            providers = {macho_install_name(path) for path in (config.cblas, config.lapacke)}
        else:
            (root / "libblas.so").symlink_to(config.cblas)
            (root / "liblapacke.so").symlink_to(config.lapacke)
            environment = prepend_path(environment, "LIBRARY_PATH", root)
            providers = set()
            for path in (config.cblas, config.lapacke):
                names = elf_dynamic_values(path, "SONAME")
                if len(names) != 1:
                    raise RuntimeError(f"linked fixture library lacks a unique ELF SONAME: {path}")
                providers.update(names)

        flags = ["--release"] if release else []
        linked = root / f"linked{exe_suffix}"
        dynamic = root / f"dynamic{exe_suffix}"
        for executable, example, output in (
            (linked, linked_path, linked_output),
            (dynamic, ["--example", "smoke", "packages/blas"], "CBLAS: 5 8 9 12\n"),
        ):
            subprocess.run(
                [config.carrot, "build", "--offline", "-j1", *flags, "-o", str(executable), *example],
                cwd=ROOT, env=environment, timeout=300, check=True,
            )
            needed = native_dependencies(executable, environment)
            if executable == linked and not providers <= needed:
                raise RuntimeError(f"manifest-only [link] consumer lacks imports: {sorted(providers - needed)}")
            if executable == dynamic and providers & needed:
                raise RuntimeError(f"ordinary BLAS consumer linked native providers: {sorted(providers & needed)}")
            if sys.platform == "win32":
                if executable == dynamic:
                    # Its normal dynamic lookup intentionally searches System32
                    # only. The explicit-path numerical gate covers Windows.
                    continue
                # Force the standalone process to use the exact audited DLL.
                shutil.copyfile(config.cblas, root / Path(config.cblas).name)
            text = subprocess.check_output([executable], cwd=ROOT, env=environment, text=True, timeout=60)
            if text != output:
                raise RuntimeError(f"standalone {executable.name} consumer did not run the expected provider checks")
    print(f"{'release' if release else 'debug'}: linked consumer ran; native imports matched on both consumers")


def verify_accelerate_bridge(path, environment):
    # The acceptance builds run in isolated temporary directories. Make the
    # bridge's development install name absolute so dyld needs no preloaded
    # library, fallback loader variables, or side effects outside this test.
    install_name = Path(macho_install_name(path))
    if not install_name.is_absolute() or not install_name.exists() or not install_name.samefile(path):
        raise RuntimeError("linked Accelerate test bridge needs its own absolute Mach-O install name")
    dependencies = native_dependencies(path, environment) - {str(install_name)}
    if not any(item.startswith("/System/Library/Frameworks/Accelerate.framework/") for item in dependencies):
        raise RuntimeError("SDK bridge did not link the system Accelerate framework")
    if any("openblas" in item.lower() or "lapacke" in item.lower() for item in dependencies):
        raise RuntimeError("SDK bridge also linked a non-Accelerate BLAS provider")

    report = subprocess.check_output(
        ["nm", "-u", path], env=environment, text=True, timeout=30,
    )
    undefined = {line.split()[-1] for line in report.splitlines() if line.strip()}
    source = (ROOT / "packages/blas/accelerate_linked/native/accelerate_bridge.c").read_text(encoding="utf-8")
    lapack = set(re.findall(r"^\s*LAPACK\(([sd][a-z]+)\),$", source, re.M))
    expected = {f"_{name}$NEWLAPACK" for name in lapack}
    if len(expected) != 22 or not expected <= undefined:
        raise RuntimeError(f"SDK bridge missed required native LAPACK symbols: {sorted(expected - undefined)}")
    for iamax in ("_cblas_isamax", "_cblas_idamax"):
        if not {iamax, f"{iamax}$NEWLAPACK"} & undefined:
            raise RuntimeError(f"SDK bridge lacks a native IAMAX import: {iamax}")
    if {"_dlopen", "_dlsym"} & undefined or any("$ILP64" in name for name in undefined):
        raise RuntimeError("SDK bridge contains a dynamic-loader or ILP64 reference")

    bridge = ctypes.CDLL(path)
    abi = bridge.carrot_accelerate_bridge_abi
    abi.argtypes = []
    abi.restype = ctypes.c_uint32
    lookup = bridge.carrot_accelerate_bridge_symbol
    lookup.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
    lookup.restype = ctypes.c_void_p
    if abi() != 1:
        raise RuntimeError("SDK bridge did not report ABI 1")
    cblas = set(re.findall(r"^\s*CBLAS\((cblas_[a-z0-9]+)\),$", source, re.M))
    known = cblas | {name + "$NEWLAPACK" for name in lapack}
    if len(cblas) != 24 or any(not lookup(name.encode("ascii"), len(name)) for name in sorted(known)):
        raise RuntimeError("SDK bridge missed required address-table entries")
    if (lookup(None, 1)
            or any(lookup(name, len(name)) for name in (b"", b"cblas_ddo", b"cblas_ddot\0", b"cblas_ddot_extra", b"dgesv", b"x" * 33))):
        raise RuntimeError("SDK bridge incorrectly accepted an unknown or invalid key")


def macho_install_name(path):
    table = subprocess.check_output(["otool", "-D", path], text=True, timeout=30)
    names = [line.strip() for line in table.splitlines()[1:] if line.strip()]
    if len(names) != 1:
        raise RuntimeError(f"linked fixture library lacks a unique Mach-O install name: {path}")
    return names[0]


def native_dependencies(path, environment):
    if sys.platform == "win32":
        report = subprocess.check_output(
            ["dumpbin", "/nologo", "/dependents", path], env=environment,
            encoding="utf-8", errors="replace", timeout=30,
        )
        return {name.lower() for name in re.findall(r"^\s*([^ \t\r\n]+\.dll)\s*$", report, re.I | re.M)}
    if sys.platform == "darwin":
        report = subprocess.check_output(["otool", "-L", path], text=True, timeout=30)
        return {
            line.strip().split(" (compatibility version ", 1)[0]
            for line in report.splitlines()[1:]
            if " (compatibility version " in line
        }
    return set(elf_dynamic_values(path, "NEEDED"))


def elf_dynamic_values(path, tag):
    table = subprocess.check_output(
        ["readelf", "--wide", "--dynamic", path], env=os.environ | {"LC_ALL": "C"},
        text=True, timeout=30,
    )
    return re.findall(rf"\({tag}\)[^\n]*\[([^\[\]\n]+)\]", table)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default="carrot", help="Carrot executable (default: carrot on PATH)")
    parser.add_argument("--cblas", type=library_path, help="trusted LP64 CBLAS provider")
    parser.add_argument("--lapacke", type=library_path, help="separate trusted LP64 LAPACKE provider")
    parser.add_argument("--import-lib", type=library_path,
                        help="MSVC import library for the verified OpenBLAS DLL, in Windows linked mode")
    parser.add_argument("--accelerate-bridge", type=library_path,
                        help="trusted macOS SDK bridge, required for --provider linked-accelerate")
    parser.add_argument("--provider", choices=("auto", "openblas", "accelerate", "system", "linked", "linked-accelerate"), default="auto",
                        help="require the selected native CBLAS provider")
    parser.add_argument("--cblas-only", action="store_true", help="omit the selected provider's LAPACK checks")
    parser.add_argument("--feature-default", action="store_true",
                        help="verify Blas.open with only the package's named native provider feature enabled")
    config = parser.parse_args()
    if config.lapacke and (not config.cblas or config.cblas_only):
        parser.error("--lapacke needs --cblas and cannot be selected with --cblas-only")
    if config.provider == "accelerate" and config.cblas:
        parser.error("--provider accelerate must use the native system framework")
    if config.provider == "system" and config.cblas:
        parser.error("--provider system cannot be combined with --cblas")
    if config.feature_default and (config.cblas or config.provider not in {"openblas", "accelerate"}):
        parser.error("--feature-default requires --provider openblas or accelerate without explicit library paths")
    if config.accelerate_bridge and config.provider != "linked-accelerate":
        parser.error("--accelerate-bridge is only for the linked-accelerate provider")
    if config.provider == "linked-accelerate" and (
        sys.platform != "darwin" or not config.accelerate_bridge or config.cblas or config.cblas_only
    ):
        parser.error("linked-accelerate requires macOS and only an explicit trusted --accelerate-bridge")
    if config.import_lib and (sys.platform != "win32" or config.provider != "linked"):
        parser.error("--import-lib is only used by the Windows linked provider")
    if config.provider == "linked":
        if not config.cblas or config.cblas_only:
            parser.error("--provider linked requires an explicit full LP64 --cblas provider")
        if sys.platform == "win32":
            if config.lapacke or not config.import_lib:
                parser.error("Windows linked mode requires --cblas DLL and matching --import-lib with LAPACKE")
            if (Path(config.cblas).name.lower() != "libopenblas.dll"
                    or Path(config.import_lib).name.lower() != "libopenblas.lib"):
                parser.error("Windows linked mode requires libopenblas.dll and libopenblas.lib")
        elif sys.platform not in {"linux", "darwin"} or not config.lapacke:
            parser.error("Linux/macOS linked mode requires both --cblas and --lapacke")

    environment = os.environ.copy()
    for setting in ("PROVIDER", "CBLAS", "LAPACKE", "FEATURE_DEFAULT"):
        environment.pop(f"CARROT_TEST_BLAS_{setting}", None)
    environment["CARROT_TEST_BLAS_PROVIDER"] = config.provider
    if config.feature_default:
        environment["CARROT_TEST_BLAS_FEATURE_DEFAULT"] = "1"
    if config.provider == "linked":
        if sys.platform == "win32":
            environment = prepend_path(environment, "PATH", Path(config.cblas).parent)
        elif sys.platform == "linux":
            environment = prepend_path(
                environment, "LD_LIBRARY_PATH", Path(config.cblas).parent, Path(config.lapacke).parent,
            )
    elif config.cblas:
        environment["CARROT_TEST_BLAS_CBLAS"] = config.cblas
    if config.lapacke and config.provider != "linked":
        environment["CARROT_TEST_BLAS_LAPACKE"] = config.lapacke
    environment.setdefault("OPENBLAS_NUM_THREADS", "1")
    try:
        if config.provider == "linked-accelerate":
            verify_accelerate_bridge(config.accelerate_bridge, environment)
        verify(config, environment, False)
        verify(config, environment, True)
        if config.provider in {"linked", "linked-accelerate"}:
            verify_link_manifest(config, environment, False)
            verify_link_manifest(config, environment, True)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"check_blas: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
