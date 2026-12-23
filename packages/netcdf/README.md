# netcdf

Read-only NetCDF-3 (classic `CDF\x01` and 64-bit offset `CDF\x02`) reader for scientific gridded datasets (issue #1876).

## Capabilities

- Parses NetCDF-3 classic and 64-bit offset headers with explicit resource bounds.
- Exposes dimensions (including unlimited record dimension), global attributes, variable attributes, and variable metadata.
- Reads typed multidimensional hyperslabs (`read_f64_hyperslab`, `read_i32_hyperslab`, `read_f32_hyperslab`, `read_i16_hyperslab`) without loading the entire file into memory.
- Surfaces `_FillValue`, `scale_factor`, and `add_offset` metadata (`ScaleInfo`) and optional unpacked `f64` values.
- Emits explicit capability diagnostics (`NetCdfError.UnsupportedFormat`) for NetCDF-4 / HDF5 files (`\x89HDF\r\n\x1a\n`).
