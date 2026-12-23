#!/usr/bin/env python3
"""Compare Carrot's public UTF-8 result and error offset with Python's strict decoder, offline."""
import argparse
import itertools
import os
from pathlib import Path
import random
import struct
import subprocess
import tempfile


def cases():
    edges = [0, 1, 2, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 512]
    yield b""
    for i in range(256):
        yield bytes([i])
    for a, b in itertools.product(range(256), repeat=2):
        yield b"x" * edges[(a + b) % len(edges)] + bytes([a, b])
    # Four-byte boundaries, truncation and the Unicode maximum; include cutoffs just inside a
    # continuation-byte range as well as overlongs, surrogates, and invalid lead/continuation bytes.
    leads = [0x80, 0xBF, 0xC0, 0xC1, 0xC2, 0xDF, 0xE0, 0xE1, 0xEC, 0xED, 0xEF, 0xF0, 0xF1, 0xF4, 0xF5, 0xFF]
    tails = [0x00, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xFF]
    for length in (2, 3):
        for lead in leads:
            for k, tail in enumerate(itertools.product(tails, repeat=length)):
                yield b"a" * edges[k % len(edges)] + b"\xc3\xa9" + bytes((lead, *tail))
    rng = random.Random(2033)
    for _ in range(2000):
        units = [rng.choice(["a", "\0", "z", "é", "€", "🥕", "\U0010ffff"]).encode() for _ in range(rng.randrange(1, 64))]
        text = b"".join(units)
        yield text
        k = rng.randrange(len(text))
        yield text[:k] + bytes([rng.randrange(256)]) + text[k + 1:]
        yield text[:k]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path, required=True)
    opts = parser.parse_args()
    exe = opts.compiler.resolve()
    with tempfile.TemporaryDirectory(prefix="carrot-utf8-oracle-") as temp:
        out = Path(temp)
        fixture = out / "records.bin"
        expected = []
        with fixture.open("wb") as records:
            for b in cases():
                records.write(struct.pack("<H", len(b)) + b)
                try:
                    b.decode("utf-8", "strict")
                    expected.append(-1)
                except UnicodeDecodeError as err:
                    expected.append(err.start)
        env = dict(os.environ, CARROT_CPU="generic", CARROT_HOME=str(out / "home"), CARROT_TARGET_DIR=str(out / "target"))
        for profile in ("debug", "release"):
            app = out / (profile + (".exe" if os.name == "nt" else ""))
            args = [str(exe), "build", "--backend", "llvm", "--offline", "-j1"]
            if profile == "release":
                args.append("--release")
            subprocess.run([*args, "-o", str(app), str(Path(__file__).with_name("utf8-oracle.ct").resolve())], env=env, check=True)
            result = subprocess.run([str(app), str(fixture)], check=True, stdout=subprocess.PIPE)
            offsets = [int(x) for x in result.stdout.splitlines()]
            if len(offsets) != len(expected):
                raise RuntimeError(f"{profile}: got {len(offsets)} offsets for {len(expected)} records")
            for n, (got, want) in enumerate(zip(offsets, expected)):
                if got != want:
                    raise RuntimeError(f"{profile}: record {n}: got {got}, Python reports {want}")
            print(f"{profile}: {len(offsets)} UTF-8 results and first-error offsets match")


if __name__ == "__main__":
    main()
