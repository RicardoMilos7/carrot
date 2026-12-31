#!/usr/bin/env python3
"""Measure filtered codegen against the complete-dispatcher opt-out on Linux.

Example: python3 crates/carrot_bench/compare_test_dispatch.py \
    --carrot /tmp/carrot --output /tmp/dispatcher-measure

The output must be empty. It receives the fixture, archive cache, all timing logs,
and receipts. Each measurement has a fresh project target but warm shared archives.
"""
import argparse
import json
import os
import pathlib
import shutil
import statistics
import subprocess
import time


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--carrot", required=True, type=pathlib.Path)
    cli.add_argument("--output", required=True, type=pathlib.Path)
    cli.add_argument("--excluded", default=600, type=int)
    cli.add_argument("--pairs", default=3, type=int)
    args = cli.parse_args()
    if args.excluded < 1 or args.pairs < 1 or not hasattr(os, "wait4"):
        cli.error("positive counts and a Unix wait4 resource-usage API are required (RSS units below are Linux KiB)")
    carrot = args.carrot.resolve()
    root = args.output.resolve()
    root.mkdir(parents=True, exist_ok=True)
    if any(root.iterdir()):
        cli.error("--output must be an empty directory")
    app = root / "manytests"
    (app / "src").mkdir(parents=True)
    (app / "carrot.toml").write_text('[package]\nname = "manytests"\nversion = "0.1.0"\n')
    source = ['test "selected" { assert_eq(7 * 9, 63)? }']
    for i in range(args.excluded):
        source.append(f'''priv fn probe_{i}(seed: i64): i64 {{
    let mut total = seed
    for n in 0..128 {{
        let x = n as i64
        if (x + total) % 3 == 0 {{ total += x + {i + 1} }}
        else {{ total += (x * 7) % {i + 3} }}
    }}
    total
}}
test "excluded {i:03d}" {{
    let total = probe_{i}({i + 1})
    assert(total > 0)?
    println("witness excluded {i:03d}: {{total}}")
}}''')
    (app / "src/lib.ct").write_text("\n\n".join(source) + "\n")
    rows = []
    for i, full in enumerate([True, False] + [mode for pair in range(args.pairs) for mode in ([True, False] if pair % 2 == 0 else [False, True])]):
        shutil.rmtree(app / "target", ignore_errors=True)
        env = dict(os.environ, CARROT_HOME=str(root / "home"), CARROT_STD_CACHE_DIR=str(root / "archives"), CARROT_NO_VERDICT_CACHE="1")
        env.pop("CARROT_FULL_TEST_DISPATCH", None)
        if full:
            env["CARROT_FULL_TEST_DISPATCH"] = "1"
        log = root / f"run-{i}.log"
        start = time.monotonic()
        with log.open("w") as stream:
            proc = subprocess.Popen([carrot, "test", ".", "--filter", "selected", "--exact", "--backend", "llvm", "--offline", "-j1"], cwd=app, env=env, stdout=stream, stderr=subprocess.STDOUT)
            _, status, usage = os.wait4(proc.pid, 0)
            proc.returncode = os.waitstatus_to_exitcode(status)
        seconds = time.monotonic() - start
        text = log.read_text()
        assert proc.returncode == 0 and f"1 passed, 0 failed, {args.excluded} filtered out" in text, text
        data = (app / "target/carrot/debug/test/manytests").read_bytes()
        marker = f"witness excluded {args.excluded - 1:03d}".encode()
        assert (marker in data) == full, "unexpected omitted-body witness in the executable"
        if i >= 2:
            row = dict(full=full, wall_s=seconds, peak_rss_kib=usage.ru_maxrss, bytes=len(data))
            rows.append(row)
            print(row, flush=True)
    (root / "receipts.json").write_text(json.dumps(rows, indent=2) + "\n")
    for full in (True, False):
        samples = [r for r in rows if r["full"] == full]
        print(full, {key: statistics.median(r[key] for r in samples) for key in ("wall_s", "peak_rss_kib", "bytes")}, flush=True)


if __name__ == "__main__":
    main()
