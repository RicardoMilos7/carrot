# Video

The official `video` package: reading, writing, converting, and filtering video, audio, and subtitles through FFmpeg.
The guide is [`packages/video/README.md`](../packages/video/README.md).

**VI1. Loading.** Nothing links to FFmpeg. The first use loads its seven libraries (`avutil`, `swresample`, `swscale`,
`avcodec`, `avformat`, `avfilter`, `avdevice`) of one release and keeps them until the program ends. FFmpeg 9 is taken
before FFmpeg 8, and no other release. `CARROT_FFMPEG_DIR` names the only directory to look in, with its `bin` and
`lib`. Without it these are searched in order: the program's directory; the system loader's search on Linux and macOS;
Homebrew's `lib` directories on macOS; the absolute directories of `PATH` on Windows. Relative directories never are.
Only `avdevice` may be missing. Failure is `VideoError.Missing`, and a later use tries again. WebAssembly programs
compile, and every use fails there.

**VI2. Two releases, one layout.** `video.raw` has the layouts of FFmpeg 9. The safe API reads only fields that both
releases have at the same place, which `packages/video/tools/bindgen.py` checks against the headers of both, and fails
if a function differs or an unreviewed variadic or inline function is left out. Functions are found by name when they
are first called; calling one that the loaded release does not have panics. The six formatting variadic functions take
already-formatted text and pass it through `"%s"`, and useful C `static inline` helpers (`av_make_q`, `av_cmp_q`,
`av_q2d`, `av_inv_q`, `avio_tell`, `av_make_error_string`, `av_bprint_is_complete`, clip, saturate, float-bit, and
bit-count helpers) are rewritten in Carrot. `AVIOContext` ends before the field whose size depends on the system.

**VI3. Errors.** Every failure is a `VideoError`: `FFmpeg` has the code, what was tried, and FFmpeg's message;
`Invalid` is a wrong argument, found before FFmpeg is asked; `Unsupported` is something that this build or this
computer cannot do; `Io` comes from the program's own reader or writer. An option that nothing used is an error. FFmpeg
prints nothing but fatal messages unless `set_log_level` says so; some encoder libraries print on their own.

**VI4. Ownership.** Every type frees what it has when it is dropped. Cloning a `Frame` or a `Packet` shares its data,
and writing to a shared one copies it first. Values can move to another task but not be used by two at once, except
`Cancel`.

**VI5. Time.** Times are `i64` counts of a `Rational` unit, which each frame and packet carries, or `f64` seconds. The
readers and the converters count seconds from the start of the file (`Input.start`), and `Input.seek` counts them as the
file does. `rescale` rounds to the nearest and halves away from zero. A picture is shown until the next one, so
`VideoReader.seek` goes on with the picture that covers the time.

**VI6. Conversion.** `Encoder` and `FilterGraph` take frames of any form and convert them to theirs. An encoder drops
frames whose time does not grow. RGB becomes YUV with the BT.709 matrix from 720 lines up and with BT.601 below, in the
limited range, unless `VideoSettings.color` says otherwise.

**VI7. Hardware.** `Cpu` never uses a graphics card. `Gpu` and `Named` fail where none can do the work. `Auto` decodes on
a card from 1920x1080 up, and AV1 only without a software decoder; it encodes on the first card whose encoder opens; and
it falls back to the processor. Frames come to main memory unless `DecoderOptions.keep_on_gpu` is set. On Linux, a kind
of device whose system libraries are missing (`libva`, `libva-drm`, `libdrm`, `libva-x11`, or `libX11`) cannot be opened:
the error names the library, and FFmpeg is not asked, because portable builds end the program there.

**VI8. Codecs by name.** An encoder is named by codec (`h264`) or by implementation (`libx264`, `h264_nvenc`). For a
codec, the package's order of preference is tried, then FFmpeg's own; an encoder that FFmpeg calls experimental is taken
only if there is no other. `Output.default_codec` names H.264 for MP4 if there is an encoder of it, and another codec
that the format can hold if there is none for the usual one. `quality` is constant quality in the encoder's scale;
without it and without a bit rate, encoders that would start from a fixed rate get one from the size and the frame rate.

**VI9. `transcode`.** It takes the best stream of pictures and that of sound, and subtitles on request. Pictures come out
upright, at a steady rate, and with even sizes, which `max_width` and `max_height` only reduce; a GIF gets its own palette
and at most 15 pictures a second unless asked otherwise. Sound keeps its rate and layout where the codec can, and its
gaps are filled. Times, chapters included, start at `start`. `Track.Copy` starts at the last key frame before it. Covers
are left out.

**VI10. Playback.** `PlaybackSession` plays the pictures and sound of a local file without depending on Radish or an
audio device. `open_async` opens on an OS thread and delivers one `Result` through a bounded channel; `poll` never waits
and `wait` joins the opener. The session starts paused; `play`, `pause`, and `resume` control the clock, and
`advance_ms` or `advance_frames` moves it (the caller drives it from its audio sink). `duration`, `duration_ms`,
`position`, and `position_ms` report the timeline. The video and audio queues are bounded (`video_queue` pictures and
`audio_queue` blocks of `audio_block_frames` frames); the video queue holds RGBA pictures at the requested size, and the
audio queue holds interleaved `f32` blocks at `sample_rate` and `channels`. Each track is read from its own input, so a
full queue of one track never starves the other. `take_frame` returns decoded pictures ahead of the clock and
`take_due_frame` returns the next picture whose timestamp the clock reached; `take_audio` returns the next block for the
sink, which calls `advance_frames(block.frames())` after consuming it. `PlaybackFrame` and `PlaybackAudio` carry the seek
generation and milliseconds, so a picture can be offered to a Radish `VideoSurface` with its generation and timestamp.
`seek` and `seek_ms` seek both inputs, reset both decoders and the resampler, flush both queues, and grow the generation;
earlier frames and blocks are stale and rejected by `is_stale`. `take_event` reports `Ended` once the inputs and queues
are drained and the clock reaches the media end, and `Error` (with `last_error` and `is_failed`) on a decode or seek
failure; the session stops after an error. Files without an audio stream play silently, and audio-only files work the
same way. No audio package, Radish package, or physical device is required for tests: a deterministic sink consumes
blocks and advances the clock. Tests cover bounded queues, markers that match picture and sound after pause, resume, and
seeks, stale generations, silent files, asynchronous open, and error events.

## Verification

`packages/video/src/video_tests.ct` encodes and reads back every kind of stream, checks pictures by content, seeks,
converts, filters, reads damaged files, and plays synthetic marker clips with a deterministic clock and sink. The tests
are skipped, and reported so, without FFmpeg; CI installs the pinned build of `packages/video/tools/ffmpeg.py` for them
on Linux and Windows. The examples of the documentation run only as far as they need no FFmpeg, unless it is in `PATH`.
