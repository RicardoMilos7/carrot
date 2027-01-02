#!/usr/bin/env python3
"""Differential P-256 ECDH test against OpenSSL using only deterministic public test scalars."""

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "packages/x509/src/p256_vectors.txt"
ORDER = int("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551", 16)
# SEC 1 ECPrivateKey with version 1 and the named P-256 curve parameters, no cached public point.
KEY_PREFIX = bytes.fromhex("30310201010420")
KEY_SUFFIX = bytes.fromhex("a00a06082a8648ce3d030107")
# DER SubjectPublicKeyInfo for id-ecPublicKey, prime256v1, a 65-byte uncompressed point.
SPKI_PREFIX = bytes.fromhex("3059301306072a8648ce3d020106082a8648ce3d030107034200")


def run(*args, **kwargs):
    return subprocess.run([str(x) for x in args], check=True, capture_output=True, timeout=300, **kwargs).stdout


def key_file(root, scalar):
    key = root / "private.der"
    key.write_bytes(KEY_PREFIX + scalar + KEY_SUFFIX)
    return key


def public(root, scalar):
    key = key_file(root, scalar)
    spki = run("openssl", "pkey", "-inform", "DER", "-in", key, "-pubout", "-outform", "DER")
    if len(spki) != len(SPKI_PREFIX) + 65 or not spki.startswith(SPKI_PREFIX) or spki[len(SPKI_PREFIX)] != 4:
        raise RuntimeError("unexpected OpenSSL P-256 public-key encoding")
    return spki[len(SPKI_PREFIX):]


def exchange(root, scalar, point):
    key = key_file(root, scalar)
    peer = root / "peer.der"
    peer.write_bytes(SPKI_PREFIX + point)
    return run("openssl", "pkeyutl", "-derive", "-keyform", "DER", "-inkey", key, "-peerkey", peer, "-peerform", "DER")


def cases(root):
    count = 0
    for line in FIXTURE.read_text().splitlines():
        n, d, q, own, result = line.split("|")
        d, q, own, result = map(bytes.fromhex, (d, q, own, result))
        if int(n) != count or len(d) != 32 or len(q) != 65 or len(result) != 32:
            raise RuntimeError(f"bad NIST fixture record {n}")
        if public(root, d) != own or exchange(root, d, q) != result:
            raise RuntimeError(f"NIST vector {n} disagrees with OpenSSL")
        yield d, q, own, result
        count += 1
    if count != 25:
        raise RuntimeError(f"expected 25 NIST cases, got {count}")
    # Test subgroup endpoints, leading zero scalars and independent arbitrary deterministic public test values.
    scalars = [1, 2, 255, 256, ORDER - 1]
    scalars += [int.from_bytes(hashlib.sha256(f"carrot-p256-case-{i}".encode()).digest(), "big") % (ORDER - 1) + 1
                for i in range(7)]
    # Final scalar is paired with the generator (first scalar 1) below. Its shared x begins with a zero byte.
    scalars.append(379)
    vals = [d.to_bytes(32, "big") for d in scalars]
    points = [public(root, d) for d in vals]
    for i, d in enumerate(vals):
        j = (i + 1) % len(vals)
        q = points[j]
        result = exchange(root, d, q)
        if len(result) != 32 or exchange(root, vals[j], points[i]) != result:
            raise RuntimeError(f"OpenSSL did not agree in both directions for test pair {i}")
        yield d, q, points[i], result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--carrot", required=True, type=Path)
    p.add_argument("--packages", type=Path, default=ROOT / "packages")
    args = p.parse_args()
    if not shutil.which("openssl"):
        p.error("the OpenSSL command is required for this independent reference test")
    with tempfile.TemporaryDirectory(prefix="carrot-p256-oracle-") as temporary:
        root = Path(temporary)
        expected = list(cases(root))
        inputs = root / "cases.txt"
        inputs.write_text("".join(f"{d.hex()}|{q.hex()}\n" for d, q, _, _ in expected))
        want = [f"{own.hex()}|{z.hex()}" for _, _, own, z in expected]
        print(run("openssl", "version").decode().strip())
        for profile in ("dev", "release"):
            binary = root / (profile + (".exe" if os.name == "nt" else ""))
            env = dict(os.environ, CARROT_HOME=str(root / (profile + "-home")), CARROT_PACKAGES=str(args.packages.resolve()),
                       CARROT_TARGET_DIR=str(root / (profile + "-target")))
            try:
                run(args.carrot.resolve(), "build", "--backend", "llvm", "--profile", profile, "--offline", "-j1",
                    "-o", binary, ROOT / "tests/x509/p256_oracle.ct", env=env)
                actual = run(binary, inputs, env=env).decode().splitlines()
            except subprocess.CalledProcessError as e:
                raise RuntimeError(f"{profile} failed: {e.stderr.decode(errors='replace')}") from e
            if actual != want:
                for i, (a, b) in enumerate(zip(actual, want)):
                    if a != b:
                        raise RuntimeError(f"{profile}: P-256 public/shared mismatch at case {i}")
                raise RuntimeError(f"{profile}: expected {len(want)} output rows, received {len(actual)}")
            print(f"{profile}: {len(actual)} public points and shared secrets match OpenSSL")


if __name__ == "__main__":
    main()
