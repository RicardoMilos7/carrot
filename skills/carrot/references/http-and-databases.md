# HTTP and Databases

For a web application with routing, validation, sessions, and tests, use
[Turnip](./web-turnip.md). This page covers the packages below it. None of them
goes in `carrot.toml`.

## HTTP Client

`Client` follows redirects, pools connections, and verifies `https` against the
system's authorities. Put time limits on it: `connect_timeout`, `read_timeout`,
and `total_timeout` are public fields (`total_timeout` is off by default).

```carrot fragment
use http
use json

struct Release : Deserialize {
    tag_name: String,
}

fn latest(url: str): Result<Release> {
    let mut client = http.Client.new()
    client.total_timeout = Option.Some(Duration.from_secs(20))
    let mut response = client.get(url).context("asking for the latest release")?
    if !response.is_success() {
        return Result.Err(AnyError.new("the server answered {response.status}"))
    }
    let body = response.text()?
    json.from_str<Release>(body)
}
```

- `client.post(url, body)` sends text. For headers or bytes, build a request:
  `http.Request.post(url)?`, then `header(name, value)` and `body_bytes(bytes)`,
  and `client.send(request)`.
- A status such as 404 is a `Response`, not an `Err`: check `is_success()`.
- Read a large body from `response.body` (a `Read`) instead of `text()`.
- Build URLs with the `url` package (`Url.parse`, `join`, `set_query`), never by
  joining user input into a string.
- `insecure_skip_verify()` is for tests only.

## Testing a Client

`httpmock` serves canned answers on a loopback port, so a test needs no network:

```carrot
use http.{Client, Method, ServerResponse}
use httpmock.{Mock, RequestMatch}

fn health(client: &Client, base: str): Result<bool> {
    let mut response = client.get("{base}/health")?
    Result.Ok(response.is_success() && response.text()? == "ready")
}

test "the service is healthy" {
    let mock = Mock.new()
    let _ = mock.expect(RequestMatch.new(Method.Get, "/health"), ServerResponse.ok("ready"))?
    let mut server = mock.start()?
    let mut client = Client.new()
    client.proxy_from_env = false
    assert(health(&client, server.url.as_str())?)?
    server.close()?
    mock.verify()?
}
```

## A Small HTTP Server

`http.Server` serves any `Handler`. Return `Result.Err` for a failure: a panic
in a handler ends the process.

```carrot
use http.{Client, Handler, HttpError, Router, Server, ServerRequest, ServerResponse}

struct Hello {}

Hello : Handler {
    fn handle(&self, req: ServerRequest): Result<ServerResponse, HttpError> {
        let name = req.param("name") orelse "world".to_string()
        Result.Ok(ServerResponse.ok("hello, {name}"))
    }
}

test "the server greets" {
    let mut router = Router.new()
    router.get("/hello/:name", Hello {})
    let server = Server.bind("127.0.0.1:0")?
    let address = server.local_addr()
    let shutdown = server.shutdown_handle()
    let running = task.spawn(|| { server.serve(router).is_ok() })
    let mut client = Client.new()
    client.proxy_from_env = false
    let mut response = client.get("http://{address}/hello/ada")?
    assert_eq(response.text()?.as_str(), "hello, ada")?
    client.close_idle()
    shutdown.shutdown()
    assert(running.join())?
}
```

## SQL Databases

`db` defines connections, values, rows, a pool, a query builder, and
migrations; `sqlite`, `postgres`, `mysql`, and `mssql` are drivers. `redis` and
`mongodb` have their own interfaces. SQLite links the system library.

```carrot
use db.{Column, Dialect, FromRow, Migration, Migrator, Table, Value, insert, select_for}
use sqlite

#[Table(name: "notes")]
struct Note : FromRow {
    id: i64,
    #[Column(name: "body")]
    text: String,
}

fn open(path: str): Result<sqlite.Database> {
    let mut conn = sqlite.open(path)?
    let migrations = [
        Migration.new(1, "notes", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)", "DROP TABLE notes"),
    ].to_list()
    let _ = Migrator.new(Dialect.Sqlite).up(&mut conn, migrations.as_slice())?
    Result.Ok(conn)
}

test "notes are stored and read back" {
    let mut conn = open(":memory:")?
    let _ = insert("notes").set("body", Value.from("milk")).run(&mut conn, Dialect.Sqlite)?
    let args = [Value.from("eggs")].to_list()
    let _ = conn.execute("INSERT INTO notes (body) VALUES (?)", args.as_slice())?
    let notes = select_for<Note>().order_asc("id").all<sqlite.Database, Note>(&mut conn, Dialect.Sqlite)?
    assert_eq(notes.len(), 2)?
    assert_eq(notes[0].text.as_str(), "milk")?
    assert_eq(notes[1].id, 2)?
}
```

- **Always bind values** (`?`, or `$1` in PostgreSQL). Never build SQL from
  input; choose identifiers such as a sort column from a fixed enum.
- Migrations are ordered by version and recorded in `schema_migrations` with a
  checksum: add a new one instead of editing one that has run.
- `db.check_sql(SCHEMA, "SELECT ...", Dialect.Sqlite)` in a `const` checks table
  and column names while compiling.
- `kv` is an embedded key-value store when SQL is more than you need.
