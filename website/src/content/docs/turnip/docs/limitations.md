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
- **A panic in a handler ends the process.** Run the server under a supervisor.
- **A timeout answers 503 but cannot stop the running handler.** What it already did stays done.
- **Cookie-only sessions cannot be revoked one by one.** Use a server store when logging out must end a stolen session.
- **A closure cannot return a view** (error E0171). Use a named function.
- **Types have no description in OpenAPI.** Reflection gives no doc comment of a type.
- **Jobs are delivered at least once**, so `run` must be idempotent.
- **`RedisJobStore` works with one Redis node.**
- **A background job push is not part of the request's transaction.**
- **The pagination cursor is encoded, not signed.**
