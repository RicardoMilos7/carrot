# dicom

Read-only local DICOM Part 10 reader for synthetic scientific-imaging fixtures (issue #1914).

> **Non-clinical notice:** This package is strictly for local, synthetic scientific-imaging fixtures and tooling. It is **not** intended for clinical diagnosis, patient records, or medical decision-making.

## Capabilities

- Verifies the 128-byte Part 10 preamble and `"DICM"` magic header.
- Parses Group `0002` File Meta Information (Explicit VR Little Endian) and reads Transfer Syntax UID `(0002,0010)`.
- Supports uncompressed little-endian transfer syntaxes:
  - Implicit VR Little Endian (`1.2.840.10008.1.2`)
  - Explicit VR Little Endian (`1.2.840.10008.1.2.1`)
- Explicitly rejects compressed, deflated, big-endian, or unknown transfer syntaxes (JPEG, JPEG 2000, RLE, Deflated Explicit VR, Explicit VR Big Endian, etc.) with `DicomError.UnsupportedTransferSyntax`.
- Parses metadata elements with typed accessors (`raw_bytes`, `as_string`, `as_u16`, `as_u32`, `as_int_string`) and dataset helpers for standard tags (`Rows`, `Columns`, `BitsAllocated`, `BitsStored`, `SamplesPerPixel`, `PhotometricInterpretation`, `PixelRepresentation`, `NumberOfFrames`, `Modality`).
- Extracts uncompressed single-frame pixel data (`(7FE0,0010)`) for 8-bit grayscale, 16-bit unsigned/signed grayscale, and 8-bit RGB, cleanly rejecting multi-frame datasets and encapsulated pixel data.
- Enforces configurable `DicomLimits` (`max_file_bytes`, `max_elements`, `max_rows`, `max_cols`, `max_pixel_bytes`) and verifies `rows * columns * samples_per_pixel * bytes_per_sample == pixel_payload.len()`.

## Example

```carrot
use dicom

let limits = dicom.DicomLimits.default()
assert_eq(limits.max_rows, 8192)
```
