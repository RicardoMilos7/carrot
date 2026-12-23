---
title: Turnip web framework
description: Controllers, validation, Problem Details, OpenAPI, sessions, sign-in, and background work with the turnip package.
---

The official `turnip` package is a web framework built on [`http`](/packages/networking/). Load it with `use turnip`;
there is nothing to add to `carrot.toml`. It needs OpenSSL 3 to link.

```carrot
use turnip.{App, TestClient}

fn app(): App {
    App.new().get("/", || { "Hello, World!".to_string() })
}

fn main(): Result<()> {
    app().run()
}

test "it answers" {
    TestClient.new(app()).get("/").send().expect_text("Hello, World!")
}
```

Turnip has its own [overview](/turnip/) and [documentation](/turnip/docs/). The exact signatures are in the
[API reference](/api/).

## When to use it

Use `turnip` when an application needs routing with typed parameters, validation, errors in one format, sessions or
sign-in, or an OpenAPI document. Use [`http`](/packages/networking/) alone when you want a plain handler and nothing
else.

Turnip is experimental, like Carrot, and is not for production. Read its
[limitations](/turnip/docs/limitations/).
