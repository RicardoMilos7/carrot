#!/usr/bin/env python3
"""Time the Carrot/Axum build and run the same loopback HTTP smoke as the other hosts."""
import argparse
import os
from pathlib import Path
import shutil
import tempfile

from check import HERE, command, smoke


def build(work, carrot):
    source = work / "axum"
    marker = work / ".carrot-social-axum"
    if not marker.is_file():
        if any(work.iterdir()):
            raise RuntimeError("Use an empty work directory; this command owns its generated files.")
        marker.touch()
    shutil.copytree(HERE / "axum", source, dirs_exist_ok=True,
                    ignore=shutil.ignore_patterns("target"))
    exe = work / ("axum-feed.exe" if os.name == "nt" else "axum-feed")
    command([carrot, "fetch", "."], source, "Carrot registry metadata and crates download")
    command([carrot, "build", ".", "--locked", "-o", exe], source,
            "Carrot build with Cargo documentation, shim compilation, and final native link")
    smoke([exe], source, "Axum / Carrot")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    parser.add_argument("--work-dir", type=Path, help="Reuse a separate build directory for repeat timings.")
    args = parser.parse_args()
    carrot = shutil.which(args.carrot)
    if carrot is None:
        parser.error("could not find the Carrot compiler")
    carrot = os.path.abspath(carrot)
    if args.work_dir:
        args.work_dir.mkdir(parents=True, exist_ok=True)
        build(args.work_dir.resolve(), carrot)
    else:
        with tempfile.TemporaryDirectory(prefix="carrot-axum-") as directory:
            build(Path(directory).resolve(), carrot)


if __name__ == "__main__":
    main()
