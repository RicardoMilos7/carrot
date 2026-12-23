#!/usr/bin/env python3
"""Measure a fresh user's first link with/without shipping std + a real official archive (CL17)."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

REPO = Path(__file__).resolve().parents[2]
PROGRAM = '''use semver.{Version, VersionReq}

fn main() {
    let v = Version.parse("1.9.0").unwrap()
    let req = VersionReq.parse("^1.2.3 || ~2.4").unwrap()
    println("{req.matches(&v)}")
}
'''


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def hashes(path):
    return {f.relative_to(path).as_posix(): digest(f) for f in sorted(path.rglob("*")) if f.is_file()}


def isolate(root):
    env = {k: v for k, v in os.environ.items() if not k.startswith("CARROT_")}
    return dict(env, CARROT_HOME=str(root / "home"), CARROT_TARGET_DIR=str(root / "target"), CARROT_JOBS="1")


def build(tool, source, output, env, release):
    flags = ["--release"] if release else []
    start = time.perf_counter()
    run = subprocess.run([tool, "build", "--backend=llvm", "--offline", "-j1", "-v", *flags, source, "-o", output],
                         cwd=source.parent, env=env, capture_output=True, check=False)
    elapsed = (time.perf_counter() - start) * 1000
    if run.returncode:
        raise RuntimeError(run.stderr.decode(errors="replace"))
    check = subprocess.run([output], env=env, cwd=source.parent, capture_output=True, check=True)
    if check.stdout.replace(b"\r\n", b"\n") != b"true\n" or check.stderr:
        raise RuntimeError(f"wrong SemVer output: {check.stdout!r} {check.stderr!r}")
    return elapsed, run.stderr.decode(errors="replace"), digest(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--rounds", default=3, type=int)
    parser.add_argument("--release", action="store_true", help="measure the Carrot release profile; default dev")
    parser.add_argument("--direct", action="store_true", help="request the experimental direct archive policy")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("--rounds must be at least one")
    driver = args.compiler.resolve(strict=True)
    identity = f"{driver.stat().st_size} {digest(driver)}\n"
    results = {"source": [], "shipped": []}
    with tempfile.TemporaryDirectory(prefix="carrot-prebuilt-") as work:
        root = Path(work)
        source = root / "main.ct"
        source.write_text(PROGRAM, encoding="utf-8")
        exe = root / ("app.exe" if os.name == "nt" else "app")
        # Give both installations exactly the same compiler, package sources and checked libraries.
        # Windows distribution DLLs searched beside the compiler stay discoverable via PATH.
        for mode in results:
            install = root / mode
            (install / "lib/carrot").mkdir(parents=True)
            shutil.copy2(driver, install / driver.name)
            (install / "lib/carrot/compiler").write_text(identity, encoding="ascii")
            shutil.copytree(REPO / "packages/semver", install / "packages/semver")
        shipped = root / "shipped"
        policy = {"CARROT_EXPERIMENTAL_DIRECT_ARCHIVES": "1" if args.direct else "0"}
        extra_path = {"PATH": str(driver.parent) + os.pathsep + os.environ.get("PATH", "")}
        env = {**isolate(root / "stage"), **extra_path, **policy, "CARROT_STD_CACHE_DIR": str(shipped / "lib/carrot")}
        _, seed_log, seed_hash = build(shipped / driver.name, source, exe, env, args.release)
        for package in ["std", "semver"]:
            if f"phase library code `{package}`:" not in seed_log:
                raise RuntimeError(f"fixture did not produce the {package} archive:\n{seed_log}")
        cache = shipped / "lib/carrot/libraries"
        src_cache = root / "source/lib/carrot/libraries"
        shutil.copytree(cache, src_cache, ignore=shutil.ignore_patterns("*.a", "*.lib", "*.code"))
        state = {mode: hashes(root / mode / "lib/carrot") for mode in results}
        for n in range(args.rounds):
            for mode in (["source", "shipped"] if not n % 2 else ["shipped", "source"]):
                with tempfile.TemporaryDirectory(prefix="user-", dir=root) as user:
                    fresh = Path(user)
                    elapsed, log, out_hash = build(root / mode / driver.name, source, exe,
                                                   {**isolate(fresh), **extra_path, **policy}, args.release)
                    for package in ["std", "semver"]:
                        made = f"phase library code `{package}`:" in log
                        if made != (mode == "source"):
                            raise RuntimeError(f"unexpected {mode} native archive hit for {package}:\n{log}")
                    if mode == "shipped" and (fresh / "home/cache/std/libraries").exists():
                        raise RuntimeError("shipped build wrote library artifacts into the fresh user cache")
                    if sys.platform.startswith("linux") and out_hash != seed_hash:
                        raise RuntimeError(f"{mode} binary differs from source-built reference")
                    results[mode].append(round(elapsed, 2))
            if any(state[m] != hashes(root / m / "lib/carrot") for m in results):
                raise RuntimeError("installed compiler cache contents were changed")
        median = {mode: statistics.median(values) for mode, values in results.items()}
        native_bytes = sum(f.stat().st_size for f in cache.iterdir() if f.suffix in {".a", ".lib", ".code"})
        report = {"compiler_sha256": identity.split()[1], "profile": "release" if args.release else "dev",
                  "requested_direct": args.direct, "actual_direct_archives": [line.strip() for line in
                  seed_log.splitlines() if "direct archive `" in line],
                  "executable_sha256": seed_hash, "checked_executable_hash_parity": sys.platform.startswith("linux"), "shipped_archive_bytes": native_bytes,
                  "wall_ms": results, "median_wall_ms": median,
                  "shipped_delta_percent": 100 * (median["shipped"] / median["source"] - 1)}
    with args.output.open("x", encoding="utf-8") as file:
        json.dump(report, file, indent=2)
        file.write("\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
