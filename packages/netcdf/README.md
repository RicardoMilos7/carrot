# netcdf

Read NetCDF-3 classic (CDF-1) and 64-bit-offset (CDF-2) scientific arrays. Inspect dimensions (including the unlimited record dimension), variables, and global or variable attributes. NetCDF-4/HDF5 returns a typed `UnsupportedFormat` error.

## Read one sample without reading the data file

```carrot
use netcdf

fn main(): Result<()> {
    let args = env.args()
    if args.len() < 2 { return Result.Ok(()) }
    let mut dataset = netcdf.Dataset.open(args[1].as_str())?
    let origin = [0 as usize]
    let count = [1 as usize]
    let cell = dataset.read_f64_hyperslab("sensor", origin[0..1], count[0..1])?
    println("{}", cell[0])
    Result.Ok(())
}
```

`Dataset.open` opens a native seekable file (including a sparse file) and retains the parsed header and file handle. Opening probes progressive prefixes starting at 4 KiB, up to 16 MiB by default; pass `max_header_bytes:` to change this. It never allocates by total file size. Each call seeks directly to the selected rows, decodes contiguous data in at most 64 KiB chunks, and returns at most `limits.max_elements` samples (default 16,777,216); a per-call `max_elements:` can tighten that ceiling. Peak memory is O(header + requested samples), and repeated reads reuse the open handle. Use the same handle sequentially; do not mutate the underlying file while reading it.

On browser WebAssembly there is no native filesystem; pass downloaded bytes to `Dataset.from_bytes` instead. If bytes are already in memory, `Dataset.from_bytes(bytes)` copies and owns the **entire** buffer. Both readers validate rank, start, count, 64-bit offsets, and truncation, and return values in row-major order. `read_f64_hyperslab` widens numeric samples without masking; `read_unpacked_hyperslab` returns optional samples after applying `_FillValue`, `scale_factor`, and `add_offset`, including NaN fill values. Character variables are not numeric.
