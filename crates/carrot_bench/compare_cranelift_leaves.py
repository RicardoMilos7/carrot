#!/usr/bin/env python3
"""Measure optional per-function native AOT reuse in changed, equivalent scalar programs (#2031)."""

import argparse
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time


def fixture(count, salt):
    """Change one leaf per edit. Call all generated leaves and check the exact combined result."""
    funs, calls, expected = [], [], 0
    for n in range(count):
        value = n + 3 + (salt if n == 0 else 0)
        lines = [f"fn f{n}(x: i64): i64 {{", "    let mut v = x"]
        answer = 7
        for i in range(10):
            lines.append(f"    if (v & {1 << (i % 8)}) == 0 {{ v = v ^ {value + i} }} else {{ v = v | {value + i} }}")
            answer = answer ^ (value + i) if not (answer & (1 << (i % 8))) else answer | (value + i)
        funs.append("\n".join([*lines, "    v", "}"]))
        calls.append(f"    result = result ^ f{n}(7)")
        expected ^= answer
    return "\n".join([*funs, "fn main() {", "    let mut result: i64 = 0", *calls,
                      f"    assert(result == {expected})", '    println("checked")', "}", ""])


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("compiler", type=Path)
    ap.add_argument("--pairs", type=int, default=7)
    ap.add_argument("--leaves", type=int, default=64)
    options = ap.parse_args()
    if options.pairs < 1 or not 2 <= options.leaves <= 200:
        ap.error("choose at least 1 pair and 2 through 200 leaves")
    compiler = options.compiler.resolve()
    with tempfile.TemporaryDirectory() as work:
        cwd = Path(work)
        source = cwd / "leaves.ct"
        results = []

        def run(on):
            env = dict(os.environ, CARROT_HOME=str(cwd / "home"), CARROT_CRANELIFT_LEAF_CACHE=str(int(on)),
                       CARROT_TRACE_CRANELIFT_CACHE="1", CARROT_TARGET_DIR=str(cwd / "target"))
            start = time.perf_counter()
            p = subprocess.run([compiler, "run", "--backend=cranelift", "--offline", "-v", "-j1", source],
                               cwd=cwd, env=env, capture_output=True, text=True, timeout=600)
            wall = 1000 * (time.perf_counter() - start)
            if p.returncode or p.stdout != "checked\n":
                raise SystemExit(f"invalid output: {p.stdout}\n{p.stderr}")
            phase = re.search(r"phase Cranelift codegen: ([0-9.]+)\s*ms", p.stderr)
            receipt = re.search(r"Cranelift AOT cached leaves: (\d+)/(\d+)", p.stderr)
            if not phase or bool(receipt) != on:
                raise SystemExit(f"missing codegen/cache receipt: {p.stderr}")
            return {"cache": on, "wall_ms": wall, "codegen_ms": float(phase[1]),
                    "hits": int(receipt[1]) if receipt else 0}

        source.write_text(fixture(options.leaves, 0), encoding="utf-8")
        _, cold = run(False), run(True)
        if cold["hits"]:
            raise SystemExit(f"expected cold cache, got {cold}")
        for pair in range(1, options.pairs + 1):
            source.write_text(fixture(options.leaves, pair), encoding="utf-8")
            for on in ((False, True) if pair % 2 else (True, False)):
                r = run(on)
                if on and r["hits"] < options.leaves - 1:
                    raise SystemExit(f"unexpected cache hit count: {r}")
                results.append({"pair": pair, **r})
        medians = {mode: {k: statistics.median(r[k] for r in results if r["cache"] == on)
                          for k in ("wall_ms", "codegen_ms")} for mode, on in (("off", False), ("on", True))}
        print(json.dumps({"leaves": options.leaves, "medians": medians, "runs": results}, indent=2))


if __name__ == "__main__":
    main()
