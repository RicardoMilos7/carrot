---
title: Routing
description: Controllers with route annotations, function routes, path patterns, groups, and named routes.
---

A controller is a struct whose annotated methods are routes. A function or closure registered on the app is a route
too. Both use the same extractors, responses, and layers.

```carrot
use turnip.{App, Controller, Json, TestClient, get, post, routes, status}

struct Note : Serialize, Deserialize, Clone {
    text: String,
}

#[routes("/notes")]
struct Notes : Controller {}

Notes {
    #[get("/:id")]
    fn show(&self, id: u64): Json<Note> {
        Json(Note { text: format("note {}", id) })
    }

    #[post("/"), status(201)]
    fn create(&self, body: Json<Note>): Json<Note> {
        Json(body.value.clone())
    }
}

fn app(): App {
    App.new().controller<Notes>().get("/ping", || { "pong".to_string() })
}

fn main(): Result<()> {
    app().run()
}

test "both kinds of route answer" {
    let client = TestClient.new(app())
    client.get("/notes/7").send().expect_text("{{\"text\":\"note 7\"}}")
    client.get("/ping").send().expect_text("pong")
}
```

## Controller rules

`#[routes("/notes")]` sets the prefix. The method annotations are `get`, `post`, `put`, `patch`, `delete`, `head`,
`options`, and `route(method: "REPORT", path: "/")`. `#[status(201)]` sets the status of a successful answer.

A route method takes `&self`, is not `priv`, is not generic, and has exactly one route annotation. Breaking a rule is
a compile-time error that names the method and its path. The controller's fields come from the
[container](/turnip/docs/state/).

## Function routes

`app.get`, `post`, `put`, `patch`, `delete`, and `route(method, path, handler)` take a function or a closure.
Calls chain, because every call returns the app.

A closure parameter has no name Turnip can match to the path, so parameters that parse from text take the path's
parameters in order. A further one is refused when the app is built, unless it is an `Option`. Read a query with
[`Query<T>`](/turnip/docs/extractors/).

A closure cannot return a view. Write `|| { "hi".to_string() }`.

## Path patterns

| Pattern | Matches | Example |
| --- | --- | --- |
| `/users` | that path | `/users` |
| `/users/:id` | one segment | `/users/42` |
| `/files/*rest` | the rest of the path | `/files/a/b.txt` |

Paths use `:name` and not `{name}`, because `{` starts an interpolation in a Carrot string.

A static segment beats a parameter, and a parameter beats a wildcard, whatever the order you register them in.
`HEAD` falls back to `GET`. `OPTIONS` is answered with `Allow`. A known path with another method is 405 with
`Allow`. A parameter is percent-decoded, except `%2F`, which stays encoded so it never splits a segment.

## Groups, mounts, and hosts

```carrot
use turnip.{App, Router}

fn main(): Result<()> {
    let mut admin = Router.new()
    admin.get("/", || { "admin".to_string() })

    App.new()
        .group("/api", |g: &mut Router| { g.get("/status", || { "ok".to_string() }) })
        .mount("/admin", admin)
        .run()
}
```

`group(prefix, build)` shares a prefix and layers. `mount(prefix, router)` puts a ready router under a prefix.
`host(name, router)` answers only for that host; `*.example.com` works.

## Named routes

`app.name("user")` names the route just registered. `req.url_for("user", [("id", "7")])` builds its path, percent
encoded. It returns `None` when the name is unknown or a parameter is missing. Two routes with one name are refused
when the app is built.

## Trailing slashes

The key `router.trailing_slash` is `strict` (the default), `redirect`, or `ignore`.

## What is checked when

| While compiling | When the app is built |
| --- | --- |
| a path that does not parse, or a `:name` with no parameter | two routes with the same method and shape |
| a parameter that is not an extractor, or a return type that is not a response | a dependency nobody provides, or a cycle |
| two parameters that consume the body | configuration that does not parse |

Every build-time problem is reported at once. Nothing in this table can become a 500 while serving.
