# QUIC v1 and HTTP/3 (`quic`)

Status: implemented (issue #550).

The `quic` official package implements QUIC v1 (RFC 9000, RFC 9001, RFC 9002), QPACK (RFC 9204), and HTTP/3 (RFC 9114)
in pure Carrot on top of `std.net.UdpSocket` and `crypto`.

## Decisions

- **Native Carrot implementation over C bridge.** QUIC v1, QPACK, and HTTP/3 are implemented natively in Carrot using
  `std.net.UdpSocket` and the official `crypto` package (AES-128-GCM, HKDF-SHA256, SHA-256). This avoids external C
  library dependencies (`quiche`, `ngtcp2`, `msquic`) and guarantees identical behavior across Linux, macOS, and Windows
  CI builds. As with `crypto`, this is an educational/experimental implementation and not a production security claim.
- **Connection migration and stateless reset.** Deferred as follow-up enhancements; single-path UDP connections and
  graceful `CONNECTION_CLOSE` are implemented first.

## Rules

- **Q-1 (Package surface).** `use quic` loads the official `quic` package with no `[dependencies]` entry. It re-exports
  `QuicError`, `TransportError`, `H3Error`, `varint_encode`, `varint_decode`, `PacketType`, `PacketHeader`,
  `InitialKeys`, `derive_initial_keys`, `QuicFrame`, `LossDetector`, `NewReno`, `QuicStream`, `QuicConnection`,
  `QuicClient`, `QuicServer`, `QpackHeader`, `QpackEncoder`, `QpackDecoder`, `H3Frame`, `H3Settings`, `H3Request`,
  `H3Response`, `H3Client`, and `H3Server`.
- **Q-2 (Variable-length integers, RFC 9000 Section 16).** `varint_encode` and `varint_decode` handle 1-, 2-, 4-, and
  8-byte encodings up to `2^62 - 1`. Values above `4611686018427387903` fail with `QuicError.InvalidVarint`.
- **Q-3 (Packets and protection, RFC 9000 / RFC 9001).** Long headers (`Initial`, `ZeroRtt`, `Handshake`, `Retry`) and
  short headers (`OneRtt`) are encoded and decoded with QUIC v1 version `0x00000001`. `derive_initial_keys` derives
  client and server `key`, `iv`, and `hp` using the RFC 9001 Section 5.2 Initial salt (`0x38762cf7f55934b34d179ae6a4c80cadccbb7f0a`)
  and HKDF-Expand-Label (`"tls13 client in"`, `"tls13 server in"`, `"tls13 quic key"`, `"tls13 quic iv"`,
  `"tls13 quic hp"`). Packets are protected with AES-128-GCM and packet-number nonce XORing.
- **Q-4 (Frames, streams, and flow control, RFC 9000).** Encodes and decodes `PADDING`, `PING`, `ACK`, `RESET_STREAM`,
  `STOP_SENDING`, `CRYPTO`, `NEW_TOKEN`, `STREAM`, `MAX_DATA`, `MAX_STREAM_DATA`, `MAX_STREAMS`, `DATA_BLOCKED`,
  `STREAM_DATA_BLOCKED`, `STREAMS_BLOCKED`, `NEW_CONNECTION_ID`, `RETIRE_CONNECTION_ID`, `PATH_CHALLENGE`,
  `PATH_RESPONSE`, `CONNECTION_CLOSE`, and `HANDSHAKE_DONE`. Supports client/server bidirectional and unidirectional
  stream IDs and connection/stream flow-control limits.
- **Q-5 (Loss detection and NewReno congestion control, RFC 9002).** `LossDetector` tracks sent packets, updates
  `smoothed_rtt`, `rttvar`, and `min_rtt`, detects packet loss at packet-number threshold 3, and computes Probe Timeout
  (PTO). `NewReno` implements slow start, congestion avoidance, and recovery (`cwnd`, `ssthresh`, `bytes_in_flight`).
- **Q-6 (QPACK, RFC 9204).** `QpackEncoder` and `QpackDecoder` implement the 99-entry static table, dynamic table,
  field section prefix (Required Insert Count + Delta Base), indexed/literal representations, and Huffman coding.
- **Q-7 (HTTP/3, RFC 9114).** Encodes and decodes `DATA` (0x0), `HEADERS` (0x1), `CANCEL_PUSH` (0x3), `SETTINGS` (0x4),
  `PUSH_PROMISE` (0x5), `GOAWAY` (0x7), and `MAX_PUSH_ID` (0xd). `H3Client` and `H3Server` exchange HTTP/3 requests and
  responses over QUIC streams on `std.net.UdpSocket`.

## Tests

- Unit tests: `packages/quic/src/tests.ct` (`carrot test packages/quic`)
- Fixtures: `tests/quic/vectors.tsv`
- Driver check: `carrot_test_driver check_quic` (`tests/driver/src/programs/quic.txt`)

## WebTransport protocol layer (#2306)

**Transport boundary.** The current local QuicClient/QuicServer synthetic
hello exchange is not TLS 1.3 QUIC authentication. Its Initial-key packet
protection does not establish private application traffic keys. The new
wire codecs and router below do not turn it into an authenticated WebTransport
server. The old connection explicitly refuses DATAGRAM send/receive, because
it has not negotiated RFC 9221's transport parameter.

- RFC 9221 DATAGRAM codec: type 0x31 includes a varint length; type 0x30
  consumes the packet remainder. Lengths are validated in the wire integer
  width before platform-size narrowing. The same check applies to HTTP/3,
  CRYPTO, NEW_TOKEN, STREAM and CONNECTION_CLOSE payload sizes.
- RFC 9297 HTTP/3 Datagram Data prefixes the session CONNECT stream ID divided
  by four. Decode returns the original stream ID and payload offset, refusing
  overflow and the actual negotiated datagram payload cap.
- [draft-ietf-webtrans-http3-17](https://datatracker.ietf.org/doc/html/draft-ietf-webtrans-http3-17)
  stream prefixes distinguish bidirectional and unidirectional streams and
  use a full client-initiated bidirectional CONNECT stream ID; close/drain
  capsules obey length, UTF-8 and codepoint checks. Unknown capsules may be
  skipped without copying. Application stream errors map to and from the
  reserved HTTP/3 range, excluding reserved values.
- Extended CONNECT parsing takes the raw ordered QPACK field section, not
  the legacy H3Request's last-value-wins representation. All required
  pseudo-headers occur exactly once and precede regular fields. The browser
  Origin is required, exact authority/path/Origin policy is verified, and
  an independent application authorization callback must accept admission.
  The router only accepts facts supplied by a protected provider: authenticated
  QUIC, actual negotiated datagram payload budget, HTTP/3 DATAGRAM setting,
  and RESET_STREAM_AT negotiation as required by draft-17. This is not a
  certificate validator and must not be fed facts invented from the old peer.
- Application queue limits independently cap sessions, streams, reliable
  messages/bytes and datagrams/bytes. Reliable contiguous offset or FIN
  does not advance when the queue is blocked. A saturated or unknown
  unreliable association drops. Session retirement removes its associations
  and queued bytes, preserving other sessions; the provider owns actual
  stream IDs, resets, SETTINGS/flow-control and reassembly.

Tests in the quic source package exercise raw wire vectors, abnormal lengths,
UTF-8, strict negotiation/header/Origin refusals, admission, independent queue
limits, retry after reliable backpressure, datagram drops and session
retirement. A separate browser-target wire fixture validates 32-bit narrowing
and byte-exact associations under the actual Wasm loader. These are protocol
tests, not real browser WebTransport network interoperability.

## Native HTTP/3 server capacity (#2306, #2342)

`WebTransportConfig.max_sessions` defaults to 32. Set it to a value from 1 through 200.
Pending and admitted connections share this limit. A full server refuses new seats until
one is released. Each session retains its independent limit of 16 application streams,
eight queued opens and eight pending 16 KiB writes per stream. Drain the shared 128-event
queue regularly. A connection limit does not guarantee a latency or throughput budget.

The native provider uses authenticated QUIC/TLS and explicit application admission. See `tests/check_webtransport_provider.py` for the native fleet and Chromium interoperability probes.
