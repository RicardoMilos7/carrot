---
title: OpenAPI and the docs page
description: An OpenAPI 3.1 document and a docs page built from your routes.
---

One call serves the document at `/openapi.json` and a page at `/docs`.

```carrot
use turnip.{ApiInfo, App, TestClient}

fn app(): App {
    App.new().get("/ping", || { "pong".to_string() }).openapi(ApiInfo.new("Ping", "1.0"))
}

test "the document and the page are served" {
    let client = TestClient.new(app())
    client.get("/openapi.json").send().expect_contains("/ping")
    client.get("/docs").send().expect_status(200)
}
```

The document is written once, when the app is built. The page is self-contained: it loads no outside resources,
follows light and dark, has search, and can send requests.

## Where it comes from

- Paths: `:id` becomes `{id}`.
- Parameters and bodies: your handler's types, with validation rules as schema keywords.
- Pagination: `PageQuery` exposes optional `page` and `per_page`; `CursorQuery` exposes `after` and `per_page`. The document uses the actual configured size default and maximum.
- Responses: the return type, and Problem Details for errors. `Page<T>` and `CursorPage<T>` describe the serialized item type, pagination fields, and the navigation `Link` header.
- Schemas: reflection over your types, with serialization renames and enums as the serializer writes them.
- Summary and description: the method's doc comment.
- Security: `ApiInfo.secured_by(SecurityScheme.bearer("auth"))` and the access annotations.

## Adjusting it

```carrot
use turnip.{Controller, api_tag, get, returns, routes, summary}

#[routes("/users")]
struct Users : Controller {}

Users {
    #[get("/:id"), api_tag("people"), summary("One user"), returns(status: 404, description: "no such user"), returns(status: 410)]
    fn show(&self, id: u64): Option<String> {
        Option.None
    }
}
```

`#[summary]`, `#[api_tag]` (not `#[tag]`, which is the serialization annotation), `#[deprecated]`, `#[hidden]`, and
`#[returns(status:, description:)]`, written once for each further answer.

`ApiInfo` also has `describe`, `server(url)`, and `at(path, docs)`; an empty `docs` removes the page.

Schemas of types have no description, since reflection gives no doc comment of a type. Routes of one host only are
left out. For a hand-written serialization, implement `Describe`.

`turnip openapi --check openapi.json` fails when the committed file is stale.
