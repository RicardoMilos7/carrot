---
title: Project layout and the turnip CLI
description: What turnip new writes, how to add code with turnip make, and every command of the CLI.
---

`turnip new shop --template minimal` writes a `main.ct` like this one. The function `app` builds the application;
`main` runs it and the tests use it.

```carrot
use turnip.{App, TestClient}

fn hello(): String {
    "Hello from shop!".to_string()
}

/// The application, built the same way by `main` and by the tests.
fn app(): App {
    App.new().get("/", hello)
}

fn main(): Result<()> {
    app().run()
}

test "the front page answers" {
    let client = TestClient.new(app())
    client.get("/").send().expect_text("Hello from shop!")
}
```

## Templates

| Template | What it writes |
| --- | --- |
| `api` (default) | a JSON API: a controller, a service with settings, an in-memory store, OpenAPI, and tests |
| `web` | HTML pages: templates, a form with CSRF and flash messages, a stylesheet, sessions, and tests |
| `minimal` | one route and one test |

A new project has this shape. The `api` template names its files after a todo list.

```text
shop/
  carrot.toml
  turnip.toml            settings
  turnip.test.toml       settings of the test profile
  .env.example           copy to .env, which git ignores
  README.md
  src/
    main.ct              fn app() and fn main()
    todo.ct              the types on the wire
    todo_controller.ct   HTTP: routes, status codes
    todo_service.ct      rules
    todo_store.ct        data
    app_tests.ct         requests through the whole app
```

Keep HTTP in controllers and rules in services. Turnip does not require these names.

## Commands

| Command | What it does |
| --- | --- |
| `turnip new <dir>` | start a project (`--template api\|web\|minimal`, `--force`) |
| `turnip dev` | build, run, and restart on every change (`--port`, `--release`, `-- <app arguments>`) |
| `turnip routes` | list every route (`--json`) |
| `turnip openapi` | print the OpenAPI document (`--out <file>`; `--check <file>` fails when the file is stale) |
| `turnip config` | show the settings in effect and where each comes from; secrets are masked |
| `turnip make <kind> <name>` | add a `controller`, `service`, `job`, `migration`, `layer`, or `test` |
| `turnip migrate` | run `up`, `down`, `status`, `reset`, `verify`, `schema`, or `new <name>` |
| `turnip build` | build an optimized executable (`--out <file>`, default `target/turnip/<name>`) |
| `turnip key` | print a new random key |
| `turnip doctor` | check that the project can be built and run |
| `turnip completions <shell>` | a completion script for `bash`, `zsh`, `fish`, or `powershell` |

`routes`, `openapi`, `config`, and `migrate` build your program and ask it, so they show what it really serves.
This works because `App.run` answers those questions instead of listening.

The CLI runs `carrot` from your `PATH`. Set `CARROT` to use another compiler.

`turnip migrate` needs the application to say how to reach the database:

```carrot fragment
app.provide(Migrations.new<sqlite.Database>(db.Dialect.Sqlite, connect))
```

See [database and paging](/turnip/docs/data/).
