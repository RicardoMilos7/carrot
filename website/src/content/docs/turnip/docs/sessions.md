---
title: Cookies, sessions, and CSRF
description: Read and write cookies, keep session data, and protect unsafe requests.
---

Add `SessionLayer`, take a `Session` parameter, and store values as JSON.

```carrot
use turnip.{App, MemorySessionStore, Session, SessionLayer, TestClient}

fn visit(session: Session): String {
    let count = (session.get<u32>("count") orelse 0) + 1
    session.set<u32>("count", &count)
    format("visit {}", count)
}

fn app(): App {
    App.new().layer(SessionLayer.new(MemorySessionStore.new(10000))).get("/", visit)
}

test "the session is kept in a cookie" {
    let client = TestClient.new(app())
    client.get("/").send().expect_text("visit 1")
    client.get("/").send().expect_text("visit 2")
}
```

A session is lazy. A request that does not touch it costs no store access and sets no cookie.

## The session cookie

It is `__Host-session`, `HttpOnly`, `Secure`, and `SameSite=Lax`, with a 256-bit random ID that stores keep only
hashed. It ends after 30 idle minutes or 12 hours in all. To change this, use `SessionLayer.with_config(store, config)`
with a `SessionConfig` (`idle_secs`, `absolute_secs`, `secure`, `same_site`, `trusted`, `csrf`, and `exempt`).

`Session` has `get`, `set`, `contains`, `remove`, `clear`, `rotate`, `destroy`, `flash`, and `take_flash`.

## Stores

| Store | Notes |
| --- | --- |
| `MemorySessionStore.new(max)` | in this process; lost on restart. When full, sessions with nobody signed in are dropped first |
| `RedisSessionStore.new(config, prefix)` | shared by every process |
| `SqlSessionStore<K>.new(connector, dollar)` | the table `turnip_sessions` |
| `CookieSessionStore.new(keys)` | the browser holds the data, sealed; nothing on the server |

A cookie-only session cannot be revoked one by one. A copied cookie works until it expires. Use a server store when
signing out must end a stolen session.

Requests of one session at the same time each save only the keys they changed.

## Cookies without sessions

`Cookies` reads the request's cookies. `Cookie.new(name, value)` builds one with `Path=/`, `HttpOnly`, `Secure`, and
`SameSite=Lax`; `response.with_cookie(&cookie)` sends it. `Cookie.host` and `Cookie.secure_prefixed` make the
`__Host-` and `__Secure-` forms.

`CookieKeys.new(secret)` needs at least 32 random bytes. It signs (`sign`, `verify`) or encrypts (`seal`, `open`) a
value bound to the cookie's name. `previous(old)` keeps an older key valid while you rotate.

## CSRF

With `SessionLayer`, an unsafe request that carries the session cookie needs the session's token, in the
`X-CSRF-Token` header or the `_csrf` form field, and must not come from another site (`Origin`, `Sec-Fetch-Site`; an `http://` origin is another site to an `https`
request). If the session store cannot be read, the answer is 503 and the handler does not run.

Without the header, Turnip reads and parses the whole `multipart/form-data` body to find `_csrf`, within the multipart
limits, before the handler runs. `Multipart` then takes those parts. A route that streams the body another way can
only be checked by the header.
A view gets the hidden input as `{{ csrf_field }}`; a handler calls `csrf_field(req)`.

`#[csrf_exempt]` opens a route for another service, such as a webhook. An app without sessions can add
`Csrf.new(keys)`, the signed double-submit form.
