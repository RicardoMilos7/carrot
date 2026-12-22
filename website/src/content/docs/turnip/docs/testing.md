---
title: Testing with TestClient
description: Send requests through the whole application with no socket, and replace services with fakes.
---

`TestClient.new(app)` builds the app in the `test` profile and sends requests straight into it. It keeps cookies, like
a browser.

```carrot
use turnip.{App, Service, State, TestClient}

struct Greeting : Service {}

Greeting {
    fn text(&self): String {
        "real".to_string()
    }
}

fn greet(g: State<Greeting>): String {
    g.get().text()
}

fn app(): App {
    App.new().service<Greeting>().get("/", greet)
}

test "a fake replaces a service" {
    let client = TestClient.new(app().replace<Greeting>(Greeting {}))
    let _ = client.get("/").send().expect_status(200).expect_text("real")
}
```

`replace<T>` puts a value in place of whatever provides `T`. With an interface, provide `any I` in the app and replace
it with a fake implementation.

## Requests

`get`, `head`, `post`, `put`, `patch`, `delete`, and `request(method, target)` start a request. Add to it with
`header`, `bearer`, `cookie`, `text`, `bytes`, `json`, `form`, or `multipart`, then call `send`.

For a form or an unsafe request with sessions or `Csrf`, `client.csrf()` gives a token the application accepts. Send
it as the `_csrf` field or the `X-CSRF-Token` header.

```carrot
use turnip.{App, CookieKeys, Csrf, TestClient}

test "a post with the token passes" {
    let keys = CookieKeys.new("k".repeat(32).as_bytes())
    let client = TestClient.new(App.new().layer(Csrf.new(keys)).post("/", || {}))
    let token = client.csrf()
    let _ = client.post("/").send().expect_status(403)
    let _ = client.post("/").header("X-CSRF-Token", token.as_str()).send().expect_status(204)
}
```

## Assertions

`expect_status`, `expect_text`, `expect_contains`, `expect_header`, and `expect_json` print the whole response when
they fail. `status`, `text()`, `json<T>()`, and `header(name)` read it.

## Signed-in users and time

`client.acting_as(user)` signs every request in. For the queue and the scheduler, use `work_jobs()` and
`run_scheduled()`. `Clock.manual(start_ms)` makes a clock you `advance`. `client.resolve<T>()` gets a service.

## WebSocket and events

`client.get("/ws").websocket()` gives a `TestSocket` (`send_text`, `send_json`, `recv_text`, `recv_json`, `close`).
`client.get("/events").events()` gives the events as the server makes them.

## Real sockets

`app.start("127.0.0.1:0")` serves in another task. It returns the address, and `stop()` drains and runs the
`on_stop` hooks. Run tests with `carrot test .`.
