#!/usr/bin/env python3
"""Build a real PyPI/FastAPI integration and exercise the shared HTTP contract."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

from check import HERE, REPO, command, smoke

PIN = "3.12.16"


def build(work, carrot, python, offline):
    marker = work / ".carrot-social-fastapi"
    if not marker.is_file():
        if any(work.iterdir()):
            raise RuntimeError("Use an empty work directory; this command owns its generated files.")
        marker.touch()
    app = work / "fastapi"
    fixture = work / "carrot"
    shutil.copytree(HERE / "fastapi", app, dirs_exist_ok=True, ignore=shutil.ignore_patterns("target"))
    shutil.copytree(HERE / "carrot", fixture, dirs_exist_ok=True, ignore=shutil.ignore_patterns("target"))
    copied_runtime = work / "carrot_exports.py"
    shutil.copyfile(REPO / "packages/python/runtime/carrot_exports.py", copied_runtime)
    artifact_suffix = ".exe" if os.name == "nt" else ""
    runner = work / ("carrot-exports" + artifact_suffix)
    probe = work / ("fastapi-probe" + artifact_suffix)
    generated = fixture / "src/generated"
    if generated.is_symlink() or not generated.parent.resolve().is_relative_to(work):
        raise RuntimeError("Refusing to overwrite an external or symlinked generated directory.")
    if generated.is_dir():
        shutil.rmtree(generated)

    command([carrot, "interop", "--lang", "python", "--module", "api", "--source", "src/api.ct",
             "--out", "src/generated"], fixture, "Carrot export generation")
    command([carrot, "build", ".", "--offline", "--bin", "exports", "-o", runner],
            fixture, "Carrot export runner build")
    command([carrot, "fetch", ".", *(["--offline", "--locked"] if offline else [])],
            app, "PyPI wheel resolution and isolation")
    command([carrot, "build", ".", "--locked", "--offline", "-o", probe],
            app, "Carrot build with isolated Python imports")

    started = time.perf_counter()
    code = subprocess.check_output([probe], text=True, cwd=app, timeout=30,
                                   env=dict(os.environ, CARROT_PYTHON=python))
    wheels = [Path(line) for line in code.splitlines()]
    if len(wheels) != 2 or any(not p.is_dir() or not p.is_relative_to(app) for p in wheels):
        raise RuntimeError(f"Unexpected wheel roots from the Carrot probe: {wheels}")
    print(f"PASS Carrot → FastAPI with Unicode: {(time.perf_counter() - started):.3f}s", flush=True)
    smoke([python, "-I", "-B", "-S", app / "server.py", work, runner,
           fixture / "src/generated/bindings.json", *wheels], app, "FastAPI / Carrot")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    parser.add_argument("--python", default=os.environ.get("CARROT_PYTHON", "python3"))
    parser.add_argument("--offline", action="store_true", help="Repeat from the pinned work directory.")
    parser.add_argument("--work-dir", type=Path, help="Reuse a separate build directory for repeat timings.")
    args = parser.parse_args()
    carrot = shutil.which(args.carrot)
    python = shutil.which(args.python)
    if not carrot or not python:
        parser.error("could not find Carrot or CPython")
    carrot, python = map(os.path.abspath, (carrot, python))
    version = subprocess.check_output([python, "-I", "-B", "-S", "-c",
        "import sys; print(sys.implementation.name, '.'.join(map(str, sys.version_info[:3])))"],
        text=True, timeout=10).strip()
    if version != f"cpython {PIN}":
        parser.error(f"this example requires CPython {PIN}, got {version}")
    if args.offline and not args.work_dir:
        parser.error("--offline requires a prepared --work-dir")
    if args.work_dir:
        args.work_dir.mkdir(parents=True, exist_ok=True)
        build(args.work_dir.resolve(), carrot, python, args.offline)
    else:
        with tempfile.TemporaryDirectory(prefix="carrot-fastapi-") as directory:
            build(Path(directory).resolve(), carrot, python, False)


if __name__ == "__main__":
    main()
