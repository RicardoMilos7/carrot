---
title: Install and write a first app
description: Start a Turnip project, add a route, test it, and run it.
---

A whole application is a builder, some routes, and `run`. The test below sends a request without opening a socket.

```carrot
use turnip.{App, TestClient}

fn hello(): String {
    "Hello, World!".to_string()
}

fn app(): App {
    App.new().get("/", hello)
}

fn main(): Result<()> {
    app().run()
}

test "the front page answers" {
    let client = TestClient.new(app())
    client.get("/").send().expect_status(200).expect_text("Hello, World!")
}
```

`run` listens on `127.0.0.1:8080` and serves until Ctrl+C, SIGINT, or SIGTERM. Then it finishes the requests in
progress and returns.

## What you need

- A [Carrot toolchain](/getting-started/installation/). `turnip` is an official package: it ships with the compiler.
- OpenSSL 3, because `server.tls` uses the `tls` package and the program links against it.

Carrot and Turnip are experimental. Do not use them in production.

## Use the package

Import it. There is nothing to add to `carrot.toml`.

```carrot fragment
use turnip.{App, Controller, Json, get}
```

## Start with the CLI

The `turnip` command creates a project, rebuilds it while you edit, and asks the built program what it serves.
It is the `turnip_cli` package in the Carrot checkout. From the root of a checkout that matches your compiler:

```sh
export CARROT_PACKAGES="$PWD/packages"
carrot install --path packages/turnip-cli --offline --root "$PWD/.turnip-cli" --no-modify-path
export PATH="$PWD/.turnip-cli/bin:$PATH"
turnip --help
```

Then:

```sh
turnip new shop          # templates: api (the default), web, minimal
cd shop
turnip dev               # build, run, restart on every change
carrot test .            # run the tests
```

`turnip dev` keeps the last good build serving when a new build fails.
[Project layout and CLI](/turnip/docs/project/) describes what `new` writes.

## Without the CLI

A Turnip app is an ordinary Carrot package. `carrot run .` starts it and `carrot test .` tests it. Put the first
example in `src/main.ct` and both work.

## Next

Read [routing](/turnip/docs/routing/) to group routes in a controller, then [extractors](/turnip/docs/extractors/)
to see how a handler receives its input.
