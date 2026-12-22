# turnip

The web framework of Carrot (`spec/turnip.md`), built on [`http`](../http/README.md). Turnip is part of an experimental
language and is not a security claim.

```
use turnip
```

An official package is never declared in `carrot.toml`. `server.tls` uses the `tls` package, so linking needs OpenSSL 3.

## A first application

A controller is a struct with annotated methods. A function or a closure is a route too.

```
use turnip.{App, Controller, Error, Json, get, post, routes, status}

struct User : Serialize, Deserialize, Clone {
    name: String,
}

#[routes("/users")]
struct Users : Controller {}

Users {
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

fn main(): Result<()> {
    App.new().controller<Users>().get("/", || { "Hello, World!".to_string() }).run()
}
```

[`examples/hello`](examples/hello/src/main.ct) adds a shared repository from the container and a test.

## Handler parameters

A name in the route's path is a path parameter (`id: u64`, `name: str`). `Json<T>`, `Form<T>`, `Query<T>`, `Path<T>`,
`http.Headers`, `Cookies`, `Multipart`, `Bytes`, `Text`, `State<T>`, `Shared<T>`, and `&Request` extract themselves.
`Option<E>` and `Result<E, turnip.Error>` let a handler take the rejection. Another `FromParam` type is a query
parameter. `#[path]`, `#[query]`, `#[header]`, and `#[cookie]` on a parameter choose the source. A closure's `FromParam`
parameters take the path's parameters in order.

Mistakes that can be seen in the signature (a path that does not parse, a parameter nothing reads, a type that is not an
extractor, two body parameters, a `priv` route method) are compile-time errors. A missing dependency, two routes with
one shape, and a bad setting are reported together by `App.build`.

A handler that panics ends the process (`spec/tasks.md`, TK8). Run the server under a supervisor.

## Responses and errors

A handler returns `()` (204), an `IntoResponse` type, `(Status, T)`, `Option<T>` (`None` is 404), or
`Result<T, E>` with `E: IntoError`. `Error` is rendered as `application/problem+json`, or as a page for a client that
prefers HTML. The cause of a 5xx is logged and shown only in the `dev` profile. `App.on_error` may return `Option.None`
to keep that answer, and `App.login_redirect("/login")` sends a browser with a 401 there.

`Json(item).status(Status.CREATED).header("Location", url)` sets a status or a header and keeps the OpenAPI schema.
A controller `Posts` names its routes `posts.show` and so on (`#[route_name]` changes it); `req.path_to(name, params)`
and the template function `url_for` build their paths.

A query or a form leaves out the names it has no field for (`#[deny_unknown_fields]` refuses them); a JSON body refuses
them unless `json.ignore_unknown_fields` is set.

## Configuration

`turnip.toml`, `turnip.<profile>.toml`, `.env`, `TURNIP_*` variables (`TURNIP_SERVER__PORT`), and `App.set`, later
winning; `App.default_setting` gives a value they override. Without `App.profile`, `TURNIP_PROFILE`, or `app.profile`,
a build with debug assertions is `dev` and a release build is `release`, which shows no error causes. `spec/turnip.md` TN17 lists the keys. A `struct X : Settings` with `#[settings("mail")]` binds a section, and
`#[value("mail.from")]` fills one field of a service or a controller.

## Behind a proxy

Set `server.trusted_proxies` to the proxy's address. The proxy must pass the client's `Host` on and set the address and
scheme headers itself. nginx:

```nginx
proxy_set_header Host $host;
proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
proxy_set_header X-Forwarded-Proto $scheme;
```

Caddy's `reverse_proxy` does all of this by itself. `X-Forwarded-Host` is ignored unless
`server.trust_forwarded_host = true`; set that only when the proxy overwrites it (nginx:
`proxy_set_header X-Forwarded-Host $host;`).

## Testing

`TestClient.new(app)` sends requests with no socket and keeps cookies. `app.replace<T>(fake)` puts a fake in the
container, `acting_as(user)` signs requests in, and `client.csrf()` gives a token for a form. See `examples/hello`.

## Layers, sessions, and sign-in

`App.new()` sends the safe headers, gives each request an id, and logs one line per request. Add the rest with
`App.layer`: `RateLimit`, `Compress`, `Cors`, `Metrics`, and others (`spec/turnip.md`, TN9).

```carrot
use turnip.{App, Auth, Authenticate, Identity, MemorySessionStore, Request, SessionGuard, SessionLayer, login}

fn user(id: str): Option<Identity> {
    Option.Some(Identity.new(id).role("member"))
}

fn main(): Result<()> {
    App
        .new()
        .layer(SessionLayer.new(MemorySessionStore.new(10000)))
        .layer(Authenticate.new().guard<Identity, SessionGuard<Identity>>(SessionGuard<Identity>.new(user)))
        .post("/login", |req: &Request| {
            // Check the password with `PasswordHasher` first, and throttle with `LoginThrottle`
            // (`attempt(req, name)`, then `succeeded(req, name)`).
            login(req, &Identity.new("ana"))
            "signed in".to_string()
        })
        .get("/me", |who: Auth<Identity>| { who.user.id.clone() })
        .run()
}
```

On a method or a controller: `#[authenticated]`, `#[roles("admin")]`, `#[can("posts.edit")]`, `#[public]`,
`#[rate_limit(limit: 5, per_seconds: 60)]`, `#[timeout(ms: 500)]`, `#[body_limit(bytes: 1024)]`,
`#[cache(seconds: 30)]`, `#[cors(origin: "https://app.example")]`, `#[csrf_exempt]`, and `#[layer(T)]`.

## Validation and OpenAPI

```
struct NewUser : Deserialize, Validate {
    #[length(min: 1, max: 20)] name: String,
    #[email] email: String,
    #[range(min: 13.0)] age: u8,
}
```

`Json<NewUser>` answers 422 with every violation and its JSON pointer. Rules across fields go in
`NewUser : Validate { fn rules(&self, violations: &mut Violations) { .. } }`.

`app.openapi(ApiInfo.new("Shop", "1.0.0"))` serves the OpenAPI 3.1 document at `/openapi.json` and a page at `/docs`
(TN15 in `spec/turnip.md`).

## Background work and data

```carrot
use db
use sqlite
use turnip.{Job, JobContext, Service, on_event, scheduled}

struct Welcome : Serialize, Deserialize { user: u64 }
Welcome : Job {
    fn run(&self, ctx: &JobContext): Result<(), turnip.Error> { Result.Ok(()) }
}

struct SignedUp : Serialize, Deserialize { user: u64 }

struct Accounts : Service {}
Accounts {
    #[scheduled(cron: "0 3 * * *")]
    fn prune(&self) {}
    #[on_event(queued: true)]
    fn greet(&self, event: &SignedUp) {}
}

let app = turnip.App.new()
    .set("database.url", ":memory:")
    .database<sqlite.Options>(db.Dialect.Sqlite, |url: str|: Result<sqlite.Options, String> {
        Result.Ok(sqlite.Options.new(url))
    })
    .sql_jobs()
    .job<Welcome>()
    .service<Accounts>()
```

Jobs are delivered at least once, so `run` must be idempotent. A handler that takes `turnip.Tx` commits on a success
and rolls back on an error. `Cache`, `Mailer`, `Page<T>`, and `LocalStorage` are described in `spec/turnip.md`
(TN19, TN20).

## Pages, files, and real time

```carrot
use turnip.{App, Socket, Sse, SseEvent, SseSender, StaticFiles, View, Views, WebSocketUpgrade}

struct Home : Serialize { name: String }

let app = App.new()
    .views(Views.dir("templates"))
    .assets("/assets", StaticFiles.dir("public"))
    .get("/", || { View("home", Home { name: "Ada".to_string() }) })
    .get("/ws", |ws: WebSocketUpgrade| {
        ws.on_upgrade(|socket: Socket| {
            let mut socket = socket
            while let Option.Some(message) = socket.recv() {
                let _ = socket.send(message)
            }
        })
    })
    .get("/ticks", || {
        Sse.spawn(3, |count: i32, tx: SseSender| {
            for i in 0..count {
                if !tx.send(SseEvent.new(format("{}", i).as_str())) {
                    break
                }
            }
        })
    })
```

`Flash`, `Redirect.back`, `Download`, and `Hub<T>` are described in `spec/turnip.md` (TN13, TN14).

## Extending turnip

| To add | Use |
| --- | --- |
| a handler parameter | implement `FromRequest`: `fn from_request(req: &Request, name: str): Result<Self, Error>`, and optionally `describe_param(param: &mut ParamMeta)`, `requires(deps: &mut Dependencies)`, `policy(body: &mut BodyPolicy)`; mark a body consumer `BodyExtractor` |
| a path or query type | implement `FromParam`: `from_param(text: str): Result<Self, String>` and optionally `param_schema(): Schema` |
| a response type | implement `IntoResponse`: `to_response(self): Response` and optionally `describe_response(meta: &mut ResponseMeta)` |
| an error type | implement `IntoError`: `into_error(self): Error` |
| a layer | implement `Layer`: `handle(&self, req: &mut Request, next: &Next): Response`; use `App.layer`, or `Service` and `#[layer(T)]` |
| a validation rule | write `T : Validate { fn rules(&self, violations: &mut Violations) }` |
| a type's schema | implement `Describe`: `schema(): Schema` |
| a settings section | `Settings` with `#[settings("key")]` |
| a route annotation | declare it in `src/annotations.ct`, write `apply_<name><C>(m: &MethodInfo, def: &mut RouteDef)`, and call it from `apply_annotations`; keep what it says in `def.meta.facts` (a `TypeMap`) |
| per-request data | `req.insert(value)` in a layer, `req.get<T>()` later (`T: Clone`) |
| a view of every route | `req.app().routes`, each with `def.method`, `def.pattern`, `def.name`, `def.controller`, `def.handler_name`, and `def.meta` (parameters, body, response, status, facts) |

Services come from `App.provide`, `App.factory`, or `App.service<T>()` for a `struct T : Service`. `App.on_start`,
`App.on_stop`, `App.health_check`, `App.on_error`, and `App.fallback` are the application's hooks.
