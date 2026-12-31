# `quic`

Official QUIC v1 (RFC 9000 / 9001 / 9002), QPACK (RFC 9204), and HTTP/3 (RFC 9114) package for Carrot, implemented
natively over `std.net.UdpSocket` and `crypto`.

```carrot
use quic
```

## Features

- **Variable-length integers (`varint`)**: RFC 9000 Section 16 1/2/4/8-byte varint codec up to `2^62 - 1`.
- **Packets & protection (`packet`)**: QUIC v1 Long and Short headers, RFC 9001 Initial salt + HKDF-Expand-Label key
  derivation, and AES-128-GCM packet protection.
- **Frames (`frame`)**: encode/decode for all QUIC v1 transport frames (`PADDING`, `PING`, `ACK`, `RESET_STREAM`,
  `STOP_SENDING`, `CRYPTO`, `NEW_TOKEN`, `STREAM`, `MAX_DATA`, `MAX_STREAM_DATA`, `MAX_STREAMS`, `DATA_BLOCKED`,
  `STREAM_DATA_BLOCKED`, `STREAMS_BLOCKED`, `NEW_CONNECTION_ID`, `RETIRE_CONNECTION_ID`, `PATH_CHALLENGE`,
  `PATH_RESPONSE`, `CONNECTION_CLOSE`, `HANDSHAKE_DONE`).
- **Loss detection & NewReno (`recovery`)**: RFC 9002 RTT estimator (`smoothed_rtt`, `rttvar`, `min_rtt`), packet-number
  threshold loss detection, PTO calculation, and NewReno congestion control.
- **QUIC transport (`conn`)**: `QuicClient`, `QuicServer`, `QuicConnection`, and `QuicStream` over `UdpSocket`.
- **QPACK (`qpack`)**: RFC 9204 static table (99 entries), dynamic table, field section prefix, and Huffman coding.
- **HTTP/3 (`h3`)**: RFC 9114 frames (`DATA`, `HEADERS`, `CANCEL_PUSH`, `SETTINGS`, `PUSH_PROMISE`, `GOAWAY`,
  `MAX_PUSH_ID`), `H3Client`, and `H3Server`.

See `spec/quic.md` for the full specification and design decisions.

## WebTransport protocol building blocks (#2306)

**The old QuicClient/QuicServer is an experimental local protocol peer.** Its
synthetic hello strings and QUIC Initial keys are not an authenticated TLS 1.3
QUIC session. Do not expose it as a secure service or use it for browser
WebTransport. It deliberately refuses the newly added DATAGRAM frame variant
at the transport boundary; the codec itself implements RFC 9221.

The following independently usable primitives are intended for an authenticated
HTTP/3 provider:

- RFC 9221 DATAGRAM frames, RFC 9297 quarter-stream-ID datagram association;
- [WebTransport over HTTP/3 draft-17](https://datatracker.ietf.org/doc/html/draft-ietf-webtrans-http3-17)
  stream prefixes, close/drain capsule codecs and application-error mapping;
- raw Extended CONNECT header admission with the draft-17 `webtransport-h3`
  token, exact authority/path and browser Origin allowlist plus an independent
  application authorization callback;
- connection-local bounded session/stream routing, independent reliable and
  datagram queue budgets, precise reliable backpressure (no offset advance on
  refusal), and drop/cancel/retire semantics.

```carrot
use quic

fn main() {
    // These are wire/header helpers for an existing protected provider; no
    // socket or secure transport is established by this example.
    let settings = [(0x33 as u64, 1 as u64)].to_list()
    let peer = quic.WebTransportPeer.checked(settings.as_slice(), 1200, true, true).unwrap()
    let request = quic.WebTransportConnect.parse([
        quic.QpackHeader.new(":method", "CONNECT"),
        quic.QpackHeader.new(":scheme", "https"),
        quic.QpackHeader.new(":authority", "example.test"),
        quic.QpackHeader.new(":path", "/play"),
        quic.QpackHeader.new(":protocol", "webtransport-h3"),
        quic.QpackHeader.new("origin", "https://example.test"),
    ].to_list().as_slice()).unwrap()
    let route = quic.WebTransportRoute.new("example.test", "/play", ["https://example.test".to_string()].to_list()).unwrap()
    let mut router = quic.WebTransportRouter.new(quic.WebTransportLimits.standard()).unwrap()
    // A real provider passes genuine negotiated transport facts and an
    // application authorization check here. Setting a boolean is not TLS.
    router.admit(0, &peer, &request, &route, |_: &quic.WebTransportConnect| true).unwrap()
    let packet = quic.webtransport_datagram(0, "ping".as_bytes(), 1200).unwrap()
    router.datagram(packet.as_slice()).unwrap()
    let _ = router.poll_datagram().unwrap()
}
```

The router consumes already reassembled contiguous stream bytes at the
application layer. The provider owns packet loss recovery, negotiated stream
and datagram flow control, SETTINGS, stream-ID allocation/non-reuse, TLS trust
and actual QUIC stream resets. An older browser draft may use a different
CONNECT token or settings; do not silently treat draft-17 as negotiated.
