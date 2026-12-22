# `websocket`

RFC 6455 WebSocket client and server protocol on top of `http`, `crypto`, and `std` tasks (`TcpStream`, `TcpListener`, `spawn`; issue #263).

## Usage

Import the official package directly without adding it to `carrot.toml`:

```carrot
use websocket
use websocket.{CloseCode, Message, WsServer, connect}

fn main() {
    let server = WsServer.bind("127.0.0.1:0").unwrap()
    let addr = server.local_addr()

    let handle = spawn(|| {
        let mut ws = server.accept().unwrap()
        if let Result.Ok(Message.Text(msg)) = ws.recv() {
            ws.send_text(format("echo: {}", msg).as_str()).unwrap()
        }
        let _ = ws.recv()
    })

    let mut client = connect(format("ws://{}/ws", addr).as_str()).unwrap()
    client.send_text("hello").unwrap()
    println("{:?}", client.recv().unwrap())
    client.close(CloseCode.Normal, "done").unwrap()
    let _ = handle.join()
}
```

## Features

- **Opening handshake** (`handshake.ct`): `ws://` and `wss://` URL parsing, `Sec-WebSocket-Key` generation, RFC 6455 `Sec-WebSocket-Accept` (SHA-1 + base64), strict HTTP/1.1 101 Switching Protocols validation, and `Sec-WebSocket-Protocol` negotiation.
- **Framing** (`frame.ct`): 7-bit, 16-bit, and 64-bit payload lengths, client masking / server unmasking, reserved-bit and control-frame validation, and `CloseCode` / `CloseFrame` encoding and validation.
- **Connection & tasks** (`conn.ct`): `WebSocket`, `WsReceiver`, `WsSender`, `upgrade`, `WsServer`, `WsConfig`, `Message` (`Text`, `Binary`, `Ping`, `Pong`, `Close`), fragmented message reassembly, automatic `Ping` -> `Pong` replies, and RFC 6455 close handshake.

A `wss://` client verifies both the certificate chain and the hostname in the URL.
`connect` and `connect_with_config` use system trust; use `connect_wss` with a
`tls.ClientConfig` for explicitly selected trust roots. Verification cannot be
disabled for `wss://`, and a failed TLS connection never retries with `ws://`.
If ALPN negotiates a protocol it must be HTTP/1.1. On the server, complete the TLS
handshake with `tls.TlsStream.accept`, then pass the stream to `accept_tls`.

## Behind `http.Server`

`websocket.upgrade(&req, config, run)` checks the handshake headers and returns the `101` response; `run` is called
with the `WebSocket` on the connection's task, over TLS too. `socket.split()` gives a `WsReceiver` and a clonable
`WsSender` for two tasks. `WsConfig` limits the frame and message sizes.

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

## Examples

- `examples/echo_server` — in-process WebSocket echo server and client exchanging text, binary, fragmented text, ping/pong, and close frames.
- `examples/chat_broadcast` — concurrent multi-client server using `spawn` tasks and subprotocol negotiation.
