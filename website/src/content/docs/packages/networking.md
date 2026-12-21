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

## Call methods with JSON-RPC

[`jsonrpc`](/api/jsonrpc/index.html) handles JSON-RPC 2.0 calls, notifications and responses. Its
client correlates responses even when they arrive out of order. Use the Content-Length framing helpers over
stdio, a socket or a pipe. Applications own the method registry, authorization and deadlines. The first
version handles one call per message, not batch arrays.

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

For several independent calls, use `encode_batch` and send the array in one frame. A batch can include
calls and notifications; only calls and invalid entries appear in its response. Use
`parse_batch_response` and `Client.accept_batch` to match all returned IDs before clearing any pending
calls. Batches have a 64-entry limit and do not give application handlers transaction semantics.

```carrot
use jsonrpc.{Client, encode_batch, parse_batch_response}

fn main(): Result<()> {
    let mut client = Client.new()
    let requests = List.from([client.call("status", Option.None)?, client.notify("refresh", Option.None)?])
    let payload = encode_batch(requests.as_slice())?
    assert(payload.as_str().starts_with("["))
    let replies = parse_batch_response(r#"[{"jsonrpc":"2.0","result":"ready","id":"1"}]"#)?
    let methods = client.accept_batch(replies.as_slice())?
    assert_eq(methods[0].as_str(), "status")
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
    assert_eq(request.properties.message_expiry, Option.Some(30))?
    Result.Ok(())
}
```

The same metadata can describe the Last Will. Set `ConnectOptions.will_delay` in seconds if the broker
should wait after unexpected disconnect before publishing it; session expiry can cause an earlier
publication. These fields are MQTT 5 only. Message expiry on the wire is a relative lifetime
handled by the broker, not a local deadline on queued client messages.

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
