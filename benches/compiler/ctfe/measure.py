#!/usr/bin/env python3
"""Alternate two compiler builds on the same unrelated-body edit; emit all phase samples as CSV."""
import argparse
import csv
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--samples", type=int, default=7)
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    compilers = [args.baseline.resolve(), args.candidate.resolve()]
    fixture = Path(__file__).resolve().parent
    original = (fixture / "src/main.ct").read_text()
    edit = "fn unrelated(): i32 {\n    1"
    assert original.count(edit) == 1
    out = csv.writer(sys.stdout)
    out.writerow(["iteration", "sample", "compiler", "wall_ms", "ctfe_ms"])
    with tempfile.TemporaryDirectory(prefix="carrot-ctfe-") as root:
        jobs = []
        for i, compiler in enumerate(compilers):
            package = Path(root) / str(i) / "app"
            (package / "src").mkdir(parents=True)
            shutil.copyfile(fixture / "carrot.toml", package / "carrot.toml")
            home = package.parent / "home"
            home.mkdir()
            jobs.append((compiler, package, dict(os.environ, CARROT_HOME=str(home))))
        # Two unmeasured checks initialize the compiler's ordinary dependencies and persistent state.
        for n in range(args.samples + 2):
            for i in ((0, 1) if n % 2 == 0 else (1, 0)):
                compiler, package, env = jobs[i]
                (package / "src/main.ct").write_text(original.replace(edit, edit[:-1] + str(1 + n % 2)))
                t = time.perf_counter()
                p = subprocess.run([compiler, "check", "-v", "-j", "1", "."], cwd=package, env=env,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=True)
                elapsed = (time.perf_counter() - t) * 1000
                ctfe = re.search(r"^\s*const eval:\s*([0-9.]+) ms", p.stdout, re.MULTILINE)
                if not ctfe:
                    raise RuntimeError(f"No const-eval timing from {compiler}: {p.stdout}")
                out.writerow([n, "warmup" if n < 2 else "measured", ["baseline", "candidate"][i],
                              f"{elapsed:.3f}", ctfe.group(1)])
                sys.stdout.flush()


if __name__ == "__main__":
    main()
