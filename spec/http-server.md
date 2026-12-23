# HTTP/1.1 Server Specification

Status: Stage 3 (issues #261, #665, #666, #314, #315, #316, #317).

The `http` package provides an HTTP/1.1 server alongside the HTTP/1.1 client (`spec/http-client.md`). It is deliberately small and composable: it handles connections, HTTP/1.1 framing, limits, graceful shutdown, and minimal request/response primitives. A batteries-included web framework belongs in a separate package built on top of `Handler`.

## Package Organization

`packages/http/src/` is split into focused modules, all re-exported from `http.ct`:

- `errors.ct` — `HttpError`
- `method.ct` — `Method` and RFC 9110 token helpers
- `headers.ct` — `Header`, `Headers`
- `url.ct` — `Url` parsing and reference resolution
- `request.ct` — client `Request`
- `wire.ct` — HTTP/1.1 wire parsing & framing (`ResponseHead`, `RequestHead`, `ParseMode`, `Framing`, `BodyReader`, `parse_response_head`, `parse_request_head`, `framing_of`, `request_framing_of`, `keeps_alive`, `encode_chunked`)
- `response.ct` — client `Body`, `Response`, `Conn`, `Idle`, `Transport`, `Budget`
- `client.ct` — `Client`
- `handler.ct` — `Handler`, `IntoResponse`, `ServerBody`, `ServerRequest`, `ServerResponse`, `Extensions`, `Router`
- `middleware.ct` — composable `Handler` wrappers (`Cors`, `ErrorHandler`, `RequestLogger`, `Timeout`)
- `server.ct` — `Server`, `ServerConfig`, `ShutdownHandle`, the accept loop, limits, graceful shutdown
- `tasks.ct` — the tasks a server started and joins when it stops
- `conn.ct`, `encode.ct`, `io.ct`, `poll.ct` — one connection: reading heads, writing responses, waiting
- `body.ct` — `RequestBody`, `BodyMode`, `BodySource`, `BodyStream`
- `upgrade.ct` — `UpgradeHandler`, `Upgraded`, `UpgradedReader`, `UpgradedWriter`
- `date.ct` — `http_date`, `write_http_date`, `write_decimal`

## Design Decisions (#665)

### HS1: Shared Types Without a Separate `http-types` Package

`Method`, `Header`, `Headers`, `Url`, `Framing`, and `HttpError` live directly in `http` and are shared by both the client and the server. `ServerRequest` and `ServerResponse` are distinct from the client's `Request` and `Response`: a server request carries parsed target/path/query/params/extensions/remote address and an already-bounded body, while a server response is produced by a handler rather than streamed from a pooled client socket.

### HS2: `Handler` Interface and Middleware Composition

Every handler and middleware implements `Handler`:

```carrot
interface Handler {
    fn handle(&self, req: ServerRequest): Result<ServerResponse, HttpError>
}
```

- **Generic middleware composition**: Middleware wraps an inner `H : Handler` generically (e.g. `Cors<H>`, `ErrorHandler<H>`, `RequestLogger<H>`), so middleware stacks are monomorphized with zero heap boxing per layer.
- **Existential dispatch where heterogeneous**: `Router` stores `any Handler` entries (`spec/existentials.md`) so routes with different handler types can be dispatched from one table.

### HS3: Bodies, Trailers, and Extensions

- `ServerBody` supports:
  - `ServerBody.Empty` — no body (`Content-Length: 0` when appropriate)
  - `ServerBody.Bytes(List<u8>)` — buffered body with known `Content-Length`
  - `ServerBody.Chunked { chunks: List<List<u8>>, trailers: Headers }` — `Transfer-Encoding: chunked` with optional trailer fields
  - `ServerBody.Shared(SharedBytes)` — bytes many responses share (`ServerResponse.shared`); they are not copied
  - `ServerBody.Stream(BodyStream)` — produced while it is sent (HS14)
  - `ServerBody.Upgrade(..)` — the handler of an upgraded connection (HS15)
- `Extensions` is a per-request key-value store (`Map<String, String>`) attached by middleware and read by handlers (`req.extensions.get("...")`, `req.extensions.insert("...", "...")`).

## HTTP/1.1 Connection Handling (#666)

### HS4: Request-Line and Header Parsing (`ParseMode`)

- `parse_request_head(head: [u8], mode: ParseMode): Result<RequestHead, HttpError>` parses `METHOD SP request-target SP HTTP/1.x CRLF headers`.
- `ParseMode.Strict` (default) requires `CRLF` line endings, valid token methods, valid HTTP/1.0 or HTTP/1.1 versions, valid header field names, and a `Host` header on HTTP/1.1 requests.
- `ParseMode.Lenient` also accepts bare `LF` line endings and trims extra linear whitespace around the request line.

### HS5: Request Smuggling Rejection

Both strict and lenient modes reject:
- Conflicting `Content-Length` and `Transfer-Encoding` headers in the same request (`400 Bad Request`).
- Multiple `Content-Length` headers with differing values (`400 Bad Request`).
- Invalid or negative `Content-Length` values (`400 Bad Request`).
- Unsupported `Transfer-Encoding` codings (`501 Not Implemented` or `400 Bad Request`). Only spaces and tabs are trimmed around header values and tokens, and tokens compare as ASCII, so `chunked` next to a no-break space is another coding.
- Obsolete header line folding (`400 Bad Request`).

### HS6: Keep-Alive, `Expect: 100-continue`, Chunked, and Upgrade

- **Keep-alive**: HTTP/1.1 connections stay open by default unless `Connection: close` is sent or `max_requests_per_conn` is reached; HTTP/1.0 connections close unless `Connection: keep-alive` is sent.
- **`Expect: 100-continue`**: The server writes `HTTP/1.1 100 Continue\r\n\r\n` when the request body is first read, which for a buffered body is right after the head and size checks and for a streamed one is the handler's first `read_chunk`. It is written even when the client sent the body without waiting. Any other expectation is `417`.
- **Chunked transfer encoding**: Incoming chunked request bodies are decoded with `BodyReader` under `max_body_bytes`; outgoing `ServerBody.Chunked` responses are written with chunk framing and optional trailers.
- **Protocol upgrade**: When a handler returns `101 Switching Protocols`, the server writes the 101 response, stops reading HTTP/1.1 requests on that connection, and runs the response's upgrade handler if it has one (HS15). Without one the connection is closed.

## Barebones Routing, Request Parsing, and Conversion (#314, #315)

### HS7: Request Parsing and Minimal `Router`

- `ServerRequest` provides `method`, `target`, `path`, `query`, `headers`, `body`, `params`, `extensions`, `remote_addr`, plus helpers: `param(name)`, `query_param(name)`, `query_params()`, `header(name)`, `body_bytes()`, `body_text()`.
- `Router` implements `Handler` and matches `(Method, pattern)` where patterns support exact segments (`/health`), named parameters (`/users/:id`), and trailing wildcards (`/files/*rest`). Unmatched paths return `404 Not Found`; matched paths with a different method return `405 Method Not Allowed`.

### HS8: Response Conversion (`IntoResponse`)

`IntoResponse` converts common return types (`ServerResponse`, `String`, `str`, `(u16, String)`, `(u16, str)`) into a `ServerResponse`.

## Middleware and Error Handling (#316)

### HS9: Composable Middleware

- `ErrorHandler<H>` converts `HttpError` from an inner handler into a consistent HTTP response (`400`, `408`, `413`, `500`).
- `Cors<H>` attaches configured `Access-Control-Allow-*` headers and answers `OPTIONS` preflight requests.
- `RequestLogger<H>` records `(method, path, status, elapsed_ms)` for each request.
- `Timeout<H>` enforces a deadline on request handling and returns `408 Request Timeout` / `504 Gateway Timeout` if exceeded.

## Graceful Shutdown, Limits, and TLS (#317)

### HS10: Limits

`ServerConfig` enforces:

| Field | Default | When exceeded |
|---|---|---|
| `max_request_line` | 8192 | `414` |
| `max_header_bytes` | 65536 | `431` |
| `max_headers` | 128 | `431` |
| `max_body_bytes` | 1048576 | `413`, before the body is read when `Content-Length` says so |
| `header_read_timeout` | 10s | total time for one head: `408`. It runs from the accept of a new connection, or from the first byte of a later request on a kept connection, and the empty lines before the request line count: at most 8 are skipped, then `400`. A connection that sends nothing for this long is closed without an answer |
| `body_read_timeout` | 30s | total time for a buffered body: `408` |
| `idle_timeout` | 30s | a kept-alive connection with no next request is closed |
| `write_timeout` | 10s | per write, not per response |
| `max_requests_per_conn` | 100 | the last response says `Connection: close` |
| `max_connections` | 10000 | no more are accepted until one closes; they wait in the listen backlog |
| `drain_timeout` | 30s | HS16 |

`parse_mode` (default `Strict`), `tls` (default `None`), `busy_poll` (HS12), and `date_header` (default `true`) are the other fields.

A malformed head is `400`, an unsupported transfer coding `501`, an unsupported version `505`, and more than one `Host` header `400` in strict mode. Whenever the server refuses a request itself it sends `Connection: close` and closes, because where the next request starts is not known. It then ends its sending side (plain TCP) and drops what still arrives for up to one second before closing, so that unread input does not reset the connection before the client has read the answer. A header name or value with CR, LF, or NUL is never written to a response; a reason phrase has control characters replaced.

A failed `accept` (for example, too many open descriptors, or a connection reset before it was accepted) is retried after 5 ms, doubling to 1 s. After 200 failures in a row `serve` returns the error. A finished connection leaves nothing behind in the server.

### HS11: Writing Responses

One read buffer and one write buffer live as long as a connection. Responses to requests that arrived together (pipelining) are collected and written with one write, flushed when nothing more is buffered or past 64 KiB. A body over 8 KiB is written from where it is, without a copy. A response to `HEAD` and a `204`, `304`, or `1xx` response carry no body (RFC 9112 section 6.3). A `Date` header is added unless `date_header` is off; its text is formatted at most once a second.

### HS12: Waiting

Before a connection waits for its next request in the reactor, it looks for data for up to `busy_poll` (default 100 µs), yielding its task in between. `Duration.zero()` turns this off. This raises throughput on busy connections at the cost of CPU time for that long after each response. A parked connection wakes at least every 250 ms to see a shutdown.

Every idle connection waits in the reactor, on Windows too, where the reactor has no limit on its waits (`spec/io.md`).

### HS13: Request Bodies

`Handler.body_mode(&req)` is called once the head is read and before the body is. It answers `Buffered` (the default: the body is in `req.body` when `handle` runs), `BufferedLimit(n)` (the same, with its own limit), or `Streamed(n)`: the server calls `handle_body(req, &mut body)` and the handler reads the body with `RequestBody.read_chunk` or `read_all`. A streamed body has the limit `n`, and each read has `header_read_timeout`, under the total `body_read_timeout`, which the handler may change with `set_deadline`. When the handler returns with the body unread, up to 64 KiB is read and dropped so the connection can be reused; a longer rest, or a body still waiting for `100 Continue`, closes the connection. `Router`, `Cors`, `ErrorHandler`, `RequestLogger`, and `Timeout` pass both methods on to what they wrap.

### HS14: Streamed Responses

`ServerResponse.stream(status, content_type, source)` sends what a `BodySource` produces. The server calls `next` for one chunk, writes and flushes it, and only then asks for the next, so a slow client slows the source down. With `length()` the response has a `Content-Length`; otherwise it is chunked (HTTP/1.0: ended by closing), with the source's `trailers()` last. A source that fails, or that does not match its declared length, cuts the response off and closes the connection.

A source should return from `next` within about a second, with `true` and no bytes when it has nothing: that is where the server notices that the client left, or that it is shutting down, in which case the stream is ended properly. A client that closes its sending side during a streamed response is taken to have left.

### HS15: Upgrades

`ServerResponse.with_upgrade(handler)` on a `101` response gives the connection to an `UpgradeHandler` once the response is written. `run` is called on the connection's task with an `Upgraded`, which reads and writes the transport (plain or TLS), starting with any bytes the client sent after its request. `split()` gives an `UpgradedReader` and a clonable `UpgradedWriter` that may be used from two tasks. An upgraded connection counts as active until `run` returns; `is_shutting_down()` tells it to finish.

### HS16: Shutdown

`ShutdownHandle.shutdown()` stops accepting. Idle kept-alive connections close within 250 ms, requests in progress finish and their responses say `Connection: close`, and streams are ended (HS14). After `drain_timeout` the reads and streams still going are cut, and after one more second `serve` returns even if a handler is still running. `shutdown` also works when the server is bound to `0.0.0.0` or `[::]`.

## Panics in Handlers

A panic in a handler ends the whole process. Carrot has no unwinding, so the server cannot contain it: a panic in any task aborts the process (`spec/tasks.md`, TK8). A handler reports a failure by returning `Result.Err`, and a deployment that must survive a panic restarts the process from outside.

## HTTP/2

`ServerConfig.http2(true)` serves HTTP/2 on the same port behind the same `Handler`: in clear text to a client with
prior knowledge, and over TLS when ALPN selects `h2` (`ServerConfig.tls_http2`). The rules are
[`spec/http2.md`](http2.md), H2-6 to H2-12; `ServerConfig.http2_limits` holds its limits. HS10 applies as said there
(H2-8), HS13 applies unchanged, HS14 applies with flow control in place of blocking writes, and HS15 does not: there is
no upgrade over HTTP/2.

## Not Provided

The `Upgrade: h2c` mechanism, server push, extended `CONNECT` (RFC 8441, so no WebSocket over HTTP/2), and HTTP/3
serving.
