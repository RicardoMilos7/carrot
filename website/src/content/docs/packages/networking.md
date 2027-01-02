---
title: Networking and security
description: Build URLs and HTTP services, resolve DNS names, establish secure transports, and integrate authentication.
---

Use `url` to construct and validate an address, then choose a client or protocol according to the server you
actually need to talk to. `http` is the starting point for ordinary requests and responses. Use `websocket` for
a bidirectional socket, `grpc` for a protobuf RPC service, and `quic` when you specifically need QUIC or HTTP/3.

For a web application with routing, validation, sessions, and OpenAPI on top of `http`, see the
[Turnip web framework](/packages/turnip/).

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

## Serve HTTP

`http.Server` serves HTTP/1.1, and HTTPS when `ServerConfig.tls` is set, to any `Handler`. A handler answers a whole
request by default. It can ask for the body to be streamed to it, and it can answer with a `BodySource` that is sent as
it is produced, which is how server-sent events work:

```carrot
use http
use http.{
    BodyMode,
    Handler,
    HttpError,
    RequestBody,
    Router,
    Server,
    ServerConfig,
    ServerRequest,
    ServerResponse,
}

struct Upload {}

Upload : Handler {
    fn handle(&self, _req: ServerRequest): Result<ServerResponse, HttpError> {
        Result.Ok(ServerResponse.empty(405))
    }

    fn body_mode(&self, _req: &ServerRequest): BodyMode {
        BodyMode.Streamed(104857600)
    }

    fn handle_body(&self, _req: ServerRequest, body: &mut RequestBody): Result<ServerResponse, HttpError> {
        let mut chunk = List<u8>.new()
        let mut total: usize = 0
        loop {
            chunk.clear()
            let n = body.read_chunk(&mut chunk, 65536)?
            if n == 0 {
                break
            }
            total = total + n
        }
        Result.Ok(ServerResponse.ok(format("received {total} bytes").as_str()))
    }
}

struct Events {
    left: u32,
}

Events : http.BodySource {
    fn next(&mut self, out: &mut List<u8>): Result<bool, HttpError> {
        out.extend_from_slice("data: tick\n\n".as_bytes())
        self.left = self.left - 1
        Result.Ok(self.left > 0)
    }
}

struct Ticks {}

Ticks : Handler {
    fn handle(&self, _req: ServerRequest): Result<ServerResponse, HttpError> {
        Result.Ok(ServerResponse.stream(200, "text/event-stream", Events { left: 3 }))
    }
}

fn main(): Result<()> {
    let mut router = Router.new()
    router.post("/upload", Upload {})
    router.get("/events", Ticks {})
    let config = ServerConfig.new().max_connections(1000)
    let server = Server.with_config("127.0.0.1:0", config)?
    let shutdown = server.shutdown_handle()
    shutdown.shutdown()
    server.serve(router)?
    Result.Ok(())
}
```

Every wait and size has a limit in `ServerConfig`. A panic in a handler ends the process, so return `Result.Err` for
failures.

### HTTP/2

`http2(true)` serves HTTP/2 on the same port, behind the same handlers, to clients that start with its preface (prior
knowledge). Every other client gets HTTP/1.1. Over TLS, `tls_http2` offers `h2` and `http/1.1` by ALPN:

```carrot
use http.{Handler, Http2Limits, HttpError, Server, ServerConfig, ServerRequest, ServerResponse}
use tls

struct Hello {}

Hello : Handler {
    fn handle(&self, req: ServerRequest): Result<ServerResponse, HttpError> {
        Result.Ok(ServerResponse.ok(format("hello over {:?}", req.http_version()).as_str()))
    }
}

fn secure(certificate: str, key: str): Result<()> {
    let identity = tls.ServerConfig.from_pem(certificate, key)?
    let mut limits = Http2Limits.new()
    limits.max_concurrent_streams = 32
    let config = ServerConfig.new().tls_http2(identity)?.http2_limits(limits)
    Server.with_config("0.0.0.0:8443", config)?.serve(Hello {})?
    Result.Ok(())
}

fn main(): Result<()> {
    let server = Server.with_config("127.0.0.1:0", ServerConfig.new().http2(true))?
    let shutdown = server.shutdown_handle()
    shutdown.shutdown()
    server.serve(Hello {})?
    Result.Ok(())
}
```

Request and response bodies are flow controlled, so a streaming source runs no faster than its client reads. There is
no connection upgrade over HTTP/2: a `101` response becomes `501`.

## Serve a WebSocket

`websocket.upgrade` turns a request into the response that opens a WebSocket on the same server. `split` gives a
receiving half and a sending half that two tasks can use:

```carrot
use http.{Handler, HttpError, Server, ServerRequest, ServerResponse}
use websocket
use websocket.{Message, WebSocket, WsConfig}

struct Chat {}

Chat : Handler {
    fn handle(&self, req: ServerRequest): Result<ServerResponse, HttpError> {
        let upgraded = websocket.upgrade(&req, WsConfig.default(), |socket: WebSocket| echo(socket))
        match upgraded {
            Result.Ok(response) => Result.Ok(response),
            Result.Err(_) => Result.Ok(ServerResponse.error(400, "expected a websocket request")),
        }
    }
}

fn echo(socket: WebSocket) {
    let (mut receiver, mut sender) = socket.split()
    while let Result.Ok(message) = receiver.recv() {
        if let Message.Text(text) = message {
            if sender.send_text(text.as_str()).is_err() {
                break
            }
        }
    }
}

fn main(): Result<()> {
    let server = Server.bind("127.0.0.1:0")?
    server.shutdown_handle().shutdown()
    server.serve(Chat {})?
    Result.Ok(())
}
```

## Secure transport and authentication

- [`tls`](/api/tls/index.html) — protect native connections using the default platform TLS stack, or select the
  experimental pure-Carrot TLS 1.3 backend as described below.
- [`crypto`](/api/crypto/index.html) — use established cryptographic operations such as hashing (SHA-2, SHA-3, BLAKE2b, BLAKE3), message
  authentication, and password storage (`crypto.password`: Argon2id, scrypt, bcrypt) through packaged APIs rather than
  implementing them in application code. The package is an experiment and has had no security audit.
- [`x509`](/api/x509/index.html) — read certificates and keys, and validate certificate paths for integrations that
  handle X.509 data. Its `p256_generate_secret`, `p256_public_key` and `p256_ecdh` functions provide validated
  P-256 ephemeral key agreement. The shared coordinate is not a session key or peer authentication; use an authenticated
  protocol and a KDF. The pure-Carrot package has not been security-audited.
- [`jwt`](/api/jwt/index.html) — work with signed tokens and keys. Apply your application's issuer, audience, and
  expiration policy when verifying a token.
- [`oauth`](/api/oauth/index.html) — integrate an OAuth 2.0 or OpenID Connect provider using client flows instead of
  building a login protocol yourself.

### Select the pure-Carrot TLS provider

The default provider remains OpenSSL on Unix and SChannel on Windows. Set this
in the application's `carrot.toml` to opt into the pure-Carrot TLS 1.3 provider
for direct and transitive connections (including HTTPS clients and servers):

```toml
[official-features.tls]
default-features = false
features = ["native_tls13"]
```

The same `tls.ClientConfig`, `tls.ServerConfig`, and `tls.TlsStream` API
applies. TLS 1.2 requests are rejected and there is no fallback to system TLS.
The native provider uses the Linux distribution's exported PEM CA bundle, or
an explicit `SSL_CERT_FILE`. On other platforms, provide a PEM bundle or a
configured trust store through `ClientConfig.with_trust`. The native provider
does not reproduce Windows or macOS platform trust-store policy, and does not
silently broaden trust when the configured source fails. Keep verification on.
The Carrot cryptography and TLS implementation has not received an independent
security audit; use the existing default platform provider for security-sensitive
deployments until it has.

## Call methods with JSON-RPC

[`jsonrpc`](/api/jsonrpc/index.html) handles JSON-RPC 2.0 calls, notifications and responses. Its
client correlates responses even when they arrive out of order. Use the Content-Length framing helpers over
stdio, a socket or a pipe. Applications own the method registry, authorization and deadlines.
The client and server also support batches of up to 64 entries.

This example builds and frames a call, then matches a synthetic reply without opening a socket:

```carrot
use json
use jsonrpc.{Client, Response, parse_request, read_frame, write_frame}

fn main(): Result<()> {
    let mut client = Client.new()
    let request = client.call("status", Option.None)?
    let mut wire = Cursor.empty()
    let text = request.encode()?
    write_frame(&mut wire, text.as_str())?

    let mut incoming = Cursor.new(wire.into_inner())
    let frame = read_frame(&mut incoming)?.unwrap()
    let decoded = parse_request(frame.as_str())?
    let response = Response { id: decoded.id.unwrap(), outcome: Result.Ok(json.Value.Bool(true)) }
    assert_eq(client.accept(&response)?.as_str(), "status")
    assert_eq(client.pending_count(), 0)
    Result.Ok(())
}
```

For several independent calls, use `Client.prepare_batch` and send its payload in one frame.
Notifications can share the batch, but they never get IDs. If a batch cannot be encoded or exceeds
the limit of 64 entries, no calls are registered. For a prepared batch you decide not to send,
cancel its returned IDs. Use `parse_batch_response` and `Client.accept_batch` to match all returned
IDs before clearing pending calls. Batches do not make handlers transactional.

```carrot
use jsonrpc.{BatchEntry, Client, parse_batch_response}

fn main(): Result<()> {
    let mut client = Client.new()
    let entries = List.from([
        BatchEntry.Call("status".to_string(), Option.None),
        BatchEntry.Notify("refresh".to_string(), Option.None),
    ])
    let batch = client.prepare_batch(entries.as_slice())?
    assert(batch.payload.as_str().starts_with("["))
    assert_eq(batch.ids.len(), 1)
    let replies = parse_batch_response(r#"[{"jsonrpc":"2.0","result":"ready","id":"1"}]"#)?
    let methods = client.accept_batch(replies.as_slice())?
    assert_eq(methods[0].as_str(), "status")
    Result.Ok(())
}
```

The package includes `examples/stdio_echo.ct` for child-process stdio. On Linux,
`examples/in_process_pipe.ct` runs the client and a server thread in one process
over two anonymous OS pipes.

## Test an HTTP client without reaching a service

[`httpmock`](/api/httpmock/index.html) creates an ephemeral loopback server and records whether calls
matched a rule. Match by method and path, then require header and body values if helpful. Call `verify()`
to report too few, too many, or unexpected calls through the test runner. Opt-in response fixtures save status,
content type and bounded body bytes, but never cookies or authorization headers.

```carrot
use http.{Client, Method, ServerResponse}
use httpmock.{Mock, RequestMatch}

fn main(): Result<()> {
    let mock = Mock.new()
    let route = RequestMatch.new(Method.Get, "/health")
    let _ = mock.expect(route, ServerResponse.ok("ready"))?
    let mut server = mock.start()?
    let mut client = Client.new()
    client.proxy_from_env = false
    let mut response = client.get(format("{}/health", server.url).as_str())?
    assert_eq(response.text()?.as_str(), "ready")
    server.close()?
    mock.verify()?
    Result.Ok(())
}
```



## Compose and submit email

[`email`](/api/email/index.html) builds MIME messages with plain text, HTML, attachments and inline
content IDs. Bcc recipients belong to the SMTP envelope and never appear in the rendered headers.
A single mailbox can include a quoted display name, nested comments, or an IPv4/IPv6 domain literal.
Comments are not sent in either the envelope or generated headers.
Use verified implicit TLS or mandatory STARTTLS for production. The fixture in this example never relays
messages, so it is safe to run locally without credentials.

```carrot
use datetime.OffsetDateTime
use email.{Mailbox, Message, Smtp, TestServer}

fn main(): Result<()> {
    let mut server = TestServer.start()?
    let mut smtp = Smtp.connect_loopback(server.port, "app.example")?
    let sender = Mailbox.parse("Ana (ops) <ana @ example.test>")?
    let mut message = Message.new(sender, "Daily summary", "The report is ready.")?
    message.add_to(Mailbox.parse("review@example.test")?)?
    smtp.send(&message, OffsetDateTime.from_unix_timestamp(0, 0)?)?
    smtp.quit()?
    let captured = server.finish()?
    assert_eq(captured.len(), 1)
    assert(captured[0].wire.contains("Subject: Daily summary"))
    assert_eq(captured[0].sender.as_str(), "<ana@example.test>")
    Result.Ok(())
}
```

Treat SMTP acceptance as acceptance by the configured relay, not final delivery.

Use `parse_address_list` for header input containing several mailboxes or named groups. Groups
may intentionally be empty (for example, undisclosed recipients). Select specific mailbox
members when adding SMTP envelope recipients; group names are not delivery addresses.

```carrot
use email.{Address, parse_address_list}

fn main(): Result<()> {
    let list = parse_address_list("Reviewers: Ana <ana@example.test>, dev@example.test;, Hidden:;")?
    assert_eq(list.len(), 2)
    assert(match list[0] {
        Address.Group { name, members } => name == "Reviewers" && members.len() == 2,
        _ => false,
    })
    Result.Ok(())
}
```


### Keep replies in the same email thread

Set a new, globally unique Message-ID for the outgoing message. Set In-Reply-To to the parent
message's ID and copy its References, then append the parent ID. These headers help mail clients
thread replies. Use Reply-To to direct replies to a different mailbox; it does not add another
delivery recipient.

```carrot
use datetime.OffsetDateTime
use email.{Mailbox, Message, MessageId}

fn main(): Result<()> {
    let sender = Mailbox.parse("notifications@example.test")?
    let parent = MessageId.parse("<ticket-42@example.test>")?
    let mut reply = Message.new(sender, "Re: Ticket 42", "The update is ready.")?
    reply.add_to(Mailbox.parse("customer@example.test")?)?
    reply.add_reply_to(Mailbox.parse("support@example.test")?)?
    reply.set_message_id(MessageId.parse("ticket-42-update-1@example.test")?)
    reply.set_in_reply_to(parent.clone())
    reply.add_reference(parent)?
    let mime = reply.encode(OffsetDateTime.from_unix_timestamp(0, 0)?)?
    assert(mime.contains("In-Reply-To: <ticket-42@example.test>"))
    assert_eq(reply.recipients().len(), 1)
    Result.Ok(())
}
```


## Publish and subscribe with MQTT

[`mqtt`](/api/mqtt/index.html) supports MQTT 3.1.1 and MQTT 5.0, all three delivery QoS levels,
retained messages, last will, acknowledgements and MQTT 5 aliases and user properties. Give a client a
TCP stream, verified TLS stream, or a binary WebSocket (`ws://` or `wss://`), then call `poll()`
to drive events. Use `wss://` for a verified encrypted WebSocket.
A caller-supplied transport opener can reconnect using bounded backoff and replay in-flight work.
Use a session checkpoint to resume in-flight messages and subscriptions after a restart.
Replay after a fresh session may redeliver application messages.
`WsTransport.open` uses system TLS trust for `wss://`. When the broker uses private roots, create a
verified `tls.ClientConfig` and use `WsTransport.open_tls`. Both require the peer to select the
`mqtt` WebSocket subprotocol; no downgrade to plaintext occurs.

The following builds a typed publication and shows where to pass it once a transport is connected:

```carrot
use mqtt.{Client, ConnectOptions, MqttError, Publish, Qos, Version}

fn send_measurement<S: Read + Write>(client: &mut Client<S>, message: Publish): Result<Option<u16>, MqttError> {
    client.publish(message)
}

fn main(): Result<()> {
    let mut client = Client<Cursor>.new(ConnectOptions.new(Version.V5, "greenhouse"))
    let mut packet = Publish.new("greenhouse/temperature", "21.4".as_bytes(), Qos.AtLeastOnce)?
    packet.retain = true
    packet.properties.add_user("unit", "C")?
    assert(!client.connected())
    assert(send_measurement(&mut client, packet).is_err())
    Result.Ok(())
}
```


### Reply to an MQTT 5 request

Subscribe to a reply topic before publishing your request. Set `response_topic` to tell the subscriber
where to respond and set `correlation_data` to match a reply to the request. These are application
conventions: the MQTT client exposes the fields, but does not publish a reply or match it automatically.
Choose an identifier that is unique across your in-flight requests. Inbound deliveries also expose any
subscription identifiers included by the broker.

```carrot
use mqtt.{MqttError, Publish, Qos}

fn reading_request(id: [u8]): Result<Publish, MqttError> {
    let mut request = Publish.new("greenhouse/read", "temperature".as_bytes(), Qos.AtLeastOnce)?
    request.properties.payload_utf8 = Option.Some(true)
    request.properties.message_expiry = Option.Some(30)
    request.properties.content_type = Option.Some("text/plain".to_string())
    request.properties.response_topic = Option.Some("greenhouse/replies/controller".to_string())
    request.properties.correlation_data = Option.Some(id.to_list())
    Result.Ok(request)
}

fn main(): Result<()> {
    let request = reading_request("reading-42".as_bytes())?
    assert_eq(request.properties.message_expiry, Option.Some(30))
    Result.Ok(())
}
```

The same metadata can describe the Last Will. Set `ConnectOptions.will_delay` in seconds if the broker
should wait after unexpected disconnect before publishing it; session expiry can cause an earlier
publication. These fields are MQTT 5 only. Message expiry on the wire is a relative lifetime
handled by the broker, not a local deadline on queued client messages.

### Tune subscriptions in MQTT 5

The usual `client.subscribe(filter, qos)` still works. Use `subscribe_with` to attach an identifier
(the broker echoes it on matching deliveries), suppress publications from the same client ID, or
control retained delivery. For shared subscriptions, use a filter like `$share/workers/sensors/+`
and leave `no_local` off. Carrot checks the broker's advertised capabilities before sending.
The subscription options are stored in session checkpoints and replayed if a new broker session
requires resubscribing.

```carrot
use mqtt.{Client, MqttError, Qos, RetainHandling, SubscribeOptions}

fn subscribe_to_readings<S: Read + Write>(client: &mut Client<S>): Result<u16, MqttError> {
    let mut options = SubscribeOptions.new(Qos.AtLeastOnce)
    options.identifier = Option.Some(17)
    options.retain_handling = RetainHandling.NewOnly
    options.no_local = true
    client.subscribe_with("greenhouse/+", options)
}
```

### Connect to a secure WebSocket broker

Pass the broker URL and your trust configuration. The URL host is the peer identity used by TLS.

```carrot
use mqtt.{Client, ConnectOptions, MqttError, Version, WsTransport}
use tls.{ClientConfig, TrustStore}

fn connect_broker(url: str, trust: &ClientConfig): Result<Client<WsTransport>, MqttError> {
    let stream = WsTransport.open_tls(url, trust)?
    let mut client = Client<WsTransport>.new(ConnectOptions.new(Version.V5, "greenhouse"))
    let _ = client.connect(stream)?
    Result.Ok(client)
}

fn main(): Result<()> {
    // Refused before any network access, because this helper only accepts wss://.
    let trust = ClientConfig.with_trust(&TrustStore.empty())?
    assert(connect_broker("ws://127.0.0.1:1/mqtt", &trust).is_err())
    Result.Ok(())
}
```

### Resume MQTT work after a restart

Store the checkpoint in a private, atomically replaced file or application database. Pass the same
broker scope, protocol and client ID when restoring it, then connect to the same broker/account.
A clean MQTT 5 connection can request a broker-assigned ID with `ConnectOptions.new(Version.V5, "")`.
Once the connection succeeds, save the assigned value from `client.client_id()` alongside the checkpoint
and use that nonempty ID when restoring. Automatic reconnects reuse the ID without needing another assignment.
The broker can decline the assignment; explicit IDs remain supported in both MQTT versions.
A checkpoint can contain private payloads; it is not encrypted or authenticated. Use a nonzero MQTT 5
session expiry if the broker should retain its session. Checkpoint writes and broker acknowledgements
are separate, so handle application work idempotently if the process can crash.

```carrot
use mqtt.{Client, ConnectOptions, Version}

fn main(): Result<()> {
    let mut options = ConnectOptions.new(Version.V5, "greenhouse")
    options.clean_start = false
    options.session_expiry = 120
    let client = Client<Cursor>.new(options.clone())
    let saved = client.session_snapshot("greenhouse-broker/east")?
    let restored = Client<Cursor>.from_session(options, "greenhouse-broker/east", saved.as_slice())?
    assert(!restored.connected())
    Result.Ok(())
}
```

### WebTransport protocol primitives

The `quic` package includes bounded WebTransport framing and application
admission/routing helpers for an already authenticated HTTP/3 provider.
Those helpers follow RFC 9221, RFC 9297 and explicit WebTransport HTTP/3
draft-17 association and capsule rules. They verify an exact browser Origin
allowlist and require independent application admission. Reliable receive
queues preserve the stream offset when full; an unreliable datagram may drop.

```carrot
use quic

fn main() {
    let packet = quic.webtransport_datagram(4, "ping".as_bytes(), 1200).unwrap()
    let (session, start) = quic.webtransport_decode_datagram(packet.as_slice(), 1200).unwrap()
    println("{session} {start}")
}
```

These codecs and queues do not establish TLS or QUIC connections. The
original local QuicClient/QuicServer synthetic handshake is experimental
and is not an authenticated, confidential transport. A real WebTransport
server needs a provider that establishes trusted QUIC/TLS, negotiates HTTP/3
settings and the client's supported WebTransport version, and owns recovery,
stream reassembly and transport flow control.

## Secure WebTransport servers

Carrot's optional native WebTransportServer in quic connects real
browser WebTransport clients over authenticated QUIC/TLS and HTTP/3.
It is separate from the experimental packet/recovery model: use the
native provider for secure public sessions, not the experimental
QuicServer.serve_one transport.

```carrot
use quic.{WebTransportConfig, WebTransportServer}

fn main() {
    let config = WebTransportConfig.new(
        "127.0.0.1:4433", "server.pem", "key.pem",
        "localhost:4433", "https://localhost:8443", "/game",
    )
    // Set an explicit absolute provider path at deployment. A relative path
    // must not search the current directory or select an insecure fallback.
    assert(WebTransportServer.open("relative-provider", &config).is_err())
}
```

Build the provider with Cargo from the repository's pinned dependency lock,
using a target directory outside the official package;
see [the native provider instructions](https://github.com/RicardoMilos7/carrot/tree/main/packages/quic/native/webtransport).
The host polls the bounded event queue, authenticates the request's
short-lived app-issued ticket, and explicitly admits it. Stream chunks are
ordered and reliable; a full queue returns WouldBlock for application retry.
Datagrams are unordered and may be dropped; cancellation and stream EOF are
separate. The provider has two runtime workers, independently limited
sessions/streams/queues and no thread per player. Use an ordinary trusted
public TLS certificate in production. For local Chromium tests, the standard
WebTransport serverCertificateHashes option authenticates a short-lived
leaf when the browser refuses local root additions for QUIC.

`WebTransportConfig.max_sessions` defaults to 32. Set it to a value from 1 through 200.
Pending and admitted connections share this limit. A full server refuses new seats until
one is released. Each session retains its independent limit of 16 application streams,
eight queued opens and eight pending 16 KiB writes per stream. Drain the shared 128-event
queue regularly. A connection limit does not guarantee a latency or throughput budget.
