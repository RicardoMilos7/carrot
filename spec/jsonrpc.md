# JSON-RPC transport

- **RPC1.** Requests, notifications, responses and errors use JSON-RPC 2.0
  IDs. A notification never generates an output frame. This package does not
  implement batches and is independent of the compiler's LSP/DAP framing.
- **RPC2.** A frame's Content-Length is its UTF-8 byte length. Bad headers,
  duplicate lengths and incomplete input terminate the reader with a framing
  error. EOF between complete frames terminates the server normally.
- **RPC3.** A stdio server with separate input/output streams writes frames
  only to stdout. Application diagnostics belong on stderr.

`carrot test --offline --lib packages/jsonrpc` exercises the protocol and
loopback server. `python3 tests/check_jsonrpc_stdio.py --carrot /absolute/path/to/carrot`
checks RPC1–RPC3 through actual pipes in both compilation profiles.
