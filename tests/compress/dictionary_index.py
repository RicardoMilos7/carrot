"""Writes packages/compress/src/brotli_dictionary_index.bin from brotli_dictionary.bin.

The encoder looks words up by the hash of their first four bytes. The index is computed here once rather than by every
encoder: little-endian `u16` heads for the 2^15 hash values, a `u16` next for each of the 13,504 words, and each
word as `length << 11 | index`. Entry ids are 1-based and 0 ends a chain.

    python tests/compress/dictionary_index.py
"""

import pathlib
import struct

BITS = [0, 0, 0, 0, 10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5]

src = pathlib.Path("packages/compress/src")
words = (src / "brotli_dictionary.bin").read_bytes()
offsets, at = {}, 0
for length in range(4, 25):
    offsets[length] = at
    at += length << BITS[length]
assert at == len(words) == 122784

head = [0] * (1 << 15)
nexts, entries = [], []
# The longest words first, so that each chain, filled from its head, tries the shortest last.
for length in range(24, 3, -1):
    for index in range((1 << BITS[length]) - 1, -1, -1):
        four = words[offsets[length] + index * length :][:4]
        h = (struct.unpack("<I", four)[0] * 0x9E3779B1 & 0xFFFFFFFF) >> 17
        nexts.append(head[h])
        entries.append((length << 11) | index)
        head[h] = len(entries)

assert len(entries) == 13504 and max(entries) < 65536
(src / "brotli_dictionary_index.bin").write_bytes(struct.pack(f"<{len(head) + 2 * len(entries)}H", *head, *nexts, *entries))
