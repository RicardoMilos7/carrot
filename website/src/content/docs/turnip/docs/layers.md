---
title: Middleware and layers
description: The safe defaults, the built-in layers, and how to write your own.
---

A layer wraps a handler. It may change the request, call `next.run(req)`, change the response, or answer on its own.

```carrot
use turnip.{App, Layer, Next, Request, Response, TestClient}

struct Stamp {}

Stamp : Layer {
    fn handle(&self, req: &mut Request, next: &Next): Response {
        next.run(req).with_header("X-App", "shop")
    }
}

fn app(): App {
    App.new().layer(Stamp {}).get("/", || { "hi".to_string() })
}

test "the layer runs" {
    TestClient.new(app()).get("/").send().expect_header("X-App", "shop")
}
```

## Where a layer applies

- `App.layer(x)`: every request, including those no route matches. The first added is outermost.
- `Router.layer(x)` inside `group` or a mounted router: the routes of that router.
- `#[layer(T)]` on a controller or method: a `struct T : Service` that implements `Layer`. `#[layer(A, second: B,
  third: C)]` names up to three.

The order is outside in: app, group, controller, method. A controller's `#[layer]` types run outside every
annotation layer, such as `rate_limit` or `timeout`, and a method's `#[layer]` types run inside them. A route without
layers pays nothing for them.

## The defaults

`App.new()` installs `RequestId`, `Trace` (not in the `test` profile), `SecurityHeaders`, and `CatchErrors`.
`App.bare()` installs none. The body limit is a server setting, `server.max_body_bytes` (1 MiB), and applies to both.

## Built-in layers

| Layer | What it does |
| --- | --- |
| `RequestId` | an `X-Request-Id` for every request |
| `Trace` | one log line per request (method, route pattern, status, time, ids, address), W3C `traceparent` |
| `Metrics` | counts by route pattern and serves `GET /metrics` ([operations](/turnip/docs/operations/)) |
| `SecurityHeaders` | `nosniff`, `X-Frame-Options`, `Referrer-Policy`, a CSP, HSTS on https |
| `CatchErrors` | gives a bare error status the problem body |
| `Timeout.ms(n)` | sets a `Deadline`; a late answer becomes 503 |
| `BodyLimit.new(n)` | a stricter body limit, 413 |
| `ConcurrencyLimit.new(n)` | at most `n` requests at once; the next is 503 with `Retry-After` |
| `Cors.new()` | nothing allowed until you name an origin; refuses `*` with credentials |
| `Compress.new()` | negotiates identity, `br`, `zstd`, or `gzip`; normally skips bodies under 860 bytes. If identity is forbidden, small buffered responses may still be encoded. Never compresses a stream; returns 406 when nothing acceptable is available |
| `Decompress.new(n)` | expands request bodies, at most `n` bytes |
| `RateLimit.new(rate)` | 429 past the rate, by address, user, or header; memory or Redis |
| `ETag {}` | derives ETags from buffered `GET` and `HEAD` answers; streams (including SSE) do not receive an automatic ETag. Applications may supply their own representation validator |
| `TrustedProxies.new(cidrs)` | believe forwarding headers from these addresses |
| `SessionLayer`, `Csrf`, `Authenticate` | [sessions](/turnip/docs/sessions/) and [sign-in](/turnip/docs/auth/) |

Forwarding headers are read only from a peer listed in `server.trusted_proxies`. Only one family is believed:
`X-Forwarded-For`, `-Proto`, and `-Host`, or `Forwarded` when `server.forwarded_headers = "forwarded"` (on the layer,
`read_forwarded()`). The other is ignored, because a client can send whichever your proxy does not set.

- The forwarded scheme is believed. Turn that off with `server.trust_forwarded_proto = false`.
- The forwarded host is **not** believed, because a forged one can end up in a link you send to somebody. Set
  `server.trust_forwarded_host = true` if you need it. Without it, the proxy must pass the client's `Host` on. On the
  layer these are `proto(false)` and `host(true)`.

```carrot
use turnip.{App, Compress, Cors, Rate, RateLimit}

fn main(): Result<()> {
    App.new()
        .layer(Cors.new().origin("https://app.example"))
        .layer(RateLimit.new(Rate.per_seconds(100, 60)))
        .layer(Compress.new())
        .get("/", || { "hi".to_string() })
        .run()
}
```

The default CSP blocks inline scripts and styles. `SecurityHeaders.new().script_nonce()` adds a per-request nonce
that a handler reads as `CspNonce`.

## Per-route annotations

```carrot
use turnip.{Controller, body_limit, cache, cors, post, rate_limit, timeout}

struct Login : Controller {}

Login {
    #[post("/login"), rate_limit(limit: 5, per_seconds: 60), body_limit(bytes: 4096), timeout(ms: 500)]
    fn login(&self) {}
}
```

The annotations are `timeout(ms:)`, `rate_limit(limit:, per_seconds:, by:)`, `body_limit(bytes:)`,
`cache(seconds:, public:)`, `cors(origin:, credentials:)`, `csrf_exempt`, and the access annotations of
[sign-in](/turnip/docs/auth/). A method's annotation wins over its controller's.

`#[cache]` only sets `Cache-Control` (`private` unless `public: true`). It stores nothing on the server.

## Timeouts

A request deadline bounds socket waits (including HTTP and database connections), timers, channel receives and pool
acquisition. A timeout produces a 503. Use `deadline.sleep(duration)?` or `deadline.receive(&channel)?` when you need
an error rather than an early wake. Abandoned database streams are closed, not reused. A pending transaction rolls back.
CPU-only loops must still call `deadline.check()?` between steps. Losing the client connection alone does not cancel
a handler; a deadline cannot undo a write already committed.
