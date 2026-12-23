---
title: Configuration keys
description: Where settings come from, and every key Turnip reads.
---

Set a key in `turnip.toml`, override it in a variable, or set it in code.

```carrot
use turnip.{App, TestClient}

test "code wins" {
    let app = App.new().set("server.max_body_bytes", "4").post("/", |b: turnip.Text| { b.value.clone() })
    let _ = TestClient.new(app).post("/").text("too long").send().expect_status(413)
}
```

```toml
[server]
port = 9000
```

## Sources, later wins

1. Turnip's defaults, then `App.default_setting(key, value)`.
2. `turnip.toml`.
3. `turnip.<profile>.toml`.
4. `.env`.
5. `TURNIP_*` environment variables. `server.port` is `TURNIP_SERVER__PORT`.
6. Code: `App.set(key, value)`.

The files are read from the working directory, or from `App.config_dir`. The profile is `dev`, `test`, or `release`:
`App.profile`, else `TURNIP_PROFILE`, else `app.profile`, else the build decides: `dev` in a debug build (`carrot run`,
`build`, `test`), `release` otherwise (`--release`). A setting that does not parse is a build error. A missing one that is needed also stops the build, and the
message names the key, the profile, the files, and the variable it was looked for in.
`turnip config` shows what is in effect and masks secrets.

## Server and routing

| Key | Default | Meaning |
| --- | --- | --- |
| `app.profile` | by build: `dev` or `release` | the profile |
| `server.host` | `127.0.0.1` | the address to listen on |
| `server.port` | `8080` | the port |
| `server.max_body_bytes` | `1048576` | largest request body |
| `server.max_connections` | `10000` | open connections |
| `server.max_requests_per_connection` | `1000000` | requests on one connection; also caps the streams of one HTTP/2 connection |
| `server.header_timeout_ms` | `10000` | time to receive the headers; 0 is none |
| `server.body_timeout_ms` | `30000` | time to receive the body; 0 is none |
| `server.idle_timeout_ms` | `30000` | idle connection; 0 is none |
| `server.write_timeout_ms` | `10000` | time to write the answer; 0 is none |
| `server.drain_timeout_ms` | `30000` | how long shutdown waits |
| `server.tls.cert`, `server.tls.key` | none | PEM files; set both |
| `server.http2` | `true` with TLS, `false` without | HTTP/2; without TLS only for a client that already knows (`h2c`) |
| `server.task_stack_bytes` | `2097152` | stack of a task that runs a request |
| `server.trusted_proxies` | none | CIDR blocks whose forwarding headers are believed |
| `server.forwarded_headers` | `x-forwarded` | which headers: `x-forwarded` or `forwarded` |
| `server.trust_forwarded_proto` | `true` | believe the forwarded scheme |
| `server.trust_forwarded_host` | `false` | believe the forwarded host |
| `forms.max_pairs` | `1000` | pairs in a form (else 413) or a query string (else 400) |
| `json.ignore_unknown_fields` | `false` | accept unknown JSON fields |
| `router.trailing_slash` | `strict` | `strict`, `redirect`, or `ignore` |
| `health.enabled` | `true` | `/health/live` and `/health/ready` |

## Uploads and paging

| Key | Default | Meaning |
| --- | --- | --- |
| `multipart.max_part_bytes` | `33554432` | largest part |
| `multipart.max_memory_bytes` | `1048576` | above this a part goes to a file |
| `multipart.max_parts` | `128` | parts in one upload |
| `paging.default_per_page` | `20` | page size |
| `paging.max_per_page` | `100` | largest page size |

## Database, cache, background, mail

| Key | Default | Meaning |
| --- | --- | --- |
| `database.url` | required with `database` | where the database is |
| `database.max_size` | `10` | pool size |
| `cache.max_entries` | `10000` | memory cache entries |
| `cache.max_bytes` | `67108864` | memory cache bytes |
| `scheduler.enabled` | `true` | run `#[scheduled]` methods |
| `jobs.in_app` | `true` | run job workers in the server |
| `mail.transport` | `memory` in test, `log` in dev, required in release | `smtp`, `log`, or `memory` |
| `mail.from` | `no-reply@localhost`; required in release | sender |
| `mail.host` | required for `smtp` | SMTP server |
| `mail.port` | `465`, or `587` with `starttls` | SMTP port |
| `mail.tls` | `tls` | `tls`, `starttls`, or `loopback` |
| `mail.username`, `mail.password` | none | sign-in |

Your own keys work the same way, through `#[value("key")]` and `Settings`
([state](/turnip/docs/state/)).
