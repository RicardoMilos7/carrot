#!/usr/bin/env python3
"""Compare a fresh compiler process after adding/removing a declaration beside 126 serde derives."""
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
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("main", type=Path, help="current released/main compiler")
    p.add_argument("candidate", type=Path)
    p.add_argument("--parent", type=Path, help="optional checkpoint without the derive cache")
    p.add_argument("--samples", default=7, type=int)
    p.add_argument("--structs", default=63, type=int)
    args = p.parse_args()
    if args.samples < 1 or args.structs < 1:
        p.error("samples and structs must be positive")
    compilers = [] if args.parent is None else [("before", args.parent.resolve())]
    compilers += [("candidate", args.candidate.resolve()), ("main", args.main.resolve())]
    src = "".join(f"struct R{i} : Serialize, Deserialize {{ alpha: i32, beta: i32, gamma: i32, delta: i32 }}\n" for i in range(args.structs)) + "\nfn main() {}\n"
    out = csv.writer(sys.stdout)
    out.writerow(["iteration", "compiler", "wall_ms", "parse_ms"])
    with tempfile.TemporaryDirectory(prefix="carrot-derive-") as temp:
        root = Path(temp)
        (root / "src").mkdir()
        (root / "carrot.toml").write_text('[package]\nname="derive_bench"\nversion="0.1.0"\nedition="2027"\n', encoding="utf-8")
        for i in range(args.samples + 2):
            (root / "src/main.ct").write_text(src + ("fn added() {}\n" if i % 2 else ""), encoding="utf-8")
            for k in range(len(compilers)):
                tag, exe = compilers[(k + i) % len(compilers)]
                env = dict(os.environ, CARROT_JOBS="1", CARROT_TARGET_DIR=str(root / ("target-" + tag)))
                start = time.perf_counter()
                r = subprocess.run([exe, "check", "-v", "."], cwd=root, env=env, check=True,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                elapsed = (time.perf_counter() - start) * 1000
                parse = re.search(r"parse \(\d+ files\): ([\d.]+) ms", r.stdout)
                if not parse:
                    raise RuntimeError(f"missing parser timing:\n{r.stdout}")
                out.writerow([i, tag, f"{elapsed:.2f}", parse[1]])
                sys.stdout.flush()


if __name__ == "__main__":
    main()
