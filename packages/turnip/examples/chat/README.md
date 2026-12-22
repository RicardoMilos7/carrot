# chat

Chat rooms over WebSocket (`WebSocketUpgrade` and `Hub`), a read-only view of a room over Server-Sent Events, and a
plain HTML page as the client. Names are checked before the upgrade, a message is at most 500 bytes, a slow member
loses the oldest messages, and another site's page cannot connect (the `Origin` check).

```sh
carrot run packages/turnip/examples/chat     # open http://127.0.0.1:8080 in two windows
carrot test packages/turnip/examples/chat
```

```sh
curl -N http://127.0.0.1:8080/rooms/lobby/events          # watch the lobby
# with websocat (or the page): everything typed is published to the room
websocat 'ws://127.0.0.1:8080/rooms/lobby/socket?name=ada'
curl -i 'http://127.0.0.1:8080/rooms/lobby/socket?name=a%20b'   # 400
```
