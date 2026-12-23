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
    parser.add_argument("--matrix", action="store_true", help="also measure dense non-ASCII, alternating, and mostly ASCII UTF-8")
    parser.add_argument("--fixture", choices=["utf8", "json"], default="utf8")
    parser.add_argument("--baseline-packages", type=Path)
    parser.add_argument("--candidate-packages", type=Path)
    parser.add_argument("--samples", type=int, default=9)
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    json = args.fixture == "json"
    if json and (not args.baseline_packages or not args.candidate_packages):
        parser.error("--fixture json requires both --baseline-packages and --candidate-packages")
    packages = {"baseline": args.baseline_packages, "candidate": args.candidate_packages}
    src = Path(__file__).with_name("json-scan.ct" if json else "scan.ct").resolve()
    cases = ([("plain", [], b"50331648"), ("short", ["short"], b"196752"),
              ("escaped", ["escaped"], b"786432")] if json else
             [("ascii", [], b"100663296"), ("mixed", ["mixed"], b"100663296")])
    if args.matrix and not json:
        cases.extend((name, [name], b"100663296") for name in ["unicode", "alternating", "mostly-ascii"])
    with tempfile.TemporaryDirectory(prefix="carrot-ascii-bench-") as directory:
        root = Path(directory)
        for k, compiler in [("baseline", args.baseline), ("candidate", args.candidate)]:
            env = dict(os.environ, CARROT_CPU="generic", CARROT_HOME=str(root / (k + "-home")), CARROT_TARGET_DIR=str(root / (k + "-target")))
            if packages[k]:
                env["CARROT_PACKAGES"] = str(packages[k].resolve())
            subprocess.run([str(compiler.resolve()), "build", "--release", "--backend", "llvm", "--offline",
                            "-j1", "-o", str(root/k), str(src)], env=env, check=True)
        writer = csv.writer(sys.stdout)
        writer.writerow(["case","compiler","sample","wall_ms","cpu_ms"])
        for case, flags, checksum in cases:
            for i in range(args.samples + 1):
                for k in (["baseline", "candidate"] if i % 2 == 0 else ["candidate", "baseline"]):
                    u = resource.getrusage(resource.RUSAGE_CHILDREN)
                    start = time.monotonic_ns()
                    run = subprocess.run([str(root/k), *flags], capture_output=True, check=True)
                    wall = (time.monotonic_ns() - start) / 1e6
                    v = resource.getrusage(resource.RUSAGE_CHILDREN)
                    if run.stdout.strip() != checksum:
                        raise RuntimeError(f"{k}/{case}: incorrect checksum {run.stdout!r}")
                    if i:
                        writer.writerow([case,k,i,round(wall,4),round(1000*(v.ru_utime+v.ru_stime-u.ru_utime-u.ru_stime),4)])

if __name__ == "__main__":
    main()
