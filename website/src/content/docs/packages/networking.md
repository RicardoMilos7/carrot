---
title: Networking and security
description: Build URLs and HTTP services, resolve DNS names, establish secure transports, and integrate authentication.
---

Use `url` to construct and validate an address, then choose a client or protocol according to the server you
actually need to talk to. `http` is the starting point for ordinary requests and responses. Use `websocket` for
a bidirectional socket, `grpc` for a protobuf RPC service, and `quic` when you specifically need QUIC or HTTP/3.

## Build a request URL

Set query values with the URL API so values are encoded independently of the address. This example does not make
a network request:

```carrot
use url.Url

fn main(): Result<()> {
    let base = Url.parse("https://example.com/api/")?
    let mut address = base.join("search")?
    address.set_query("q", "red kuri squash")
    println(address.href())
    Result.Ok(())
}
```

Pass the resulting address to your client rather than inserting user input into the URL by string concatenation.

## Protocols and connections

- [`url`](/api/url/index.html) — parse an address, resolve a relative link, and work with query parameters and forms.
- [`dns`](/api/dns/index.html) — encode DNS messages, resolve records, and manage cache or resolver settings. See
  the [DNS guide](/packages/dns/) for the supported transports and record types.
- [`http`](/api/http/index.html) — issue HTTP requests or serve HTTP routes. Request and response types are useful
  even before a program opens a socket.
- [`websocket`](/api/websocket/index.html) — exchange messages over long-lived WebSocket connections as a client or server.
- [`grpc`](/api/grpc/index.html) — implement gRPC clients and services. Use [`protobuf`](/api/protobuf/index.html) for
  schemas and message encoding.
- [`quic`](/api/quic/index.html) — use the QUIC transport and HTTP/3 when the peer supports them.
- [`proxy`](/api/proxy/index.html) — connect through an HTTP CONNECT or SOCKS proxy when your deployment requires one.
- [`browser`](/api/browser/index.html) — call explicitly registered JavaScript capabilities from a
  `wasm32-browser` program. It is not a native socket or process API.

## Secure transport and authentication

- [`tls`](/api/tls/index.html) — protect native connections using the platform TLS stack. Check the package API and
  target documentation for the required system libraries.
- [`crypto`](/api/crypto/index.html) — use established cryptographic operations such as hashing and message
  authentication through packaged APIs rather than implementing them in application code.
- [`x509`](/api/x509/index.html) — read certificates and keys, and validate certificate paths for integrations that
  handle X.509 data.
- [`jwt`](/api/jwt/index.html) — work with signed tokens and keys. Apply your application's issuer, audience, and
  expiration policy when verifying a token.
- [`oauth`](/api/oauth/index.html) — integrate an OAuth 2.0 or OpenID Connect provider using client flows instead of
  building a login protocol yourself.
