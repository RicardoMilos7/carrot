"""Writes packages/crypto/src/password_vectors.txt, known answers from other implementations.

BLAKE2b and scrypt come from Python's hashlib, Argon2 from argon2-cffi (the reference C library), bcrypt from the
`bcrypt` package (OpenBSD's code), and PBKDF2 from hashlib. Run it from the repository root in a temporary
environment:

    uv run --no-project --with argon2-cffi==25.1.0 --with bcrypt==5.0.0 python tests/crypto/password/generate.py

Every value is drawn from a fixed seed, so a rerun writes the same file. Lines:

    blake2b|key hex|message hex|digest length|digest hex
    verify|password hex|encoded hash
"""

import base64
import hashlib
import pathlib
import random

import argon2.low_level
import bcrypt

rng = random.Random(1510)
out = []


def data(n):
    return rng.randbytes(n)


def b64(raw):
    return base64.b64encode(raw).decode().rstrip("=")


def verify(password, encoded):
    out.append(f"verify|{password.hex()}|{encoded}")


for n in [0, 1, 3, 127, 128, 129, 255, 256, 257, 1000]:
    for key_len, size in [(0, 64), (0, 32), (32, 32), (64, 1), (1, 20)]:
        key, msg = data(key_len), data(n)
        digest = hashlib.blake2b(msg, key=key, digest_size=size).hexdigest()
        out.append(f"blake2b|{key.hex()}|{msg.hex()}|{size}|{digest}")

types = [argon2.low_level.Type.ID, argon2.low_level.Type.I, argon2.low_level.Type.D]
for kind in types:
    for m, t, p, length, plen, slen in [
        (8, 1, 1, 32, 8, 8),
        (32, 3, 4, 32, 0, 16),
        (64, 2, 1, 16, 70, 16),
        (100, 1, 3, 65, 20, 32),
        (1024, 2, 2, 32, 12, 16),
        (4096, 1, 1, 100, 200, 16),
        (600, 4, 1, 64, 1, 16),
    ]:
        password, salt = data(plen), data(slen)
        encoded = argon2.low_level.hash_secret(password, salt, t, m, p, length, kind, version=19)
        verify(password, encoded.decode())

for ln, r, p, length, plen in [(1, 1, 1, 32, 0), (4, 1, 1, 32, 8), (6, 2, 3, 32, 20), (8, 8, 1, 64, 100), (10, 4, 2, 32, 5)]:
    password, salt = data(plen), data(16)
    key = hashlib.scrypt(password, salt=salt, n=1 << ln, r=r, p=p, dklen=length, maxmem=1 << 27)
    verify(password, f"$scrypt$ln={ln},r={r},p={p}${b64(salt)}${b64(key)}")


def text(n):
    return bytes(rng.randrange(1, 256) for _ in range(n))


for n in [0, 1, 8, 31, 71, 72]:
    for cost in [4, 5]:
        password = text(n)
        salt = bcrypt.gensalt(cost)
        # gensalt draws from the system; take the salt from the fixed seed instead.
        alphabet = "./ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"
        body = "".join(alphabet[rng.randrange(64)] for _ in range(21)) + alphabet[rng.randrange(4) * 16]
        salt = salt[:7] + body.encode()
        verify(password, bcrypt.hashpw(password, salt).decode())

for name, rounds in [("sha256", 1), ("sha256", 1000), ("sha512", 3)]:
    password, salt = data(24), data(16)
    key = hashlib.pbkdf2_hmac(name, password, salt, rounds, 32)
    verify(password, f"$pbkdf2-{name}$i={rounds},l=32${b64(salt)}${b64(key)}")

path = pathlib.Path("packages/crypto/src/password_vectors.txt")
path.write_bytes(("\n".join(out) + "\n").encode())
print(len(out), "vectors")
