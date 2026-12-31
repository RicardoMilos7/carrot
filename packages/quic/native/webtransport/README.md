# Secure native WebTransport provider (ABI 1)

This optional library is separate from the experimental QuicConnection
packet/recovery model in Carrot. It never uses that model for authenticated
traffic. It uses pinned web-transport-quinn 0.15.1,
web-transport-proto 0.8.1, Quinn and rustls TLS 1.3, which negotiate both the
current HTTP/3 WebTransport token/capabilities and compatible older peers.
No insecure certificate-verifier fallback is enabled. Distribute the
native library alongside the application, not an arbitrary DLL from the
working directory.

Build the library and independent trusted client with the pinned lock:

```sh
cargo build --locked --release --target-dir target/webtransport-provider --manifest-path packages/quic/native/webtransport/Cargo.toml --lib --example native_probe
carrot build packages/quic/examples/webtransport_echo.ct --release -o webtransport_echo
```

Always specify a Cargo target directory outside packages/quic, as above.
The provider's generated build files must never enter the official package
checksum or release source archive.

The native library is named libcarrot_webtransport_provider.so on Linux,
libcarrot_webtransport_provider.dylib on macOS, and
carrot_webtransport_provider.dll on Windows. Locate it in the configured
Cargo target directory, then pass its **absolute path** to
quic.WebTransportServer.open. Provide a certificate/key PEM pair and a
numeric UDP bind address. Put the exact expected browser origin, authority
and route in WebTransportConfig. The app receives the parsed path and
query in each admitted-route Request and must explicitly call admit
after authenticating a short-lived, preferably single-use ticket. Missing
approval times out; wrong origins, hosts and routes never reach the app.
Do not log URL tickets. The echo example's fixed ticket is only a disposable
test fixture, not an authentication mechanism for production.

Use poll in a game/network tick. Each session's streams have distinct IDs.
open_stream requests an asynchronous stream open, and carries a cookie
back in the resulting stream event. write queues ordered chunks (not
application message boundaries) of at most 16 KiB; WouldBlock means retain
the same chunk and retry, never silently drop reliable bytes. FIN seals
the local writing direction, while the peer's EOF arrives separately.
datagram is best effort, unordered, capped at 1200 bytes and the negotiated
peer limit; shedding old/over-limit datagrams is expected. cancel_stream
resets/stops the stream; close_session closes the whole session, reports
SessionClosed (cookie carries the peer application code, bytes its bounded
reason). Only explicit listener destruction joins its two runtime workers.

Resource limits: 1–200 simultaneous pending/active connections; one application
session per QUIC connection under this provider; 16 application streams per
session; 8 queued 16 KiB writes per stream; 8 queued open requests per session;
128 reliable events of up to 16 KiB in the host queue (plus bounded per-stream
read buffers); 32 KiB Quinn datagram buffers and 1 MiB per-connection QUIC
send/receive windows. Stateless Retry validates source addresses before taking
a session permit, and negotiation/admission/open timeouts bound unfinished
work. No OS thread per connection or stream. This is native server
functionality, not a browser server; browser clients use WebTransport directly.

## Verification

Run the independent native TLS client (OpenSSL needed only to make ephemeral
test certificates; no system CA changes):

```sh
python3 packages/quic/native/webtransport/tests/native_loopback.py \
  --provider /absolute/path/to/provider-library \
  --server ./webtransport_echo --client /absolute/path/to/native_probe
```

Run the actual browser integration on a Linux host with openssl, certutil,
Python Playwright and Chromium:

```sh
python3 packages/quic/native/webtransport/tests/browser_loopback.py \
  --provider /absolute/path/to/provider-library --server ./webtransport_echo \
  --chromium /absolute/path/to/chromium
```

The browser fixture trusts a disposable CA in a private NSS database for its
HTTPS page. Chromium's [root-store policy](https://chromium.googlesource.com/chromium/src/+/HEAD/net/data/ssl/chrome_root_store/faq.md)
does not accept locally added roots for QUIC; for loopback WebTransport it uses
the standard authenticated serverCertificateHashes option for the exact
short-lived ECDSA certificate and verifies a wrong hash is refused. It never
passes an ignore-certificate-errors flag. For public deployment use a properly
trusted public CA identity; that certificate path and physical Windows/macOS
browser runs are not claimed as verified by the Linux fixture.

Observed on Linux x86-64: native trusted-root TLS rejected an unknown CA,
wrong route, wrong origin and wrong ticket; exchanged 100,000 ordered bytes,
both client/server bidirectional and unidirectional streams and a datagram,
then closed. A separate saturation phase held eight independently
authenticated connections together, refused the ninth, and observed three
process threads both idle and loaded (Linux /proc sampling).
Actual Chromium 156 independently rejected the wrong leaf hash, origin and
ticket and exchanged the same 100,000 bytes, both bidi/uni initiation directions
and datagrams before clean closure. This does not claim internet deployment or multi-device
performance. Cargo unit tests verify configuration bounds, C ABI fail-closed
input validation and bounded reliable queue backpressure.
