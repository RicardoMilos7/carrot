---
title: Views and static files
description: Render templates with auto-escaping, share flash messages, and serve files safely.
---

`View(name, data)` renders a template from the `template` package with auto-escaping. Templates can be read from a
directory or built into the program.

```carrot
use turnip.{App, TestClient, View, ViewResponse, Views}

struct Page : Serialize {
    name: String,
}

fn hello(): ViewResponse {
    View("hello", Page { name: "<Ada>".to_string() })
}

fn app(): App {
    let pages = [("hello.html", "<h1>Hello {{{{ name }}}}</h1>")]
    App.new().views(Views.embedded(pages)).get("/", hello)
}

test "values are escaped" {
    TestClient.new(app()).get("/").send().expect_contains("Hello &lt;Ada&gt;")
}
```

The doubled braces are a Carrot string escape. In a `.html` file, or with `embed("views/hello.html")`, write
`{{ name }}`.

## Loading templates

- `Views.dir("views")`: files under the directory, read again when they change.
- `Views.embedded([(name, text), ..])`: part of the program. Add `.reload_from("src/views")` to follow changes in the
  `dev` profile.
- `share(name, value)`: a variable every page can read.
- `require([names])`: the app does not build when a named template is missing.

Every template is read and checked when the app is built. `ViewResponse` adds `with`, `code` (the status),
`fragment(block)`, and `partial(block)`, which answers only that block to htmx requests.

A page reads `flash`, `errors`, `old`, and `csrf_field` by itself when the app has sessions. See
[forms and uploads](/turnip/docs/forms/).

## Static files

```carrot
use turnip.{App, StaticFiles}

fn main(): Result<()> {
    App.new()
        .assets("/assets", StaticFiles.embedded().file("app.css", "body {{ margin: 0 }}"))
        .run()
}
```

`StaticFiles.dir(path)` serves a directory and `embedded()` serves files built into the program with `file` or
`bytes`. Both answer with a strong `ETag`, byte ranges, conditional requests, and `Last-Modified` from a directory.
A request for a file with a `.br`, `.zst`, or `.gz` sibling can get the compressed form.
Dotfiles are refused, and no path leaves the directory, links included.

In a template, `{{ asset("app.css") }}` (after `Views.assets("/assets", files)`) writes a URL with a version, which
may be cached for ever. `max_age` sets how long other files stay fresh.

For a single-page application, `app.spa(files.fallback_file("index.html"))` answers unknown paths without an
extension with that file.

## Downloads

`Download.file(path)` or `Download.bytes(name, content)` answers with a `Content-Disposition` that keeps the name safe.
The path is used as given. Serve a name that a client chose with `StaticFiles`, not `Download`.
