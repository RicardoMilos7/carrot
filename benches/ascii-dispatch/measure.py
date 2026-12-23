#!/usr/bin/env python3
"""Measure the identical borrowed UTF-8 validator under two compiled Carrot executables (Linux)."""
import argparse
import csv
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile
import time

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", required=True, type=Path)
    parser.add_argument("--candidate", required=True, type=Path)
    parser.add_argument("--samples", type=int, default=9)
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    src = Path(__file__).with_name("scan.ct").resolve()
    with tempfile.TemporaryDirectory(prefix="carrot-ascii-bench-") as directory:
        root = Path(directory)
        for k, compiler in [("baseline", args.baseline), ("candidate", args.candidate)]:
            env = dict(os.environ, CARROT_CPU="generic", CARROT_HOME=str(root / (k + "-home")), CARROT_TARGET_DIR=str(root / (k + "-target")))
            subprocess.run([str(compiler.resolve()), "build", "--release", "--backend", "llvm", "--offline",
                            "-j1", "-o", str(root/k), str(src)], env=env, check=True)
        writer = csv.writer(sys.stdout)
        writer.writerow(["case","compiler","sample","wall_ms","cpu_ms"])
        for case, flags in [("ascii", []), ("mixed", ["mixed"])]:
            for i in range(args.samples + 1):
                for k in (["baseline", "candidate"] if i % 2 == 0 else ["candidate", "baseline"]):
                    u = resource.getrusage(resource.RUSAGE_CHILDREN)
                    start = time.monotonic_ns()
                    run = subprocess.run([str(root/k), *flags], capture_output=True, check=True)
                    wall = (time.monotonic_ns() - start) / 1e6
                    v = resource.getrusage(resource.RUSAGE_CHILDREN)
                    if run.stdout.strip() != b"100663296":
                        raise RuntimeError(f"{k}/{case}: incorrect checksum {run.stdout!r}")
                    if i:
                        writer.writerow([case,k,i,round(wall,4),round(1000*(v.ru_utime+v.ru_stime-u.ru_utime-u.ru_stime),4)])

if __name__ == "__main__":
    main()
