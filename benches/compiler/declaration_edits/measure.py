#!/usr/bin/env python3
"""Measure a fresh compiler process after adding/removing one unrelated declaration."""
import argparse
import csv
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--functions", type=int, default=128)
    args = parser.parse_args()
    if args.samples < 1 or args.functions < 2:
        parser.error("need at least one sample and two functions")
    executables = (args.baseline.resolve(), args.candidate.resolve())
    lines = ["fn f0(x: i32): i32 { x + 1 }"]
    for i in range(1, args.functions):
        lines.append(f"fn f{i}(x: i32): i32 {{ f{i-1}(x) + 1 }}")
    lines.append("fn main() {}")
    src = "\n".join(lines)
    out = csv.writer(sys.stdout)
    out.writerow(["iteration", "sample", "compiler", "wall_ms", "check_bodies_ms", "bodies_checked", "bodies_cached"])
    with tempfile.TemporaryDirectory(prefix="carrot-decl-") as root:
        jobs = []
        for i, exe in enumerate(executables):
            base = Path(root) / str(i)
            pkg = base / "app"
            (pkg / "src").mkdir(parents=True)
            (base / "home").mkdir()
            (pkg / "carrot.toml").write_text('[package]\nname = "declaration_edits"\nedition = "2027"\n')
            jobs.append((exe, pkg, dict(os.environ, CARROT_HOME=str(base / "home"))))
        for n in range(args.samples + 2):
            for i in ((0, 1) if n % 2 == 0 else (1, 0)):
                exe, pkg, env = jobs[i]
                (pkg / "src/main.ct").write_text(("fn marker(): i32 { 1 }\n" if n % 2 else "") + src + "\n")
                t = time.perf_counter()
                p = subprocess.run([exe, "check", "-j", "1", "-v", "."], cwd=pkg, env=env, text=True,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT, check=True)
                elapsed = (time.perf_counter() - t) * 1000
                m = re.search(r"check bodies \((\d+) checked, (\d+) cached\): ([\d.]+) ms", p.stdout)
                if not m:
                    raise RuntimeError(f"No body counters: {p.stdout}")
                out.writerow([n, "warmup" if n < 2 else "measured", ["baseline", "candidate"][i],
                              f"{elapsed:.3f}", m[3], m[1], m[2]])
                sys.stdout.flush()


if __name__ == "__main__":
    main()
