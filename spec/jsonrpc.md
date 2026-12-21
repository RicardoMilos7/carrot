# JSON-RPC transport

- **RPC1.** Requests, notifications, responses and errors use JSON-RPC 2.0
  IDs. A notification never generates a reply. This package is independent
  of the compiler's LSP/DAP framing.
- **RPC2.** A frame's Content-Length is its UTF-8 byte length. Bad headers,
  duplicate lengths and incomplete input terminate the reader with a framing
  error. EOF between complete frames terminates the server normally.
- **RPC3.** A stdio server with separate input/output streams writes frames
  only to stdout. Application diagnostics belong on stderr.
- **RPC4.** A batch has at most 64 entries and runs in input order. Invalid
  entries produce null-ID errors, notifications are omitted, and a batch of
  only valid notifications produces no frame. An empty array yields a single
  Invalid Request response; an over-limit array is rejected before dispatch.
  The client validates all correlation IDs before removing any from a batch.
  Preparing a new batch allocates and registers IDs only after its complete
  JSON payload is valid and fits the message limit.

`carrot test --offline --lib packages/jsonrpc` exercises the protocol and
loopback server. `python3 tests/check_jsonrpc_stdio.py --carrot /absolute/path/to/carrot`
checks RPC1–RPC4 through child-process pipes in both compilation profiles.
On Linux it also checks a client and server in the same process, with two
anonymous OS pipes, exact UTF-8 reply bytes and orderly EOF.
