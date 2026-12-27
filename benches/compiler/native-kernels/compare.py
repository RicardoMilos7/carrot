#!/usr/bin/env python3
"""Compare already-built baseline/candidate binaries; refuse differing result digests."""
import argparse
import json
import statistics
import subprocess
from collections import defaultdict


def sample(program):
    out = subprocess.check_output([program], text=True)
    values = defaultdict(list)
    for line in out.splitlines():
        kernel, trial, nanos, digest = line.split()
        if int(trial):  # First invocation is warmup, independently in each fresh process.
            values[kernel].append((int(nanos), int(digest)))
    if not values:
        raise ValueError(f"{program} reported no measured samples")
    return values


def compare(baseline, candidate, repetitions):
    runs = []
    for pair in range(repetitions):
        paths = [baseline, candidate]
        if pair % 2:
            paths.reverse()
        data = {exe: sample(exe) for exe in paths}
        base, cand = data[baseline], data[candidate]
        if base.keys() != cand.keys():
            raise ValueError("the two executables measured different workloads")
        result = {}
        for kernel in sorted(base):
            left, right = base[kernel], cand[kernel]
            ds = {d for _, d in left + right}
            if len(ds) != 1 or len(left) != len(right):
                raise ValueError(f"{kernel}: result mismatch")
            result[kernel] = {
                "baseline_ns": [t for t, _ in left],
                "candidate_ns": [t for t, _ in right],
                "digest": ds.pop(),
            }
        runs.append(result)
    summary = {}
    for kernel in sorted(runs[0]):
        med = statistics.median
        baseline_ns = [med(r[kernel]["baseline_ns"]) for r in runs]
        candidate_ns = [med(r[kernel]["candidate_ns"]) for r in runs]
        summary[kernel] = {
            "baseline_median_ns": med(baseline_ns),
            "candidate_median_ns": med(candidate_ns),
            "median_paired_change_pct": med(100 * (y / x - 1) for x, y in zip(baseline_ns, candidate_ns)),
            "faster_pairs": sum(y < x for x, y in zip(baseline_ns, candidate_ns)),
            "pairs": repetitions,
        }
    return {"runs": runs, "summary": summary}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline")
    parser.add_argument("candidate")
    parser.add_argument("--pairs", type=int, default=12)
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error("--pairs must be positive")
    print(json.dumps(compare(args.baseline, args.candidate, args.pairs), indent=2))
