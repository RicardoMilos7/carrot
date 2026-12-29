# WebVTT cue index

Use `parse_webvtt(source)` to validate a UTF-8 string and obtain a
`CaptionTrack`. Call `seek(position_ms)` for the indices of every active
cue, in source order. The interval is start-inclusive, end-exclusive.
`cues()` returns the ordered cue view; `to_webvtt()` reproduces the source
byte for byte, including LF, CRLF, bare CR and BOM.

The parser accepts cue timings, cue IDs, overlaps, notes, and opaque cue text. Only a genuinely empty line separates cues: spaces inside a caption are data. Each cue exposes raw `settings` (for example `line:80% align:start`); unknown or malformed settings are preserved without changing timestamps or prescribing layout. A 1 MiB source limit, 4096-cue limit, and six-digit hours bound
processing. It rejects STYLE, REGION, and unsorted timings.
The package does not interpret cue markup or open media resources.

Run the fixture with `carrot test --offline --interpret packages/webvtt`.

## Radish chapter and caption preview

From the repository root:

```sh
preview=packages/webvtt/examples/radish-preview
carrot run "$preview" -- "$preview/chapters.vtt" "$preview/captions.vtt"
carrot run "$preview" -- "$preview/chapters.vtt" "$preview/captions.vtt" preview.png
```

The first command opens the interactive chapter controls; the second renders
a 600×360 PNG headlessly at the second chapter, where both sample captions
are active. Neither opens a video, audio device, or network connection.

## Typed errors

Public operations return `WebVttError`, which implements `Error`. In a `fn main(): Result<()>`, propagate a failure directly with `?`. Code that previously returned `Result<T, String>` can migrate its error type or explicitly use `.map_err(|e| e.to_string())` at that boundary.
