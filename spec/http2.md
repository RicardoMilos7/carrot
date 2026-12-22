# HTTP/2

Status: implemented (issues #549 and the Turnip server work).

HTTP/2 (RFC 9113) and HPACK (RFC 7541) are part of the official `http` package, written in Carrot. There is no separate
`http2` package. The client uses it when ALPN selects `h2`; the server uses it when `ServerConfig.http2(true)` is set.

## Frames, HPACK, and the client

- **H2-1 (Surface).** `use http` gives `HttpVersion`, the frame types (`H2Frame`, `H2FrameType`, `H2FrameHeader`,
  `H2FrameFlags`, `H2Settings`, `H2FloodLimits`), `HpackHeader`, `HpackEncoder`, `HpackDecoder`, `H2Stream`,
  `H2StreamState`, `H2FlowWindow`, `H2PrioritySpec`, `H2Connection` (a state machine that does no I/O),
  `H2Error`, `H2ErrorCode`, `CONNECTION_PREFACE`, and `Http2Limits`.
- **H2-2 (Frame codec).** Every frame type of RFC 9113 is encoded and decoded. Unknown types are kept as
  `H2Frame.Unknown` and ignored. A frame over `SETTINGS_MAX_FRAME_SIZE` (16384) is a `FRAME_SIZE_ERROR`.
- **H2-3 (`H2Connection` limits).** `H2FloodLimits` bounds `RST_STREAM`, `CONTINUATION`, and `SETTINGS` frames and the
  decoded header list; past one of them `on_frame` returns `H2Error.FloodLimit`. The server does not use
  `H2Connection`; its limits are H2-8.
- **H2-4 (HPACK).** The static table, the dynamic table with size updates, prefix integers, all four field forms, and
  Huffman coding with strict padding. The examples of RFC 7541, Appendix C, are tests. The encoder leaves a string
  plain when Huffman coding does not make it shorter.
- **H2-5 (Client).** `Client` speaks HTTP/2 when ALPN selects `h2`, which it offers with its own TLS configurations, or
  when `version` is `HttpVersion.Http2`. It uses one connection for one request, sends the body as the server's windows
  allow, splits a large header block into `CONTINUATION` frames, leaves out the connection-specific fields and `Host`,
  and reports a reset or a `GOAWAY` that covers the request as an error.

## Server

- **H2-6 (Turning it on).** `ServerConfig.http2(true)` serves HTTP/2 on the same port as HTTP/1.1, behind the same
  `Handler`. On a plain connection the server looks for the client preface (prior knowledge) and otherwise speaks
  HTTP/1.1; the `Upgrade: h2c` mechanism, which RFC 9113 removed, is not supported. On TLS the protocol is what ALPN
  chose: `ServerConfig.tls_http2(identity)` offers `h2` and `http/1.1`, sets `tls`, and turns `http2` on. A server
  whose own `tls` configuration offers no `h2` serves HTTP/1.1. Without `http2(true)` the preface is answered
  `505`, as before.
- **H2-7 (Tasks).** One task per connection reads frames and is the only writer; a second one waits for the socket to
  become readable; each request runs in a task of its own. Frames that are ready together are written together, up to
  64 KiB a write.
- **H2-8 (Limits).** `ServerConfig.http2_limits(Http2Limits)`:

  | Field | Default | When exceeded |
  |---|---|---|
  | `max_concurrent_streams` | 100 | `RST_STREAM(REFUSED_STREAM)`. A stream counts until its handler has returned |
  | `initial_window_size` | 262144 | `FLOW_CONTROL_ERROR` on the stream |
  | `connection_window_size` | 1048576 | `FLOW_CONTROL_ERROR`, the connection ends |
  | `max_resets` | 200 | `GOAWAY(ENHANCE_YOUR_CALM)`. Counts streams the client resets before their response ended, and streams refused or reset for a fault, in one `flood_window` |
  | `max_control_frames` | 1000 | `GOAWAY(ENHANCE_YOUR_CALM)`. Counts `SETTINGS`, `PING`, `PRIORITY`, empty `DATA` that ends nothing, and unknown frames in one `flood_window` |
  | `flood_window` | 30s | the period of the two counts above |
  | `max_continuations` | 32 | `GOAWAY(ENHANCE_YOUR_CALM)`; so is a header block over four times `max_header_bytes` |
  | `stall_timeout` | 30s | `RST_STREAM(CANCEL)` for a response that sends less than 16 KiB in this long for want of window |
  | `max_streams_per_connection` | 10000 | `GOAWAY(NO_ERROR)` with the last stream; it and those before it are answered |

  `ServerConfig` limits apply as for HTTP/1.1: `max_header_bytes` (also advertised as
  `SETTINGS_MAX_HEADER_LIST_SIZE`) and `max_headers` give `431`, `max_request_line` bounds `:path` (`414`),
  `max_body_bytes` or the handler's `BodyMode` give `413`. A header list over four times `max_header_bytes`, counted as
  it is decoded, ends the connection (`ENHANCE_YOUR_CALM`), so a small block cannot expand without bound.
  `header_read_timeout` bounds the preface and an unfinished header block, `body_read_timeout` a buffered body
  (`408`), `idle_timeout` a connection with no streams, and `write_timeout` each write. `max_requests_per_conn` is for
  HTTP/1.1 only.
- **H2-9 (Requests).** A request with a missing, repeated, unknown, or late pseudo-header, an uppercase field name, a
  connection-specific field, `te` other than `trailers`, a `Host` that differs from `:authority`, or a body that
  disagrees with `content-length` is malformed: `RST_STREAM(PROTOCOL_ERROR)`, and the connection goes on. `:authority`
  becomes the `host` header and several `cookie` fields are joined with `"; "`. `ServerRequest.http_version` is
  `HttpVersion.Http2`. `100 Continue` is sent when a body with `expect: 100-continue` is wanted. Request trailers are
  read with `RequestBody.trailers`. Padding is removed and priorities are ignored.
- **H2-10 (Responses).** Connection-specific fields a handler sets are left out, and `set-cookie` is never indexed.
  `DATA` is sent as the stream and connection windows allow, one frame of each ready stream in turn, so a large
  response does not hold up the others. A streamed `BodySource` is asked for its next chunk when the last one has been
  taken by the window, so a slow client slows its source. Its `trailers()` follow the body, and a length that does not
  match what it produced resets the stream. There is no upgrade over HTTP/2: a `101` response is replaced by `501`,
  and `CONNECT` is `501`. Request bodies that a handler leaves unread are dropped and their window given back; a
  response complete before its request body ended is followed by `RST_STREAM(NO_ERROR)`.
- **H2-11 (Cancellation and shutdown).** `RST_STREAM` from the client, or losing the connection, closes the request
  body and drops the streaming source; a handler that is running is not stopped, and its response is discarded.
  `shutdown` sends `GOAWAY` with the highest stream id and a `PING`, accepts the requests already on their way until
  the answer (or one second), then sends the final `GOAWAY`, finishes the streams in progress, ends streamed
  responses, and closes. After `drain_timeout` what is left is cut.
- **H2-12 (Errors of the peer).** A connection error sends `GOAWAY` with the RFC's code (`PROTOCOL_ERROR`,
  `FRAME_SIZE_ERROR`, `FLOW_CONTROL_ERROR`, `STREAM_CLOSED`, `COMPRESSION_ERROR`, or `ENHANCE_YOUR_CALM`) and closes.
  Server push is never used.

## Tests

- `packages/http/src/h2_server_tests.ct`: the server, frame by frame over loopback: errors and their codes, flow
  control with small windows, many streams, the attacks of H2-8 (including Rapid Reset, CVE-2023-44487), cancellation,
  shutdown, TLS with ALPN, and this package's client.
- `packages/http/src/h2_tests.ct`: frames, `H2Connection`, and HPACK.
- `tests/http2/hpack_vectors.tsv` and `carrot_test_driver check_http2` (`tests/driver/src/programs/http2.txt`).
