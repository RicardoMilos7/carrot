#!/usr/bin/env python3
"""Exercise the actual pinned SwiftPM compiler integration, not mocked bindings.
Install Swift 6.4.4 and bubblewrap before running; Carrot never installs a SDK.
"""
from pathlib import Path
import argparse
import os
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--swift", default=os.environ.get("CARROT_SWIFT") or shutil.which("swift"))
    parser.add_argument("--profile", default="dev")
    args = parser.parse_args()
    if sys.platform != "linux" or not args.swift or not shutil.which("bwrap"):
        parser.error("native Linux, Swift 6.4.4 and bubblewrap are required")
    # Retain the swift driver basename (the SDK's swift and swiftc may be symlinks).
    swift = os.path.abspath(args.swift)
    version = subprocess.check_output([swift, "--version"], text=True)
    if "Swift version 6.4.4 " not in version:
        parser.error(f"expected exact Swift 6.4.4, received {version.strip()}")
    env = os.environ | {"CARROT_SWIFT": swift, "CARROT_SWIFT_TEST": "1", "CARROT_NO_VERDICT_CACHE": "1"}
    commands = [
        ["cargo", "test", "--locked", "--profile", args.profile, "-p", "carrot_driver", "--bin", "carrot", "foreign::swiftpm::"],
        ["cargo", "test", "--locked", "--profile", args.profile, "-p", "carrot_driver", "--test", "swiftpm_bindings", "--", "--test-threads=1"],
    ]
    for command in commands:
        status = subprocess.run(command, cwd=ROOT, env=env).returncode
        if status:
            return status
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
