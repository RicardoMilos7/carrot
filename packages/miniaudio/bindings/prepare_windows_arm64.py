#!/usr/bin/env python3
"""Prepare the exact miniaudio 0.11.23 header for a Windows ARM64 C build."""

import argparse
import hashlib
from pathlib import Path

SHA256 = "7e4f3f13c8fe66df2080ac3dd12a89193e3c2463cb7f067c798abd7331cd8ee6"
LIMIT = 8 * 1024 * 1024
ORIGINAL = b"            MA_ATOMIC_MSVC_ARM_INTRINSIC(dst, 0, order, _InterlockedExchange, ma_atomic_flag, long);"
REPLACEMENT = b"""            /* Preserve MA_ATOMIC_MSVC_ARM_INTRINSIC's order and discard the old flag. */
            switch (order)
            {
                case ma_atomic_memory_order_relaxed:
                    (void)_InterlockedExchange_nf((volatile long*)dst, 0);
                    break;
                case ma_atomic_memory_order_consume:
                case ma_atomic_memory_order_acquire:
                    (void)_InterlockedExchange_acq((volatile long*)dst, 0);
                    break;
                case ma_atomic_memory_order_release:
                    (void)_InterlockedExchange_rel((volatile long*)dst, 0);
                    break;
                default:
                    (void)_InterlockedExchange((volatile long*)dst, 0);
                    break;
            }"""


def prepare(source, output):
    with source.open("rb") as stream:
        body = stream.read(LIMIT + 1)
    if len(body) > LIMIT or hashlib.sha256(body).hexdigest() != SHA256:
        raise ValueError("expected the original pinned miniaudio 0.11.23 header")
    if body.count(ORIGINAL) != 1:
        raise ValueError("the reviewed Windows ARM64 flag clear no longer occurs exactly once")
    # Upstream expands a value-returning macro inside a void C function.
    # Preserve the surrounding header, its dual-license notice, and each
    # intrinsic's ordering. Write a new copy; never edit the pinned input.
    with output.open("xb") as stream:
        stream.write(body.replace(ORIGINAL, REPLACEMENT))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("header", type=Path)
    parser.add_argument("output", type=Path, help="a fresh miniaudio.h under an existing include directory")
    args = parser.parse_args()
    if args.output.name != "miniaudio.h":
        parser.error("output must be named miniaudio.h")
    try:
        prepare(args.header, args.output)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
