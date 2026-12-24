# JSON-RPC 2.0

`use jsonrpc` to parse and encode JSON-RPC 2.0 requests, notifications and
responses, or to run a client and server over a pipe or socket. The package
uses the Content-Length framing shared by LSP and DAP, but is independent of
the compiler's internal `carrot_json` crate.

- `Client.call` allocates a string correlation ID. Send `request.encode()`
  with `write_frame`; read a string with `read_frame` and decode it with
  `parse_response`. `Client.accept` removes the matching pending request and
  returns its method name. Cancel an unsent or abandoned call explicitly.
- A `Handler` handles one typed method and optional JSON object or array of
  parameters. Return `RpcError` with `METHOD_NOT_FOUND` or `INVALID_PARAMS`
  to reject an unknown method or bad parameters. `dispatch` omits replies
  to notifications regardless of the handler's result.
- Use `serve_stream` for a duplex transport or `serve` for separate input
  and output. `FramedReader` buffers input and should be reused until EOF.
  Set deadlines and authenticate or authorize peers in the application.
- Message bodies are bounded to 1 MiB, framing headers to 4 KiB, and the
  client to 1,024 pending calls. Framing errors terminate the stream; do
  not reuse a reader after them.
- Use `Client.prepare_batch` for batches of 1–64 items when a client should
  allocate the IDs. Invalid or oversized batches do not register calls.
  Send the returned payload with `write_frame`; cancel its IDs if it is
  abandoned. `encode_batch` instead accepts existing requests and IDs.
  Decode batch replies with `parse_batch_response`.
  Server dispatch skips notifications, includes individual invalid-entry
  errors, and never emits an empty response array. It processes entries
  sequentially. `Client.accept_batch` matches all replies without clearing
  pending IDs if any is unknown or repeated. Batches do not make handlers
  transactional, and valid requests can run before an oversized reply is
  detected.

Run the exact JSON-RPC 2.0 example fixtures, one-byte reads, malformed headers,
correlation tests, and a real loopback client/server round trip with:

```sh
carrot test --offline --lib packages/jsonrpc
```

The `stdio_echo` example reads and writes only Content-Length frames. Run it
through the standard library's stdin and stdout handles: diagnostics stay on
stderr. The native integration test uses real subprocess pipes in debug and
release, including Unicode, notifications that do not reply, and partial
input followed by EOF. On Linux the same check also runs
`examples/in_process_pipe.ct`, where both sides are in one process and use
two anonymous OS pipes.

```sh
python3 tests/check_jsonrpc_stdio.py --carrot /absolute/path/to/carrot
```

[JSON-RPC 2.0 specification](https://www.jsonrpc.org/specification)
