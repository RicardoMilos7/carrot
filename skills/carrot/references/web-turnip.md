# Web Applications with Turnip

Turnip is Carrot's web framework: typed handlers, controllers, dependency
injection, validation, OpenAPI, sessions, sign-in, templates, WebSockets, jobs,
and a test client that needs no socket. Import it with `use turnip`; it is an
official package, so it never goes in `carrot.toml`.

Docs: [Turnip handbook](https://ricardomilos7.github.io/carrot/turnip/docs/)
(routing, extractors, responses, auth, data, deployment, limitations) and the
[API](https://ricardomilos7.github.io/carrot/api/). In a Carrot checkout, read
`packages/turnip/README.md`, `spec/turnip.md`, and the complete applications in
`packages/turnip/examples/` (`hello`, `todo_api`, `blog`, `chat`, `uploads`,
`jobs_mail`, `oauth_login`).

Turnip is experimental and makes no security claim. On Linux and macOS a
program that uses it links OpenSSL 3; Windows uses the system's TLS.

For a small server with no framework, or an HTTP client, see
[HTTP and Databases](./http-and-databases.md).

## The Shape of an App

Write one `fn app(): App`. `main` runs it, and every test builds a client from
it, so the tests exercise the routes, layers, and settings that ship.

```carrot
use turnip.{App, Controller, Error, Json, TestClient, get, post, routes, status}

struct User : Serialize, Deserialize, Clone {
    name: String,
}

#[routes("/users")]
struct Users : Controller {}

Users {
    /// Fetch one user.
    #[get("/:name")]
    fn show(&self, name: str): Result<Json<User>, Error> {
        if name != "ada" {
            return Result.Err(Error.not_found("no such user"))
        }
        Result.Ok(Json(User { name: name.to_string() }))
    }

    #[post("/"), status(201)]
    fn create(&self, body: Json<User>): Json<User> {
        Json(body.value.clone())
    }
}

fn app(): App {
    App.new().controller<Users>().get("/ping", || { "pong".to_string() })
}

fn main(): Result<()> {
    app().run()
}

test "users are found or refused" {
    let client = TestClient.new(app())
    let _ = client.get("/users/ada").send().expect_status(200).expect_contains("ada")
    let _ = client.get("/users/bob").send().expect_status(404)
    let _ = client.post("/users").json(&User { name: "eve".to_string() }).send().expect_status(201)
    let _ = client.get("/ping").send().expect_text("pong")
}
```

`run` listens on `127.0.0.1:8080` until Ctrl+C, SIGINT, or SIGTERM, then drains
the requests in progress. `carrot run .` starts the app; `carrot test .` tests it.

## Routing

- **Controllers:** `#[routes("/prefix")]` on a `struct X : Controller`, and one
  of `#[get]`, `#[post]`, `#[put]`, `#[patch]`, `#[delete]`, `#[head]`,
  `#[options]`, or `#[route(method:, path:)]` on each method. Import each
  annotation by name. A route method takes `&self`, is not `priv`, and is not
  generic.
- **Function routes:** `app.get(path, handler)` and its siblings take a function
  or a closure. A closure's parsed parameters take the path's parameters **in
  order**, and a closure cannot return a view: write
  `|| { "hi".to_string() }`, not `|| "hi"` (`E0171`).
- **Paths** use `/users/:id` for one segment and `/files/*rest` for the rest,
  never `{id}` (a brace starts an interpolation). Static beats a parameter,
  which beats a wildcard, whatever the registration order.
- **Groups:** `.group("/api", |g: &mut Router| { ... })`,
  `.mount("/admin", router)`, and `.host("*.example.com", router)`.
- **Names:** `Posts.show` is the route `posts.show`; build its path with
  `req.path_to("posts.show", [("id", "7")])?` or, in a template,
  `url_for("posts.show", "id", post.id)`.

Signature mistakes (an unknown extractor, two body parameters, a `:name` with no
parameter) are compile-time errors. Missing dependencies, duplicate routes, and
bad settings are all reported together when the app is built.

## Handler Parameters

| Parameter | Reads |
| --- | --- |
| a name in the path (`id: u64`, `slug: str`) | the path segment; one that does not parse is 404 |
| `Json<T>`, `Form<T>`, `Multipart`, `Bytes`, `Text` | the body (at most one per handler); the value is `body.value` |
| `Query<T>`, `Path<T>` | the query string or every path parameter as a struct |
| any other `FromParam` type (`page: Option<u32>`) | one query parameter; a missing one is 400 unless it is an `Option` |
| `#[header("x-tenant")] t: String`, `#[query]`, `#[cookie]`, `#[path]` | the named source |
| `State<T>` (read with `.get()`), `Shared<T>` | a service from the container |
| `Session`, `Flash`, `Auth<U>`, `Cookies`, `http.Headers`, `&Request` | what the name says |
| `Tx` | the request's database transaction |
| `PageQuery`, `Deadline`, `ClientInfo`, `WebSocketUpgrade` | paging, the time limit, the client, an upgrade |

`Option<E>` is `None` only when the value is **absent**; a present but wrong
value is still an error. `Result<E, turnip.Error>` hands the rejection to the
handler. For your own types implement `FromParam`
(`fn from_param(text: str): Result<Self, String>`) or `FromRequest`
(`fn from_request(req: &Request, name: str): Result<Self, Error>`).

JSON bodies refuse unknown members with 400 unless
`json.ignore_unknown_fields = true`; queries and forms ignore them unless the
struct has `#[deny_unknown_fields]`.

## Responses and Errors

Return `()` (204), `String`, `Json<T>`, `Html(..)`, `(Status, T)`, `Option<T>`
(`None` is 404), `Redirect.to(path)`, `View(name, data)`, `Page<T>`, or a
`Result<T, E>`. `Json(v).status(Status.CREATED).header("Location", url)` sets
both and keeps the OpenAPI schema.

`?` converts errors from `std` and the official packages into `turnip.Error`,
which renders as RFC 9457 `application/problem+json` (or a page for a browser).
Constructors: `bad_request`, `unauthorized`, `forbidden`, `not_found`,
`conflict`, `unprocessable`, `internal(cause)`, and
`new(status, code, title)`, plus `.with_detail(..)`. The cause of a 5xx is
logged and shown to clients only in the `dev` profile. Give a domain error an
`IntoError` impl:

```carrot
use turnip.{App, Error, IntoError, Status, TestClient}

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

test "a domain error has its own status" {
    let client = TestClient.new(App.new().post("/buy", buy))
    let _ = client.post("/buy").send().expect_status(409).expect_contains("sold_out")
}
```

**A panic in a handler ends the whole process.** Never `unwrap` anything a
request can influence; return an `Error`. In production run under a supervisor
(`turnip serve ./app`, systemd, or a container restart policy).

## Validation

List `Validate` on the struct and annotate its fields. `Json`, `Form`, and
`Query` check it before the handler runs and answer 422 with every violation and
its JSON pointer.

```carrot
use turnip.{App, Json, TestClient, Validate, Violations, email, length, range}

struct NewUser : Serialize, Deserialize, Validate {
    #[length(min: 1, max: 20)] name: String,
    #[email] email: String,
    #[range(min: 13.0)] age: u8,
}

// A rule across fields: leave `Validate` out of the list and write it.
struct Signup : Deserialize {
    #[length(min: 8)] password: String,
    repeat: String,
}

Signup : Validate {
    fn rules(&self, violations: &mut Violations) {
        if self.password != self.repeat {
            violations.add("/repeat", "mismatch", "must match the password")
        }
    }
}

fn app(): App {
    App
        .new()
        .post("/users", |body: Json<NewUser>| { body.value.name.clone() })
        .post("/signup", |_body: Json<Signup>| {})
}

test "every wrong field is reported" {
    let client = TestClient.new(app())
    let bad = NewUser { name: String.new(), email: "nope".to_string(), age: 9 }
    let _ = client
        .post("/users")
        .json(&bad)
        .send()
        .expect_status(422)
        .expect_contains("\"/name\"")
        .expect_contains("\"/email\"")
}
```

Rules: `length`, `items`, `range` (bounds written `1.0`), `not_blank`, `email`,
`url`, `pattern("regex")`, `one_of("a,b")`, `required`, `matches_field`,
`check(fn)`, `check_number(fn)`, and `nested`. A struct without `Validate`
accepts whatever parses.

## Services and Shared State

The container holds one value per type, built once at start-up. A
`struct T : Service` or `: Controller` declares what it needs as `Shared<U>`
fields. Shared values must be `Send + Sync`: use `Mutex`, `RwLock`, or an atomic
to change them.

```carrot
use std.sync.Mutex

use turnip.{App, Controller, Service, TestClient, post, routes}

struct Counter {
    hits: Mutex<u64>,
}

struct Visits : Service {
    counter: Shared<Counter>,
}

Visits {
    fn add(&self): u64 {
        self.counter.get().hits.lock(|n|: u64 {
            *n += 1
            *n
        })
    }
}

#[routes("/visits")]
struct Api : Controller {
    visits: Shared<Visits>,
}

Api {
    #[post("/")]
    fn record(&self): String {
        format("{}", self.visits.get().add())
    }
}

fn app(): App {
    App.new().provide(Counter { hits: Mutex.new(0) }).service<Visits>().controller<Api>()
}

test "the counter is shared" {
    let client = TestClient.new(app())
    let _ = client.post("/visits").send().expect_text("1")
    let _ = client.post("/visits").send().expect_text("2")
}
```

`provide(value)` registers a value (`provide<any I>(value)` as an interface),
`service<T>()` a service, `factory(make)` a computed one, and `replace<T>(fake)`
swaps one in a test.

## Configuration

Later sources win: defaults and `App.default_setting`, `turnip.toml`,
`turnip.<profile>.toml`, `.env`, `TURNIP_*` variables (`server.port` is
`TURNIP_SERVER__PORT`), then `App.set(key, value)`. The profile is `dev` in a
debug build, `release` with `--release`, and `test` under `TestClient`. Keep
secrets in the environment. `#[value("shop.motto")]` fills one field of a
service, and a `struct X : Deserialize, Settings` with `#[settings("shop")]`
binds a section.

Common keys: `server.host`, `server.port`, `server.max_body_bytes` (1 MiB),
`server.trusted_proxies`, `server.tls.cert`/`.key`, `database.url`,
`json.ignore_unknown_fields`, `mail.transport`.

## Database

`App.database` provides a pool; a handler that takes `Tx` runs in one
transaction that commits on a success and rolls back on an error or a status of
400 or above. Turnip has no ORM: write SQL with `?` parameters for every
dialect, and never build it from input.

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
    App
        .new()
        .set("database.url", ":memory:")
        .database<sqlite.Options>(db.Dialect.Sqlite, connect)
        .migrate([notes].to_list())
        .post("/notes", add)
}

test "a note is saved" {
    let _ = TestClient.new(app()).post("/notes").send().expect_text("saved")
}
```

A service can hold `Shared<Db>` and call `query`/`execute` itself (see the
`TodoRepo` in `examples/todo_api`). For a list, take `PageQuery` and return
`page.of<T>(items, total)`.

## Layers, Sessions, and Sign-in

`App.new()` installs a request id, one log line per request, safe headers, and
problem bodies for bare errors; `App.bare()` installs nothing. Add others with
`App.layer(..)` (the first added is outermost): `Cors`, `RateLimit`, `Compress`,
`Metrics`, `Timeout`, `ETag`, `SessionLayer`, `Authenticate`. Per route, use
`#[rate_limit(limit: 5, per_seconds: 60)]`, `#[timeout(ms: 500)]`,
`#[body_limit(bytes: 4096)]`, `#[cache(seconds: 30)]`, or `#[layer(T)]`. A layer
of your own:

```carrot
use turnip.{App, Layer, Next, Request, Response, TestClient}

struct Stamp {}

Stamp : Layer {
    fn handle(&self, req: &mut Request, next: &Next): Response {
        next.run(req).with_header("X-App", "shop")
    }
}

test "the layer runs" {
    let app = App.new().layer(Stamp {}).get("/", || { "hi".to_string() })
    let _ = TestClient.new(app).get("/").send().expect_header("X-App", "shop")
}
```

Nothing is protected until you say so. Guards (`SessionGuard`, `BearerGuard`,
`BasicGuard`, `ApiKeyGuard`) find the user, `Auth<U>` requires one, and
`#[authenticated]`, `#[roles("admin")]`, `#[can("posts.edit")]`, and `#[public]`
set access on a controller or method:

```carrot
use turnip.{
    App,
    Auth,
    Authenticate,
    Identity,
    MemorySessionStore,
    Request,
    SessionGuard,
    SessionLayer,
    TestClient,
    login,
}

fn load_user(id: str): Option<Identity> {
    Option.Some(Identity.new(id).role("member"))
}

fn app(): App {
    App
        .new()
        .layer(SessionLayer.new(MemorySessionStore.new(10000)))
        .layer(Authenticate.new().guard<Identity, SessionGuard<Identity>>(SessionGuard<Identity>.new(load_user)))
        .post("/login", |req: &Request| {
            // Check the password with `PasswordHasher` first, throttled by `LoginThrottle`.
            login(req, &Identity.new("ana"))
            "signed in".to_string()
        })
        .get("/me", |who: Auth<Identity>| { who.user.id.clone() })
}

test "only a signed-in user has a profile" {
    let client = TestClient.new(app())
    let _ = client.get("/me").send().expect_status(401)
    let _ = client.post("/login").send().expect_status(200)
    let _ = client.get("/me").send().expect_text("ana")
}
```

With `SessionLayer`, an unsafe request that carries the session cookie also needs
the CSRF token: `{{ csrf_field }}` in a form, or the `X-CSRF-Token` header. In a
test, `client.csrf()` gives one and `client.acting_as(user)` signs requests in.

## Pages, Real Time, and Background Work

- **Views:** `.views(Views.dir("views"))` and `View("home", data)` render an
  auto-escaped template. In a `.html` file write `{{ name }}`; inside a Carrot
  string literal, every brace is doubled (`{{{{ name }}}}`).
- **Files:** `.assets("/assets", StaticFiles.dir("public"))`; `Multipart` for
  uploads, `LocalStorage` to keep them.
- **WebSocket and SSE:** take `WebSocketUpgrade` and return
  `ws.on_upgrade(|socket: Socket| { ... })`; return `Sse.spawn(state, run)` for
  events; `Hub<T>` broadcasts to rooms.
- **Jobs:** `T : Job`, `app.job<T>()`, then `queue.get().push(&job)?` from a
  `State<Queue>`. Delivery is **at least once**, so `run` must be idempotent.
  `#[scheduled(cron: "0 3 * * *")]` and `#[on_event]` annotate service methods.
- **OpenAPI:** `.openapi(ApiInfo.new("Shop", "1.0.0"))` serves `/openapi.json`
  and `/docs` from the handler types and doc comments.
- **Operations:** `/health/live` and `/health/ready` exist by default;
  `Metrics.new()` serves `/metrics` with no access control.

```carrot
use turnip.{App, Error, Job, JobContext, Queue, State, TestClient}

struct Welcome : Serialize, Deserialize {
    user: u64,
}

Welcome : Job {
    fn run(&self, ctx: &JobContext): Result<(), Error> {
        ctx.check()
    }
}

fn signup(queue: State<Queue>): Result<String, Error> {
    let _ = queue.get().push(&Welcome { user: 1 })?
    Result.Ok("ok".to_string())
}

test "the job runs" {
    let client = TestClient.new(App.new().job<Welcome>().post("/signup", signup))
    let _ = client.post("/signup").send().expect_text("ok")
    assert_eq(client.work_jobs(), 1)?
}
```

## Testing

`TestClient.new(app)` uses the `test` profile, opens no socket, and keeps
cookies. Build a request with `header`, `bearer`, `cookie`, `text`, `json(&v)`,
`form([("k", "v")])`, or `multipart`, then `send()`. Check it with
`expect_status`, `expect_text`, `expect_contains`, `expect_header`, and
`expect_json`, or read `.json<T>()` and `.header(name)`. Each test runs in its
own empty directory, so a SQLite file named `test.db` is private to it, and a
`turnip.toml` in the package is **not** read: set what a test needs with
`app().set(key, value)`.

`client.run_scheduled()` runs due schedules, `client.get("/ws").websocket()`
speaks WebSocket, and `app.start("127.0.0.1:0")` serves on a real socket.

## The `turnip` Command

It is the `turnip_cli` package of a Carrot checkout. Install it from a checkout
that matches the compiler:

```sh
CARROT_PACKAGES="$PWD/packages" carrot install --path packages/turnip-cli --offline
```

| Command | Does |
| --- | --- |
| `turnip new shop --template api` | a project with tests (`api`, `web`, or `minimal`) |
| `turnip dev` | build, run, and restart on every change |
| `turnip make controller Orders` | adds a `controller`, `service`, `job`, `migration`, `layer`, or `test` |
| `turnip routes`, `turnip config` | the real routes; the settings and their sources |
| `turnip openapi --check openapi.json` | fails when the committed document is stale |
| `turnip migrate up` | migrations (the app must provide `Migrations`) |
| `turnip build`, `turnip serve ./app` | an optimized executable; run one with restarts |

The app works without it: `carrot run .` and `carrot test .` are enough.
