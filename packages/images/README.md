# `images`

Image decoding, encoding, format detection, and processing in pure Carrot (issues #267, #325, #326, #327, #617, #1788).

```carrot
use images
use images.{Filter, Format, Image, Rgba}

fn main() {
    let mut img = Image.filled(16, 16, Rgba.rgb(30, 60, 120)).unwrap()
    images.fill_rect(&mut img, 4, 4, 8, 8, Rgba.rgb(240, 180, 40))

    let resized = images.resize(&img, 32, 32, Filter.Bilinear).unwrap()
    let png = images.encode(&resized, Format.Png).unwrap()
    let decoded = images.decode(png.as_slice()).unwrap()
    println("{}x{} ({} bytes PNG)", decoded.width(), decoded.height(), png.len())
}
```

## Supported formats

| Format | Decode | Encode | Notes |
| --- | --- | --- | --- |
| PNG | Yes | Yes | Gray8, GrayAlpha8, Rgb8, Rgba8, indexed palette + tRNS, 8/16-bit, all 5 filters, Adam7 interlacing |
| APNG | Yes (`decode_apng`) | Yes (`encode_apng`, `encode_apng_frames`) | Frame rectangles, blend/dispose ops, delays, loop count, separate default image, bounded frame count and bytes; see below |
| JPEG | Yes | Yes | Baseline (SOF0, single- and multi-scan) and progressive (SOF2) decode, 4:4:4/4:2:2/4:2:0, grayscale, restart intervals; baseline encode quality 1–100; clear `Unsupported` error on arithmetic/12-bit |
| GIF | Yes | Yes | GIF87a/GIF89a, global/local palettes, transparency, interlacing, multi-frame `GifAnimation` |
| WebP | Yes (VP8L, VP8) | Yes (`encode_webp` lossless, `encode_webp_lossy` lossy) | RIFF/WEBP container, lossless VP8L and lossy VP8 key-frame decode & encode, `VP8X` + `ALPH` transparency; animated WebP is `Unsupported` |
| BMP | Yes | Yes | 24-bit BGR, 32-bit BGRX (opaque BI_RGB) or explicit RGB(A) bit masks, 8-bit palette, either row order. RGBA output declares alpha in a BITMAPV4HEADER |
| ICO / CUR | Yes | Yes | Multi-entry directory (`decode_ico_entries`), PNG & 32-bit DIB payloads, CUR hotspots. `save("*.cur")` uses hotspot (0,0); `encode_cur(&img, x, y)` sets it explicitly |
| QOI | Yes | Yes | Full QOI specification (RGB & RGBA) |
| PNM | Yes | Yes | P1–P6 (PBM, PGM, PPM) and P7 PAM; 1–4-channel PAM reads MAXVAL 1–65535 (big-endian for 16-bit, rounded to the nearest 8-bit sample) |
| TIFF | Yes | Yes | Baseline TIFF (`II` and `MM`), uncompressed, PackBits, and Deflate; chunky or planar strips, horizontal prediction; gray, RGB(A), palette |

The ordinary TIFF decoder returns display-order pixels for all eight TIFF
orientations. Use `let (stored, tag) = decode_tiff_raw(bytes, limits)?` for the
original scanline order and its orientation tag. Width and height limits apply
to the stored image and to the final display orientation when requested.

TIFF alpha is exposed as straight RGBA/gray-alpha. Associated samples
(`ExtraSamples=1`) are unpremultiplied with floor division, clamped to 255,
and zeroed for alpha zero; unassociated samples (2) are preserved. Other
explicit extra-sample kinds are not interpreted as alpha.

For 32-bit Windows ICO/CUR DIBs, one or more nonzero alpha bytes selects
per-pixel alpha. If every alpha byte is zero, the legacy AND mask supplies
opacity. Destination-dependent XOR effects are not representable in RGBA.
PNG-backed icon entries retain their PNG alpha.

`save` respects the requested Netpbm subtype: `.pbm` writes packed P4 (BT.709
luma <128 is black), `.pgm` P5 (BT.709 luma), `.ppm` P6 (RGB), and `.pam` P7
with original channels. PBM, PGM and PPM discard alpha without compositing;
use PAM to retain it. Generic `.pnm` picks P5, P6 or P7 according to channels.

## Choose PNG export speed

Use `encode_png_with(&image, PngOptions.fast())` for previews or reports. It uses zlib level 1.
The existing `encode_png(&image)` keeps its default level 6 and unfiltered scanlines. For custom
settings, `PngOptions { level: 0, filter: PngFilter.NoFilter }` stores uncompressed scanlines;
level 9 spends more CPU searching for matches. `PngFilter.Sub` differences neighboring pixels
on each row, which can help smooth gradients. All options preserve the pixels exactly.

```carrot
use images.{Image, PngOptions, Rgba, decode, encode_png_with}

fn main() {
    let image = Image.filled(40, 30, Rgba.rgb(10, 40, 70)).unwrap()
    let preview = encode_png_with(&image, PngOptions.fast()).unwrap()
    assert_eq(decode(preview.as_slice()).unwrap(), image)
}
```

## Decode and encode APNG frames

APNG goes through explicitly named functions, not the GIF facade: an APNG has a default image that may sit
outside the animation, and frames are sub-rectangles with their own blend and disposal. `decode`, `decode_png`,
and `open` are unchanged and return the default image of any PNG, animated or not.

- `images.decode_apng(bytes, Limits.default(), max_frames)` returns an `ApngAnimation` with the canvas size,
  `loop_count` (`0` is forever), `default_image`, `default_is_frame`, and `frames`.
- `images.encode_apng(&anim)` encodes an `ApngAnimation` (including sub-rectangles, blend/dispose ops, loop count,
  and `default_is_frame == false` for a separate default image). `images.encode_apng_frames(frames, delays_ms, loop_count: 0)`
  is a shorthand for full-canvas frames with per-frame millisecond delays.
- Each `ApngFrame` has an RGBA8 `image` of its rectangle, `x_offset`/`y_offset`, `delay_num`/`delay_den`
  (`delay_ms()` reads a zero denominator as 100), `dispose` (`None`, `Background`, `Previous`), and `blend`
  (`Source`, `Over`).
- When an `fcTL` precedes the `IDAT`, the default image is also frame 0 (`default_is_frame`). Otherwise the
  default image is shown only by non-APNG decoders and is not played.
- `anim.compose()` renders every frame onto a transparent canvas, applying blend and the previous frame's
  disposal (a first-frame `Previous` acts as `Background`).
- `max_frames` is checked against `acTL` before decoding, and the canvas, each frame, and the sum of the default
  image and frames as RGBA8 are checked against `Limits`: `ImageError.LimitExceeded`. A broken sequence (wrong
  `fcTL`/`fdAT` numbers, a frame outside the canvas, a count that disagrees with `acTL`, a PNG with no `acTL`) is
  `ImageError.InvalidData`. Invalid animations passed to `encode_apng` (no frames, zero-size canvas or frame,
  frame outside the canvas) return `ImageError.InvalidParameter`.

```carrot
use images.{Image, Limits, Rgba, decode_apng, encode_apng_frames}

fn main() {
    let mut frames = List<Image>.new()
    frames.push(Image.filled(4, 4, Rgba.rgb(255, 0, 0)).unwrap())
    frames.push(Image.filled(4, 4, Rgba.rgb(0, 0, 255)).unwrap())
    let delays: [u16; 2] = [100, 200]
    let bytes = encode_apng_frames(frames.as_slice(), delays[0..2], loop_count: 0).unwrap()
    let anim = decode_apng(bytes.as_slice(), Limits.default(), 16).unwrap()
    println("{} frames, {} ms", anim.frames.len(), anim.frames[1].delay_ms())
}
```

## Inspect and import a DDS DXT1 texture

- `images.inspect_dds_bc1_mips(bytes, Limits.default())` returns dimensions,
  byte offset, length and block-row stride for every level. The ranges
  address the original DDS slice, so reading raw BC1 blocks needs no copy.
- `images.decode_dds_bc1_mips(bytes, Limits.default())` returns one
  straight-alpha RGBA8 `Image` per level, base level first. It does not
  generate missing levels or convert color space.
- `images.decode_dds_bc1(bytes, Limits.default())` still accepts only a single
  2D surface. It rejects a chain instead of dropping its smaller images.

This subset covers tightly packed 2D legacy DXT1, with one layer and one
face. Non-power-of-two extents halve separately, rounded down to at least
one texel. Partial chains are allowed; a compressed level always contains
at least one 8-byte block. A supplied DDS linear size describes level 0,
not the entire chain. BC1 can contain a transparent-black selector, and
partial edge blocks are cropped when decoding to RGBA8. The full layout
and the combined potential RGBA8 size are checked against `Limits`
before returning metadata or allocating rasters.

For GPU upload of the decoded RGBA8 images, allocate
`gpu.Device.rgba_mip_chain` with the base image dimensions and the number of
stored levels, then call `gpu.Device.update_rgba_mip` for each image index
with that image's `as_bytes()`. On a device requested with
`texture_compression_bc`, `gpu.Device.bc1_mip_chain` and
`gpu.Device.update_bc1_mip` can instead consume the original block
ranges directly. The pinned GPU provider requires both base dimensions
to be multiples of four; for example, the 7×5 DDS fixture still needs
the CPU decode path. The offsets describe logical levels and packed
blocks, not the padded row layout of a GPU copy buffer.

These explicit functions do not add `Format.Dds` or change
`detect_format`, `decode`, `open`, or `save`. DX10 headers, arrays, cube
maps, volume textures and other DDS codecs remain unsupported.
See Microsoft's [DDS texture layout](https://learn.microsoft.com/en-us/windows/win32/direct3ddds/dds-file-layout-for-textures)
and [DXT1 block layout](https://learn.microsoft.com/en-us/windows/win32/direct3d9/opaque-and-1-bit-alpha-textures).

## Read KTX2 textures and Basis Universal mips

Read the texture's level ranges without allocating pixels, or request a
specific stored mip as a top-left RGBA8 image:

```carrot
use images.{Image, ImageError, decode_ktx2, ktx2_info}

fn smallest_mip(encoded: [u8]): Result<Image, ImageError> {
    let info = ktx2_info(encoded)?
    decode_ktx2(encoded, mip: info.levels.len() - 1)
}
```

- `images.ktx2_info(bytes, Ktx2Limits.default())` validates header, descriptor,
  metadata, level offsets/order/alignment, and BasisLZ slice tables. Each level
  range addresses the original input. Defaults cap encoded bytes and each
  cumulative expanded/RGBA mip budget at 256 MiB, metadata at 8 MiB, and
  array lengths and volume depth at 256. Set lower limits for untrusted assets.
- `images.decode` detects `Format.Ktx2` and returns level 0. `decode_ktx2`
  decodes R8, RG8, RGB8, RGBA8 and BGRA8, raw or using Zlib/Zstandard, to
  straight-alpha RGBA8. Read `info.transfer_function` for color space (1 linear,
  2 sRGB); the conversion never applies gamma. Raster decoding does not flatten
  arrays, volume textures, cube maps or premultiplied images. KTX2 encoding,
  GPU block transcoding and automatic mip generation are not provided.
- Native ETC1S and LDR UASTC use the published
  [Khronos libktx](https://github.com/KhronosGroup/KTX-Software/releases) shared
  library (4.4 or newer with the compatible ABI). Install it in the normal
  system library location, or set `CARROT_KTX_LIBRARY` to its absolute path.
  Build `packages/images/examples/ktx_worker.ct` with `carrot build` and set
  `CARROT_KTX_WORKER` to its absolute executable path. The probe and each level
  run in a separate process. A failed transcode returns `ImageError.InvalidData`. `images.basis_available()` or `info.can_decode_rgba()` can guide
  source selection. A missing provider returns `ImageError.Unsupported`
  instead of treating compressed bytes as pixels.
- On `wasm32-browser` the byte-based raster and metadata paths work without a
  provider. For Basis, register `ktxBasisFunctions` from
  `browser/basis.mjs` with an already initialized Khronos
  `libktx_read` browser module. The adapter processes input/output in bounded
  chunks and makes no network requests. Without it, provide a PNG/JPEG
  alternative when authoring optional KHR_texture_basisu assets for those
  clients. Browser calls to `images.open` and `images.save` need a host file
  picker/download path instead; call the byte-based codec functions.
- Real Khronos-generated ETC1S/UASTC fixtures cover mip offsets, alpha and
  decoded bytes. To require the provider rather than exercise the unavailable
  path, run `CARROT_TEST_KTX_PROVIDER=1 carrot test packages/images KTX2` with
  the native library configured.

In a browser app, load the provider from your own local/bundled assets and
register it before starting the Carrot guest:

```js
import { instantiate } from "./app.mjs";
import { ktxBasisFunctions } from "./basis.mjs";
import { bundledKtxReadWasmBytes } from "./local-ktx-wasm-bytes.mjs";

// Load Khronos libktx_read.js as a classic script before this module.
const ktx = await globalThis.createKtxReadModule({
    wasmBinary: bundledKtxReadWasmBytes,
});
const app = await instantiate(undefined, { functions: ktxBasisFunctions(ktx) });
app.run();
```

The helper accepts `{ maxBytes }`, default 128 MiB per encoded/expanded/RGBA
budget. To verify both Node and real Chromium with the official provider,
extract the pinned `libktx_read` ZIP from the 4.4.2 release and run:

```sh
python3 tests/check_ktx2_browser.py --carrot /path/to/carrot \
  --provider /path/to/extracted/libktx_read --chromium /path/to/chrome-headless-shell
```

The official `KTX-Software-4.4.2-Web-libktx_read.zip` SHA-256 is
`dbade8edfbbae4a8aa432d98a61b374c906fe062545c43f95ccace78e9af0465`.
CI verifies this digest before extracting or loading the provider. The
verification disables fetch after setup and compares the resulting bytes.

## Export explicit raster pages to PDF

`encode_raster_pdf(pages, RasterPdfOptions.new(width_points, height_points, background, margin_points: 0))`
accepts one straight-alpha RGBA8 `Image` per page. Paper uses points (72 per inch);
612×792 is US Letter and 595×842 is rounded A4. Each raster is fitted and
centered inside the margin without cropping or stretching. The explicit
opaque `Rgb` background fills the paper and flattens alpha using rounded
sRGB-channel source-over, without an ICC or linear-light conversion.

This opt-in encoder returns deterministic PDF 1.4 bytes. It makes no file,
printer, viewer or network request and inserts no dates, file paths, titles,
actions, links, attachments or external resources. Choose the output path
in your application and explicitly write the returned bytes if desired.

There are hard limits: 1–32 pages, 16,384 pixels per image axis and 8 Mi pixels
across all pages (32 MiB RGBA8 input). The borrowed rasters are not copied:
one output allocation holds uncompressed RGB data plus at most 2 KiB per
page and 4 KiB, less than 24.067 MiB. Preflight validates every page before
allocating the document. These export limits are separate from decoder
`Limits` and cannot be raised. Raster quality depends on the source pixels;
a 240 DPI full Letter page fits this limit, while a 300 DPI full Letter
page needs a smaller raster. Export is synchronous.

PDF is not added to `Format`, `detect_format`, `decode`, `open`, or `save`.
There is no PDF reader, native print dialog, automatic pagination, selectable
text, vector drawing, tagged accessibility, embedded font, PDF/A or color
management guarantee. For its image XObjects, page tree and byte-offset
cross-reference table, see the [Adobe PDF reference](https://opensource.adobe.com/dc-acrobat-sdk-docs/pdfstandards/pdfreference1.7old.pdf).

## Effects and the GPU

`Pipeline` chains operations and runs them together, on every core or on the GPU:

```carrot
use images
use images.{Blend, Filter, Image, Pipeline, Rgba}

fn main() {
    let photo = Image.filled(640, 480, Rgba.rgb(90, 120, 200)).unwrap()
    let logo = Image.filled(64, 64, Rgba.white()).unwrap()
    let card = Pipeline.new()
        .cover(320, 320)
        .blur(1.5)
        .sharpen(0.8)
        .saturation(1.2)
        .vignette()
        .blend(&logo, 240, 240, Blend.Screen, opacity: 0.7)
        .run(&photo)
        .unwrap()
    println("{card.width()}x{card.height()}")
}
```

- **Size and shape:** `resize`, `fit`, `cover`, `crop`, `pad`, `flip_horizontal`, `flip_vertical`, `rotate90`,
  `rotate180`, `rotate270`, `rotate` (any angle), `perspective`, `swirl`, `bulge`, `wave`
- **Blur and detail:** `blur`, `box_blur`, `motion_blur`, `bilateral`, `median`, `sharpen`, `unsharp_mask`, `convolve`,
  `emboss`, `edges`, `dilate`, `erode`, `open`, `close`, `pixelate`, `noise`
- **Color:** `brightness`, `contrast`, `exposure`, `gamma`, `levels`, `curve`, `channel_curve`, `lookup`, `saturation`,
  `vibrance`, `hue_rotate`, `temperature`, `tint`, `grayscale`, `sepia`, `invert`, `posterize`, `solarize`, `threshold`,
  `color_matrix`, `vignette`, `opacity`, `convert`
- **Compositing:** `blend` with 15 modes, `mask`, `chroma_key`, `drop_shadow`
- **Analysis:** `Histogram` (`mean`, `percentile`, `split`), `auto_contrast`, `equalize`

By default (`Accelerator.Auto`) the package finds the GPU by itself, uses it for work that gains from it, and falls back
to the CPU. `images.set_accelerator(Accelerator.Cpu)` or `Gpu` decides for the process, `CARROT_ACCELERATOR=cpu` or `gpu`
from outside it, and `Pipeline.on(...)` for one pipeline. The GPU needs the wgpu library of the [`gpu`](https://github.com/RicardoMilos7/carrot/blob/main/packages/gpu/README.md)
package at run time; nothing links to it. The rules are in [`spec/images.md`](https://github.com/RicardoMilos7/carrot/blob/main/spec/images.md).

On a 16-thread desktop with a Radeon RX 7800 XT, for a 3840x2160 image, in milliseconds:

| Operation | CPU | GPU |
| --- | --- | --- |
| `resize` to 1000x700, Lanczos3 (484 before `Pipeline`, on one core) | 9 | 6 |
| `blur(30.0)` | 185 | 43 |
| `bilateral(3.0, 30.0)` | 392 | 22 |
| `median(3)` | 83 | 28 |
| `invert()` | 5 | 9 |

## Processing operations

- `resize(img, width, height, filter)` with `Filter.Nearest`, `Filter.Bilinear`, `Filter.Bicubic`, `Filter.Lanczos3`, `Filter.Box`, and
  `Filter.Mitchell`
- `crop(img, x, y, width, height)`
- `flip_horizontal`, `flip_vertical`, `rotate90`, `rotate180`, `rotate270`
- `fill_rect`, `overlay`, `Image.get_pixel`, `Image.set_pixel`, `Image.blend_pixel`
- Color conversion: `to_rgba8`, `to_rgb8`, `to_gray8`, `to_gray_alpha8`, `convert`, `srgb_to_linear`, `linear_to_srgb`, `rgb_to_luma_bt709`, `rgb_to_luma_bt601`
- ICC color management: `IccProfile` (`srgb`, `linear_srgb`, `display_p3`, `adobe_rgb`, `from_bytes`), `IccStatus` (`Missing`, `Valid`, `Unsupported`, `Invalid`), bounded extraction (`extract_icc`, `extract_icc_png`, `extract_icc_jpeg`, `extract_icc_tiff`, up to `MAX_ICC_PROFILE_BYTES` = 4 MiB), `encode_png_with_icc`, `encode_jpeg_with_icc`, `encode_tiff_with_icc`, and explicit `convert_icc(img, src, dst, ColorProvider.BuiltIn | ColorProvider.LittleCms)` (preserving alpha verbatim; optional runtime-loaded `liblcms2` via `ColorProvider.LittleCms`)
- Format detection and safety limits: `detect_format`, `decode_with_limits`, `Limits`

## Examples

Runnable example packages live in `packages/images/examples/`:

- `basic_processing` — create an image, draw, crop, resize, convert color types, and encode to PNG and JPEG
- `format_converter` — detect format from magic bytes and round-trip across PNG, QOI, BMP, PNM, TIFF, ICO, and WebP
- `gif_animation` — build a multi-frame animated GIF with per-frame delays and transparency, encode, and decode it back
