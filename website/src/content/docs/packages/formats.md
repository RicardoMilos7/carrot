---
title: Formats and text
description: Read and write structured data, process Unicode and markup, and work with compressed files and archives.
---

Choose the format to match the producer and consumer. JSON is handy for exchanging structured data over a web API;
CSV is for rows and columns; TOML is often easier for people to edit. For machine-to-machine data, adopt the binary
format your other tools already use. Derive `Serialize` and `Deserialize` on your records to share the same
types across compatible codecs.

## Decode CSV into records

This example treats the first row as column names, then reads each `count` as an integer rather than a string:

```carrot
use csv

struct Harvest : Deserialize {
    crop: String,
    count: u32,
}

fn main(): Result<()> {
    let rows = csv.from_str<Harvest>("crop,count\ncarrot,12\nradish,8\n")?
    for row in rows {
        println("{}: {}", row.crop, row.count)
    }
    Result.Ok(())
}
```

To write a table without consuming it, pass `&rows` to `csv.to_string`. The streaming writer likewise borrows each typed record with `writer.write(&record)` or raw row with `writer.write_row(&fields)`.

Use `csv.StreamReader` instead when the source is a file or pipe that you don't want to read into memory first.
For large in-memory tables, `csv.from_str_par` and `csv.to_string_par` (and their `_with` variants) run in parallel
with the same records, order, and serial error line, column, record index, and field path.

## Structured and binary data

- [`config`](/api/config/index.html) loads layered configuration. Its JSON reader borrows the source while
  scanning: input bytes aren't copied into a second buffer. The returned values and their source names are owned,
  so they remain usable when the input string goes out of scope.
- [`json`](/api/json/index.html) — decode and encode typed JSON, or work with tokens and document values when the
  shape isn't known in advance. See the [JSON guide](/packages/json/).
- [`csv`](/api/csv/index.html) — parse and write tabular records, choose delimiters, and stream large inputs.
- [`toml`](/api/toml/index.html) — read or write TOML, including typed application settings.
- [`yaml`](/api/yaml/index.html) — exchange YAML documents with tools that expect it.
- [`ini`](/api/ini/index.html) — edit sectioned configuration while preserving comments and order.
- [`xml`](/api/xml/index.html) — parse and write XML using a small document tree or typed serialization.
- [`protobuf`](/api/protobuf/index.html) — share data defined by a `.proto` schema; generate Carrot types and use
  the wire codec with existing protobuf services or files.
- [`cbor`](/api/cbor/index.html) — use the CBOR binary data format for structured data.
- [`msgpack`](/api/msgpack/index.html) — encode or decode MessagePack when your peers or tools use that wire format.
- [`bincode`](/api/bincode/index.html) — store compact typed data when both ends already agree on the schema,
  such as a local cache. The byte stream does not describe the original type.

## Text, markup, and content

- [`charset`](/api/charset/index.html) — convert legacy encodings into UTF-8 before parsing or displaying the text.
- [`unicode`](/api/unicode/index.html) — find grapheme boundaries, measure display columns, or resolve text direction.
  See the [Unicode guide](/packages/unicode/).
- [`i18n`](/api/i18n/index.html) — format numbers, currencies, dates, plurals, and Fluent (`.ftl`) messages with
  BCP 47 fallback chains and compile-time argument checking. See the [localization guide](/packages/i18n/).
- [`parser`](/api/parser/index.html) — compose small parsers for a custom text or binary grammar.
- [`regex`](/api/regex/index.html) — search, capture, or replace text that follows a regular-expression pattern.
- [`markdown`](/api/markdown/index.html) — read CommonMark and GitHub-flavored Markdown for documentation or content.
- [`html`](/api/html/index.html) — parse, query, escape, and sanitize HTML. Parsing and sanitizing are different
  operations; choose the sanitizer when displaying untrusted markup.
- [`template`](/api/template/index.html) — render a reusable text or HTML template with typed application data.
- [`mime`](/api/mime/index.html) — work with media types, identify common file types, or read multipart form data.
- [`semver`](/api/semver/index.html) — parse and compare semantic versions, and check if a version meets a requirement.

## Compression and archives

- [`compress`](/api/compress/index.html) — encode or decode compressed streams or data buffers: gzip, Brotli,
  Zstandard, and more. Raw DEFLATE, gzip and zlib one-shot encoding transfers the finished buffer without a second
  full-stream copy. Levels 1–9 use the same deterministic pure-Carrot hash-chain search and output formats.
  The gzip, Brotli, and Zstandard writers can flush mid-stream for streamed HTTP responses.
- [`archive`](/api/archive/index.html) — work with archives such as ZIP, tar, and RAR. An archive groups entries;
  compression is a separate concern that `archive` can handle through `compress`.
- [`checksum`](/api/checksum/index.html) — use checksums and non-cryptographic hashes for tasks like detecting accidental
  file damage. They are not authentication; see [networking and security](/packages/networking/) for cryptographic APIs.

## Scientific grids

The `netcdf` reader recognizes both classic and 64-bit-offset NetCDF-3 datasets. A sole record variable is packed between records, unlike multiple interleaved record variables. Raw numeric hyperslabs preserve NaNs. An unpacked hyperslab returns `None` if and only if a sample matches its declared fill value, including a declared NaN.

To read a slice of a large or sparse file, open it with `let mut grid = netcdf.Dataset.open(path)?`. Call `grid.read_f64_hyperslab("sensor", start, count)?` with one coordinate per dimension. The seekable reader keeps metadata and decodes only the requested rows; a small slice does not allocate the whole file. Header memory (16 MiB cap by default) and returned samples (default limit 16,777,216) are independently bounded. Use `Dataset.from_bytes` only when you want an owned copy of an existing byte buffer. See the [NetCDF API](/api/netcdf/index.html).

## Inspect Excel worksheets

`xlsx.Workbook.open(path)` reads sparse cells without filling every missing row or column. `sheet.cell("F7")` uses standard A1 addresses even when the file omits a reference after an explicit cell. Contradictory or backward coordinates are rejected. Shared, inline, and rich text decode OOXML escaped UTF-16 units exactly once: an escaped underscore does not turn literal text into a control character.

## Index caption tracks

`webvtt.parse_webvtt(source)` keeps the original text for byte-exact re-export, including CR, LF or CRLF. Each cue exposes its timing, caption text and raw placement settings. Use `track.seek(milliseconds)` to get all active cue indices; settings never affect temporal lookup.

ISO dates and times (`t="d"`) return `CellValue.DateSerial`, just like style-based numeric dates. The fraction represents time of day, not a second date epoch. Use the workbook's `is_date1904()` when converting the integer day to a calendar date.

Both vector PDF drawing operations and WebVTT parsing return typed errors. Propagate them with `?` from a `Result<()>` entry point, or match `PdfError.UnsupportedGlyph(codepoint)` and `WebVttError.Syntax { line, reason }` for diagnostics.

PDF text uses Base-14 fonts for WinAnsi runs and an embedded, selectable DejaVu Sans subset for supported Unicode runs. Greek and Cyrillic labels render on systems without that font installed. An unsupported glyph returns an error before changing the page, rather than producing a blank symbol.
