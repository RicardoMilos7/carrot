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
        rows = values[kernel]
        if int(trial) != len(rows) or int(nanos) <= 0:
            raise ValueError(f"{program}: unordered trial or nonpositive interval for {kernel}")
        rows.append((int(nanos), int(digest)))
    if not values or any(len(rows) < 2 for rows in values.values()):
        raise ValueError(f"{program} needs a warmup and at least one measured sample per kernel")
    if any(len({d for _, d in rows}) != 1 for rows in values.values()):
        raise ValueError(f"{program} changed a result digest between trials")
    return {kernel: rows[1:] for kernel, rows in values.items()}


def paired_summary(baseline_ns, candidate_ns):
    med = statistics.median
    return {
        "baseline_median_ns": med(baseline_ns),
        "candidate_median_ns": med(candidate_ns),
        "median_paired_change_pct": med(100 * (y / x - 1) for x, y in zip(baseline_ns, candidate_ns)),
        "faster_pairs": sum(y < x for x, y in zip(baseline_ns, candidate_ns)),
        "pairs": len(baseline_ns),
    }


def compare(baseline, candidate, repetitions, *, child_cpu_clock=None):
    runs = []
    cpu_runs = []
    for pair in range(repetitions):
        # Key by role, not path: even an A/A test must run two independent processes.
        paths = [("baseline", baseline), ("candidate", candidate)]
        if pair % 2:
            paths.reverse()
        data, cpu = {}, {}
        for role, exe in paths:
            if child_cpu_clock:
                before = child_cpu_clock()
            data[role] = sample(exe)
            if child_cpu_clock:
                elapsed = child_cpu_clock() - before
                if elapsed <= 0:
                    raise ValueError(f"insufficient child CPU timer resolution for {exe}")
                cpu[role] = elapsed
        if cpu:
            cpu_runs.append(cpu)
        base, cand = data["baseline"], data["candidate"]
        if base.keys() != cand.keys() or (runs and base.keys() != runs[0].keys()):
            raise ValueError("different workloads between runs")
        result = {}
        for kernel in sorted(base):
            left, right = base[kernel], cand[kernel]
            digest = left[0][1]
            if (right[0][1] != digest or len(left) != len(right)
                    or (runs and (runs[0][kernel]["digest"] != digest
                                  or len(runs[0][kernel]["baseline_ns"]) != len(left)))):
                raise ValueError(f"{kernel}: result or trial count mismatch")
            result[kernel] = {
                "baseline_ns": [t for t, _ in left],
                "candidate_ns": [t for t, _ in right],
                "digest": digest,
            }
        runs.append(result)
    summary = {}
    for kernel in sorted(runs[0]):
        med = statistics.median
        baseline_ns = [med(r[kernel]["baseline_ns"]) for r in runs]
        candidate_ns = [med(r[kernel]["candidate_ns"]) for r in runs]
        summary[kernel] = paired_summary(baseline_ns, candidate_ns)
    result = {"runs": runs, "summary": summary}
    if cpu_runs:
        result["whole_process_cpu"] = {
            "runs_ns": cpu_runs,
            "summary": paired_summary([r["baseline"] for r in cpu_runs], [r["candidate"] for r in cpu_runs]),
        }
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline")
    parser.add_argument("candidate")
    parser.add_argument("--pairs", type=int, default=12)
    parser.add_argument("--process-cpu", action="store_true", help="also record whole-child user+system CPU (Unix; includes setup, warmup and oracle)")
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error("--pairs must be positive")
    cpu_clock = None
    if args.process_cpu:
        try:
            import resource
        except ImportError:
            parser.error("--process-cpu requires Unix getrusage; omit it for portable elapsed measurements")

        def cpu_clock():
            usage = resource.getrusage(resource.RUSAGE_CHILDREN)
            return round((usage.ru_utime + usage.ru_stime) * 1_000_000_000)

    print(json.dumps(compare(args.baseline, args.candidate, args.pairs, child_cpu_clock=cpu_clock), indent=2))
