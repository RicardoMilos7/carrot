---
title: Operations
description: Health checks, metrics, tracing, logging, hooks, and graceful shutdown.
---

Health endpoints are there by default. Add checks for what the app needs.

```carrot
use turnip.{App, Metrics, TestClient}

fn app(): App {
    App.new()
        .layer(Metrics.new())
        .health_check("disk", || { Result.Ok(()) })
        .get("/", || { "hi".to_string() })
}

test "health and metrics answer" {
    let client = TestClient.new(app())
    let _ = client.get("/health/live").send().expect_status(200)
    let _ = client.get("/health/ready").send().expect_status(200)
    let _ = client.get("/").send()
    client.get("/metrics").send().expect_contains("route=\"/\"")
}
```

## Health

`/health/live` says the process is up. `/health/ready` runs every `health_check` and answers 503, naming the failed
checks, while one fails. A database adds the check `database`. Set `health.enabled = false` to remove both.

## Metrics

`Metrics` counts requests and their duration by method, route pattern, and status, and serves the Prometheus text
format at `/metrics`. Unknown paths are counted as `unmatched`, so they add no series. `Metrics.with_registry` shares
a registry with your own metrics. The endpoint has no access control: keep it off the public network.

## Tracing and logs

`Trace`, installed by `App.new` outside the `test` profile, logs one line per request: method, route pattern, status,
time, request ID, trace ID, and address. It never logs the path, query, or headers. It reads and writes W3C
`traceparent`, and writes to standard error through a queue, so requests do not wait on the terminal. A full queue
drops lines. `RequestId` adds `X-Request-Id`.

## Start and stop

`on_start(hook)` runs before the server accepts requests; an error stops the start. `on_stop(hook)` runs after the
requests have drained. On SIGINT, SIGTERM, or Ctrl+C the server stops accepting and waits up to
`server.drain_timeout_ms` for requests, scheduled runs, and jobs.

## TLS

Set `server.tls.cert` and `server.tls.key` to PEM files. Both are needed. 
## HTTP/2

Over TLS the server offers HTTP/2 and HTTP/1.1, and the client picks one by ALPN, unless `server.http2` is `false`.
Without TLS it speaks only HTTP/1.1, unless `server.http2` is `true`; then it also serves HTTP/2 to a client that
starts with the HTTP/2 preface (`h2c` with prior knowledge). The limits on headers, body size, and time hold for both.
`server.max_requests_per_connection` also caps the streams of one HTTP/2 connection.
