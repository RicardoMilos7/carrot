---
title: Extractors
description: How a handler parameter gets its value from the path, query, headers, cookies, and body.
---

A handler says what it needs in its parameters. Turnip fills them before the handler runs, and rejects a request that
cannot fill them.

```carrot
use turnip.{App, Controller, Query, TestClient, get, header, routes}

struct Filter : Deserialize {
    tag: Option<String>,
    limit: Option<u32>,
}

#[routes("/items")]
struct Items : Controller {}

Items {
    #[get("/:id")]
    fn show(&self, id: u64, #[header("x-tenant")] tenant: String): String {
        format("{} of {}", id, tenant)
    }

    #[get("/")]
    fn list(&self, filter: Query<Filter>): String {
        format("limit {}", filter.value.limit orelse 10)
    }
}

fn app(): App {
    App.new().controller<Items>()
}

test "parameters are filled or refused" {
    let client = TestClient.new(app())
    client.get("/items/3").header("x-tenant", "acme").send().expect_text("3 of acme")
    client.get("/items/x").header("x-tenant", "acme").send().expect_status(404)
    client.get("/items/3").send().expect_status(400)
    client.get("/items?limit=5").send().expect_text("limit 5")
    client.get("/items?limit=five").send().expect_status(400)
}
```

## How a parameter is read

The annotation decides. Without one, the name and type do.

1. A name in the route's path is a path parameter. Its type implements `FromParam`: integers, floats, `bool`,
   `char`, `String`, `uuid.Uuid`, your own type, or `str` (a view into the request). A value that does not parse is 404.
2. A type that implements `FromRequest` extracts itself.
3. A `Shared<T>` comes from the [container](/turnip/docs/state/).
4. Any other `FromParam` type is a query parameter. A missing one is 400 unless it is an `Option`.

`#[path("x")]`, `#[query("x")]`, `#[header("x-y")]`, and `#[cookie("x")]` choose the source or the name.

## Extractors

| Type | What it reads |
| --- | --- |
| `Json<T>` | a JSON body, validated; a wrong `Content-Type` is 415, bad JSON is 400 with line and column |
| `Form<T>` | an `application/x-www-form-urlencoded` body, validated |
| `Query<T>` | the query string as a struct, validated |
| `Path<T>` | all path parameters as a struct |
| `Multipart` | a `multipart/form-data` upload ([forms](/turnip/docs/forms/)) |
| `Bytes`, `Text` | the whole body |
| `http.Headers` | every header |
| `Cookies` | the request's cookies |
| `State<T>` | a shared service |
| `&Request` | the request itself |
| `Session`, `Flash`, `Auth<U>` | [sessions](/turnip/docs/sessions/) and [sign-in](/turnip/docs/auth/) |
| `Tx` | the request's [database transaction](/turnip/docs/data/) |
| `PageQuery`, `CursorQuery` | paging |
| `LastEventId`, `WebSocketUpgrade` | [real time](/turnip/docs/realtime/) |
| `ClientInfo`, `CspNonce`, `Deadline` | the client's address, the CSP nonce, the time limit |

A handler takes at most one parameter that consumes the body.

`Option<E>` is `None` only when the value is absent. A value that is there and wrong is still an error.
`Result<E, turnip.Error>` lets the handler take the rejection and decide.

## Unknown fields and limits

A query string and a form often carry more than a handler reads. `Query<T>` and `Form<T>` leave out a name that `T`
has no field or `#[alias]` for. Put `#[deny_unknown_fields]` on `T` to refuse it instead.

A JSON body refuses an unknown member with 400. The setting `json.ignore_unknown_fields = true` leaves unknown members
of structs out, at any depth. `#[deny_unknown_fields]` still refuses them.

| Limit | Answer |
| --- | --- |
| more than `forms.max_pairs` (1000) pairs in a form | 413 |
| more than `forms.max_pairs` pairs in a query string | 400 |
| JSON nested deeper than 64 arrays and objects | 400 |
| JSON so deep that reading it would take over half the request's stack | 400 |

A request runs on a stack of `server.task_stack_bytes` (2 MiB). The JSON limits also hold for WebSocket `recv_json`.
A debug build uses much more stack than a release build, so it can refuse a body that a release build accepts.

## Your own parameter type

Implement `FromParam` for a type read from text, such as an identifier.

```carrot
use turnip.{App, FromParam}

struct Sku {
    code: String,
}

Sku : FromParam {
    fn from_param(text: str): Result<Sku, String> {
        if text.starts_with("SKU-") {
            Result.Ok(Sku { code: text.to_string() })
        } else {
            Result.Err("expected SKU-...".to_string())
        }
    }
}

fn main(): Result<()> {
    App.new().get("/stock/:sku", |sku: Sku| { sku.code.clone() }).run()
}
```

For anything that needs the whole request, implement `FromRequest`:
`fn from_request(req: &Request, name: str): Result<Self, Error>`. It can also override `describe_param` (for OpenAPI),
`requires` (container needs), and `policy` (how the body is taken). Mark a body consumer with `BodyExtractor`.
