# compress

Compression formats and checksums in pure Carrot (issue #265; `spec/compress.md`). It is an official package: it ships
with the compiler, and `use compress` loads it with no manifest entry. It links no C library.

```carrot
use compress
use compress.gzip
```

## What it provides

Each format is a module with a one-shot `decompress` (and `compress` where there is an encoder), and streaming types
that implement `Read` and `Write`, so they compose with files, sockets, and each other.

| Format | Module | Decode | Encode | Streaming |
| --- | --- | --- | --- | --- |
| DEFLATE (RFC 1951) | `deflate` | yes | levels 0-9 | `DeflateReader`, `DeflateWriter` |
| Deflate64 (zip method 9) | `deflate64` | yes | no | `Deflate64Reader` |
| zlib (RFC 1950) | `zlib` | yes | levels 0-9 | `ZlibReader`, `ZlibWriter` |
| gzip (RFC 1952), several members | `gzip` | yes | levels 0-9 | `GzipReader`, `GzipWriter` |
| Zstandard (RFC 8878), several frames | `zstd` | full | levels 1-19 (a simpler encoder than the reference's) | `ZstdReader`, `ZstdWriter` |
| LZ4 frame and block | `lz4` | yes | level 1 fast, 2-9 deeper search | `Lz4Reader`, `Lz4Writer` |
| Snappy raw and framed | `snappy` | yes | yes | `SnappyReader`, `SnappyWriter` (framed) |
| Brotli (RFC 7932) | `brotli` | yes | levels 0-9 (default 5) | `BrotliReader`, `BrotliWriter` |
| xz, with the delta filter and every branch converter (x86, ARM, ARM-Thumb, ARM64, PowerPC, IA-64, SPARC, RISC-V) | `xz` | yes | no | `XzReader` |
| LZMA (`.lzma`, "LZMA alone") | `lzma` | yes | no | `LzmaReader` |
| bzip2 | `bzip2` | yes | levels 1-9 | `Bzip2Reader`, `Bzip2Writer` |
| Unix `compress` LZW (`.Z`) | `lzw` | yes | 9-16 bit codes | `LzwReader`, `LzwWriter` |

The checksums are in `checksum`: `crc32`, `crc32c`, `crc64` (the xz check), `adler32`, `xxh32`, and `xxh64`, with
the incremental `Crc32`, `Adler32`, `Xxh32`, and `Xxh64`.

`flush` on the DEFLATE, gzip, zlib, Zstandard, and Brotli writers is a sync flush, so a server can compress
server-sent events or a page chunk by chunk and the client can decode each chunk as it arrives.

The DEFLATE, gzip and zlib one-shot encoders transfer their finished buffers without a second full-stream copy.
The hash-chain search keeps the same level parameters and deterministic stream bytes. See the repository's
`benches/deflate/README.md` for measured release throughput, output ratios and the reference zlib comparison.

For HTTP, Brotli levels 4-6 give smaller bodies than gzip level 6 (about 85-99% of its size on HTML, JSON, and
JavaScript samples) at a lower speed; levels 0-3 are the fast ones, 7-9 are for files compressed once.

Every failure is a `CompressError`: `Corrupt`, `Truncated`, `Checksum`, `Unsupported`, or `Io`. Through `Read` and
`Write` it becomes an `IoError` (`to_io`): a truncated stream is `IoError.UnexpectedEof`.

```carrot
use compress
use compress.gzip
use compress.{GzipReader, ZstdWriter}

fn main() {
    let text = "the same words, the same words, the same words".as_bytes()

    // One shot.
    let packed = gzip.compress(text, 9)
    let back = gzip.decompress(packed.as_slice()).unwrap()
    println("{} -> {} -> {}", text.len(), packed.len(), back.len())

    // Streaming: a writer wraps any `Write`, a reader any `Read`.
    let mut writer = ZstdWriter.new(Cursor.empty())
    writer.write_all(text).unwrap()
    let frame = writer.finish().unwrap().into_inner()
    println("zstd frame: {} bytes", frame.len())

    let mut reader = GzipReader.new(Cursor.new(packed))
    println("{}", reader.read_to_string().unwrap())
}
```

## Decisions

- **Pure Carrot, no C libraries.** Wrapping zlib, libzstd, and the others would be faster to write, but each is a
  native dependency to build and link on every platform, and a C library's memory errors are outside what the
  compiler checks. The decoders are ports of the format specifications, checked against vectors written by the
  reference implementations (`tests/compress`).
- **Decoders cover the formats as written; some encoders are absent or simpler.** The gaps are named in
  `spec/compress.md`: Zstandard and zlib dictionaries, Brotli's large-window extension, and bzip2's randomised blocks
  are `Unsupported`. xz, LZMA, and Deflate64 have no encoder: their decoders are what reading archives needs. The
  Brotli encoder does not split blocks, so its ratio at high levels is well below the reference's.
  The Zstandard encoder writes valid frames with a simpler match finder than the reference's, so its ratio is lower.
- **Checksums are always verified.** A stream whose CRC, Adler-32, xxHash, or xz check does not match is
  `CompressError.Checksum`, even when the data looked fine.
- **Streaming everywhere.** A reader decodes as it is read and keeps only the window the format needs, so a large
  stream never has to fit in memory.
