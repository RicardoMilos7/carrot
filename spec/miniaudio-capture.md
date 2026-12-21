# Miniaudio device streaming (#1298)

`Audio.capture` opens an interleaved float input stream and owns its
miniaudio device, context, and single-producer/single-consumer PCM ring.
The caller selects a sample rate in 8–192 kHz, 1–8 channels, and a frame
capacity fitting at most 8,388,608 samples. Opening a real device is
explicit and never falls back to Null. `Backend.Null` provides silent
input without using a microphone.

The device callback copies complete frames into preallocated storage,
uses no Carrot callbacks, and performs no allocation or blocking
operations. It copies at most two contiguous spans and atomically counts
incoming frames discarded when the ring has no space. It does not
overwrite the oldest unread frames.

`Capture.read_into` takes a pre-sized mutable list of complete frames.
It never waits for more input, returns the frames copied, and preserves
the unused tail. `Capture.read` offers a bounded allocating wrapper.
Use both methods from a single consumer. The owned capture handle retains
the bridge library, stops and joins the callback on drop, then frees the
ring and native context. ABI-1 native libraries built before this API can
continue to decode, encode, and play. Capture reports a missing native
symbol until the bridge is rebuilt.

The deterministic C fixture checks order and overflow at wraparound.
The Null device fixture checks the real callback, nonblocking reads,
bounds, and teardown without hardware. Physical input and native
macOS/Windows capture are separate verification.

## Streaming playback

`Audio.stream` starts with an empty output queue; `Audio.stream_prefilled`
copies a validated initial block before device startup. They use the same
sample rate, channel count, and capacity bounds as capture. The default
backend refuses to fall back silently to Null. Input is finite interleaved
float PCM in complete frames.

The stream has one producer, its owner. `PlaybackStream.write` validates the
input, copies the frame prefix that fits, and returns that count without
waiting or allocating on the success path. The caller retains any unaccepted
tail. The native consumer copies up to two spans from the fixed queue per
callback and zeroes any missing output frames, counting the underrun with a
lock-free atomic. No user code runs in the callback. Queue depth is a snapshot,
not a hardware presentation counter. Drop joins the device before freeing its
queue and releases the retained bridge. Old bridge builds report missing
symbols for streaming playback without affecting existing methods.

`PlaybackStream.write_generated` invokes a `FnMut` sample producer on the
calling thread. Its complete-frame count is bounded by the initial free
queue space and the size of the caller's pre-sized scratch list. Only
this owner can advance the write cursor, so the native consumer cannot
invalidate that free space. The generated prefix is validated before
publication; a nonfinite sample does not enqueue a partial block. The
unused scratch tail is retained and an empty write does not call the
producer. This changes neither the native symbols nor the callback code.

The deterministic C fixture checks partial and empty writes, wrapping, stereo
sample order, silence, buffer bounds, and refill after an underrun. The Carrot
Null example checks validation, real callbacks, and stream ownership. The
instrumented lifetime example also includes a failed stream start.

## Device-free PCM processing

Audio.convert uses miniaudio's float data converter and standard channel
mapping. It predicts the output size before processing and rejects
insufficient output capacity without returning a prefix. Input and
output are whole interleaved frames. Empty buffers do not enter native
processing. Each conversion starts with fresh resampler state.

Audio.filter applies a second-order low-pass or high-pass filter with a
positive cutoff below Nyquist and Q in [0.01, 20]. Each call uses fresh
state, frees native DSP resources, preserves buffer length and PCM format,
and validates the returned samples. This is a whole-buffer operation, not
a realtime callback or a streaming effect. Existing device APIs are
unchanged. Newly built bridges export names for all pinned ma_result
enumerators; older ABI-1 library errors retain numeric status and text.

The native DSP example covers channel conversion, exact frame counts
under resampling, low/high-pass DC response, boundary refusal, and error
names without a device. The native bridge uses the pinned
miniaudio 0.11.23 header supplied by the builder and does not expose
its platform-specific device or filter structure layout as a public ABI.

## Stateful native effect chains

`Audio.effect_chain` owns and orders up to eight native miniaudio effect
nodes. The graph is fixed after construction; passing no effects is
pass-through. Low- and high-pass orders are 1–8, and band-pass orders are
2, 4, 6, or 8. Frequencies are at least 1 Hz and strictly below Nyquist.
Notch, peak, and shelf Q values are in [0.01, 20], and equalizer gain is in
[−24, 24] dB. Delay is 1 frame to 2 seconds, with a decay in [0, 0.99].
Aggregate delay memory is bounded by 8,388,608 float samples.

Processing is synchronous and takes complete interleaved float frames in
the configured format. Safe methods reject nonfinite or unnormalized input
before touching output or state; effect gains can exceed the nominal input
range and are not clipped. History survives block and empty-call boundaries.
Passing silent samples advances effects and produces their tail. The native
graph clears its borrowed input reference before returning. A native error
or nonfinite result requires discarding the output and recreating the graph.
Dropping the graph unlinks and destroys all nodes before closing the retained
library. The graph does not open a device or run user callbacks. Old ABI-1
bridges continue to work for original methods and report missing symbols
for effects.

`Audio.effect_graph` adds explicit acyclic routing to the same processor.
It accepts up to eight nodes and seventeen routes. Index nodes from zero
and declare them in topological order: an edge may only go from the input
or a lower node index to a higher index or the output. Every output bus
must be connected exactly once, and each node must receive input. A native
splitter duplicates all channels to buses 0 and 1; other sources have only
bus 0. Multiple routes into a target are summed without clipping. A route
has finite linear gain in [0, 1]. Malformed topology is rejected before
allocation. State survives block boundaries just as for linear chains.
When a splitter is present the bridge pulls at most one native cache
chunk at a time, so all arms consume the same frames before the next
chunk starts. Arbitrary caller block sizes do not change the result.

`Audio.effect_graph_with_biquads` accepts `EffectStage.Standard` and
`EffectStage.Custom` with the same topology rules. A custom stage consumes
the native miniaudio biquad with `a0 = 1` and recurrence
`y[n] = b0*x[n] + b1*x[n-1] + b2*x[n-2] - a1*y[n-1] - a2*y[n-2]`.
Validation uses the actual f32 coefficients: each finite feedforward
coefficient is in [−8, 8], and the denominator's poles must lie strictly
inside radius 0.999. Both Carrot and the bridge enforce this check.
This does not cap output amplitude; nonfinite results are still rejected.
The additional opaque graph entry point takes a bounded separate
coefficient table; the legacy linear and routing ABI layouts and symbols
are unchanged. Legacy open calls cannot consume custom stages.

### Compiler-checked real-time projection

`std.realtime.project_pcm<N>` accepts a
captureless literal of type `Fn([f32; N]): f32`, with `1 <= N <= 8`.
It permits just `frame[K]` for a literal in-range index, optionally
negated. It reduces the typed literal to a constant before code generation;
no closure is retained or invoked. The low nibble is `N`, bits 4–6 are
`K`, bit 7 is the sign inversion, and higher bits must be zero.

`Audio.stream_projected` and `stream_projected_prefilled` pass the plan
to an optional ABI-1 symbol. Carrot and the bridge independently validate
the plan and frame sizes. The started device owns the validated plan and
a bounded ring of complete `N`-channel input frames. The native callback
produces one mono sample per consumed frame by selecting the channel and,
when requested, flipping its IEEE binary32 sign bit. Underrun frames are
positive zero. Ring writes, capacity, underruns, and queue depth are
measured in frames. The ordinary stream preserves its native bulk copy.

`std.realtime.route_pcm<N, M>` extends the same rule to a literal output
array `[f32; M]` containing one to eight selections. Outputs can reorder
or duplicate inputs. The checker accepts only a captureless, statement-free
literal, and verifies each output element as a literal in-range read with
optional sign inversion. An array repeat or computed expression is not a
route. The checked `u64` stores `N` and `M` in bits 0–3 and 4–7, then one
nibble per output in increasing order: three index bits and one sign bit.
All unused bits are zero. The bridge independently checks this encoding
before allocating or starting the device; bounds do not depend on the
provenance of the integer. `Audio.stream_routed` and
`stream_routed_prefilled` keep an N-channel input ring and configure an
M-channel device. The native callback has bounded work per frame with no
allocation, locks or Carrot call; an identity route uses the ordinary
bulk-copy callback. All output channels get positive-zero underrun frames.

Arbitrary realtime Carrot closures are not accepted. The normal `Fn`
checks (CL5–CL8) do not impose transitive no-allocation, no-blocking, or
no-panic rules, even for a fixed-array input. These device callbacks never
invoke Carrot.
A general realtime closure would need a compiler-checked function effect:
all reachable operations must have bounded execution without allocation,
blocking, or panic, including implicit bounds and arithmetic checks,
destructors, and transitive calls. Any FFI target would need the same
contract, and the bridge would have to retain captured values until
the device stopped the last callback. The owner-thread producer is an
alternative, not that guarantee.

## Optional in-memory FLAC encoding

When the bridge is built with libFLAC, `Audio.encode_flac_pcm16` accepts
bounded complete frames of interleaved signed 16-bit PCM. The native
encoder writes only inside the output capacity and may seek only within
previously written output so it can finalize STREAMINFO with frame counts,
frame sizes, and the PCM checksum. The returned byte length is the high-water
mark, not the final cursor position. Any write or seek failure returns an
error without a partial result. Without libFLAC, the method reports an
unavailable encoder; built-in FLAC decoding remains independent.

## Configuration ABI and lifetime conformance

The layout fixture compares native C offsets and Carrot's bindgen output
for six upstream configuration structs, including nested backend fields.
The full device, decoder and DSP configs remain out of the production
ABI. This keeps applications independent of platform-specific config
packing and avoids compiling the full upstream raw module.

The Linux native lifetime fixture tracks only resources whose native
initializers succeeded. It checks decoder cleanup on successful and
capacity-refused reads, context/device cleanup after injected start
failure, and exactly-once destruction of running Null playback and
capture. Instrumentation is opt-in in the test build and absent from the
production bridge. A positive count is direct lifetime evidence but does
not substitute for a leak-sanitizer run.

## Optional upstream FFI declarations

The package's raw-binding generator accepts only the digest-pinned
miniaudio 0.11.23 header and writes a freshly generated module for the
caller's C target and flags. It selects the native API families for
devices, contexts, codecs, converters, and standard effect nodes.
Native backing objects remain opaque; the C build supplying their
storage and symbols must use that same target and header configuration.
The safe bridge does not link to, depend on, or expose the generated module.

In the Unix native gate the direct-FFI consumer switches the real Null
device on and off, round-trips four exact PCM16 samples through WAV,
decodes the committed FLAC to eight exact samples,
checks mono-to-stereo conversion, and attaches a biquad to a graph.
The C fixture provides correctly aligned storage and bounded synchronous
WAV I/O. It does not expose a realtime Carrot closure.
