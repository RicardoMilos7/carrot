---
title: Database, transactions, and paging
description: A pooled database, a transaction per request, migrations, pages, and files.
---

Turnip has no ORM. You write SQL with the `db` package. `App.database` provides a pool, and a handler that takes `Tx`
runs in one transaction.

```carrot
use db
use sqlite
use turnip.{App, Error, TestClient, Tx}

fn connect(url: str): Result<sqlite.Options, String> {
    Result.Ok(sqlite.Options.new(url))
}

fn add(tx: Tx): Result<String, Error> {
    let _ = tx.execute("INSERT INTO notes (body) VALUES (?)", [db.Value.from("milk")])?
    Result.Ok("saved".to_string())
}

fn app(): App {
    let notes = db.Migration.new(1, "notes", "CREATE TABLE notes (body TEXT)", "DROP TABLE notes")
    App.new()
        .set("database.url", ":memory:")
        .database<sqlite.Options>(db.Dialect.Sqlite, connect)
        .migrate([notes].to_list())
        .post("/notes", add)
}

test "a note is saved" {
    TestClient.new(app()).post("/notes").send().expect_text("saved")
}
```

## Database

`database<K>(dialect, connect)` reads `database.url` and `database.max_size` (10). It provides `Shared<Db>` and
`Shared<Pool<K>>`, and adds the readiness check `database`. `Db` has `execute`, `query`, `connect`, `ping`, and
`migrate`. Its SQL writes parameters as `?` for every dialect. The parameters are an array, a
`List`, or a slice of `db.Value`.

`App.migrate(migrations)` applies migrations when the app is built.

## Transactions

The request's first `Tx` begins the transaction and every `Tx` of the request shares it. It commits when the answer
has no failure and a status below 400, and rolls back otherwise. A failed commit answers with that error. `Tx` has
`execute`, `query`, `query_opt`, and `with` for the connection itself.

There is no `#[transactional]` annotation. A method could run SQL outside the transaction without noticing.

## Paging

```carrot
use turnip.{Page, PageQuery}

fn list(page: PageQuery): Page<u32> {
    let all: List<u32> = [1 as u32, 2 as u32, 3 as u32].to_list()
    page.of<u32>(all, 3)
}
```

`?page=2&per_page=50` gives `page.offset()` and `page.limit()` for your query. The answer is
`{"items":[..],"total":n,"page":p,"per_page":k,"pages":m}` with `Link` headers. `per_page` is clamped to
`paging.max_per_page`.

`CursorQuery` and `CursorPage<T>` page by cursor. Fetch `fetch_limit()` rows, then call `q.of(items, cursor_of)`.
A cursor is encoded, not signed: check what you read from it.

## Files

`LocalStorage.new(dir, base_url, keys)` implements `Storage`: `put`, `get`, `delete`, `size`, `url`, and
`temporary_url`. Keys are checked, no path leaves the directory, and writes are atomic. `put_stream` limits the size,
and `serve(req)` answers signed URLs as downloads, with
`Range` and conditional requests.
