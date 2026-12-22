"""Measure elapsed time and per-child maximum RSS; invoke with the two release executables."""
import argparse
import csv
import os
import subprocess
import sys
import time

def sample(binary):
    start = time.monotonic_ns()
    with subprocess.Popen([binary], stdout=subprocess.PIPE, stderr=subprocess.PIPE) as p:
        # The known fixture emits one short line. Do not call communicate(), which
        # would reap the child before wait4 can return its own high-water mark.
        output = p.stdout.read()
        errors = p.stderr.read()
        _, status, usage = os.wait4(p.pid, 0)
        p.returncode = os.waitstatus_to_exitcode(status)
        if p.returncode != 0 or output != b"Bilbao\n":
            raise RuntimeError((binary, p.returncode, output, errors))
    rss = usage.ru_maxrss / 1024 if sys.platform == "darwin" else usage.ru_maxrss
    return (time.monotonic_ns() - start) / 1e6, (usage.ru_utime + usage.ru_stime)*1000, round(rss)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline")
    parser.add_argument("candidate")
    parser.add_argument("--pairs", type=int, default=9)
    args = parser.parse_args()
    # Warm each executable, then reverse the order on alternate pairs.
    pair = [("baseline", args.baseline), ("candidate", args.candidate)]
    for _, binary in pair:
        sample(binary)
    writer = csv.writer(sys.stdout)
    writer.writerow(["pair", "version", "elapsed_ms", "cpu_ms", "max_rss_kib"])
    for i in range(args.pairs):
        for version, binary in (pair if i % 2 == 0 else pair[::-1]):
            ms, cpu, rss = sample(binary)
            writer.writerow([i + 1, version, round(ms, 3), round(cpu, 3), rss])

if __name__ == "__main__":
    main()
