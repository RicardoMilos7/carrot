---
title: Responses and errors
description: Return types, Problem Details, your own error types, and the last word on errors.
---

A handler returns a value. `Result` carries the failure, and `?` converts the errors of `std` and the official
packages into `turnip.Error`.

```carrot
use turnip.{App, Error, Json, Status, TestClient}

struct Item : Serialize {
    id: u64,
}

fn find(id: u64): Result<Json<Item>, Error> {
    if id != 1 {
        return Result.Err(Error.not_found("there is no such item"))
    }
    Result.Ok(Json(Item { id }))
}

fn app(): App {
    App.new().get("/items/:id", find)
}

test "a missing item is a problem document" {
    let answer = TestClient.new(app()).get("/items/2").send()
    let _ = answer
        .expect_status(404)
        .expect_header("Content-Type", "application/problem+json")
        .expect_contains("there is no such item")
}
```

## What a handler may return

| Return | Answer |
| --- | --- |
| `()` | 204 |
| `String`, `str` | 200 `text/plain` |
| `Json<T>` | 200 JSON |
| `Html(..)` | an HTML page |
| `Status` | that status |
| `(Status, T)` | `T` with that status |
| `Option<T>` | `T`, or 404 |
| `Result<T, E>` | `T`, or the error |
| `Redirect` | `to` (303), `temporary` (307), `permanent` (308), `back(req)` |
| `Bytes`, `Stream`, `Response` | what you build |
| `Negotiated<T>` | JSON when `Accept` allows it, else 406. The most specific matching media range wins: `application/json;q=0, */*` refuses JSON. Both results vary on `Accept` |
| `Reply<Json<T>>` | JSON with its own status or headers |
| `ViewResponse`, `Download`, `Sse` | [pages](/turnip/docs/views/) and [streams](/turnip/docs/realtime/) |
| `Page<T>`, `CursorPage<T>` | [a page of results](/turnip/docs/data/) |

To add a format, implement `IntoResponse` (`to_response`, and `describe_response` for OpenAPI) for your type.

## Errors are Problem Details

`turnip.Error` has a status, a stable `code`, a title, a detail, field errors, and a private cause. It is rendered as
[RFC 9457](https://www.rfc-editor.org/rfc/rfc9457) `application/problem+json`, or as an HTML page when the client
prefers HTML.

```json
{"type":"about:blank","title":"Validation failed","status":422,"code":"validation_failed","errors":[{"pointer":"/title","code":"length","message":"must have between 1 and 80 characters"}]}
```

The constructors are `bad_request`, `unauthorized`, `forbidden`, `not_found`, `conflict`, `unprocessable(fields)`,
`internal(cause)`, and `new(status, code, title)`. Add `with_detail` or `with_header`.

The cause of a 5xx is logged with the request ID. Clients see it only in the `dev` profile.

## Your own error types

Implement `IntoError` to use your type as the `E` of a `Result`.

```carrot
use turnip.{App, Error, IntoError, Status}

enum ShopError {
    SoldOut,
}

ShopError : IntoError {
    fn into_error(self): Error {
        Error.new(Status.CONFLICT, "sold_out", "Sold out")
    }
}

fn buy(): Result<String, ShopError> {
    Result.Err(ShopError.SoldOut)
}

fn main(): Result<()> {
    App.new().post("/buy", buy).run()
}
```

## A status or a header on a JSON answer

`Json(value).status(status)` and `.header(name, value)` change the answer and keep the schema in OpenAPI.

```carrot
use turnip.{App, Json, Reply, Status, TestClient}

struct Item : Serialize {
    id: u64,
}

fn create(): Reply<Json<Item>> {
    Json(Item { id: 1 }).status(Status.CREATED).header("Location", "/items/1")
}

test "created, with its address" {
    let client = TestClient.new(App.new().post("/items", create))
    let _ = client.post("/items").send().expect_status(201).expect_header("Location", "/items/1")
}
```

## The last word on errors

`App.on_error(hook)` replaces how errors are rendered. The hook returns a `Response`, or an `Option<Response>` where
`Option.None` keeps the usual answer. `App.login_redirect(path)` turns a 401 into a 303 to `path` when the request
prefers HTML. Other clients still get the 401, and `on_error` comes first when it answers.

```carrot
use turnip.{App, Error, Request, Response, Status, TestClient}

fn teapot(_req: &Request, failed: &Error): Option<Response> {
    if failed.status == Status.NOT_FOUND {
        Option.Some(Response.text("nothing here"))
    } else {
        Option.None
    }
}

test "the hook answers some errors, and a browser is sent to sign in" {
    let app = App
        .new()
        .on_error(teapot)
        .login_redirect("/login")
        .get("/me", || { Error.unauthorized("") })
    let client = TestClient.new(app)
    let _ = client.get("/x").send().expect_text("nothing here")
    let _ = client.get("/me").header("Accept", "text/html").send().expect_header("Location", "/login")
    let _ = client.get("/me").send().expect_status(401)
}
```

`App.fallback(answer)` answers requests that no route matches.

## Panics

A handler that panics ends the process. A panic in any task stops a Carrot program, and Turnip cannot contain it.
Return an `Error` for every failure that a request can cause, and run the server under a supervisor that starts it
again. See [deployment](/turnip/docs/deployment/).
