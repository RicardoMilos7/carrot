# `video`

Video and audio through [FFmpeg](https://ffmpeg.org): reading, writing, converting, filtering, capturing, and
streaming, with safe types over all of it and FFmpeg's whole C API below them.

```carrot
use video.{Hardware, TranscodeOptions, transcode}

fn main() {
    let options = TranscodeOptions {
        max_height: Option.Some(720),
        quality: Option.Some(24),
        hardware: Hardware.Auto,
        ..TranscodeOptions.default()
    }
    match transcode("holiday.mov", "holiday.mp4", options) {
        Result.Ok(_) => println("done"),
        Result.Err(e) => println("{e}"),
    }
}
```

## FFmpeg

The package loads FFmpeg 9 or 8 when it is first used. Programs build and start without it, and `video.version()` says
which one is there or why there is none. It looks in the directory that `CARROT_FFMPEG_DIR` names; without that
variable, beside the program and then where the system keeps its libraries (on Windows, in `PATH`).

| System | How to get the shared libraries |
| --- | --- |
| Linux | The package manager, if it has FFmpeg 8 or 9 (`libavcodec62` or `63`), or the script below |
| macOS | `brew install ffmpeg` |
| Windows | The script below. A `ffmpeg.exe` alone is not enough: most of them have the libraries inside |

`python3 packages/video/tools/ffmpeg.py target/ffmpeg` downloads a pinned LGPL build for Linux or Windows and checks
its SHA-256. To ship a program, put the libraries beside it.

**License.** The package has none of FFmpeg's code. FFmpeg is under the LGPL (2.1 or 3 or later, by build), and builds with GPL parts,
such as x264 and x265, are under the GPL: `video.version()` tells which one is loaded. Whoever ships the libraries must
follow that license. Some codecs, H.264 and HEVC among them, are also under patents in some countries.

## Whole files

| Function | What it does |
| --- | --- |
| `probe(url)` | Format, length, streams, chapters, and tags |
| `transcode(from, to, options)` | Converts: codec, size, rate, quality, a part, filters, GPU |
| `transcode_streams(input, output, options, progress)` | The same from and to anything, with progress and `Cancel` |
| `remux(from, to)` | Another container without encoding again |
| `extract_audio(from, to)` | Only the sound |
| `thumbnail(url, seconds, max_width, max_height)` | One picture |
| `read_audio(url, rate, channels)` | The sound as `List<f32>` |

The end of the output's name chooses the format: `.mp4`, `.mkv`, `.webm`, `.mov`, `.gif`, `.mp3`, `.flac`, and over a
hundred more.

### Read pictures

Pictures are `images.Image`s in RGBA, upright, and with square pixels:

```carrot
use images.{Accelerator, Pipeline}
use video.VideoReader

fn main(): Result<()> {
    if !video_is_there("holiday.mp4") {
        return Result.Ok(())
    }
    let mut reader = VideoReader.open("holiday.mp4")?
    reader.seek(30.0)?
    let look = Pipeline.new().saturation(1.3).vignette()
    while let Option.Some(picture) = reader.read()? {
        let image = look.run(&picture.image)?
        println("{picture.seconds:.2} s: {image.width()}x{image.height()}")
    }
    Result.Ok(())
}

fn video_is_there(path: str): bool {
    VideoReader.open(path).is_ok()
}
```

`ReaderOptions` sets a size, filters, the stream, and where to decode. To show a video in a
[Radish](https://github.com/RicardoMilos7/carrot/blob/main/packages/radish/README.md) app, hand each picture to its `VideoSurface` with `(picture.seconds * 1000.0) as u64`.
`VideoSurface.new()` limits each frame to 4 MiB; call `VideoSurface.with_budget(bytes)` to opt into a
larger total resident budget for full-resolution 1080p (8,294,400 bytes) or 4K (33,177,600 bytes) frames.

### Play a file

`PlaybackSession` is a bounded, clock-driven player for both tracks of a local file. It does not open an audio device or
depend on Radish: the caller advances the clock (for example from its audio sink) and receives RGBA pictures with
millisecond timestamps and a seek generation, ready for a Radish `VideoSurface` (`surface.offer(session.generation(),
frame.pts_ms, Shared.new(frame.image))`). `open_async` opens in the background, `pause`/`resume` control the clock,
`seek` flushes both queues and makes earlier generations stale, and `take_event` reports `Ended` and `Error`. Silent
files play too.

```carrot
use video.{PlaybackOptions, PlaybackSession}

fn main() {
    match PlaybackSession.open_with("holiday.mp4", PlaybackOptions.default()) {
        Result.Ok(mut session) => {
            if let Result.Ok(()) = session.play() {
                if let Option.Some(frame) = session.take_due_frame() {
                    println("first picture at {} ms", frame.pts_ms)
                }
                if let Option.Some(block) = session.take_audio() {
                    let _ = session.advance_frames(block.frames())
                }
            }
        }
        Result.Err(e) => println("{e}"),
    }
}
```

`PlaybackOptions` sets the picture size and filters, the streams, the audio block size and rate, and the two queue
bounds. Audio blocks are interleaved `f32` samples at the requested rate and channel count; a deterministic test sink
can consume them and call `advance_frames` without any audio hardware.

### Write pictures and sound

```carrot
use images.{Image, Rgba}
use video.{AudioSettings, Rational, VideoWriter, WriterOptions, is_available}

fn main(): Result<()> {
    if !is_available() {
        return Result.Ok(())
    }
    let options = WriterOptions {
        sound: Option.Some(AudioSettings.new(48000, 1)?),
        ..WriterOptions.new(640, 360, Rational.new(30, 1))
    }
    let mut film = VideoWriter.create("tone.mkv", options)?
    for frame in 0..90 {
        let level = (frame * 255 / 90) as u8
        film.write_image(&Image.filled(640, 360, Rgba.rgb(level, 40, 120))?)?
        let tone: List<f32> = (frame * 1600..(frame + 1) * 1600).map(|i| (i as f32 * 0.0576).sin() * 0.2).collect()
        film.write_samples(tone.as_slice())?
    }
    let _ = film.finish()?
    Result.Ok(())
}
```

## Parts

- **`PlaybackSession`** plays the pictures and sound of a local file against a caller-driven clock, with bounded queues,
  asynchronous open, seeking that flushes both tracks, and end/error events.
- **`Input`** opens a file, a URL (`https`, `rtsp`, `srt`, `rtmp`, `hls`, … as the build has them), a capture device,
  bytes (`from_bytes`), or any `Read + Seek` (`from_reader`). It has streams, chapters, programs, covers, seeking,
  timeouts, and `Cancel` from another task.
- **`Output`** is its counterpart (`create`, `to_memory`, `to_writer`), with tags, chapters, attachments, and stream
  roles.
- **`Decoder`** and **`Encoder`** work on processors and graphics cards. Encoders take frames of any size, format, rate,
  or layout and convert them.
- **`FilterGraph`** runs FFmpeg's filters (`scale`, `overlay`, `drawtext`, `loudnorm`, … over 400) in its own
  notation, with any number of inputs and outputs, and **`PacketFilter`** its bitstream filters.
- **`Scaler`** and **`Resampler`** convert single frames.
- **`SubtitleDecoder`** and **`SubtitleEncoder`** handle text and picture subtitles.
- **`video.registry`** lists codecs, formats, filters, protocols, devices, and the options of each.
- **`video.raw`** has all of FFmpeg's exported C functions (some 900), its structures, its constants, wrappers for its
  six formatting variadic functions (`av_log`, `av_log_once`, `av_strlcatf`, `av_asprintf`, `av_bprintf`, `avio_printf`,
  passing already-formatted text through `"%s"`), and Carrot rewrites of its useful C `static inline` helpers
  (`av_make_q`, `av_cmp_q`, `av_q2d`, `av_inv_q`, `avio_tell`, `av_make_error_string`, `av_bprint_is_complete`,
  clip/saturate/float-bit/bit-count helpers). It is generated by `tools/bindgen.py` from the headers of both versions.

```carrot
use video.{Decoder, FilterGraph, FilterInput, Input, MediaKind}

fn sharpest_moment(path: str): Result<()> {
    let mut input = Input.open(path)?
    let stream = match input.best(MediaKind.Video) {
        Option.Some(stream) => stream,
        Option.None => return Result.Ok(()),
    }
    let mut decoder = Decoder.new(&stream)?
    let mut graph = FilterGraph.new(List.from([FilterInput.Video(stream.parameters().video().unwrap())]), "blurdetect")?
    while let Option.Some(packet) = input.read()? {
        if packet.stream() != stream.index() {
            continue
        }
        for frame in decoder.decode(&packet)? {
            for measured in graph.filter(&frame)? {
                println("{measured.seconds():?}: {measured.metadata().get("lavfi.blur"):?}")
            }
        }
    }
    Result.Ok(())
}

fn main() {
    let _ = sharpest_moment("holiday.mp4").is_ok()
}
```

## Graphics cards

`Hardware` chooses: `Auto`, `Cpu`, `Gpu`, or `Named("cuda")`. `Auto` decodes on a card from Full HD up if one can, and
encodes there if it has the codec; whatever fails goes to the processor. `Gpu` is an error where no card can do it.
NVIDIA (NVDEC/NVENC), AMD (AMF, VA-API), Intel (Quick Sync, VA-API), and Apple (VideoToolbox) are covered, as well as
Direct3D 11 and 12 and Vulkan for decoding. `VideoWriter` and `Encoder` use the processor unless told otherwise, as the
same quality takes fewer bits there.

On a 16-thread desktop with a Radeon RX 7800 XT and FFmpeg 9.1:

| Work | Processor | Card |
| --- | --- | --- |
| Read 1920x1080 H.264 as RGBA images, pictures a second | 310 | 255 |
| Convert 5 s of 1920x1080 at 30 a second to H.264, seconds | 1.0 | 0.9 |
| The same to AV1 | 1.1 | 0.9 |

## Limits

- `av_sscanf` is omitted from `video.raw` (parse strings with Carrot's `str` methods instead); the six formatting
  variadic functions take already-formatted C text and pass it through a fixed `"%s"` format string.
- WebAssembly programs compile, but `is_available()` is false there.
- Files from strangers are parsed by FFmpeg's C code. Keep FFmpeg up to date, and set `InputOptions.options`
  `protocol_whitelist` if a file must not open others.

## Examples

- [`examples/convert`](https://github.com/RicardoMilos7/carrot/tree/main/packages/video/examples/convert) converts a file and shows the progress.
- [`examples/contact_sheet`](https://github.com/RicardoMilos7/carrot/tree/main/packages/video/examples/contact_sheet) makes one image of a video's moments.

The rules are in [`spec/video.md`](https://github.com/RicardoMilos7/carrot/blob/main/spec/video.md).
