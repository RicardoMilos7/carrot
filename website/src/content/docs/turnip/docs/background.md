---
title: Jobs, scheduling, events, cache, and mail
description: Work outside a request, on a schedule or from an event, and the services around it.
---

A job is a serializable type that implements `Job`. Register it, then push it to the queue.

```carrot
use turnip.{App, Error, Job, JobContext, Queue, State, TestClient}

struct Welcome : Serialize, Deserialize {
    user: u64,
}

Welcome : Job {
    fn run(&self, ctx: &JobContext): Result<(), Error> {
        ctx.check()
    }
}

fn signup(queue: State<Queue>): Result<String, Error> {
    let _ = queue.get().push(&Welcome { user: 1 })?
    Result.Ok("ok".to_string())
}

fn app(): App {
    App.new().job<Welcome>().post("/signup", signup)
}

test "the job runs" {
    let client = TestClient.new(app())
    client.post("/signup").send().expect_text("ok")
    assert_eq(client.work_jobs(), 1)?
}
```

## Jobs

`Queue` has `push`, `push_later`, named queues with `concurrency`, and retries with exponential backoff and jitter.
`Job.options()` sets the queue, attempts, timeout, and backoff; `unique_key` stops duplicates. Failed jobs are kept
and can be retried or forgotten.

Delivery is **at least once**. A job whose lease runs out, or whose worker dies, runs again, so `run` must be
idempotent. A push is not part of a request's `Tx`.

The default store is memory. `app.sql_jobs()` uses the database, and `RedisJobStore.new(config, prefix)` with
`Queue.new(store, clock)` uses Redis (one node). Workers run in the app unless `jobs.in_app = false`.
`App.run_worker()` runs them in a process of their own.

## Scheduled tasks and events

```carrot
use turnip.{Error, Service, on_event, scheduled}

struct SignedUp : Serialize, Deserialize {
    user: u64,
}

struct Accounts : Service {}

Accounts {
    #[scheduled(cron: "0 3 * * *")]
    fn prune(&self) {}

    #[on_event(queued: true)]
    fn greet(&self, event: &SignedUp): Result<(), Error> {
        Result.Ok(())
    }
}
```

Register the service with `app.service<Accounts>()`. `#[scheduled]` takes exactly one of `cron` (five fields, or six
with seconds first; checked while compiling) and `every_seconds`, plus `zone` (IANA, `UTC` by default),
`jitter_seconds`, and `overlap`. A run that is still going when the next is due makes that one be skipped, unless
`overlap: true`. An error is logged and counted, never fatal.

`Events.emit(value)` calls every `#[on_event]` listener of that type and returns the first error. With
`queued: true` the event goes through the queue instead. Tests move the clock and call `client.run_scheduled()`.

A period (`every_seconds`) is measured in monotonic time, so changing the system clock does not move it. A cron
expression follows the wall clock of its zone, including the change to and from summer time:

| Cron expression | Time skipped by the change | Time repeated by the change |
| --- | --- | --- |
| names its hours (`30 2 * * *`) | runs once, right after the gap | runs once, the first time |
| runs through the hours (`*` or `*/n`) | nothing is added | both passes run |

## Cache

```carrot
use turnip.{Cache, Clock}

fn main(): Result<()> {
    let cache = Cache.memory(100, 65536, Clock.system())
    let price = cache.remember<u32>("price", Duration.from_secs(60), || { Result.Ok(5) })?
    assert_eq(price, 5)
    Result.Ok(())
}
```

An app has a `Shared<Cache>` over memory, bounded by `cache.max_entries` and `cache.max_bytes`. `remember` runs one
loader per key in a process. `remember_stale` answers the old value while one task reloads. Invalidate by
`invalidate_tag` or `invalidate_prefix`. For a cache shared between processes, use
`Cache.new(RedisCache.new(config, prefix), clock)`. A failing store reads as a miss.

## Mail

`app.mail()` provides `Shared<Mailer>` from the `mail.*` [keys](/turnip/docs/configuration/): `smtp`, `log`, or
`memory`. In the `test` profile it keeps what is sent; in `dev` it writes mail to standard error.

```carrot
use turnip.{Email, Mailer}

struct Who : Serialize {
    name: String,
}

fn main(): Result<()> {
    let mailer = Mailer.memory("shop@example.test")
    mailer.add_template("hello", "<p>Hello {{{{ name }}}}</p>").unwrap()
    mailer.send_template<Who>(Email.new("ada@example.test", "Welcome"), "hello", &Who { name: "Ada".to_string() })?
    mailer.expect_sent(|mail| mail.html.as_str() == "<p>Hello Ada</p>")
    Result.Ok(())
}
```

`send` delivers now. `send_later` queues it for a worker, with retries.
