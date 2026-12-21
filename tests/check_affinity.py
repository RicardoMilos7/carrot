#!/usr/bin/env python3
"""Gate the native affinity library in both build profiles."""

import argparse
import json
import os
import platform
from pathlib import Path
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SUFFIX = ".exe" if os.name == "nt" else ""
MANDATORY = {
    "core ranges preserve sparse bit positions and reject overflow",
    "Linux NUMA distance axes use sparse online IDs and retain memory-only nodes",
    "Linux NUMA snapshots reject bad sysfs rows and retry a changing online axis",
    "NUMA memory parsing keeps sparse node IDs, byte units, and unknown values",
    "native NUMA memory snapshots never invent a missing count",
    "Linux NUMA memory allowlist preserves sparse node IDs across the whole mask",
    "Linux native NUMA memory-node allowance agrees with the calling thread status",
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
    "Win64 process group masks never mislabel a partial or changing snapshot",
    "Windows reports the current process group without mistaking it for global hard affinity",
    "Windows NUMA working set ignores nonresident and bad page flag records",
    "Windows NodeAllocator drops both resized and final List mappings",
}

# A successful test on the wrong host can intentionally do no native work.
# A strict gate therefore requires its affirmative signal from the named
# test in each profile, not merely a pass or the absence of a SKIP line.
HARD_TEST = "current thread may be restricted to one of its native CPU IDs"
INTERLEAVE_TEST = "Linux NUMA interleave installs the requested regional policy when permitted"
STRIPE_TEST = "Windows advisory NUMA memory spans stripes and preserves bytes on resize"
EVIDENCE = {
    "linux-hard-affinity": ("Linux", HARD_TEST),
    "linux-numa-topology": ("Linux", "native NUMA memory snapshots never invent a missing count"),
    "linux-numa-allowed-memory": ("Linux", "Linux native NUMA memory-node allowance agrees with the calling thread status"),
    "linux-numa-bind": ("Linux", "Linux NUMA allocator binds and preserves resized contents when allowed"),
    "linux-numa-interleave-policy": ("Linux", INTERLEAVE_TEST),
    "linux-numa-release": ("Linux", INTERLEAVE_TEST),
    "linux-numa-two-node-policy": ("Linux", INTERLEAVE_TEST),
    "linux-numa-observed-two-nodes": ("Linux", INTERLEAVE_TEST),
    "windows-hard-affinity": ("Windows", HARD_TEST),
    "windows-cpu-sets": ("Windows", "Windows CPU Set preferences round trip without editing hard thread affinity"),
    "windows-process-groups": ("Windows", "Windows reports the current process group without mistaking it for global hard affinity"),
    "windows-multi-group-membership": (
        "Windows", "Windows reports the current process group without mistaking it for global hard affinity",
    ),
    "windows-multi-group-primary-mask": (
        "Windows", "Windows reports the current process group without mistaking it for global hard affinity",
    ),
    "windows-numa-topology": ("Windows", "native NUMA memory snapshots never invent a missing count"),
    "windows-numa-release": ("Windows", "Windows NodeAllocator drops both resized and final List mappings"),
    "windows-numa-stripes": ("Windows", STRIPE_TEST),
    "windows-numa-two-preferences": ("Windows", STRIPE_TEST),
    "windows-numa-residency": ("Windows", STRIPE_TEST),
    "windows-numa-observed-two-nodes": ("Windows", STRIPE_TEST),
    "macos-affinity-unsupported": ("Darwin", HARD_TEST),
}


def missing_evidence(required, events):
    observed = {
        (event.get("name"), line)
        for event in events if event.get("event") == "test_passed"
        for line in event.get("stdout", "").splitlines()
    }
    return sorted(item for item in set(required) if (EVIDENCE[item][1], f"VERIFY {item}") not in observed)



def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / f"carrot{SUFFIX}")
    parser.add_argument("--expect-platform", choices=("Linux", "Darwin", "Windows"),
                        help="fail if running on a different native OS")
    parser.add_argument("--expect-arch", choices=("x86_64", "aarch64"),
                        help="fail if running in a different processor ABI")
    parser.add_argument("--require", action="append", default=[], choices=sorted(EVIDENCE),
                        help="require affirmative native evidence; repeat as needed")
    args = parser.parse_args()
    system = platform.system()
    arch = {"amd64": "x86_64", "arm64": "aarch64", "arm64e": "aarch64"}.get(
        platform.machine().lower(), platform.machine().lower(),
    )
    if args.expect_platform is not None and args.expect_platform != system:
        parser.error(f"expected {args.expect_platform} but found {system}")
    if args.expect_arch is not None and args.expect_arch != arch:
        parser.error(f"expected {args.expect_arch} but found {arch}")
    for requirement in args.require:
        if EVIDENCE[requirement][0] != system:
            parser.error(f"{requirement} requires {EVIDENCE[requirement][0]}, not {system}")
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
                    if line.startswith(("SKIP ", "VERIFY ", "Linux resident NUMA", "Windows resident NUMA")):
                        print(line)
            absent = missing_evidence(args.require, events)
            if absent:
                print(f"{profile}: required native evidence was not observed: {', '.join(absent)}", file=sys.stderr)
                return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
