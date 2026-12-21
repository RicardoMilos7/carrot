#!/usr/bin/env python3
"""Gate the native affinity library in both build profiles."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SUFFIX = ".exe" if os.name == "nt" else ""
MANDATORY = {
    "core ranges preserve sparse bit positions and reject overflow",
    "NUMA memory parsing keeps sparse node IDs, byte units, and unknown values",
    "native NUMA memory snapshots never invent a missing count",
    "Windows NUMA mask projection preserves several processor groups",
    "ACPI SLIT preserves asymmetry when Windows node IDs are sparse and reordered",
    "ACPI SLIT rejects duplicate identifiers, damaged headers, and malformed sizes",
    "current thread may be restricted to one of its native CPU IDs",
    "pin a live dedicated thread without changing the caller's affinity",
    "thread pool jobs cannot change worker affinity via a result handle",
    "scheduler shared set pins a single worker without changing its count",
    "scheduler one per core sets distinct native workers before tasks run",
    "scheduler only applies the last plan installed before startup",
    "Linux NUMA allocator binds and preserves resized contents when allowed",
    "Linux NUMA interleave installs the requested regional policy when permitted",
    "preferred NUMA node lists reject duplicates and preserve supplied stripe order",
    "advisory NUMA stripes round tail pages and rotate sparse nodes in input order",
    "advisory NUMA stripe refusal releases each owned region exactly once",
    "advisory NUMA stripes reject invalid alignment and oversized requests before reserving",
    "Windows advisory NUMA memory spans stripes and preserves bytes on resize",
    "Windows CPU Set topology maps sparse IDs across groups and respects reservations",
    "Windows CPU Set topology rejects corrupt and ambiguous records",
    "Windows CPU Set snapshots retry bounded growth and reject inconsistent sizes",
    "Windows CPU Set preferences round trip without editing hard thread affinity",
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / f"carrot{SUFFIX}")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="carrot-affinity-") as work:
        env = os.environ | {"CARROT_PACKAGES": str(ROOT / "packages"), "CARROT_TARGET_DIR": str(Path(work) / "target")}
        for profile in ("debug", "release"):
            flags = ["--release"] if profile == "release" else []
            proc = subprocess.run(
                [str(args.carrot.resolve()), "test", "--offline", "--lib", "--verbose", "--format", "json", "-j1",
                 *flags, "packages/affinity"],
                cwd=ROOT, env=env, encoding="utf-8", capture_output=True, timeout=300, check=False,
            )
            if proc.returncode:
                print(proc.stdout, file=sys.stderr, end="")
                print(proc.stderr, file=sys.stderr, end="")
                return proc.returncode
            events = [json.loads(line) for line in proc.stdout.splitlines()]
            passed = {e["name"] for e in events if e.get("event") == "test_passed"}
            missing = sorted(MANDATORY - passed)
            if missing:
                print(f"{profile}: missing mandatory affinity checks: {missing}", file=sys.stderr)
                return 1
            print(f"{profile}: {len(passed)} affinity tests passed")
            for event in events:
                for line in event.get("stdout", "").splitlines():
                    if line.startswith("SKIP "):
                        print(line)
    return 0


if __name__ == "__main__":
    sys.exit(main())
