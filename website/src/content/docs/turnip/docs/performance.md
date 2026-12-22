---
title: Performance
description: Measured numbers, how they were measured, and what the design avoids.
---

Turnip is built on the `http` package. A request for a static route costs no allocation or lock in the router, and a
route without layers pays nothing for layers.

```carrot
use turnip.App

fn main(): Result<()> {
    App.bare().get("/plaintext", || { "Hello, World!".to_string() }).run()
}
```

## Numbers

Measured on one Windows machine over loopback with 64 connections. They are from that machine only.

| Measurement | Result |
| --- | --- |
| Plaintext, no pipelining | about 213,000 requests/s, on par with the bare `http` server |
| Plaintext, pipelining depth 16 | about 2.1 million requests/s |
| With the default middleware of `App.new` | 174,000 versus 196,000 for the bare server: 88.5% |
| Memory | 48 MB |

The bare `http` server measured about 168,000 to 179,000 requests/s without pipelining in separate runs. That is why
we say only that Turnip is on par with it, not faster. A load test over loopback measures the client too.

Measure your own application with your own load. Turnip's numbers say little about a handler that queries a database.

## What the design does

- The router is a radix tree per method, built once and read-only. Parameters are offsets into the path.
- Views into the request mean a route that reads no header copies none.
- Headers are written once into a reused buffer, pipelined responses are written together, and the `Date` header is
  formatted once a second.
- Everything from the container is built before the first request.
