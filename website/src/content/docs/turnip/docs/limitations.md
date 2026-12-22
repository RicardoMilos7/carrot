---
title: Known limitations
description: What Turnip cannot do today.
---

Read this before you choose Turnip.

```carrot
use turnip.{App, Deadline, Error}

// A timeout cannot stop this handler; it has to look at the deadline itself.
fn slow(deadline: Deadline): Result<String, Error> {
    for _step in 0..10 {
        deadline.check()?
    }
    Result.Ok("done".to_string())
}

fn main(): Result<()> {
    App.new().get("/", slow).run()
}
```

- **Carrot is experimental.** So is its `crypto` package. Nothing here is for production.
- **A panic in a handler ends the process.** Use `turnip serve ./app` to restart it. All in-flight requests in that process are lost; no request is replayed.
- **A timeout answers 503 but cannot stop the running handler.** What it already did stays done ([#2017](https://github.com/RicardoMilos7/carrot/issues/2017)).
- **It listens on IPv4 only** ([#2018](https://github.com/RicardoMilos7/carrot/issues/2018)).
- **Cookie-only sessions cannot be revoked one by one.** Use a server store when logging out must end a stolen session.
- **A closure cannot return a view** (error E0171). Use a named function.
- **Types have no description in OpenAPI.** Reflection gives no doc comment of a type.
- **Jobs are delivered at least once**, so `run` must be idempotent.
- **`RedisJobStore` works with one Redis node.**
- **Pushing a job is not part of a database transaction.**
- **A debug build uses much more stack than a release build.** It may refuse nested JSON that a release build
  accepts.
- **Redis support is tested against scripted replies only,** not against a real server.
- **The PostgreSQL and MySQL paths are untested ([#2019](https://github.com/RicardoMilos7/carrot/issues/2019)).**
- **The pagination cursor is encoded, not signed.**
