---
title: Forms and uploads
description: Validate a form, send the user back with errors, and receive files.
---

A handler can take `Result<Form<T>, Error>` to handle a rejected form itself.

```carrot
use turnip.{App, Error, Form, TestClient, Validate, length, not_blank}

struct NewNote : Deserialize, Validate {
    #[not_blank, length(max: 200)] text: String,
}

fn add(form: Result<Form<NewNote>, Error>): String {
    match form {
        Result.Ok(found) => format("added {}", found.value.text),
        Result.Err(rejected) => format("refused: {}", rejected.status.code),
    }
}

fn app(): App {
    App.new().post("/notes", add)
}

test "a form is checked" {
    let client = TestClient.new(app())
    client.post("/notes").form([("text", "milk")]).send().expect_text("added milk")
    client.post("/notes").form([("text", "  ")]).send().expect_text("refused: 422")
}
```

## Post, redirect, get

With [sessions](/turnip/docs/sessions/), `Flash` carries messages to the next request. `flash.success("Saved")` adds a
message. `flash.back_with(req, &rejected)` keeps the field errors and what was typed, and redirects to the page the
form came from.

```carrot
use turnip.{Error, Flash, Form, Redirect, Request, Validate, not_blank}

struct NewNote : Deserialize, Validate {
    #[not_blank] text: String,
}

fn create(form: Result<Form<NewNote>, Error>, flash: Flash, req: &Request): Redirect {
    match form {
        Result.Ok(found) => {
            flash.success("Saved")
            Redirect.to("/")
        }
        Result.Err(rejected) => flash.back_with(req, &rejected),
    }
}
```

The page then reads `errors.text` and `old.text`. Fields whose names suggest a secret (`password`, `secret`, `token`,
`_csrf`) are never kept.

## Uploads

`Multipart` reads a `multipart/form-data` body. MIME parameter names such as `boundary`, `name`, and `filename` are case-insensitive; values can be tokens or quoted strings (including quoted semicolons). A route that takes it streams the body, and large parts go to
temporary files.

```carrot
use turnip.{App, Error, Multipart, TestClient}

fn upload(form: Multipart): Result<String, Error> {
    let Option.Some(doc) = form.part("doc") else {
        return Result.Err(Error.bad_request("send a `doc` file"))
    }
    Result.Ok(format("{} bytes", doc.byte_size()))
}

fn app(): App {
    App.new().post("/upload", upload)
}

test "a file arrives" {
    let client = TestClient.new(app())
    client.post("/upload").multipart([("title", "x")], [("doc", "a.txt", "hello")]).send().expect_text("5 bytes")
}
```

A part has `name`, `file_name`, and `content_type`, which the client chose: do not trust them. Read it with `bytes()`
or `text()`, or write it with `save(path)`. The limits are the `multipart.*`
[configuration keys](/turnip/docs/configuration/).

With sessions, a form that uploads a file needs `{{ csrf_field }}` too. Turnip finds `_csrf` in a multipart body
([CSRF](/turnip/docs/sessions/#csrf)).

To keep uploads, use `LocalStorage`, which checks keys, writes atomically, and makes signed URLs.
See [database and paging](/turnip/docs/data/).
