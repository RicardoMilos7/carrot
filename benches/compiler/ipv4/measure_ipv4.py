"""Measure checked numeric IPv4 socket operations on two prebuilt release binaries."""
import argparse
import csv
from pathlib import Path
import subprocess
import sys

EXPECTED = (("tcp", 512, 512 * ord("q")), ("udp", 4096, 4096 * ord("u")))


def sample(binary):
    run = subprocess.run([binary], check=True, capture_output=True, timeout=60, text=True)
    lines = run.stdout.splitlines()
    if len(lines) != len(EXPECTED):
        raise ValueError(f"{binary} returned unexpected output: {lines!r}")
    rows = []
    for line, expected in zip(lines, EXPECTED):
        name, count, checksum, nanos = line.split(",")
        result = (name, int(count), int(checksum))
        if result != expected or int(nanos) <= 0:
            raise ValueError(f"{binary}: wrong workload result: {line}")
        rows.append((*result, int(nanos)))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--pairs", type=int, default=15)
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error("--pairs must be at least one")
    pair = [("baseline", args.baseline.resolve()), ("candidate", args.candidate.resolve())]
    for _, binary in pair:
        sample(binary)  # fixed untimed warmup, equal for both versions
    writer = csv.writer(sys.stdout)
    writer.writerow(["pair", "version", "operation", "roundtrips", "checksum", "elapsed_ns", "ns_per_roundtrip"])
    for i in range(args.pairs):
        for version, binary in (pair if i % 2 == 0 else pair[::-1]):
            for name, count, checksum, elapsed in sample(binary):
                writer.writerow([i + 1, version, name, count, checksum, elapsed, round(elapsed / count, 3)])


if __name__ == "__main__":
    main()
