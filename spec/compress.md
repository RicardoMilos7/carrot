# Compress

The compress package (stage 3, issue #265; `packages/compress`). It is an ordinary official package (`spec/packages.md`,
PKG15-PKG18) written entirely in Carrot, so this page says what each format accepts, produces, and reports, and which
tests witness each rule. The rule IDs are CMP1-CMP19. The package documentation, `packages/compress/README.md`,
repeats the decisions for users.

Every rule is witnessed by the fixtures under `tests/compress/` (run by `carrot_test_driver check_compress`), by the conformance
cases in `tests/s3_compress/`, or by the `test` items and documentation examples in `packages/compress/src` (run by
`carrot_test_driver check_source_tests`).

## CMP1. Scope (decision)

The package is pure Carrot and links no C library (issue #265 weighed wrapping zlib, libzstd, and the others: each is a
native dependency on every platform, and a C library's memory errors are outside what the compiler checks). It
provides:

| Format | Module | Decoder | Encoder |
| --- | --- | --- | --- |
| DEFLATE (RFC 1951) | `deflate` | CMP5 | CMP6 |
| Deflate64 (zip method 9) | `deflate64` | CMP5 | none |
| zlib (RFC 1950) | `zlib` | CMP7 | CMP7 |
| gzip (RFC 1952) | `gzip` | CMP8 | CMP8 |
| LZ4 block and frame | `lz4` | CMP9 | CMP9 |
| Snappy raw and framed | `snappy` | CMP10 | CMP10 |
| Zstandard (RFC 8878) | `zstd` | CMP11 | CMP12 |
| Brotli (RFC 7932) | `brotli` | CMP13 | CMP19 |
| LZMA (`.lzma`) | `lzma` | CMP14 | none |
| xz | `xz` | CMP15 | none |
| bzip2 | `bzip2` | CMP16 | CMP16 |
| Unix `compress` (`.Z`) | `lzw` | CMP17 | CMP17 |

LZMA and xz are decoded only: reading archives needs their decoders, and their encoders are large. A decode-only
module has no `compress` function, so calling one is `E0002` (`tests/s3_compress/decode_only`).

## CMP2. Errors

Every fallible function reports `CompressError`: `Corrupt { format, detail }`, `Truncated { format }`,
`Checksum { format }`, `Unsupported { format, feature }`, or `Io(IoError)`. Its message names the format
(`corrupt gzip data: the checksum does not match`). A streaming type reports through `Read` and `Write`, so it gives
`to_io()`: `Io` keeps its value, `Truncated` is `IoError.UnexpectedEof`, and the rest are an `IoError.Read` of kind
`InvalidData` whose path is the message. Decoding never panics on bad input: every damaged vector in
`tests/compress/vectors.txt` (`!error`) is an error, whole and through the reader.

## CMP3. Checksums

`checksum` has `crc32` (IEEE, reflected), `crc32c` (Castagnoli), `crc64` (ECMA-182 reflected, the xz check),
`adler32`, `xxh32(data, seed)`, and `xxh64(data, seed)`, and the incremental `Crc32`, `Adler32`, `Xxh32`, and `Xxh64`
with `update` and `value`. A format's checksum is always verified; a mismatch is `Checksum`, even when the data decoded.
Witnessed by `tests/compress/checksums.kat` (answers from the plain implementations in `carrot_test_driver regen_compress`, anchored to
the published check values) and by the damaged vectors.

## CMP4. Streaming

Each decoder pulls its input through a buffered source over any `Read` and decodes into a window that keeps only what
the format can refer back to, so a reader's memory is bounded by the format's window, not the stream's length. Each
format has a one-shot `decompress(data: [u8]): Result<List<u8>, CompressError>` and a reader (`GzipReader.new(inner)`
and so on) that implements `Read`; each encoder has a one-shot `compress(data, level)` and a writer
(`GzipWriter.new(inner)` or `with_level(inner, level)`) that implements `Write` and whose `finish()` ends the stream and
returns the inner writer. `flush` on the DEFLATE, gzip, zlib, Zstandard, and Brotli writers is a sync flush: it ends
the current block so that everything written so far can be decoded from the bytes emitted so far, and the stream goes
on. A reader of those five formats returns the bytes it has already decoded before it asks its input for more, so a
flushed, unfinished stream (server-sent events, a streamed page) yields every flushed chunk; only reading past them is
`Truncated`. Witnessed by `flush_tests.ct`. Without `flush`, the streaming forms give the same bytes as the one-shot forms for every read and write size:
the runner decodes every vector at reads of 7 and 65,536 bytes and writes every input in pieces of 1, 4, 13, 40, ...
bytes.

## CMP5. DEFLATE decoding

Stored, fixed, and dynamic Huffman blocks, with the 32 KiB window. Incomplete or oversubscribed code tables, a distance
before the start of the output, a stored block whose length does not match its complement, and the reserved block type
are `Corrupt`; input that ends inside a block is `Truncated`.

Deflate64 (`deflate64.decompress`, `Deflate64Reader`), PKWARE's extension that zip method 9 uses, is the same decoder
with a 64 KiB window, distance codes 30 and 31 (base distances 32,769 and 49,153, with 14 extra bits), and length code
285 standing for 3 plus 16 extra bits instead of 258. There is no Deflate64 encoder. Witnessed by the vectors 7-Zip
writes (`far.d64` holds a match 34,000 bytes back, which plain DEFLATE rejects) and the `test` items in `deflate64.ct`.

## CMP6. DEFLATE encoding

`level` 0 writes stored blocks; 1-9 find matches with hash chains over the 32 KiB window, with zlib's search limits per
level, greedily at 1-3 and lazily at 4-9, and write each block stored, with fixed codes, or with dynamic codes,
whichever is smallest. The search compares the first two bytes and the bytes around the current best length,
which a longer match must share; it reuses the query bytes across candidates and skips a search whose previous match
cannot be beaten by the remaining input. The match limits, candidate order, ties and emitted bytes do not change.
The one-shot raw, gzip and zlib writers transfer the completed output buffer rather than copying the whole compressed
stream, with wrapper headers written into that buffer before encoding (#2178).
The output is read by zlib (`carrot_test_driver check_compress` decodes every encoder's output with Python's `zlib`).
The [DEFLATE benchmark](../benches/deflate/README.md) measures levels 1, 6 and 9 across text, source, binary and random
inputs against the C zlib reference, checks deterministic complete streams and records throughput and ratios.
`python benches/deflate/measure.py --carrot target/ci/carrot --smoke` runs a complete small matrix in CI.

## CMP7. zlib

A two-byte header (the method must be deflate, and the header check must hold), a DEFLATE stream, and the big-endian
Adler-32 of the data. A preset dictionary (`FDICT`) is `Unsupported`.

## CMP8. gzip

A file is one or more members; it decodes to their concatenation, as `gzip -d` does. A member's header may carry
`FEXTRA`, `FNAME`, `FCOMMENT`, and `FHCRC` (skipped, not checked); reserved flags are `Corrupt`; the trailer's CRC-32 and length mod 2^32 are checked. A method
other than deflate is `Unsupported`. The writer writes one member with no name and no time.

## CMP9. LZ4

The block format (`compress_block`, `decompress_block(data, max_size)`) and the frame format (magic `0x184D2204`):
linked or independent blocks, block and content checksums (xxHash32), the content size, skippable frames, and the
legacy format of `lz4 -l`. A frame version other than 1 and a dictionary ID are `Unsupported`. Level 1 is the fast
encoder; 2-9 search deeper. Frames written here use independent 4 MiB blocks with a content checksum.

## CMP10. Snappy

The raw format (`compress`, `decompress`, `decompressed_len`) and the framing format (`compress_framed`,
`decompress_framed`, `SnappyReader`, `SnappyWriter`): the stream identifier, compressed and uncompressed chunks with
the masked CRC-32C, and padding and skippable chunks. A framed stream must start with its identifier, so empty input is
`Truncated`; an empty stream is the identifier alone. A reserved unskippable chunk is `Unsupported`.

## CMP11. Zstandard decoding

Frames with or without the content size and checksum, several frames and skippable frames in a row, raw, RLE, and
compressed blocks, Huffman-coded literals (including repeated tables and four streams), FSE-coded sequences with
predefined, RLE, repeated, and described tables, and the repeat offsets. Dictionaries are `Unsupported`, and so is a
window larger than 2 GiB.

## CMP12. Zstandard encoding

`level` 1-19 (default 3) writes one frame with the content size and an xxHash64 checksum. Matches come from hash
chains over the window, greedily at levels 1-2 and with one step of lazy evaluation above; literals are Huffman-coded
when that is smaller, sequences use the predefined FSE tables or tables built for the block, whichever costs less, and
a block that would not shrink is stored raw. The encoder is simpler than the reference's, so its ratio is lower at a given
level; its output is read by the reference decoder (`carrot_test_driver check_compress`, through `compression.zstd` or
`zstandard`).

## CMP13. Brotli decoding

The whole of RFC 7932: meta-blocks (compressed, uncompressed, and metadata), prefix codes (simple and complex), block
switching, context modelling for literals and distances, the static dictionary with its 121 transforms, and window
sizes up to 16 MiB. The large-window extension (not in RFC 7932) is `Unsupported`.

## CMP14. LZMA

The LZMA decoder and the LZMA2 chunk layer shared with xz, and the `.lzma` format: a 13-byte header (properties,
dictionary size, and the uncompressed size or "unknown", in which case the end marker ends the data).

## CMP15. xz

Streams one after another with stream padding, blocks with their headers and filter chains (LZMA2 last, delta and the
branch converters for x86, PowerPC, IA-64, ARM, ARM-Thumb, SPARC, ARM64, and RISC-V before it), the CRC32, CRC64, and
SHA-256 checks or none, and the index, which is checked against the blocks.

## CMP16. bzip2

Streams one after another; the block CRCs and the stream CRC are checked. `level` 1-9 is the block size in units of
100,000 bytes. Randomised blocks (written only by bzip2 0.9.0) are `Unsupported`.

## CMP17. LZW

The `.Z` format of Unix `compress`: a three-byte header (magic `1F 9D` and the largest code width), codes of 9 up to
16 bits in groups of eight, and the block mode's clear code. The encoder's `level` is the largest code width (9-16).
The LZW of GIF and TIFF is a different variant and is not this format.

## CMP19. Brotli encoding

`brotli.compress(data, level)` (default 5) and `BrotliWriter` write RFC 7932 streams at levels 0-9 (a higher level is
9), in three tiers: 0-3 greedy matching, for responses made on the fly; 4-6 lazy matching with literal context
modelling, and from 5 the static dictionary; 7-9 deeper searches, for files compressed once. The window grows with the
level from 18 to 22 bits. A meta-block is stored raw when compressing would not shrink it, and a small one may use a
flat literal code. The dictionary is used with the identity transforms only, optionally after a space. The encoder does
not split blocks or model distance contexts, so its ratio is well below the reference's at its higher qualities; at
levels 4-6 it beats gzip level 6 on HTML, JSON, and JavaScript. Every output is read by the package's decoder
(`brotli_enc.ct`), and the golden streams of `tests/compress/brotli_golden` are both reproduced byte for byte by the
runner and were read by the reference decoder when they were written (`tests/compress/brotli_golden.py`). The index of
the static dictionary is `brotli_dictionary_index.bin`, made by `tests/compress/dictionary_index.py`.

## CMP18. Fixtures (verification)

`carrot_test_driver regen_compress` writes the fixtures: eight inputs made by a fixed generator (empty, one byte, text,
zeros, random bytes, a mix, x86-like code, and random bytes repeated past 32 KiB), about 200 vectors compressed by the
reference implementations (Python's `gzip`, `zlib`, `bz2`, and `lzma`, the `gzip` command, the `zstandard`, `lz4`,
`python-snappy`, `brotli`, and `ncompress` bindings of the reference C libraries, and 7-Zip for Deflate64) at several
levels and options, 20 damaged vectors, and the checksum answers. `--check` needs only the standard library. The runner in `tests/compress/runner` decodes every vector whole
and streamed, computes every checksum, and round-trips every input through every encoder and writer;
`carrot_test_driver check_compress` runs it, has the reference decoders read what the encoders wrote, and checks that a damaged
copy of a vector and a wrong answer are noticed. `tests/s3_compress/streams` is the conformance case.
