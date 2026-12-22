---
title: Deployment
description: Build an executable, set the release profile, and keep the process running.
---

Build once, copy the executable, and set the profile.

```sh
turnip build --out shop          # or: carrot build --release . -o shop
TURNIP_PROFILE=release TURNIP_SERVER__HOST=0.0.0.0 ./shop
```

The app listens on `127.0.0.1` unless you set `server.host`. The target needs OpenSSL 3, which the program links
against. Templates and files you embed travel inside the executable; a `turnip.toml` you use must be copied too.

## Profile

`release` hides error causes. It requires `mail.from` and `mail.transport` if the app calls `mail()`. Keep secrets in
environment variables such as `TURNIP_DATABASE__URL`.

## A supervisor

A panic in a handler ends the process, so something must start it again. With systemd:

```ini
[Service]
ExecStart=/opt/shop/shop
WorkingDirectory=/opt/shop
Environment=TURNIP_PROFILE=release
Restart=always
KillSignal=SIGTERM
```

A container restart policy does the same job. `SIGTERM` drains the requests in progress before the process exits.

## Behind a proxy

Set `server.trusted_proxies` to the proxy's addresses (CIDR blocks), so the client's address and scheme are read from
its headers.

## Health

Point the load balancer at `/health/ready` and the restart check at `/health/live`.
