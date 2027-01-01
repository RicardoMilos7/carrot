#!/usr/bin/env python3
"""One-shot pure-Carrot versus the C zlib behind Python, with independent decode checks."""

import argparse
import csv
import hashlib
import os
from pathlib import Path
import platform
import statistics
import subprocess
import sys
import tempfile
import time
import zlib

try:
    import resource  # POSIX only; the native Windows smoke still records wall time.
except ImportError:
    resource = None

ROOT = Path(__file__).resolve().parents[2]
FORMATS = {"deflate": -15, "gzip": 31, "zlib": 15}
LEVELS = (1, 6, 9)


def fill(seed, size):
    return (seed * ((size + len(seed) - 1) // len(seed)))[:size]


def corpora(size, stress=False):
    fixtures = ROOT / "tests/compress/inputs"
    # Text and x86-like binary come from the independent existing DEFLATE fixtures; the latter is
    # synthetic opcode-shaped data, not a measured native object file. Both span multiple blocks.
    source = b"\n".join(p.read_text(encoding="utf-8").encode("utf-8") for p in sorted((ROOT / "std/src").glob("*.ct")))
    binary = (fixtures / "mixed.bin").read_bytes() + (fixtures / "x86.bin").read_bytes()
    random = b"".join(hashlib.sha256(i.to_bytes(8, "little")).digest() for i in range((size + 31) // 32))
    result = {
        "text": fill((fixtures / "text.bin").read_bytes(), size),
        "source": fill(source, size),
        "binary": fill(binary, size),
        "random": random[:size],
    }
    if stress:
        # Many nearly matching records share 63 prefix bytes and a byte after the differing field. The first
        # record of the same group in a window can extend one byte farther; the others must not be rescanned.
        prefix = hashlib.sha512(b"carrot-deflate-near-match").digest()[:63]
        records = bytearray()
        for i in range((size + 95) // 96):
            records += prefix + bytes((i % 128, (i // 128) % 2)) + hashlib.sha256(i.to_bytes(8, "little")).digest()[:31]
        result["near-match"] = bytes(records[:size])
    return result


def build(compiler, packages, work, name):
    binary = work / (name + (".exe" if os.name == "nt" else ""))
    env = dict(os.environ, CARROT_HOME=str(work / (name + "-home")), CARROT_PACKAGES=str(packages.resolve()),
               CARROT_TARGET_DIR=str(work / (name + "-target")))
    subprocess.run([str(compiler.resolve()), "build", "--release", "--backend", "llvm", "--offline", "-j1",
                    "-o", str(binary), str(Path(__file__).with_name("encode.ct"))], env=env, check=True, stdout=sys.stderr)
    return binary


def encode(which, binary, level, format, source, packed_file, data):
    if which == "reference":
        cpu_start = time.process_time_ns()
        start = time.perf_counter_ns()
        worker = zlib.compressobj(level, zlib.DEFLATED, FORMATS[format])
        packed = worker.compress(data) + worker.flush()
        nanos = time.perf_counter_ns() - start
        cpu_ns = time.process_time_ns() - cpu_start
    else:
        if resource:
            before = resource.getrusage(resource.RUSAGE_CHILDREN)
        out = subprocess.run([str(binary.resolve()), format, str(level), str(source), str(packed_file)],
                             capture_output=True, check=True, text=True, timeout=60)
        if resource:
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
            cpu_ns = round((after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime) * 1e9)
        else:
            cpu_ns = ""
        nanos, count = map(int, out.stdout.strip().split(","))
        packed = packed_file.read_bytes()
        if count != len(packed):
            raise RuntimeError(f"{which} reported {count} bytes, actually wrote {len(packed)}")
    decoder = zlib.decompressobj(FORMATS[format])
    actual = decoder.decompress(packed) + decoder.flush()
    if not decoder.eof or decoder.unused_data or decoder.unconsumed_tail or actual != data:
        raise RuntimeError(f"{which}/{format}/{level} failed independent complete-stream decode")
    if nanos <= 0:
        raise RuntimeError("nonpositive compression time")
    return nanos, cpu_ns, packed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, help="compiler to build candidate (and baseline packages, if given)")
    parser.add_argument("--candidate-packages", type=Path, default=ROOT / "packages")
    parser.add_argument("--baseline-packages", type=Path)
    parser.add_argument("--candidate-bin", type=Path, help="previously built encode.ct executable")
    parser.add_argument("--baseline-bin", type=Path, help="previously built encode.ct executable")
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--size", type=int, default=262144)
    parser.add_argument("--smoke", action="store_true", help="small complete matrix with generous CI guardrails")
    parser.add_argument("--stress", action="store_true", help="also measure the synthetic near-match hash-chain corpus")
    parser.add_argument("--corpus", action="append", choices=["text", "source", "binary", "random", "near-match"],
                        help="measure only these corpora (repeatable)")
    args = parser.parse_args()
    if not args.candidate_bin and not args.carrot:
        parser.error("--carrot or --candidate-bin is required")
    if args.baseline_packages and not args.carrot:
        parser.error("--baseline-packages requires --carrot")
    if args.size <= 0 or args.samples <= 0:
        parser.error("--size and --samples must be positive")
    size = 65536 if args.smoke else args.size
    samples = 1 if args.smoke else args.samples
    print(f"C zlib {zlib.ZLIB_RUNTIME_VERSION}; {platform.platform()}; bytes/case={size}; samples={samples}", file=sys.stderr)
    with tempfile.TemporaryDirectory(prefix="carrot-deflate-bench-") as temporary:
        work = Path(temporary)
        builds = {"candidate": args.candidate_bin or build(args.carrot, args.candidate_packages, work, "candidate")}
        if args.baseline_bin or args.baseline_packages:
            builds["baseline"] = args.baseline_bin or build(args.carrot, args.baseline_packages, work, "baseline")
        builds["reference"] = None
        writer = csv.writer(sys.stdout)
        writer.writerow(["corpus", "bytes", "input_sha256", "format", "level", "sample", "order", "implementation",
                         "ns", "cpu_ns", "packed_bytes", "packed_sha256", "mib_per_s", "packed_ratio"])
        stress = args.stress or args.smoke or "near-match" in (args.corpus or [])
        for corpus, data in corpora(size, stress).items():
            if args.corpus and corpus not in args.corpus:
                continue
            source = work / "input.bin"
            source.write_bytes(data)
            digest = hashlib.sha256(data).hexdigest()
            for format in FORMATS:
                for level in LEVELS:
                    first = {}
                    times = {key: [] for key in builds}
                    for sample in range(samples + 1):  # warm-up excluded from recorded samples
                        order = list(builds) if sample % 2 == 0 else list(reversed(builds))
                        for index, key in enumerate(order):
                            nanos, cpu_ns, packed = encode(key, builds[key], level, format, source, work / "packed.bin", data)
                            previous = first.setdefault(key, packed)
                            if previous != packed:
                                raise RuntimeError(f"{key}/{corpus}/{format}/{level} emitted nondeterministic bytes")
                            if key == "candidate" and "baseline" in first and first["baseline"] != packed:
                                raise RuntimeError(f"{corpus}/{format}/{level} changed the old Carrot stream bytes")
                            if key == "baseline" and "candidate" in first and first["candidate"] != packed:
                                raise RuntimeError(f"{corpus}/{format}/{level} changed the old Carrot stream bytes")
                            if args.smoke:
                                # A loose upper time bound catches pathological regressions/hangs on hosted CI;
                                # native performance ratios are evidence to review, not cross-machine gates.
                                if nanos > 2_000_000_000 or len(packed) > size + 1024:
                                    raise RuntimeError(f"{key}/{corpus}/{format}/{level} exceeds smoke budget")
                            if sample:
                                times[key].append(nanos)
                                writer.writerow([corpus, size, digest, format, level, sample, index, key,
                                                 nanos, cpu_ns, len(packed), hashlib.sha256(packed).hexdigest(),
                                                 f"{size * 1e9 / nanos / 1048576:.6f}", f"{len(packed) / size:.8f}"])
                    medians = ", ".join(f"{key}={statistics.median(values) / 1e6:.3f}ms" for key, values in times.items())
                    print(f"{corpus}/{format}/{level}: {medians}", file=sys.stderr)


if __name__ == "__main__":
    main()
