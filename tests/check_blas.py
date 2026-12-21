#!/usr/bin/env python3
"""Exercise the committed BLAS oracles against a real provider, rejecting skips."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]


def library_path(value):
    path = Path(value)
    if not path.is_absolute() or not path.is_file():
        raise argparse.ArgumentTypeError("pass an existing, absolute path to a trusted LP64 library")
    return str(path)


def verify(config, environment, release):
    command = [config.carrot, "test", "--lib", "--offline", "--format", "json", "-j1"]
    if release:
        command.append("--release")
    command += ["packages/blas", "NumPy SciPy CBLAS oracle"]
    if not config.cblas_only:
        command += ["NumPy SciPy LAPACKE oracle"]
    mode = "release" if release else "debug"
    completed = subprocess.run(
        command, cwd=ROOT, env=environment, stdout=subprocess.PIPE,
        encoding="utf-8", errors="replace", timeout=300, check=False,
    )
    if completed.returncode:
        print(completed.stdout, file=sys.stderr, end="")
        raise RuntimeError(f"{mode}: Carrot exited with status {completed.returncode}")

    expected = {
        f"NumPy SciPy {provider} oracle {precision}"
        for provider in (["CBLAS"] if config.cblas_only else ["CBLAS", "LAPACKE"])
        for precision in ("f32", "f64")
    }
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
        raise RuntimeError(f"{mode}: did not record exactly {len(expected)} passing native oracle tests")
    print(f"{mode}: {len(expected)} native oracle tests passed, zero skipped")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default="carrot", help="Carrot executable (default: carrot on PATH)")
    parser.add_argument("--cblas", type=library_path, help="trusted LP64 CBLAS provider (default: Blas.open())")
    parser.add_argument("--lapacke", type=library_path, help="separate trusted LP64 LAPACKE provider")
    parser.add_argument("--cblas-only", action="store_true", help="verify CBLAS only, e.g. for Apple Accelerate")
    config = parser.parse_args()
    if config.lapacke and (not config.cblas or config.cblas_only):
        parser.error("--lapacke needs --cblas and cannot be selected with --cblas-only")

    environment = os.environ.copy()
    environment.pop("CARROT_TEST_BLAS_CBLAS", None)
    environment.pop("CARROT_TEST_BLAS_LAPACKE", None)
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
