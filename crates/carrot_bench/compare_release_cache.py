#!/usr/bin/env python3
"""Measure the old and streamed release-cache comparisons on Linux."""

import argparse
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]

# The previous merge read both complete files as Lists before comparing.
OLD = """fn equal_library_files_br(from: str, into: str): bool {
    let lhs = fs.read(from)
    let rhs = fs.read(into)
    !lhs.is_err() && !rhs.is_err() && lhs.unwrap() == rhs.unwrap()
}
"""

MAIN = """fn main() {
    let args = env.args()
    assert(args.len() == 3)
    let started = Instant.now()
    assert(equal_library_files_br(args[1].as_str(), args[2].as_str()))
    let nanos = started.elapsed().as_nanos()
    println("{nanos}")
}
"""


def compare(executable, original, copy):
    with subprocess.Popen([executable, original, copy], stdout=subprocess.PIPE) as process:
        _, status, usage = os.wait4(process.pid, 0)
        process.returncode = os.waitstatus_to_exitcode(status)
        if process.returncode:
            raise RuntimeError(f"{executable.name} returned {process.returncode}")
        nanos = int(process.stdout.read())
    return nanos / 1e6, usage.ru_maxrss / 1024


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, required=True)
    parser.add_argument("--source", type=Path, default=ROOT / "tests/driver/src/build_release.ct")
    parser.add_argument("--temp-dir", type=Path)
    parser.add_argument("--samples", type=int, default=9)
    parser.add_argument("fixtures", type=Path, nargs="+")
    args = parser.parse_args()
    if sys.platform != "linux" or args.samples < 1:
        parser.error("Linux and at least one sample are required")
    source = args.source.read_text(encoding="utf-8")
    new = source[source.index("priv const LIBRARY_COMPARE_BLOCK_BR:"):source.index("// Seed the optimized pass")]
    with tempfile.TemporaryDirectory(prefix="release-cache-compare-", dir=args.temp_dir) as temporary:
        root = Path(temporary)
        programs = []
        for name, impl in (("whole", OLD), ("stream", new)):
            src, program = root / f"{name}.ct", root / name
            src.write_text("use std.env\nuse std.fs\nuse std.time.Instant\n\n" + impl + "\n" + MAIN, encoding="utf-8")
            subprocess.run(
                [str(args.carrot.resolve()), "build", "--release", "--offline", "--backend", "llvm", "-j1",
                 str(src), "-o", str(program)],
                check=True,
            )
            programs.append(program)
        print("fixture,size_mib,whole_ms,stream_ms,whole_peak_rss_mib,stream_peak_rss_mib")
        for fixture in args.fixtures:
            clone = root / "second.ctlib"
            shutil.copyfile(fixture, clone)
            for program in programs:
                compare(program, fixture, clone)
            samples = [[], []]
            for i in range(args.samples):
                for run in (i % 2, (i + 1) % 2):
                    samples[run].append(compare(programs[run], fixture, clone))
            stats = [[statistics.median(column) for column in zip(*runs)] for runs in samples]
            print(f"{fixture.name},{fixture.stat().st_size / (2 ** 20):.2f},{stats[0][0]:.2f},{stats[1][0]:.2f},"
                  f"{stats[0][1]:.2f},{stats[1][1]:.2f}", flush=True)


if __name__ == "__main__":
    main()
