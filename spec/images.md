# Image processing

The processing half of the official `images` package: where it runs, what it computes, and how exact it is. The codecs
are described in [`packages/images/README.md`](../packages/images/README.md).

**IP1. Where work runs.** `Accelerator.Cpu` uses every core of the CPU. `Accelerator.Gpu` uses the GPU through the `gpu`
package. `Accelerator.Auto`, the default, uses the GPU for work that is likely to finish sooner there, transfers
included, and never fails because of it: without a hardware adapter, a wgpu library, or native GPU support on the target
(every WebAssembly target), and after a GPU error, the CPU does the work. A software adapter does not count as a GPU.
Opening a device takes some 0.4 s, so `Auto` opens one only after a program has done enough work to have gained as much.
`set_accelerator` chooses for the process, the `CARROT_ACCELERATOR` environment variable (`auto`, `cpu`, or `gpu`) sets
the starting choice, and `Pipeline.on` chooses for one pipeline. `Gpu` fails with `ImageError.Accelerator` when the GPU
cannot do the work; it does not fall back.

**IP2. The device.** The package opens one device for the process, on first use, and keeps it with its pipelines until
`release_gpu` or the end. Tasks take turns. `with_gpu_device` and `with_gpu_pipeline` run other code on the same device;
that code must not call an image operation. A device that fails is closed, and the next use opens another.

**IP3. Pipelines.** A `Pipeline` is a list of operations; building one does no work and cannot fail. `run` checks every
parameter against the size the image has at that point and returns `ImageError.InvalidParameter` before computing
anything if one is out of range, NaN included. The operations work in RGBA8 and round to the nearest byte after each one.
The result has the input's color type, or that of `convert`. Alpha takes part in the operations even if the result does
not keep it. An empty pipeline returns the image converted. `resize` (the function) and `Pipeline.resize` compute the
same, except that the function does not weight colors by alpha.

**IP4. Exactness.** The CPU's result is the same on every machine with IEEE 754 arithmetic. The GPU computes the same
formulas with 32-bit floats: after one operation a channel, weighted by its alpha, differs from the CPU's by at most 2,
and longer chains add up. Moves of whole pixels (`crop`, flips, quarter turns), lookup tables, `median`, `dilate`,
`erode`, and `noise` do not differ.

**IP5. Edges.** Blurs, sharpening, and every neighborhood operation read the nearest edge pixel for positions outside.
`resize` leaves such positions out and normalizes the rest. `rotate` and `perspective` read `background` there, and
`swirl`, `bulge`, and `wave` read the edge. Blurs weight colors by alpha.

**IP6. Blending.** `Blend` has the separable modes of W3C Compositing and Blending Level 1 with its formulas, and `Add`,
`Subtract`, and `Divide`. The top image may lie partly or wholly outside.

**IP7. Histograms.** `Histogram.of` counts each channel and the BT.709 luma. `percentile(share)` is the smallest luma
that at least that share of the pixels do not exceed. `split` maximizes the variance between the two sides (Otsu).
`auto_contrast` maps the `clip` and `1 - clip` percentiles to black and white, and `equalize` flattens the cumulative
histogram of the luma; both use one curve for the three color channels.

**IP8. Static PNG encoding.** `encode_png` retains its existing default output (zlib level 6 and PNG filter 0).
`encode_png_with` accepts zlib levels 0 through 9 and a fixed None or Sub scanline filter. The fast preset selects
level 1 and no filter; level 0 stores the scanline data without compression. Sub subtracts the left sample of the same
channel modulo 256, resetting at each row. Neither the filter nor the compression level changes pixel values.
Invalid levels, dimensions or mismatched pixel storage fail before scanning or compressing the input.

**IP9. KTX2.** `ktx2_info` bounds encoded input, metadata, mip count, dimensions and
both cumulative expanded and RGBA byte totals. It validates ranges and layout
before allocating pixels or calling the optional native Khronos KTX provider.
`decode_ktx2` returns the selected stored mip of a plain straight-alpha surface
as RGBA8, applies orientation/swizzle, and leaves encoded transfer and alpha
semantics intact. Portable channel decoders support raw, Zlib and Zstandard;
Basis ETC1S/UASTC requires the isolated native libktx worker or the optional browser libktx_read adapter and returns `Unsupported` when absent.
Metadata can describe texture types that cannot be rasterized. No decoder
silently generates missing mips or fetches a provider.

**IP10. Static PNG headers.** The first chunk must be IHDR and it must occur exactly once. The valid bit depths
are 1, 2, 4, 8 and 16 for grayscale, 1, 2, 4 and 8 for indexed color, and 8 and 16 for RGB, grayscale with
alpha, and RGBA. Violations of these header rules return `ImageError.InvalidData` before scanline decoding.

## Verification

`packages/images/src/pipeline_tests.ct` has known answers for the operations, compares every operation on the GPU with
the CPU (skipped, and reported so, without a GPU), and checks the parameter errors. `tests.ct` covers the functions.
`packages/images/src/png.ct` tests PNG header validation and the supported color-type and bit-depth combinations.

## Native Basis failures (#2340)

Build the native decoder with `carrot build packages/images/examples/ktx_worker.ct -o ktx-worker`
and set `CARROT_KTX_WORKER` to the absolute path of that trusted executable.
Use a compatible Khronos KTX Software 4.4 library on the system search path or set
`CARROT_KTX_LIBRARY` to its absolute path. A library alone is insufficient. A failed probe
returns `Unsupported`. The worker reads one request and returns one bounded RGBA level.
If the provider terminates, rejects the payload or returns a short or oversized level,
the caller receives `ImageError.InvalidData`. Replace the previous asset only after a successful decode.

The regression in `tests/check_asset_regressions.py` simulates a terminating provider. The reference mips live in `packages/images/src/fixtures/ktx2`.
