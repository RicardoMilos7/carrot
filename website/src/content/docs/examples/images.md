---
title: Image Processing & Codecs
description: Decoding, encoding, format detection, resizing, cropping, color conversion, and animated GIFs with the official images package.
---

The official `images` package provides pure-Carrot image decoding, encoding, format detection, safety limits, and
processing operations. It supports PNG, baseline JPEG, GIF (including animations), lossless WebP, BMP, ICO/CUR, QOI,
PNM (P1–P7), baseline TIFF, and KTX2 texture decoding.

Runnable example packages live in
[`packages/images/examples/`](https://github.com/RicardoMilos7/carrot/tree/main/packages/images/examples):

- [`basic_processing`](https://github.com/RicardoMilos7/carrot/tree/main/packages/images/examples/basic_processing) —
  create an image, draw rectangles, crop, resize with `Filter.Bilinear`, convert to grayscale, and encode to PNG and
  JPEG.
- [`format_converter`](https://github.com/RicardoMilos7/carrot/tree/main/packages/images/examples/format_converter) —
  detect formats from magic bytes and round-trip an image through PNG, QOI, BMP, PNM, TIFF, ICO, and lossless WebP.
- [`gif_animation`](https://github.com/RicardoMilos7/carrot/tree/main/packages/images/examples/gif_animation) —
  construct a multi-frame `GifAnimation` with per-frame delays and transparency, encode it, and decode the frames back.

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

## Decode PNG images

`images.decode` and `images.decode_png` return `ImageError.InvalidData` if a PNG has a misplaced or duplicate IHDR
chunk or uses a bit depth its color type does not support. Grayscale accepts 1, 2, 4, 8 and 16 bits.
Indexed color accepts 1, 2, 4 and 8 bits. RGB, grayscale with alpha, and RGBA accept 8 and 16 bits.

## Decode APNG frames

`images.decode_apng` reads an animated PNG. It is a named decoder rather than part of the GIF API: the default image
may sit outside the animation, and each frame is a sub-rectangle with its own blend and disposal. `images.decode` still
returns the default image of any PNG. A frame-count argument and `Limits` bound the work, and an overrun is
`ImageError.LimitExceeded`.

```carrot
use images
use images.{ImageError, Limits}

fn main() {
    let plain = images.encode(&images.Image.filled(2, 2, images.Rgba.rgb(1, 2, 3)).unwrap(), images.Format.Png).unwrap()
    // An ordinary PNG has no `acTL` chunk, so it is not an APNG.
    match images.decode_apng(plain.as_slice(), Limits.default(), 64) {
        Result.Err(ImageError.InvalidData(_)) => println("not an APNG"),
        _ => println("unexpected"),
    }
}
```

Each `ApngFrame` carries its RGBA8 `image`, `x_offset`, `y_offset`, `delay_ms()`, `dispose`, and `blend`; the
animation has `loop_count`, `default_image`, and `default_is_frame`, and `compose()` renders every frame onto a canvas.

## Inspect or decode a KTX2 mip

`ktx2_info(encoded)` returns dimensions, transfer function and validated mip
ranges into the original bytes. `decode_ktx2(encoded, mip: 1)` reads the second
stored mip as top-left RGBA8 without applying gamma. `decode(encoded)`
detects KTX2 and decodes its largest level.

```carrot
use images.{Image, ImageError, decode_ktx2, ktx2_info}

fn smallest_mip(encoded: [u8]): Result<Image, ImageError> {
    let info = ktx2_info(encoded)?
    decode_ktx2(encoded, mip: info.levels.len() - 1)
}
```

Raw and Zlib/Zstandard 8-bit KTX2 images run without a provider, including
WebAssembly. To decode Basis Universal ETC1S or UASTC on native platforms,
install [Khronos libktx](https://github.com/KhronosGroup/KTX-Software/releases)
and configure the isolated decoder.

Build the native decoder with `carrot build packages/images/examples/ktx_worker.ct -o ktx-worker`
and set `CARROT_KTX_WORKER` to the absolute path of that trusted executable.
Use a compatible Khronos KTX Software 4.4 library on the system search path or set
`CARROT_KTX_LIBRARY` to its absolute path. A library alone is insufficient. A failed probe
returns `Unsupported`. The worker reads one request and returns one bounded RGBA level.
If the provider terminates, rejects the payload or returns a short or oversized level,
the caller receives `ImageError.InvalidData`. Replace the previous asset only after a successful decode.

For browser
Basis textures, load your local libktx_read module and use the
[Carrot host adapter](https://github.com/RicardoMilos7/carrot/blob/main/packages/images/browser/basis.mjs). Applications
can use `info.can_decode_rgba()` to select an alternate image when needed.

## Create, resize, and encode an image

```carrot
use images
use images.{Filter, Format, Image, Rgba}

fn main() {
    let mut canvas = Image.filled(16, 16, Rgba.rgb(24, 48, 96)).unwrap()
    images.fill_rect(&mut canvas, 4, 4, 8, 8, Rgba.rgb(240, 180, 40))

    let cropped = images.crop(&canvas, 2, 2, 12, 12).unwrap()
    let resized = images.resize(&cropped, 24, 24, Filter.Bilinear).unwrap()

    let png = images.encode(&resized, Format.Png).unwrap()
    let decoded = images.decode(png.as_slice()).unwrap()
    println("{}x{} png={} bytes exact={}", decoded.width(), decoded.height(), png.len(), decoded == resized)
}
```

## Keep image formats and transparency intact

`images.save(&image, path)` chooses the exact Netpbm subtype from the extension:
`.pbm` writes an MSB-first P4 bitmap (BT.709 luma below 128 is black), `.pgm`
writes P5 grayscale and `.ppm` writes P6 RGB. These three drop alpha without
compositing. Use `.pam` for P7 with the original channels, or `.pnm` to choose
automatically. P7 input accepts whitespace-delimited header fields, Gray,
Gray+Alpha, RGB and RGBA, and big-endian samples up to MAXVAL 65535. Samples
are rounded to the nearest 8-bit value.

For Windows, 32-bit BI_RGB bitmaps import with opaque alpha, even if the
unused high bytes are zero. RGBA BMP export declares an explicit alpha mask.
`.cur` writes a real Windows cursor with hotspot (0,0); `.ico` writes an icon.
Use `encode_cur` to place the hotspot anywhere inside the image. Legacy 32-bit
DIB icons or cursors with exclusively zero high bytes use their AND mask.
One nonzero alpha byte selects per-pixel alpha for the whole entry.

```carrot
use images.{Image, Limits, Rgba, decode_ico_entries, encode_cur}

fn main() {
    let cursor = Image.filled(16, 16, Rgba.rgb(30, 200, 150)).unwrap()
    let bytes = encode_cur(&cursor, 4, 7).unwrap()
    let entries = decode_ico_entries(bytes.as_slice(), Limits.default()).unwrap()
    assert_eq(entries[0].hotspot_x, 4)
    assert_eq(entries[0].hotspot_y, 7)
}
```

TIFF imports support both contiguous and plane-separated strips, including
partial last strips, PackBits, Deflate and horizontal differencing. Associated
alpha becomes straight alpha; zero-alpha associated pixels have zero color.
The ordinary decoder applies the orientation tag for display. If you need the
original scanlines, `decode_tiff_raw` returns the stored dimensions and pixels
along with the unmodified orientation (1–8).

```carrot
use images.{Image, Limits, Rgba, decode_tiff_raw, encode_tiff}

fn main() {
    let image = Image.filled(3, 2, Rgba.rgb(90, 150, 210)).unwrap()
    let file = encode_tiff(&image).unwrap()
    let (stored, orientation) = decode_tiff_raw(file.as_slice(), Limits.default()).unwrap()
    assert_eq(stored, image)
    assert_eq(orientation, 1)
}
```
