---
title: Deployment
description: Build an executable, set the release profile, and keep the process running.
---

Build once and copy the executable. A release build runs in the `release` profile by itself.

```sh
turnip build --out shop          # or: carrot build --release . -o shop
TURNIP_SERVER__HOST=0.0.0.0 ./shop
```

The app listens on `127.0.0.1` unless you set `server.host`. The target needs OpenSSL 3, which the program links
against. Templates and files you embed travel inside the executable; a `turnip.toml` you use must be copied too.

## Profile

A debug build uses `dev`. A build without debug assertions, such as `--release`, uses `release` unless
`TURNIP_PROFILE` or `app.profile` says otherwise. `release` hides error causes. It requires `mail.from` and `mail.transport` if the app calls `mail()`. Keep secrets in
environment variables such as `TURNIP_DATABASE__URL`.

## A supervisor

To serve a built executable with automatic restarts, run `turnip serve ./shop` (on Windows,
`turnip serve .\shop.exe`). No compiler, project manifest, or file watcher is needed. A panic ends the
child, including its other in-flight requests and in-memory state. The supervisor starts a fresh child;
it does not replay requests. A default handler panic includes the request ID in stderr. Repeated failures
back off from 100 ms to 5 seconds. An intentional zero exit or shutdown stops the supervisor.

You can instead supervise the executable with systemd:

```ini
[Service]
ExecStart=/opt/shop/shop
WorkingDirectory=/opt/shop
Environment=TURNIP_SERVER__HOST=127.0.0.1
Restart=always
KillSignal=SIGTERM
```

A container restart policy does the same job. `SIGTERM` drains the requests in progress before the process exits.

## Behind a proxy

Set `server.trusted_proxies` to the proxy's addresses (CIDR blocks), so the client's address and scheme are read from
its headers. Set `server.forwarded_headers = "forwarded"` if your proxy sends `Forwarded` and not `X-Forwarded-*`.

## Health

Point the load balancer at `/health/ready` and the restart check at `/health/live`.

### IPv6 listeners

Set `server.host` to `::1` for local IPv6 or `::` for all IPv6 interfaces. Keep the port in `server.port`. Connect with a bracketed URL such as `http://[::1]:8080/`. On every platform an IPv6 wildcard listener is **IPv6-only**; expose a separate IPv4 listener or a reverse proxy when both families are needed. Turnip reports the unbracketed client address in `ClientInfo.ip`.
