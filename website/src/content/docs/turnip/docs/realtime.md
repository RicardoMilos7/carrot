---
title: WebSocket, server-sent events, and Hub
description: Two-way sockets, event streams, and broadcast rooms.
---

A WebSocket handler takes `WebSocketUpgrade` and returns the response of `on_upgrade`. The test client can speak to
it without a socket.

```carrot
use turnip.{App, TestClient, Socket, WebSocketUpgrade}
use websocket.Message

fn echo(ws: WebSocketUpgrade): turnip.Response {
    ws.on_upgrade(|socket: Socket| {
        let mut socket = socket
        while let Option.Some(message) = socket.recv() {
            let _ = socket.send(message)
        }
    })
}

fn app(): App {
    App.new().get("/ws", echo)
}

test "messages come back" {
    let mut peer = TestClient.new(app()).get("/ws").websocket().unwrap()
    peer.send_text("hi")
    assert_eq(peer.recv_text().unwrap().as_str(), "hi")?
}
```

## WebSocket

The handler runs in the connection's own task. When it returns, the connection closes. `socket.split()` gives a
receiver and a sender for two tasks. `send_json` and `recv_json` use JSON text.

Only the same origin may connect, unless you call `allow_origin(origin)` or `allow_any_origin()`. Settings:
`protocols`, `max_message_bytes` (1 MiB), `ping_every` (30 s), and `idle_timeout` (90 s).

## Server-sent events

```carrot
use turnip.{App, Sse, SseEvent, SseSender}

fn ticks(): Sse {
    Sse.spawn(1000, |every: i32, events: SseSender| {
        while events.send(SseEvent.new("tick")) {
            sleep(Duration.from_millis(every as u64))
        }
    })
}

fn main(): Result<()> {
    App.new().get("/events", ticks).run()
}
```

`Sse.spawn(state, run)` runs a producer in its own task; `send` returns `false` when the client has gone.
`Sse.channel(channel)` and `Sse.iter(events)` stream from those. A comment keeps a quiet stream open every 15 seconds.
`SseEvent` has `named`, `with_id`, `retry`, and `json`. A handler reads a reconnecting browser's position from
`LastEventId`. `Compress` never holds a stream back.

## Hub

A `Hub<T>` broadcasts to rooms. Each member has a bounded queue.

```carrot
use turnip.{Hub, SlowPolicy}

fn main() {
    let hub = Hub<u32>.new(16, SlowPolicy.DropOldest)
    let member = hub.join("lobby")
    let reached = hub.publish("lobby", 7 as u32)
    assert_eq(reached, 1)
    assert_eq(member.recv(), Option.Some(7 as u32))
}
```

`SlowPolicy` is `DropOldest`, `DropNewest`, or `Disconnect`. `publish` never waits. A member leaves when dropped.
Provide the hub to the app and take it as `Shared<Hub<String>>`. A `Hub` reaches one process;
`RedisBroadcaster.start(config, prefix, hub)` reaches every server that shares a Redis.
