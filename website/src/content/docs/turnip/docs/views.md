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

## Where a value cannot go

Some places cannot be escaped safely, so a `{{ }}` there is an error:

- an event handler attribute (`on*`, `hx-on*`, `x-on*`, `@*`), a tag name, an attribute name, or a comment;
- inside `<script>`: a JavaScript comment or regular expression, right after a `\` in a string, or after code the
  engine cannot follow.

In script code a value is written as a JSON literal, and inside a string or template literal it is escaped for that
string. To give a value to a handler, put it in a `data-` attribute and read it from a script file. The full rules are
in [`spec/template.md`](https://github.com/RicardoMilos7/carrot/blob/main/spec/template.md).

## Loading templates

- `Views.dir("views")`: files under the directory, read again when they change.
- `Views.embedded([(name, text), ..])`: part of the program. Add `.reload_from("src/views")` to follow changes in the
  `dev` profile.
- `share(name, value)`: a variable every page can read.
- `require([names])`: the app does not build when a named template is missing.

Every template is read and checked when the app is built. `ViewResponse` adds `with`, `code` (the status),
`fragment(block)`, and `partial(block)`, which answers only that block to a normal htmx request. A boosted request or a history restore gets the full page. Partial responses vary on `HX-Request`, `HX-Boosted`, and `HX-History-Restore-Request` so caches can distinguish these views.

A page reads `flash`, `errors`, `old`, and `csrf_field` by itself when the app has sessions. See
[forms and uploads](/turnip/docs/forms/). A member of `old` or `errors` that is not there reads as empty, so a form
nobody has sent needs no guard. `is defined` and `default` still see it as missing.

A page also has `url_for` for [named routes](/turnip/docs/routing/#named-routes).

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
`bytes`. Both support byte ranges and conditional requests. The ETag identifies a hash of the representation bytes, not its size or timestamp. Embedded content and disk snapshots up to 64 KiB have a strong ETag. Larger disk files stream from an open descriptor and use a weak ETag: an in-place writer could still change bytes during the transfer. Only a strong ETag can satisfy `If-Range`. Disk responses also include `Last-Modified`.
A request for a file with a `.br`, `.zst`, or `.gz` sibling can get the compressed form.
Dotfiles are refused, and no path leaves the directory, links included.

In a template, `{{ asset("app.css") }}` (after `Views.assets("/assets", files)`) writes a URL with a version, which
may be cached for ever. `max_age` sets how long other files stay fresh.

| Setting on `StaticFiles` | What it does |
| --- | --- |
| `hashed_names()` | also caches for ever a file whose name has a content hash, such as `app.3f9a1c2b.js`. Off unless you ask |
| `cache_bytes(bytes)` | memory for files of up to 64 KiB from a directory (32 MiB; 0 keeps none) |
| `revalidate_after(every)` | how long a kept file is served before the bytes are read again, even if size and timestamp are unchanged (1 second; zero rereads on every request) |

For a single-page application, `app.spa(files.fallback_file("index.html"))` answers unknown paths without an
extension with that file.

## Downloads

`Download.file(path)` or `Download.bytes(name, content)` answers with a `Content-Disposition` that keeps the name safe.
The path is used as given. Serve a name that a client chose with `StaticFiles`, not `Download`.

The `Content-Type` follows the name. `content_type(kind)` replaces it: for a file a client uploaded, give the type you
checked when you took it.
