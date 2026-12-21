# MQTT client

`use mqtt` for MQTT 3.1.1 and MQTT 5.0 over a caller-owned byte transport.
Start `Client<TcpStream>.new(ConnectOptions.new(Version.V311, "device"))`,
then call `connect(mqtt.tcp(address)?)`. For verified TLS use `tls_tcp`
and a client instantiated for its returned TLS stream. For a WebSocket broker
use `Client<WsTransport>` and `WsTransport.open`, which requires the
negotiated `mqtt` subprotocol and only exchanges binary messages.
Use `wss://` for verified encryption with system trust or `WsTransport.open_tls`
when your application provides private roots. The latter requires a secure URL
and neither path allows insecure verification or plaintext fallback.

- Configure through the public fields of `ConnectOptions`: protocol
  version, clean start, keep alive, MQTT 5 expiry and topic alias limits,
  property pairs, and optional last will. An empty ID on a clean MQTT 5
  connection requests an assigned ID from a supporting broker. Read it
  using `client.client_id()`; reconnects reuse it, and applications must
  save it alongside checkpoints that survive a process restart.
- `publish`, `subscribe`, `unsubscribe`, `ping` initiate operations;
  `poll` drives replies and inbound messages. Distinguish broker reason
  codes from transport failures. The caller schedules pings alongside
  the returned negotiated `keep_alive` and sets stream read deadlines.
- QoS 0 delivers without acknowledgement; QoS 1 supports acknowledgement
  and replay; QoS 2 follows PUBREC/PUBREL/PUBCOMP and suppresses duplicate
  delivery within a live process. Set `Publish.retain` for retained publishes.
  MQTT 5 inbound topic aliases resolve per connection; outbound aliases
  are validated against the peer and replays send full topic names.
- MQTT 5 publishers and Wills can carry a payload format, message expiry,
  content type, response topic and opaque correlation bytes. For request/reply,
  subscribe to the response topic first, then include it and a correlation ID
  on the request. The responder publishes to that topic and echoes the ID.
  The client exposes incoming metadata and any broker-provided subscription IDs.
  When a Will is configured, set `ConnectOptions.will_delay` to delay broker
  publication after an unexpected disconnect.
- Use `subscribe_with` to request MQTT 5 subscription IDs, No Local,
  Retain As Published, and Retain Handling. The client checks advertised
  wildcard, shared-subscription, and subscription-ID support before sending.
  These options survive checkpoint restore and automatic resubscription.
- `poll_with_reconnect` retries transport failures using a caller-supplied
  opener and bounded exponential backoff. A reconnect keeps in-flight
  IDs for a resumed broker session, or reestablishes subscriptions and
  republishes pending messages if the broker lost the session. That
  fresh-session policy can redeliver an application message. If the broker
  now disallows a queued message's QoS or retain flag, replay fails rather
  than silently downgrading it or writing part of the publish backlog. Use
  `session_snapshot(scope)` and `Client.from_session(options, scope, bytes)`
  to persist that state across process restarts. Store the bytes atomically
  in an application-owned private location; the package does not open files,
  discover brokers or negotiate authentication automatically.
- A checkpoint contains protocol version, client ID, the application’s broker
  scope, acknowledged subscriptions, outgoing in-flight work, and incoming
  QoS 2 records waiting for PUBREL. It excludes negotiated connection state,
  topic-alias mappings and sockets. It preserves application metadata and
  can read legacy version-1 and version-2 checkpoints. Use the same endpoint/account and
  `clean_start = false` on restore. MQTT 5 needs a nonzero session expiry to
  retain broker state across reconnects. Limit checkpoints to private trusted
  storage: they contain message contents and carry no authentication.
  Save after changing pending state; this is not a transaction with the broker
  or your application, so a crash between checkpoints may lose or repeat work.
- Packets, topic aliases, properties, and pending work are bounded.
  A protocol error terminates the transport instead of resynchronizing
  untrusted bytes.

Run the fixture-driven TCP, TLS, WebSocket and secure WebSocket broker exchanges, v5 properties and
QoS 2, v3.1.1 session replay, and negative framing tests:

```sh
carrot test --offline --lib packages/mqtt
```

[MQTT v3.1.1](https://docs.oasis-open.org/mqtt/mqtt/v3.1.1/os/mqtt-v3.1.1-os.html)
| [MQTT v5.0](https://docs.oasis-open.org/mqtt/mqtt/v5.0/os/mqtt-v5.0-os.html)
