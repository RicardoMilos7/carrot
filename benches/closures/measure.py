#!/usr/bin/env python3
"""Compare compiler and callback performance across a compatible control and the newly supported source."""

import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time


def measure(command, env):
    start = time.perf_counter_ns()
    run = subprocess.run(command, env=env, capture_output=True, check=False)
    elapsed = (time.perf_counter_ns() - start) / 1e6
    if run.returncode:
        raise SystemExit(f"{command[0]} exited {run.returncode}:\n{run.stderr.decode(errors='replace')}")
    return elapsed, run.stdout.decode().strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", required=True, type=Path)
    parser.add_argument("--candidate", required=True, type=Path)
    parser.add_argument("--samples", default=9, type=int)
    parser.add_argument("--verify-only", action="store_true", help="compile/run all three variants; report no timings")
    parser.add_argument("--keep-cache", type=Path, help="directory with per-compiler caches to reuse")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    source = (Path(__file__).parent / "workload.ct.in").read_text()
    n = 10_000_000
    folded = n * (n - 1) // 2 + n * 17
    expected = f"{folded},{folded + 1}"
    binaries = {"baseline": args.baseline.resolve(), "candidate": args.candidate.resolve()}
    variants = [("baseline", "explicit"), ("candidate", "explicit"), ("candidate", "inferred-marked")]
    samples = {f"{cc}/{src}": {"compile_ms": [], "process_ms": []} for cc, src in variants}
    with tempfile.TemporaryDirectory(prefix="carrot-closure-bench-") as tmp:
        base = Path(tmp)
        # One untimed warmup per variant; thereafter rotate the three cases to reduce order/thermal bias.
        for r in range(1 if args.verify_only else args.samples + 1):
            order = variants[r % 3:] + variants[:r % 3]
            for cc, src in order:
                case = f"{cc}/{src}"
                env = os.environ.copy()
                env["CARROT_HOME"] = str((args.keep_cache or (base / "cache")).resolve() / cc)
                env["CARROT_JOBS"] = "1"
                directory = base / cc / src / str(r)
                directory.mkdir(parents=True)
                # A fresh target is intentional: measure a real app build, not a no-change artifact lookup.
                env["CARROT_TARGET_DIR"] = str(directory / "target")
                file = directory / "main.ct"
                tag = ": Fn(i64): i64" if src == "explicit" else ""
                worker = ("let answer = on_worker(|| folded + 1)" if src == "explicit" else
                          "let job: FnOnce(): i64 + Send = || folded + 1\n    let answer = on_worker(job)")
                file.write_text(source.replace("@LOCAL_TYPE@", tag).replace("@WORKER@", worker))
                out = directory / ("program.exe" if os.name == "nt" else "program")
                ctime, _ = measure([str(binaries[cc]), "build", "--release", "--backend", "llvm",
                                    "-j1", "-o", str(out), str(file)], env)
                rtime, stdout = measure([str(out)], env)
                if stdout != expected:
                    raise SystemExit(f"{case}: expected {expected!r}, got {stdout!r}")
                if r:
                    samples[case]["compile_ms"].append(ctime)
                    samples[case]["process_ms"].append(rtime)
    result = {"checksum": expected, "verified": list(samples)}
    if not args.verify_only:
        result["samples"] = samples
        result["medians_ms"] = {
            case: {key: statistics.median(v) for key, v in values.items()}
            for case, values in samples.items()
        }
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
