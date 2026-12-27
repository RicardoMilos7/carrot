#!/usr/bin/env python3
"""Compare whole edit/compile/test loops on generated packages, with verified output and no verdict replay."""
import argparse
import json
import os
import platform
from pathlib import Path
import statistics
import subprocess
import tempfile
import time


def source(count, salt):
    parts = []
    calls = []
    want = 0
    for i in range(count):
        v = (i * 13 + 19 + (salt if i == 0 else 0)) % 1024
        parts.append(f"fn mix{i}(x: i64): i64 {{ (x ^ {v}) | {i % 16} }}")
        calls.append(f"    result = result ^ mix{i}(17)")
        want ^= (17 ^ v) | (i % 16)
    return "\n".join([*parts, 'test "checked native helpers" {', '    let mut result: i64 = 0',
                      *calls, f'    assert(result == {want})?', '    println("verified-test-result")', '}', ''])


def doc_source(count, salt):
    """The same helpers and observable assertion as a runnable doc example.
    Group call sites to keep each checked function in the bounded automatic subset."""
    lines = []
    want = 0
    for i in range(count):
        v = (i * 13 + 19 + (salt if i == 0 else 0)) % 1024
        lines.append(f"fn mix{i}(x: i64): i64 {{ (x ^ {v}) | {i % 16} }}")
        want ^= (17 ^ v) | (i % 16)
    groups = []
    for c in range(0, count, 16):
        lines.append(f"fn group{c}(): i64 {{")
        lines.append("    " + " ^ ".join(f"mix{i}(17)" for i in range(c, min(c + 16, count))))
        lines.append("}")
        groups.append(f"group{c}()")
    lines.extend(["fn main() {", "    let result = " + " ^ ".join(groups),
                  f"    if result != {want} {{ return }}", '    println("verified-test-result")', "}"])
    return "\n".join(["/// ```", *("/// " + line for line in lines), "/// ```", "fn sample() {}", ""])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("--shape", choices=["block", "doc"], default="block")
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--sizes", type=int, nargs="+", default=[4, 128])
    parser.add_argument("--modes", nargs="+", choices=["llvm", "cranelift", "jit"], default=["llvm", "cranelift", "jit"])
    args = parser.parse_args()
    if args.rounds < 1 or any(n < 1 or n > 1024 for n in args.sizes):
        parser.error("use positive rounds and 1-1024 helpers")
    compiler = args.compiler.resolve()
    data = {
        "compiler_version": subprocess.check_output([compiler, "--version"], text=True).strip(),
        "host": f"{platform.system()} {platform.machine()}",
        "cpu_affinity": sorted(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else None,
        "rounds": args.rounds,
        "shape": args.shape,
        "method": "paired changed-source edit+test; rotating order; first round discarded",
        "data": {},
    }
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        for size in args.sizes:
            rows = {b: [] for b in args.modes}
            for offset in range(args.rounds + 1):
                order = args.modes[offset % len(args.modes):] + args.modes[:offset % len(args.modes)]
                for b in order:
                    root = tmp / f"case-{size}-{b}"
                    (root / "src").mkdir(parents=True, exist_ok=True)
                    (root / "carrot.toml").write_text('[package]\nname="dev_test_loop"\nversion="0.1.0"\n', encoding="utf-8")
                    make_source = source if args.shape == "block" else doc_source
                    (root / "src/lib.ct").write_text(make_source(size, offset), encoding="utf-8")
                    cmd = [compiler, "test", "--offline", "--lib" if args.shape == "block" else "--doc", "-j1", "-v",
                           "--jit" if b == "jit" else f"--backend={b}", str(root)]
                    env = dict(os.environ, CARROT_NO_VERDICT_CACHE="1", CARROT_TARGET_DIR=str(root / "target"))
                    if b == "jit":
                        env["CARROT_CC"] = str(root / "intentionally-missing-linker")
                    start = time.perf_counter_ns()
                    r = subprocess.run(cmd, text=True, capture_output=True, env=env)
                    ms = (time.perf_counter_ns() - start) / 1e6
                    text = r.stdout + r.stderr
                    if r.returncode or "1 passed" not in text or "verified-test-result" not in text:
                        raise SystemExit(f"{b} failed semantic oracle:\n{text}")
                    if args.shape == "block" and b in ("cranelift", "jit") and f"{size} test leaves; LLVM test harness" not in text:
                        raise SystemExit(f"{b} did not compile the requested leaves:\n{text}")
                    if offset:
                        rows[b].append(ms)
            data["data"][str(size)] = {b: {"median_ms": statistics.median(times), "samples_ms": times} for b, times in rows.items()}
    print(json.dumps(data, indent=2))


if __name__ == "__main__":
    main()
