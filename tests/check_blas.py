#!/usr/bin/env python3
"""Exercise committed BLAS oracles and window contracts against a real provider."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys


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
    "native level 2 and 3 operations preserve neighboring elements of borrowed windows",
    "native GEMM writes into a fixed stack array window without moving it",
}
LAPACKE = {
    "NumPy SciPy LAPACKE oracle f32",
    "NumPy SciPy LAPACKE oracle f64",
    "native LAPACKE agrees with portable math solves inverse and determinant",
    "native LAPACKE pivoted LU solves both orientations and preserves padding",
    "native LAPACKE f32 LU with column padding and Cholesky reuse",
    "native LAPACKE QR returns checked Householder storage",
    "native LAPACKE inverse and determinant handle pivots and singular inputs",
    "native LAPACKE least squares and transposed minimum norm have known solutions",
    "native LAPACKE eigenvalue routines cover symmetric and conjugate pairs",
    "native LAPACKE thin SVD reconstructs tall and wide matrices",
    "native borrowed Cholesky solves preserve factors and offset buffers",
    "native LAPACKE dense and least-squares solves honor borrowed offsets",
    "native LAPACKE factorizations leave borrowed padding and exterior intact",
    "borrowed LAPACKE inverse and determinant match both precisions and orders",
    "borrowed LAPACKE inverse and determinant distinguish empty invalid and singular inputs",
}
SHARED_LAPACK = {
    "native LAPACK Cholesky and pivoted solve preserve padded f32 windows",
    "native LAPACK Cholesky and pivoted solve preserve padded f64 windows",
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
        expected |= SHARED_LAPACK
        if config.provider != "accelerate":
            expected |= LAPACKE
    if config.provider == "openblas":
        expected.add(OPENBLAS)
    if config.feature_default:
        command += ["--features", config.provider]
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default="carrot", help="Carrot executable (default: carrot on PATH)")
    parser.add_argument("--cblas", type=library_path, help="trusted LP64 CBLAS provider")
    parser.add_argument("--lapacke", type=library_path, help="separate trusted LP64 LAPACKE provider")
    parser.add_argument("--provider", choices=("auto", "openblas", "accelerate", "system"), default="auto",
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

    environment = os.environ.copy()
    for setting in ("PROVIDER", "CBLAS", "LAPACKE", "FEATURE_DEFAULT"):
        environment.pop(f"CARROT_TEST_BLAS_{setting}", None)
    environment["CARROT_TEST_BLAS_PROVIDER"] = config.provider
    if config.feature_default:
        environment["CARROT_TEST_BLAS_FEATURE_DEFAULT"] = "1"
    if config.cblas:
        environment["CARROT_TEST_BLAS_CBLAS"] = config.cblas
    if config.lapacke:
        environment["CARROT_TEST_BLAS_LAPACKE"] = config.lapacke
    environment.setdefault("OPENBLAS_NUM_THREADS", "1")
    try:
        verify(config, environment, False)
        verify(config, environment, True)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"check_blas: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
