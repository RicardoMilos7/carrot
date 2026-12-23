# todo_api

A JSON CRUD API over SQLite.

- Migrations (`migrate`), a repository built from the container (`TodoRepo : Service`), and a controller.
- Validation by annotation: a bad body is 422 Problem Details with a JSON pointer per field.
- Paging (`PageQuery`, `Page<T>`) with `Link` headers, and sorting from a fixed list of words.
- Optimistic concurrency: `GET` sends an `ETag` (`ETag` layer), `PUT` needs `If-Match` (428 without, 412 when stale).
- OpenAPI 3.1 at `/openapi.json` and a page at `/docs`.

## Run

`turnip.toml` names the database file, so run from this folder (`TURNIP_DATABASE__URL` overrides it):

```sh
cd packages/turnip/examples/todo_api
carrot run .
carrot test .
```

SQLite is the system library (`libsqlite3-dev` on Linux; Windows and macOS have it).

```sh
curl -i -H 'Content-Type: application/json' -d '{"title":"write docs"}' http://127.0.0.1:8080/api/todos
curl 'http://127.0.0.1:8080/api/todos?sort=title&page=1&per_page=10'
curl -i http://127.0.0.1:8080/api/todos/1                       # note the ETag
curl -i -X PUT -H 'Content-Type: application/json' -H 'If-Match: "PASTE-THE-ETAG"' \
     -d '{"title":"write more docs","done":true}' http://127.0.0.1:8080/api/todos/1
curl -i -X DELETE http://127.0.0.1:8080/api/todos/1
curl -i -H 'Content-Type: application/json' -d '{"title":"  "}' http://127.0.0.1:8080/api/todos   # 422
```
