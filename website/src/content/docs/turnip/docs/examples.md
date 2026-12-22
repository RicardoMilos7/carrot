---
title: Example applications
description: Seven small applications in the Turnip package, and what each one shows.
---

The package has seven applications in
[`packages/turnip/examples`](https://github.com/RicardoMilos7/carrot/tree/main/packages/turnip/examples). Each has a
README with `curl` commands and tests of its own. Run one from its folder:

```sh
cd packages/turnip/examples/todo_api
carrot run .     # http://127.0.0.1:8080
carrot test .
```

| Application | What it shows | Read about |
| --- | --- | --- |
| [hello](https://github.com/RicardoMilos7/carrot/tree/main/packages/turnip/examples/hello) | a controller, a function route, and a shared service | [first app](/turnip/docs/), [state](/turnip/docs/state/) |
| [todo_api](https://github.com/RicardoMilos7/carrot/tree/main/packages/turnip/examples/todo_api) | a JSON CRUD API over SQLite: migrations, validation, paging, sorting, `ETag` with `If-Match`, OpenAPI | [database](/turnip/docs/data/), [OpenAPI](/turnip/docs/openapi/) |
| [blog](https://github.com/RicardoMilos7/carrot/tree/main/packages/turnip/examples/blog) | server-rendered pages: views, sign-up and sign-in, sessions, CSRF, flash messages, author-only edits | [views](/turnip/docs/views/), [authentication](/turnip/docs/auth/) |
| [chat](https://github.com/RicardoMilos7/carrot/tree/main/packages/turnip/examples/chat) | chat rooms over WebSocket, and a read-only view over server-sent events | [real time](/turnip/docs/realtime/) |
| [uploads](https://github.com/RicardoMilos7/carrot/tree/main/packages/turnip/examples/uploads) | multipart uploads with size and type limits, safe storage, downloads with `Range` | [forms and uploads](/turnip/docs/forms/) |
| [jobs_mail](https://github.com/RicardoMilos7/carrot/tree/main/packages/turnip/examples/jobs_mail) | a job that sends mail, an event listener, a scheduled task, a cache | [background work](/turnip/docs/background/) |
| [oauth_login](https://github.com/RicardoMilos7/carrot/tree/main/packages/turnip/examples/oauth_login) | sign-in by OpenID Connect against a mock provider, with no account or network | [authentication](/turnip/docs/auth/) |

`todo_api` and `blog` use the system SQLite library (`libsqlite3-dev` on Linux). `uploads` has no accounts, so put
authentication and a rate limit in front of it before anyone else can reach it.
