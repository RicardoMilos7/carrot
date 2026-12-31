---
title: Audio
description: Decode WAV/FLAC/Ogg Vorbis/MP3, resample, apply DSP, and stream real-time audio with the official audio package.
---

The official `audio` package provides pure-Carrot audio decoding and encoding, sample-format and sample-rate
conversion, DSP building blocks, a real-time-safe callback API, and cross-platform playback and capture backends.
It requires no native codec libraries (`ffmpeg`, `libflac`, `libvorbis`, `libmpg123`).

## Decode, process, and encode WAV

Use `detect_format` or `decode` to read WAV, FLAC, Ogg Vorbis, or MP3 bytes into an interleaved `f32` `AudioBuffer`.
Edit buffers, convert sample formats with optional TPDF dithering, resample, and write WAV output with `encode_wav` or
`encode_wav_with`.

```carrot
use audio.{
    AudioBuffer,
    BiquadFilter,
    BiquadType,
    ResampleQuality,
    SampleFormat,
    decode,
    encode_wav_with,
    remix_channels,
    resample,
}

fn main() {
    let mono = AudioBuffer.sine(440.0, 0.05, 44100, 1, 0.5)
    let mut stereo = remix_channels(&mono, 2).unwrap()
    let mut lpf = BiquadFilter.new(44100.0, 2, BiquadType.LowPass, 2000.0, 0.707, 0.0).unwrap()
    lpf.process_buffer(&mut stereo)

    let resampled = resample(&stereo, 48000, ResampleQuality.WindowedSinc).unwrap()
    let wav_bytes = encode_wav_with(&resampled, SampleFormat.I24, true).unwrap()
    let roundtrip = decode(wav_bytes.as_slice()).unwrap()
    assert_eq(roundtrip.sample_rate, 48000)
    assert_eq(roundtrip.channels, 2)
}
```

## Stream and seek long audio files

For long native WAV, FLAC, MP3 and Ogg Vorbis recordings, use
`FileDecoder` rather than decoding the complete source into memory. It owns
one seekable regular file and decodes at most 16,384 frames per request into
a reusable interleaved `List<f32>` at the source sample rate. Reads may loop
exactly at source-frame boundaries. Seek changes the logical frame; for
compressed formats the next read may replay codec history without retaining
the entire stream in memory.

The MP3 duration scan records one validated file offset per 32 frames, up to 65,536
offsets (512 KiB). A distant seek primes the bit reservoir from the preceding block and
decodes at least two preroll frames before the target. It preserves the decoder’s sample
timeline, including encoder delay. If the index or history is insufficient, decoding falls
back to cancellable replay. Opening still scans the entire file.

Use a producer task and a shared cancellation token for duration scans and
seek-history replay. This complete, device-free example demonstrates a
cancelled operation without touching any audio file:

```carrot
use std.task.CancellationToken

use audio.{AudioError, FileDecoder}

fn main() {
    let stop = CancellationToken.new()
    stop.cancel()
    match FileDecoder.open_cancellable("not-opened.wav", &stop) {
        Result.Err(reason) => assert_eq(reason, AudioError.Cancelled),
        Result.Ok(_) => panic("cancelled opening should fail"),
    }
}
```

For normal decoding, use `FileDecoder.open(path)` and
`decoder.read(&mut block, 1024, looping: true)`. For cancellation during work,
pass a live token to `open_cancellable(path, &stop)` and
`read_cancellable(&mut block, 1024, &stop, looping: true)`. A cancelled read
returns `AudioError.Cancelled`, empties the block and preserves the logical
cursor. EOF remains a successful short or zero read; errors indicate malformed
or unreadable data. Cancellation checks between bounded codec operations;
an OS file operation already in progress is not forcibly interrupted. File I/O
and decoding belong on the producer, never inside a real-time audio callback.
Feed its decoded PCM through the existing ring buffer.

## Real-time-safe callbacks and offline rendering

Audio callbacks receive a pre-allocated `RtBuffer` and a `CallbackContext`. To pass data between your main thread and
the audio thread without locking or allocating on the audio thread, use `RingBuffer` (a lock-free SPSC queue) with
`OutputStream.open_ring` or `InputStream.open_ring`. Use `OfflineRenderer` for deterministic headless rendering.

```carrot
use audio.{
    CallbackContext,
    OfflineRenderer,
    RingBuffer,
    RtBuffer,
    StreamConfig,
}

fn main() {
    let rb = RingBuffer.new(256)
    let seed = List<f32>.from([0.25, -0.25, 0.5, -0.5])
    assert_eq(rb.push_slice(seed.as_slice()), 4)

    let mut renderer = OfflineRenderer.new(StreamConfig.new(48000, 1, 4)).unwrap()
    let out = renderer.render(1, |dst: &mut RtBuffer, _ctx: CallbackContext| {
        let _ = rb.pop_into_rt(dst)
    })
    assert_eq(out.frame_count(), 4)
    assert((out.samples[2] - 0.5).abs() < 0.0001)
}
```

## High-level player, mixer, recorder, and devices

`Player` controls one decoded buffer with pause/resume/seek/looping/volume and reports finished and device-loss state.
`Mixer` mixes multiple sounds with separate SFX and music buses and renders both offline and zero-allocation RT blocks.
`AudioRecorder` returns bounded whole-frame blocks with a sticky overrun flag and level metering. `DeviceMonitor`
compares device snapshots to report added, removed, and changed endpoints.

```carrot
use audio.{AudioBuffer, AudioRecorder, BackendKind, MixBus, Mixer, PlaybackState, Player, StreamConfig}

fn main() {
    let tone = AudioBuffer.sine(440.0, 0.05, 48000, 1, 0.2)
    let mut player = Player.open(tone, Option.Some(BackendKind.Null)).unwrap()
    player.set_looping(true).unwrap()
    player.play().unwrap()
    assert(player.state() == PlaybackState.Playing)

    let mut mixer = Mixer.new(48000, 1, 4).unwrap()
    let sound = mixer.add_sound(&AudioBuffer.sine(880.0, 0.01, 48000, 1, 0.2)).unwrap()
    let _voice = mixer.play_on(sound, MixBus.Music).unwrap()
    let block = mixer.mix(32)
    assert_eq(block.frame_count(), 32)

    let mut cfg = StreamConfig.new(48000, 1, 128)
    cfg.backend = Option.Some(BackendKind.Null)
    let mut recorder = AudioRecorder.open(cfg, 4096).unwrap()
    let chunk = recorder.read_block().unwrap()
    assert(chunk.frames <= 1024)
    recorder.stop()
}
```

Radish wraps the same package in an app-owned `AudioService` for music players, games, and explicit microphone
recording. Effects load, play, pause, resume, stop, seek, loop, and set volumes or recording; `AudioEvent` messages
return rate-limited positions, finished/stopped/failed/device-lost results, device lists/changes, and bounded
recording blocks/levels. `AudioConfig.headless()` selects the Null backend for tests. See the
[Radish audio guide](../../radish/docs/audio/) and `packages/radish/examples/audio_player.ct`.

## Backends and platform support

`detect_backend()` selects the host's live pure-Carrot backend:

| Backend | Platform | Status |
| --- | --- | --- |
| `BackendKind.Wasapi` | Windows | Live (default on Windows) event-driven playback, capture, and endpoint discovery via `windows.wasapi` COM vtables. |
| `BackendKind.WinMm` | Windows | Live fallback playback and capture via `windows.winmm` (`winmm.dll`, `CALLBACK_EVENT`). |
| `BackendKind.PulseAudio` | Linux | Live (default when PulseAudio/PipeWire socket is present) playback and capture over the native `AF_UNIX` socket protocol. |
| `BackendKind.Alsa` | Linux | Live playback and capture loading `libasound.so.2` dynamically via `std.dylib.Library` (zero build-time link dependency) plus `/proc/asound/pcm` discovery. |
| `BackendKind.CoreAudio` | macOS | Live (default on macOS) `AudioQueue` playback, capture, and HAL discovery loading `AudioToolbox`/`CoreAudio` dynamically via `std.dylib.Library`. |
| `BackendKind.CoreAudio` | iOS | Live (default on iOS) `AudioQueue` playback and capture under the app's `AVAudioSession`. |
| `BackendKind.AAudio` | Android | Live (default on Android) playback and capture loading `libaaudio.so` dynamically. |
| `BackendKind.Null` | All | Paced OS-thread virtual backend for headless apps and CI. |

For low-level platform constants, structs, and declarations, see [platform bindings](/packages/platform-bindings/).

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

## Bounded PCM16 helpers

The earlier in-memory PCM16 API (`PcmSpec`, `pcm16`, `PcmCursor`, `decode_wave_pcm16`, and `encode_wave_pcm16`) remains
available for bounded, zero-I/O 16-bit mixing and frame-indexed looping navigation (up to 16 MiB per buffer and 16384
frames per block).
