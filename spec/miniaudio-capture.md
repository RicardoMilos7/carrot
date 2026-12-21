# Miniaudio device capture (#1298)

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
