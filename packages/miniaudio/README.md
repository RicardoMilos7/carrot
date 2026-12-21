# miniaudio 0.11.23

Memory WAV/FLAC decoding, IEEE float WAV and optional lossless PCM16 FLAC
encoding, fixed-buffer and streaming playback, and bounded audio capture. File codecs do
not require a device. The Null backend plays and records silence without
accessing an audio card.

```carrot
use miniaudio.{Audio, Backend, Pcm}

fn play_silence(): Result<()> {
    let audio = Audio.open()?
    let pcm = Pcm.new(48000, 1, List.from([0.0 as f32, 0.0]))?
    let playback = audio.play(&pcm, Backend.Null)?
    assert(playback.frames_consumed() <= 2)
    Result.Ok(())
}
```

The explicit bridge in `native/bridge.c` keeps device and decoder structs
out of the package ABI. It owns a private PCM copy and the realtime callback
only copies samples or fills silence and updates a lock-free counter. Use
`Pcm.generate` to fill that fixed buffer with a Carrot closure before opening
the device. The native audio thread never calls Carrot. `Audio.capture` explicitly
opens an input device and copies interleaved frames into a fixed-capacity
queue. Use `Capture.read_into` with a pre-sized buffer to avoid allocating
on repeated reads. If the consumer falls behind, the newest excess frames
are discarded and counted by `dropped_frames`. Dropping `Capture` stops
the device before releasing the queue and shared library. Physical input
requires an authorized device; the examples only open the Null backend.

Dropping `Playback` stops the device and joins callback use before freeing
the context and its samples. Decode output is bounded and not returned
partially on error. MP3 support is disabled. Upstream miniaudio handles FLAC
decoding, and the optional libFLAC bridge adds in-memory PCM16 encoding.

## Decode WAV or FLAC in blocks

Use `Audio.decoder` when you need to process a long track without keeping
its full decoded PCM in memory. It owns a bounded copy of the encoded
bytes (up to 8 MiB), does not open a device, and may outlive both your
encoded byte buffer and the `Audio` handle. Dropping it closes the native
decoder exactly once. Rebuild the bridge for this API; existing
ABI-1 bridges still implement the original one-shot `Audio.decode`.

```carrot
use miniaudio.{Audio, AudioError}

fn count_frames(audio: &Audio, encoded: [u8]): Result<u64, AudioError> {
    let mut decoder = audio.decoder(encoded, 48000, 2)?
    let mut samples = List<f32>.new()
    samples.resize(512 * decoder.channels() as usize, 0.0)
    let mut total: u64 = 0
    loop {
        let frames = decoder.read_into(&mut samples)?
        if frames == 0 { break }
        total = total + frames as u64
    }
    Result.Ok(total)
}
```

In the reusable buffer, only the first `frames * decoder.channels()`
samples are valid for this block. Use `read` to get an owned `Pcm` instead,
or `rewind` to replay the same source. Discard a buffer after a failed
read; it may have been partly written.

```sh
carrot run packages/miniaudio/examples/decode_blocks.ct -- /tmp/libcarrot_miniaudio.so \
  packages/miniaudio/tests/fixture.wav packages/miniaudio/tests/fixture.flac
```

## Stream playback and real-time projection

Use `Audio.stream` for an empty queue or `Audio.stream_prefilled` to queue an
initial block before startup. Generate or decode interleaved samples on your
own thread, then call `PlaybackStream.write` to enqueue them. It returns a
frame count without waiting for space; keep the unaccepted tail for the next
write. Use `queued_frames` as a refill hint and `underrun_frames` to detect
gaps. The callback never calls app code: it copies up to two spans from the
fixed ring and writes silence for any missing frames. Dropping the stream
stops the device and discards buffered frames.

For procedural audio, allocate a scratch list once and call
`PlaybackStream.write_generated` on the owner thread. The closure receives
the frame index within the block and the channel. It produces only the
complete frames that fit the scratch list and the queue's free-space
snapshot; it is not called for a full queue. The library never runs this
closure on the audio thread, and the unused scratch tail is untouched.
Advance your playback position by the count returned on success. A
nonfinite sample rejects the entire block.

```carrot
use miniaudio.{Audio, AudioError, Backend, PlaybackStream}

fn new_stream(audio: &Audio, initial: [f32]): Result<PlaybackStream, AudioError> {
    audio.stream_prefilled(48000, 2, 2048, initial, Backend.Null)
}
```

With a built bridge, run `carrot run packages/miniaudio/examples/stream_null.ct -- /tmp/libcarrot_miniaudio.so`
for a real Null-device refill/underrun smoke test. The deterministic native
ring test additionally verifies sample order and wraparound without a device.
Older ABI-1 bridges still work for their original APIs; rebuild for streaming
playback.

Use a compiler-checked projection to select a channel from each fixed input
frame and optionally invert its sign during playback. The compiler reduces
the literal to a small plan, so the audio thread still runs no Carrot code.
The device output is mono; writes and queue counts use full input frames.

```carrot
use std.realtime
use miniaudio.{Audio, AudioError, Backend, PlaybackStream}

fn project_right(audio: &Audio, frames: [f32]): Result<PlaybackStream, AudioError> {
    let plan = realtime.project_pcm<2>(|frame| -frame[1])
    audio.stream_projected_prefilled(48000, plan, 2048, frames, Backend.Null)
}
```

Provide a literal that only reads `frame[K]` with a constant in-range
channel, optionally negated. Captures, calls, and general DSP are not
accepted. Use `write_generated` for more general caller-thread code.
Rebuild the bridge for the optional projected-playback entry point.

For multichannel output, use `std.realtime.route_pcm<N, M>` and
`Audio.stream_routed[_prefilled]`. The literal output array can reorder,
discard or duplicate channels and invert any selected sample. For
example, `realtime.route_pcm<2, 2>(|frame| [frame[1], -frame[0]])` swaps
stereo and inverts the second output. Input and output widths can each be
one to eight channels, with no arbitrary processing on the device thread.
The [Null example](examples/stream_routed.ct) uses three inputs and two
outputs, and the optional routed entry point requires a rebuilt bridge.

## Convert and filter PCM

Audio.convert resamples and remixes bounded interleaved buffers without
opening a device. Supply the output rate, channel count, and maximum
frames. If the result would exceed that limit the whole call fails.
Audio.filter offers second-order low-pass and high-pass processing on
a complete buffer. Each filter call starts with fresh state; it is not
a stateful streaming effect. The latest bridge reports the symbolic
miniaudio status alongside its message and numeric value.

## Stateful effect chains

Build a device-free effect chain once and reuse it across PCM blocks. The
chain runs synchronously on the caller's thread, not in an audio callback.
Effect nodes run in the order you specify; their filter history and delay
lines carry over from one block to the next.

```carrot
use miniaudio.{Audio, AudioError, Effect, EffectChain}

fn create_effects(audio: &Audio): Result<EffectChain, AudioError> {
    let effects = [Effect.LowPass(1200.0, 2), Effect.Delay(4800, 0.4)]
    audio.effect_chain(48000, 2, effects[0..2])
}
```

Use `process` for an owned result or `process_into` with pre-sized output
storage. Inputs must be normalized float samples in complete interleaved
frames; effects may amplify the output so the bridge does not clip it. Feed
silence to render the tail. The chain supports up to eight native low-pass,
high-pass, band-pass, notch, peaking, shelf, or delay nodes. It is not a
general graph editor and never runs a Carrot closure in native audio.

With a built bridge, run
`carrot run packages/miniaudio/examples/effects.ct -- /tmp/libcarrot_miniaudio.so`.
The native fixture exercises all eight node types with differently partitioned
blocks and checks the exact stereo echo and no-effect pass-through:

```sh
cc -std=c17 packages/miniaudio/tests/effect_chain.c /tmp/libcarrot_miniaudio.so -lm -o /tmp/miniaudio-effect-chain
/tmp/miniaudio-effect-chain
```

On Linux with a GNU-compatible linker, inject failure at every allocation in a
partially built native chain and verify the allocation count returns to zero:

```sh
cc -std=gnu11 -pthread -I/path/to/miniaudio packages/miniaudio/tests/effect_alloc_failure.c \
  packages/miniaudio/native/bridge.c -Wl,--wrap=malloc,--wrap=calloc,--wrap=free -ldl -lm \
  -o /tmp/miniaudio-effect-allocation
/tmp/miniaudio-effect-allocation
```

### Route effects in parallel

For a dry/wet mix, use `effect_graph` with an explicit splitter. Its two
outputs receive identical samples; send one directly to the graph output
and the other through a delay or filter. Multiple routes to a node or the
output are summed. Each output bus can be connected only once, and
node-to-node edges must point to a later index.

```carrot
use miniaudio.{Audio, AudioError, Effect, EffectGraph, EffectNode, EffectRoute, EffectSource, EffectTarget}

fn dry_wet(audio: &Audio): Result<EffectGraph, AudioError> {
    let stages = [EffectNode.Split, EffectNode.Process(Effect.Delay(4800, 0.0))]
    let routes = [
        EffectRoute.new(EffectSource.Input, EffectTarget.Node(0)),
        EffectRoute.new(EffectSource.Node(0, 0), EffectTarget.Output, gain: 0.75),
        EffectRoute.new(EffectSource.Node(0, 1), EffectTarget.Node(1)),
        EffectRoute.new(EffectSource.Node(1, 0), EffectTarget.Output, gain: 0.25),
    ]
    audio.effect_graph(48000, 2, stages[0..2], routes[0..4])
}
```

This supports up to eight nodes and seventeen routes. Every node and
output bus must be connected. The graph is fixed after construction
and never runs a Carrot callback on an audio thread. An ordinary Carrot
`Fn` bound controls capture ownership, not whether the body or a
callee can allocate, block, or panic. Use `Pcm.generate` or produce blocks
on the caller thread and queue them with `Audio.stream` instead.

Verify the native dry/wet mix without hardware:

```sh
carrot run packages/miniaudio/examples/effect_routing.ct -- /tmp/libcarrot_miniaudio.so
cc -std=c17 packages/miniaudio/tests/effect_routing.c /tmp/libcarrot_miniaudio.so -lm -o /tmp/miniaudio-routing
/tmp/miniaudio-routing
```

### Custom second-order filters

Use `Biquad.new(b0, b1, b2, a1, a2)` for a normalized coefficient set with
`a0 = 1`. The bridge rejects nonfinite inputs, feedforward coefficients
outside [−8, 8], and feedback poles at or beyond radius 0.999. The filter
does not clip large gains. Existing graphs keep their original ABI; custom
nodes use a separately resolved symbol, so rebuild the bridge to use them.

```carrot
use miniaudio.{Audio, AudioError, Biquad, EffectGraph, EffectRoute, EffectSource, EffectStage, EffectTarget}

fn shape(audio: &Audio): Result<EffectGraph, AudioError> {
    let custom = Biquad.new(0.5, 0.25, 0.125, -0.5, 0.25)?
    let stages = [EffectStage.Custom(custom)]
    let routes = [
        EffectRoute.new(EffectSource.Input, EffectTarget.Node(0)),
        EffectRoute.new(EffectSource.Node(0, 0), EffectTarget.Output),
    ]
    audio.effect_graph_with_biquads(48000, 2, stages[0..1], routes[0..2])
}
```

With a built bridge, run
`carrot run packages/miniaudio/examples/biquad.ct -- /tmp/libcarrot_miniaudio.so`.
The native fixture additionally checks identity, stereo impulse response
across block boundaries, malformed coefficient indices and unstable poles:

```sh
cc -std=c17 packages/miniaudio/tests/biquad.c /tmp/libcarrot_miniaudio.so -lm -o /tmp/miniaudio-biquad
/tmp/miniaudio-biquad
```

## Building the native bridge on Linux

Obtain the trusted upstream `miniaudio.h` from release tag `0.11.23`.
No build-time or runtime download is performed by this package.

```sh
cc -std=gnu11 -O2 -fPIC -shared -pthread -I/path/to/miniaudio \
  packages/miniaudio/native/bridge.c -ldl -lm -o /tmp/libcarrot_miniaudio.so
carrot test packages/miniaudio
carrot run packages/miniaudio/examples/headless.ct -- /tmp/libcarrot_miniaudio.so \
  packages/miniaudio/tests/fixture.wav packages/miniaudio/tests/fixture.flac
```

The example requires the native bridge and tests decoded sample equality,
bounded output rejection, exact WAV round-trip and null-device playback.
For capture conformance, use:

```sh
carrot run packages/miniaudio/examples/capture_null.ct -- /tmp/libcarrot_miniaudio.so
cc -std=gnu11 -O2 -pthread -I/path/to/miniaudio \
  packages/miniaudio/tests/capture_ring.c -ldl -lm -o /tmp/miniaudio-ring
/tmp/miniaudio-ring
```

The C fixture checks wrap, stereo order, bounds, and overflow without a
device. The Carrot example checks silent Null capture and `Drop` on Linux.
Existing ABI-1 bridges still support their original codecs and playback;
rebuild the bridge to enable capture.

To enable FLAC encoding, install the development headers and library for
libFLAC from a trusted source, then add `-DCMA_WITH_FLAC_ENCODER` and
`-lFLAC` to the compile/link command above. Add `encode-flac` after the
fixture paths to check mono/stereo round-trips and the finalized FLAC
metadata: exact frame counts, final frame sizes, and the PCM checksum.
Without that flag, FLAC decoding still works and attempting FLAC encoding
returns an error; pass `no-flac` to the example to check that configuration.

With the encoder enabled, the device-free C fixture checks exact-fit and
undersized output buffers (assuming the built bridge is at the same path):

```sh
cc -std=c17 packages/miniaudio/tests/flac_buffer.c /tmp/libcarrot_miniaudio.so -o /tmp/miniaudio-flac-buffer
/tmp/miniaudio-flac-buffer
```

Regenerate the WAV with `python3 packages/miniaudio/tests/make_fixture.py`.
The corresponding FLAC uses unmodified samples from that WAV, encoded
by `ffmpeg -i fixture.wav -map_metadata -1 -c:a flac fixture.flac`.

The C11 bridge is also suitable for a native Clang/MSVC or MinGW build
with the platform SDK. The native teardown checks use the Null backend;
they do not verify a real audio device. Runtime defaults
are `libcarrot_miniaudio.so`, `libcarrot_miniaudio.dylib`, and the Windows
system `carrot_miniaudio.dll`. For an explicit authorized absolute
library path use `unsafe Audio.open_path`.

For Windows ARM64, prepare a separate include directory with the package
helper before compiling the bridge. It verifies the original pin and
corrects the upstream flag-clear intrinsic's invalid return in C without
changing the atomic memory order. Use the original header for bindgen.

    python packages/miniaudio/bindings/prepare_windows_arm64.py path/to/miniaudio.h arm64-include/miniaudio.h

Compile the bridge with `arm64-include` on its include path. Create that
directory before running the helper; it never replaces a header.

To verify in-memory DSP against the built bridge:

    carrot run packages/miniaudio/examples/dsp.ct -- /tmp/libcarrot_miniaudio.so

The example checks real mono/stereo mixing, upsampling and downsampling,
DC response for both filters, nonstandard rate/size rounding, and a
native status name on an insufficient output bound.

## Opt in to the upstream C declarations

The safe `miniaudio` package does not link miniaudio at compile time. For
programs that need direct `ma_*` calls, generate a separate module against
the exact pinned 0.11.23 header and the native target you will link:

```sh
python3 packages/miniaudio/bindings/generate_upstream.py /path/to/miniaudio.h src/upstream.ct -- \
  -D MA_NO_MP3 -D MA_NO_ENGINE -D MA_NO_RESOURCE_MANAGER
```

Use the C flags from the build that supplies your symbols. The flags above
match this package's bridge; a Linux GCC setup may also need
`-I "$(cc -print-file-name=include)"`. The generator validates the header
digest, uses `carrot bindgen`, and refuses to replace an existing module.
It selects contexts/devices, decoders/encoders, PCM converters, node graphs,
and splitter, biquad, pass, notch, peak, shelf, and delay nodes. It is not
a snapshot of the engine, resource manager, or every upstream declaration.

Import `upstream` in the consuming project and link an object or library
that exports the actual upstream symbols with `--link-lib PATH` or the
project's `[link]` table. Do not mix headers, target layouts, or builds:
native resources must be allocated at their true C size and alignment,
stay pinned in memory through their native lifetime, and be uninitialized
before their storage is released. The generator intentionally leaves
backend objects opaque; **do not** allocate them with the size of an
opaque Carrot type. The sources in `bindings/fixtures/` demonstrate
direct, independently compiled calls with C-owned storage. The native
gate stages the Carrot probe beside its generated module in a temporary
package; it is not discovered by ordinary `carrot test packages/miniaudio`.
Raw FFI is unsafe; this does not add a safe Carrot callback to a realtime
audio thread.

## Verify native layouts and lifetimes

    bash packages/miniaudio/tests/verify_native.sh /path/to/miniaudio.h

Pass `--upstream` before the header path to also run the generated
declarations against the pinned C implementation in both profiles.

This positive gate compares 148 layout lines from a native C compiler and
a test-only Carrot bindgen snapshot of upstream miniaudio 0.11.23. It covers
device, decoder, encoder, converter, resampler, and allocator configs,
including the fields of the nested device backend configs. It does not
expose these structs in the production bridge ABI. The headers are supplied
by the caller, not downloaded.

The gate also checks exact decoder, context, and device teardown in both
debug and release. It counts calls around the real native implementation,
uses the Null device, and exercises failed decoder initialization, a
decode size refusal, block decoding and rewind, failed playback/capture
starts, and owned device destruction. This is native resource accounting, not LeakSanitizer or
testing with an actual sound card.

The Unix gate also runs the exact native playback callback on a separate
thread while the producer refills a 17-frame ring. It verifies all 32,768
stereo frames in order, the silence added during underruns, and the final
underrun counter without opening an audio device.

On Windows the layout comparison can be run separately: compile
tests/config_layout.c with your native C17 compiler and the pinned header,
then compare its stdout with:

    carrot run --offline packages/miniaudio/tests/layout_probe

Regenerate the test-only snapshot from the same upstream header with
tests/regenerate_layout.py; see its --help. Supplying the local C include
directory to bindgen can be necessary (for example -I
"$(cc -print-file-name=include)" on GCC).

`python3 tests/check_miniaudio.py --carrot /absolute/path/to/carrot` is the CI
entry point. It verifies the upstream header digest before comparing native C
and Carrot layouts. Use `--header /path/to/miniaudio.h` to run offline with
that exact header. On Windows, run from a native Visual Studio developer
shell for the matching x64 or ARM64 SDK with Clang available. The gate
builds the bridge DLL, verifies exact decoder and Null-device teardown,
checks decoded WAV/FLAC samples, and runs regular, projected and routed
Null playback in debug and release. No physical audio device is needed.
On Unix the CI entry point also generates the raw module and checks direct
Null device, in-memory WAV round-trip and FLAC decoding, sample conversion, and node graph
calls against the actual upstream implementation in both profiles.
Run `verify_native.sh --upstream /path/to/miniaudio.h` to include that
check outside CI.

On Linux with Clang and compiler-rt, also instrument the native bridge,
exact PCM routing tests, and Carrot Null lifetime fixture:

    python3 tests/check_miniaudio.py --carrot /absolute/path/to/carrot \
      --header /path/to/miniaudio.h --sanitize address-leak

This checks decoder failure and cleanup, failed device starts, and playback and
capture teardown without opening a physical device. A sanitizer error, a leak,
or a LeakSanitizer runtime that cannot start fails the check. On a constrained
host where LeakSanitizer cannot inspect the process, select `--sanitize address`
to run the AddressSanitizer checks only; that is not a leak check. Set
`CARROT_CC` to an explicit Clang executable if necessary.
