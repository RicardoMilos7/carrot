# audio

Pure-Carrot audio decoding, encoding, format conversion, resampling, DSP, and real-time-safe playback and capture for Carrot (issue #627, [spec/audio.md](https://github.com/RicardoMilos7/carrot/blob/main/spec/audio.md)).

```carrot
use audio.{AudioBuffer, ResampleQuality, decode, encode_wav, resample}

fn main() {
    let tone = AudioBuffer.sine(440.0, 0.25, 44100, 1, 0.5)
    let up = resample(&tone, 48000, ResampleQuality.WindowedSinc).unwrap()
    let wav = encode_wav(&up).unwrap()
    let decoded = decode(wav.as_slice()).unwrap()
    assert_eq(decoded.sample_rate, 48000)
}
```

## Features

- **Codecs (pure Carrot, zero native codec dependencies):**
  - **WAV**: read and write PCM (`U8`, `I16`, `I24`, `I32`), IEEE float (`F32`, `F64`), G.711 A-law/mu-law, `WAVE_FORMAT_EXTENSIBLE` (>2 channels), and `LIST`/`INFO` metadata.
  - **FLAC** (RFC 9639): native decoder supporting `STREAMINFO`, `SEEKTABLE`, `VORBIS_COMMENT`, CRC-8/CRC-16 checks, `CONSTANT`/`VERBATIM`/`FIXED`/`LPC`, Rice/Rice2, wasted bits, stereo decorrelation, and 4–32 bit depths.
  - **Ogg Vorbis** (RFC 3533 + Vorbis I): Ogg CRC-32 demuxer plus complete Vorbis I decoder (codebooks, Floor 0/1, Residue 0/1/2, square-polar coupling, slope window, FFT-based IMDCT, overlap-add, granule trimming).
  - **MP3** (MPEG-1/2/2.5 Layer III): ID3v2/ID3v1 tags, Xing/Info/LAME/`Lavf`/`Lavc` gapless trimming, bit reservoir, Huffman decoding, MS & intensity stereo, short/mixed/start/stop blocks, antialiasing, IMDCT, and 32-band polyphase synthesis filterbank.
- **Conversion & resampling:**
  - `SampleFormat` conversion (`U8`, `I16`, `I24`, `I32`, `F32`, `F64`, `ALaw`, `MuLaw`) with optional TPDF dithering (`DitherRng`).
  - Planar/interleaved helpers (`deinterleave`, `interleave`) and ITU-R BS.775 channel remixing (`remix_channels`).
  - Offline `resample()` and stateful streaming `Resampler` with `Linear`, `Cubic`, and Blackman-windowed sinc (`WindowedSinc`) quality modes.
- **DSP & synthesis:** `ToneGenerator`, `BiquadFilter` (RBJ EQ cookbook), `AdsrEnvelope`, `fft_radix2`, `dominant_frequency`, `db_to_linear`/`linear_to_db`, and `AudioBuffer` editing utilities (`normalize`, `fade_in`, `fade_out`, `mix_in`, `reverse`, `to_mono`, `to_stereo`).
- **Bounded PCM16 helpers (retained API):** `PcmSpec`, `pcm16`, `PcmCursor`, `decode_wave_pcm16`, and `encode_wave_pcm16` remain available for fixed-limit in-memory PCM16 mixing, looping cursor navigation, and classic 16-bit WAVE bytes (up to 16 MiB).
- **Real-time-safe callback API:**
  - `RtBuffer` pre-allocated sample view and lock-free SPSC `RingBuffer` (`Send + Sync`, atomic cursors, zero heap allocation in `pop_into_rt`/`push_from_rt`/`push_one`/`pop_one`).
  - `OutputStream.open` / `open_with` / `open_ring` and `InputStream.open` / `open_with` / `open_ring`.
  - `OfflineRenderer` for deterministic headless block rendering.

## High-level playback, mixing, recording, and devices

- `Player` owns one decoded `AudioBuffer` on an output stream with `play`, `pause`, `resume`, `stop`, `seek`,
  `set_looping`, `set_volume`, `state`, `position`, `finished_count`, and `device_lost`. It starts paused and uses a
  zero-allocation callback.
- `Mixer` mixes several sounds at once with independent `MixBus.Sfx` / `MixBus.Music` gains, pre-allocated voices,
  per-voice pause/seek/loop/volume controls, `mix(frames)` for offline rendering, and `mix_into_rt` for zero-allocation
  blocks. `add_sound` converts sample rate/channel layout once.
- `AudioRecorder` captures through a bounded lock-free ring and returns whole-frame `RecordedBlock`s
  (`read` / `read_block`) with overrun flags and `level` / `level_dbfs` metering.
- `DeviceMonitor` polls `list_devices` snapshots for added, removed, and changed endpoints; `list_output_devices` and
  `list_input_devices` filter by direction. Device capabilities (`min_channels`, `max_channels`,
  `default_sample_rate`, `supported_formats`) travel with each `DeviceInfo`.
- Streams expose `device_lost` and `StreamStats.device_lost` for invalidated endpoints; `simulate_device_lost` makes
  loss deterministic in tests.

Runnable examples:

```sh
carrot run packages/audio/examples/tone.ct -- --list-devices
carrot run packages/audio/examples/tone.ct -- --offline
carrot run packages/audio/examples/tone.ct -- --play
carrot run packages/audio/examples/mic_meter.ct -- --record
```

## Playback and capture backends

| Backend | Platform | Status in pure Carrot |
| --- | --- | --- |
| `BackendKind.Wasapi` | Windows | **Live** (default on Windows) event-driven playback, capture, and endpoint discovery via `windows.wasapi` COM vtables |
| `BackendKind.WinMm` | Windows | **Live** fallback playback and capture via `windows.winmm` (`winmm.dll`, `CALLBACK_EVENT`) |
| `BackendKind.PulseAudio` | Linux | **Live** (default when PulseAudio/PipeWire socket is present) playback and capture over native `AF_UNIX` socket protocol |
| `BackendKind.Alsa` | Linux | **Live** playback and capture loading `libasound.so.2` dynamically via `std.dylib.Library` (zero build-time link dependency) plus `/proc/asound/pcm` discovery |
| `BackendKind.CoreAudio` | macOS | **Live** (default on macOS) `AudioQueue` playback, capture, and HAL discovery loading `AudioToolbox`/`CoreAudio` dynamically via `std.dylib.Library` |
| `BackendKind.CoreAudio` | iOS | **Live** (default on iOS) `AudioQueue` playback and capture under the app's `AVAudioSession` |
| `BackendKind.AAudio` | Android | **Live** (default on Android) playback and capture loading `libaaudio.so` dynamically |
| `BackendKind.Null` | All | **Live** paced OS-thread virtual backend for headless rendering and CI |

## Android and iOS

Playback and capture use the same types as on a desktop. The app must handle
three things that the system leaves to it.

**Ask for the microphone.** Without the permission, opening capture gives
`AudioError.PermissionDenied` (on Android 10 and 11, a
`DeviceError` that names the permission). The package never asks by itself. On Android,
declare `android.permission.RECORD_AUDIO` in the manifest and call
`requestPermissions`. On iOS, set `NSMicrophoneUsageDescription` in `Info.plist`
and call `requestRecordPermission`.

**Hold the audio during interruptions.** `interrupt_audio()` holds every stream
in the process, and `resume_audio()` lets them continue where they were. On iOS
the package calls both when a phone call or another app takes the audio. On
Android, forward the focus changes yourself, through a native function of your
app that calls them:

```java
AudioManager.OnAudioFocusChangeListener listener = change -> {
    if (change == AudioManager.AUDIOFOCUS_GAIN) nativeResumeAudio();
    else nativeInterruptAudio();
};
```

**Pick a route only if you need to.** iOS chooses the route. On Android you can
name one as `aaudio:<id>`, with an id from `AudioDeviceInfo.getId()`.

Both systems accept `I16` and `F32` samples. AAudio takes 8000–192000 Hz and up
to 8 channels, and converts to the device's rate. If a headset is unplugged on
Android, the stream moves to the new route; if none appears within 2 seconds,
`device_lost()` becomes true.

No backend is ever replaced by silence. If a system has no live backend, opening
a stream fails unless you ask for `BackendKind.Null` by name.

An emulator shows that audio is delivered, not that it can be heard. Check the
speaker, headset, and microphone on a physical phone before you ship.

## Platform linking

`packages/audio/carrot.toml` links only `winmm` and `ole32` on Windows (`[target.windows.link] libs = ["winmm", "ole32"]`). Linux and macOS require no build-time native audio link dependencies; `libasound.so.2` and Apple's `AudioToolbox`/`CoreAudio` frameworks are loaded dynamically at run time with `std.dylib.Library`.

## Verification

```sh
carrot test packages/audio
carrot test --release packages/audio
target/carrot_test_driver check_audio
```

### Streaming from a file

For long native WAV, FLAC, MP3 and Ogg Vorbis sources, use `FileDecoder` on a producer thread rather
than loading the entire song with `decode_file`. The decoder works at the
source sample rate, writes finite interleaved `f32` samples, and retains only
32 KiB of encoded scratch regardless of WAV duration. FLAC retains a bounded
encoded frame (at most 16 MiB), one decoded block (at most 65,535 frames ×
8 channels), and at most 4,096 seek points. Accurate FLAC seeks verify frame
headers and CRC; without a seek table, backwards seeks replay from the beginning.
FLAC streams with unknown duration are scanned at open. MP3 retains one
MPEG frame, bounded bit reservoir and synthesis history; it reads Xing/LAME
encoder delay and padding. Ogg Vorbis validates every Ogg page CRC and
sequence, retains packets up to 1 MiB and bounds expanded codebook storage
to 128 MiB; final granule sets the end boundary. Chained/multiplexed Ogg
streams and format changes within MP3 are refused. MP3 and Vorbis duration
scans never retain the complete source; backward seeks replay from the beginning
so their CPU cost grows with distance. Run seeks on the feeder, not the callback. The caller can keep
one output list and reuse its allocation. A read is bounded to 16,384 frames.

```carrot
use audio.FileDecoder

fn main(): Result<()> {
    let mut decoder = FileDecoder.open("theme.wav")?
    let mut block = List<f32>.with_capacity(1024 * decoder.channels() as usize)
    decoder.seek(decoder.sample_rate() as u64 * 30)?
    let read = decoder.read(&mut block, 1024, looping: true)?
    println("Read {read} frames from {} Hz", decoder.sample_rate())
    Result.Ok(())
}
```

Reads distinguish errors from short/zero EOF; a looping read wraps at the
exact source-frame boundary. Use `FileDecoder.open_cancellable(path, &token)`
for scans at open and `decoder.read_cancellable(&mut block, 1024, &token)`
for bounded blocks and compressed seek-history replay. The shared
`std.task.CancellationToken` can be cancelled by another task. A cancelled
operation returns `AudioError.Cancelled`; a cancelled read empties the output
and retains the original logical cursor, so a fresh token can retry. Normal
EOF is still a successful short/zero read. `seek` changes the logical frame
in O(1); the next read performs any required I/O or history replay. Cancellation
is cooperative at metadata/chunk/page/packet/frame and bounded I/O
checkpoints, not a hard deadline or forced interruption of an OS syscall.
No worker is started by the API.

These are synchronous seekable regular-file APIs, not real-time audio callbacks.
Use the ring-buffer APIs to deliver decoded PCM to the device. Source probing
and decoding share one already-opened file descriptor. Truncated file reads
return `UnexpectedEof`, and malformed data (including CRC-valid invalid
Vorbis comment headers) is rejected. Unsupported containers/codec variants
return an error rather than invoking the unbounded whole-file decoder.

The checked-in `examples/stream_file.ct` prints the source duration and reads
eight 1,024-frame blocks. A Linux x86-64 Release smoke measurement used generated
8 kHz mono silence (FFmpeg `anullsrc`, 60 s and 3,600 s), with the process peak
resident set measured by `wait4`. These are single-run process RSS observations,
not allocator or device playback benchmarks:

| format | 60 s peak RSS (KiB) | 3,600 s peak RSS (KiB) |
| --- | ---: | ---: |
| FLAC | 1,032 | 1,028 |
| MP3 | 1,160 | 1,288 |
| Vorbis | 1,288 | 1,336 |

All three reported 480,000 and 28,800,000 source frames respectively and
read 8,192 frames. For reproduction, create local fixtures with
`ffmpeg -f lavfi -i anullsrc=r=8000:cl=mono -t 60 -c:a flac short.flac`
(and repeat with `-t 3600`, `libmp3lame`/MP3, or `libvorbis`/Ogg).
Build the example with `carrot build --release packages/audio --example stream_file`
and point the resulting executable at each fixture. Exact file sizes and timing
depend on encoder settings. Real-time device and non-Linux behavior require
their own validation.
