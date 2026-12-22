---
title: Security posture
description: What is safe by default, what you must do, and what is not claimed.
---

Turnip is part of an experimental language. It is **not a security claim**, and Carrot's `crypto` package is an
experiment too. Do not use either to protect anything that matters.

The defaults follow the OWASP ASVS where it applies.

```carrot
use turnip.{App, TestClient}

test "new apps send safe headers" {
    let app = App.new().get("/", || { "hi".to_string() })
    let answer = TestClient.new(app).get("/").send()
    let answer = answer.expect_header("X-Content-Type-Options", "nosniff")
    assert(answer.header("Content-Security-Policy").is_some())?
}
```

## On by default

- Safe response headers and a CSP that blocks inline scripts and styles (`App.new`).
- A 1 MiB request body limit and server timeouts for headers, bodies, and idle connections.
- Templates that auto-escape.
- Forwarding headers ignored unless the peer is in `server.trusted_proxies`, and then only one family of them
  (`server.forwarded_headers`).
- Limits on form and query pairs and on JSON depth.
- Session cookies that are `__Host-`, `HttpOnly`, `Secure`, `SameSite=Lax`, and CSRF checks with `SessionLayer`.
- Error causes hidden from clients outside `dev`.
- Same-origin WebSocket.
- Static files that refuse dotfiles and paths outside their root.

## Yours to do

- Add `Authenticate` and access annotations. Nothing is protected until you say so.
- Add `RateLimit` to sign-in routes, and call `LoginThrottle.attempt(req, name)` before checking a password.
- Serve over HTTPS, or behind a proxy that does.
- Validate input. A struct without `Validate` accepts whatever parses.
- Keep `/metrics` and `/docs` off the public network if that matters to you.
- Run under a supervisor: a panic in a handler ends the process.
