---
title: State and dependency injection
description: Share values between handlers, build services from the container, and bind configuration.
---

The container holds one value per type. Controllers and services take it as `Shared<T>`. Everything is built once,
when the app is built.

```carrot
use std.sync.Mutex

use turnip.{App, Controller, Service, TestClient, post, routes}

struct Counter {
    hits: Mutex<u64>,
}

struct Visits : Service {
    counter: Shared<Counter>,
}

Visits {
    fn add(&self): u64 {
        self.counter.get().hits.lock(|n|: u64 {
            *n += 1
            *n
        })
    }
}

#[routes("/visits")]
struct Api : Controller {
    visits: Shared<Visits>,
}

Api {
    #[post("/")]
    fn record(&self): String {
        format("{}", self.visits.get().add())
    }
}

fn app(): App {
    App.new().provide(Counter { hits: Mutex.new(0) }).service<Visits>().controller<Api>()
}

test "the counter is shared" {
    let client = TestClient.new(app())
    client.post("/visits").send().expect_text("1")
    client.post("/visits").send().expect_text("2")
}
```

A value shared between requests must be `Send` and `Sync`. Use `Mutex`, `RwLock`, or an atomic to change it.

## Registering

| Call | Registers |
| --- | --- |
| `app.provide(value)` | a value; `provide<any I>(value)` registers it as an interface |
| `app.service<T>()` | a `struct T : Service`, whose fields are resolved |
| `app.factory(make)` | what `make(&mut Resolver)` returns, built when first needed |
| `app.replace<T>(value)` | a fake in place of whatever provides `T`, for [tests](/turnip/docs/testing/) |

A function handler can take `State<T>` (and read it with `.get()`) or `Shared<T>`.

A dependency that nobody provides, or a cycle, is reported by `App.build`, which names the type and who asked for it.

## Configuration values and sections

`#[value("mail.from")]` fills one field of a service or controller from the configuration. A `Settings` struct binds
a whole section. A missing key stops the build. The message names the key, the profile, the files, and the variable.
`App.default_setting` gives a value in code that files and the environment override.

```carrot
use turnip.{App, Service, Settings, settings, value}

#[settings("shop")]
struct ShopSettings : Deserialize, Settings {
    name: String,
}

struct Greeter : Service {
    #[value("shop.motto")] motto: Option<String>,
    settings: Shared<ShopSettings>,
}

fn main(): Result<()> {
    App.new().set("shop.name", "Turnip Hill").service<Greeter>().run()
}
```

See [configuration](/turnip/docs/configuration/) for where values come from.

## Per-request values

A layer stores a value with `req.insert(value)`. A handler with `&Request` reads it with `req.get<T>()`, where `T` is
`Clone`. There is no global mutable state.
